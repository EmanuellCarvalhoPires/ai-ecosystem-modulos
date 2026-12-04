//! Regras das tools do módulo `ai-ecosystem-codigo` (AIE-211), sem dependência do runtime
//! assíncrono: cada tool recebe o contexto e os argumentos e devolve texto ou erro.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::acerto::{self, FontesSessoes};
use crate::atualizacao::{
    agrupar_em_blocos, localizar_cli, localizar_python, preparar_blocos, Atualizacoes,
    LIMITE_PADRAO,
};
use crate::busca::{self, EstadoGrafo, FonteSpeckit, Pedido};
use crate::consulta::{self, OpcoesCaminho, OpcoesNo};
use crate::frescor;
use crate::grafo::CacheGrafos;
use crate::impacto::{self, Opcoes};
use crate::localizar::{self, Repositorio};
use crate::pontes;
use crate::speckit;
use crate::texto::cache_global;

/// Ids das tools do módulo.
pub const TOOLS: &[&str] = &[
    "code_search",
    "code_node",
    "code_path",
    "code_graph_status",
    "code_impact",
    "code_tauri_links",
    "code_graph_update",
    "code_search_report",
];

/// O que as tools precisam: onde procurar os grafos e o estado compartilhado do módulo.
#[derive(Clone)]
pub struct ContextoCodigo {
    pub cofre: PathBuf,
    pub pastas_projeto: Vec<PathBuf>,
    pub limite_resposta: usize,
    pub cache: Arc<CacheGrafos>,
    pub atualizacoes: Arc<Atualizacoes>,
    /// Sessões e Inspector que o relatório de acerto da `code_search` lê (AIE-225).
    pub sessoes: FontesSessoes,
}

fn texto(args: &Value, chave: &str) -> Option<String> {
    args.get(chave)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

fn booleano(args: &Value, chave: &str) -> bool {
    args.get(chave).and_then(Value::as_bool).unwrap_or(false)
}

fn numero(args: &Value, chave: &str) -> Option<u64> {
    args.get(chave).and_then(Value::as_u64)
}

/// Lista de textos de um argumento: aceita a lista JSON ou um texto separado por vírgulas.
fn lista_de_textos(args: &Value, chave: &str) -> Vec<String> {
    match args.get(chave) {
        Some(Value::Array(itens)) => itens
            .iter()
            .filter_map(Value::as_str)
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect(),
        Some(Value::String(texto)) => texto
            .split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

fn cortar(texto: String, limite: usize) -> String {
    if limite == 0 || texto.chars().count() <= limite {
        return texto;
    }
    let mut cortado: String = texto.chars().take(limite).collect();
    cortado.push_str("\n…(resposta cortada no limite do app; refine com `depth`, `limit` ou um alvo mais específico)");
    cortado
}

fn repositorio(ctx: &ContextoCodigo, args: &Value) -> Result<Repositorio, String> {
    localizar::resolver(
        texto(args, "path").as_deref(),
        &ctx.cofre,
        &ctx.pastas_projeto,
    )
}

fn cabecalho(repo: &Repositorio, frescor: &frescor::Frescor) -> String {
    format!(
        "Repositório: {} (achado por {})\nGrafo: {}\n",
        repo.raiz.display(),
        repo.origem,
        frescor.resumo()
    )
}

/// `code_search` (AIE-218): acha o repositório como as outras tools `code_*`, lê o índice de
/// texto em cache e devolve o texto compacto e o conteúdo estruturado.
fn buscar_arquivos(ctx: &ContextoCodigo, args: &Value) -> Result<(String, Value), String> {
    let pedido = texto(args, "request").ok_or_else(|| {
        "informe `request`: o pedido em linguagem natural (o texto do ticket ou da demanda)"
            .to_string()
    })?;
    // Sem grafo a busca responde só por texto (aviso `no_graph`): o repositório não precisa de
    // `graphify-out/graph.json`, ao contrário das outras tools `code_*`.
    let repo = localizar::resolver_para_busca(
        texto(args, "path").as_deref(),
        &ctx.cofre,
        &ctx.pastas_projeto,
    )?;
    let (indice, _, _) = cache_global().obter(&repo.raiz);
    // Grafo lido (em cache) e arquivos de código mudados depois dele.
    let mut motivo_sem_grafo: Option<String> = None;
    let grafo = if repo.tem_grafo() {
        match ctx.cache.obter(&repo.grafo) {
            Ok(grafo) => Some(grafo),
            Err(erro) => {
                motivo_sem_grafo = Some(format!("não consegui ler o graph.json: {erro}"));
                None
            }
        }
    } else {
        None
    };
    let alterados = grafo
        .as_ref()
        .map(|g| frescor::avaliar(&repo, g).alterados)
        .unwrap_or_default();
    let estado = match &grafo {
        Some(grafo) => EstadoGrafo::Presente {
            grafo,
            alterados: &alterados,
        },
        None => EstadoGrafo::Ausente(motivo_sem_grafo.as_deref()),
    };
    let achado_por = if repo.origem.starts_with("caminho ") {
        String::new()
    } else {
        format!(" (achado por {})", repo.origem)
    };
    let cabecalho = format!("Repositório: {}{achado_por}", repo.raiz.display());
    // Monorepo: um `path` dentro de um subprojeto (pasta com manifesto abaixo da raiz) limita a
    // busca a ele quando não vem `folder` (aviso `subproject_scope`).
    let subprojeto =
        localizar::escopo_do_subprojeto(&repo, texto(args, "path").as_deref(), &ctx.cofre);
    let pedido = Pedido {
        pedido,
        termos: lista_de_textos(args, "terms"),
        pasta: texto(args, "folder"),
        subprojeto,
        extensoes: lista_de_textos(args, "extensions"),
        limite: numero(args, "limit"),
    };
    let maximo = match ctx.limite_resposta {
        0 => busca::MAXIMO_CARACTERES,
        limite => limite.min(busca::MAXIMO_CARACTERES),
    };
    // Projeto do cofre (pelo `.graphify` ou pelo nome) e a Documentação Speckit dele: contexto,
    // nunca ranking de arquivos. A leitura do git do `stale_speckit` não usa o cofre de segredos.
    let abertura = speckit::abrir(&repo.raiz, &ctx.cofre);
    let resposta = busca::buscar_com_speckit(
        &indice,
        &cabecalho,
        &pedido,
        &estado,
        FonteSpeckit::Consultado(&abertura),
        maximo,
    )?;
    Ok((resposta.texto, resposta.estruturado))
}

fn status(ctx: &ContextoCodigo, args: &Value) -> Result<String, String> {
    let repo = repositorio(ctx, args)?;
    let grafo = ctx.cache.obter(&repo.grafo)?;
    let frescor = frescor::avaliar(&repo, &grafo);
    let ruido = (0..grafo.nos.len()).filter(|n| grafo.eh_ruido(*n)).count();
    let mut saida = cabecalho(&repo, &frescor);
    saida.push_str(&format!(
        "Nós: {} ({} de ruído: bibliotecas externas e referências sem arquivo, fora das análises). Arestas: {}. Arquivos: {}.\n",
        grafo.nos.len(),
        ruido,
        grafo.arestas.len(),
        grafo.arquivos().count()
    ));
    if !frescor.alterados.is_empty() {
        let amostra: Vec<&str> = frescor
            .alterados
            .iter()
            .take(20)
            .map(String::as_str)
            .collect();
        saida.push_str(&format!(
            "Arquivos de código mudados depois do grafo (as análises deles podem estar erradas):\n  {}{}\n",
            amostra.join("\n  "),
            if frescor.alterados.len() > 20 {
                format!("\n  (+{} omitidos)", frescor.alterados.len() - 20)
            } else {
                String::new()
            }
        ));
    }
    match ctx.atualizacoes.estado(&repo.raiz) {
        Some(trabalho) => saida.push_str(&trabalho.resumo()),
        None if frescor.desatualizado() => saida.push_str(
            "Para atualizar: code_graph_update (reextrai em segundo plano só os arquivos mudados, por blocos, sem LLM).",
        ),
        None => {}
    }
    Ok(saida)
}

fn impacto(ctx: &ContextoCodigo, args: &Value) -> Result<String, String> {
    let alvo = texto(args, "target").ok_or_else(|| {
        "informe `target`: símbolo, `arquivo::símbolo`, id do nó ou caminho de arquivo".to_string()
    })?;
    let repo = repositorio(ctx, args)?;
    let grafo = ctx.cache.obter(&repo.grafo)?;
    let frescor = frescor::avaliar(&repo, &grafo);
    let opcoes = Opcoes {
        profundidade: numero(args, "depth").map_or(2, |n| n as usize),
        incluir_ruido: booleano(args, "include_noise"),
        todos_os_candidatos: booleano(args, "all_matches"),
        limite: numero(args, "limit").map_or(80, |n| n.max(1) as usize),
        busca_no_codigo: args
            .get("search_code")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    };
    let pontes = pontes::varrer(&repo.raiz);
    let analise = impacto::analisar(&grafo, &repo.raiz, &pontes, &alvo, &opcoes)?;
    let mut saida = cabecalho(&repo, &frescor);
    let alterados_do_alvo: Vec<&str> = analise
        .alvos
        .iter()
        .filter_map(|a| grafo.nos[*a].arquivo.as_deref())
        .filter(|a| frescor.alterados.iter().any(|x| x == a))
        .collect();
    if !alterados_do_alvo.is_empty() {
        saida.push_str(&format!(
            "ATENÇÃO: o arquivo do alvo mudou depois do grafo ({}); a análise pode estar incompleta.\n",
            alterados_do_alvo.join(", ")
        ));
    }
    saida.push_str(&impacto::formatar(&grafo, &analise, &opcoes));
    Ok(saida)
}

/// `code_node` (AIE-221): detalhes de um símbolo e das arestas que entram e saem dele.
fn detalhar_no(ctx: &ContextoCodigo, args: &Value) -> Result<String, String> {
    let alvo = texto(args, "target").ok_or_else(|| {
        "informe `target`: símbolo, `arquivo::símbolo`, id do nó ou caminho de arquivo".to_string()
    })?;
    let repo = repositorio(ctx, args)?;
    let grafo = ctx.cache.obter(&repo.grafo)?;
    let frescor = frescor::avaliar(&repo, &grafo);
    let opcoes = OpcoesNo {
        relacao: texto(args, "relation"),
        limite: numero(args, "limit")
            .map_or(consulta::LIMITE_ARESTAS_PADRAO, |n| n.max(1) as usize),
        incluir_ruido: booleano(args, "include_noise"),
    };
    let (indice, corpo) = consulta::consultar_no(&grafo, &alvo, &opcoes)?;
    let mut saida = cabecalho(&repo, &frescor);
    if grafo.nos[indice]
        .arquivo
        .as_deref()
        .is_some_and(|a| frescor.alterados.iter().any(|x| x == a))
    {
        saida.push_str(&format!(
            "ATENÇÃO: o arquivo do nó mudou depois do grafo ({}); linhas e arestas podem estar velhas.\n",
            grafo.nos[indice].arquivo.as_deref().unwrap_or_default()
        ));
    }
    saida.push_str(&corpo);
    Ok(saida)
}

/// `code_path` (AIE-221): o caminho mais curto entre dois pontos do grafo.
fn caminho_entre(ctx: &ContextoCodigo, args: &Value) -> Result<String, String> {
    let de = texto(args, "from").ok_or_else(|| {
        "informe `from`: o ponto de partida (símbolo, `arquivo::símbolo`, id do nó ou arquivo)"
            .to_string()
    })?;
    let para = texto(args, "to").ok_or_else(|| {
        "informe `to`: o ponto de chegada (símbolo, `arquivo::símbolo`, id do nó ou arquivo)"
            .to_string()
    })?;
    let repo = repositorio(ctx, args)?;
    let grafo = ctx.cache.obter(&repo.grafo)?;
    let frescor = frescor::avaliar(&repo, &grafo);
    let opcoes = OpcoesCaminho {
        sem_direcao: booleano(args, "undirected"),
        incluir_ruido: booleano(args, "include_noise"),
    };
    let (nos, corpo) = consulta::consultar_caminho(&grafo, &de, &para, &opcoes)?;
    let mut saida = cabecalho(&repo, &frescor);
    let alterados: Vec<&str> = nos
        .iter()
        .filter_map(|n| grafo.nos[*n].arquivo.as_deref())
        .filter(|a| frescor.alterados.iter().any(|x| x == a))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    if !alterados.is_empty() {
        saida.push_str(&format!(
            "ATENÇÃO: arquivos do caminho mudaram depois do grafo ({}); o caminho pode estar velho.\n",
            alterados.join(", ")
        ));
    }
    saida.push_str(&corpo);
    Ok(saida)
}

fn pontes_tauri(ctx: &ContextoCodigo, args: &Value) -> Result<String, String> {
    let repo = repositorio(ctx, args)?;
    let pontes = pontes::varrer(&repo.raiz);
    let mut saida = format!(
        "Repositório: {} (lido do código atual, não do grafo)\n",
        repo.raiz.display()
    );
    saida.push_str(&pontes.relatorio(
        texto(args, "command").as_deref(),
        booleano(args, "only_unmatched"),
        numero(args, "limit").map_or(60, |n| n.max(1) as usize),
    ));
    Ok(saida)
}

fn atualizar(ctx: &ContextoCodigo, args: &Value) -> Result<String, String> {
    let repo = repositorio(ctx, args)?;
    let limite = numero(args, "timeout_minutes")
        .map(|m| Duration::from_secs(m.clamp(1, 120) * 60))
        .unwrap_or(LIMITE_PADRAO);
    let completo = texto(args, "mode").as_deref() == Some("full");
    if completo {
        let cli = localizar_cli();
        ctx.atualizacoes.iniciar(
            &repo.raiz,
            &cli,
            &[OsString::from("update"), OsString::from(".")],
            limite,
        )?;
        return Ok(format!(
            "Atualização completa iniciada em segundo plano: `graphify update .` em {} (tempo-limite {} min). Atenção: em repositórios grandes o modo completo pode travar no resolvedor de chamadas cruzadas e parar no tempo-limite; o padrão (`mode: \"changed\"`) atualiza por blocos. Acompanhe com code_graph_status.",
            repo.raiz.display(),
            limite.as_secs() / 60
        ));
    }
    let grafo = ctx.cache.obter(&repo.grafo)?;
    let frescor = frescor::avaliar(&repo, &grafo);
    if frescor.sem_git {
        return Err("o repositório não é git (ou o git não está no PATH): não há como saber o que mudou. Use `mode: \"full\"`.".into());
    }
    if frescor.alterados.is_empty() {
        return Ok(format!(
            "Nada a atualizar: nenhum arquivo de código mudou depois do grafo ({}).",
            frescor.resumo()
        ));
    }
    let python = localizar_python(&repo.raiz).ok_or_else(|| {
        "não achei o Python do Graphify (graphify-out/.graphify_python nem a instalação do uv). Use `mode: \"full\"` ou reinstale o Graphify.".to_string()
    })?;
    let blocos = agrupar_em_blocos(&frescor.alterados);
    let argumentos = preparar_blocos(&repo.raiz, &blocos)?;
    ctx.atualizacoes
        .iniciar(&repo.raiz, &python, &argumentos, limite)?;
    Ok(format!(
        "Atualização do grafo iniciada em segundo plano em {}: {} arquivo(s) de código mudados em {} bloco(s) (~1 min por bloco; tempo-limite {} min). Só reextrai o código (AST, sem LLM); as comunidades e os nomes anteriores são reaproveitados; documentos e .pen continuam do último build semântico. Acompanhe com code_graph_status; as próximas consultas releem o graph.json quando ele mudar.",
        repo.raiz.display(),
        frescor.alterados.len(),
        blocos.len(),
        limite.as_secs() / 60
    ))
}

/// Resposta de uma tool: o texto e, quando a tool tem contrato estruturado (`code_search`), o
/// mesmo conteúdo para o `structuredContent`.
pub struct Saida {
    pub texto: String,
    pub estruturado: Option<Value>,
}

/// Executa a tool e devolve o texto e o conteúdo estruturado (se a tool tiver) ou a mensagem de
/// erro.
pub fn executar_estruturado(
    ctx: &ContextoCodigo,
    tool: &str,
    args: &Value,
) -> Result<Saida, String> {
    if tool == "code_search" {
        // O corte de 6.000 caracteres é da própria tool (nunca corta o grupo editar).
        let (texto, estruturado) = buscar_arquivos(ctx, args)?;
        return Ok(Saida {
            texto,
            estruturado: Some(estruturado),
        });
    }
    if tool == "code_search_report" {
        // Só leitura: lê as sessões e o Inspector, nunca grava; sem corte do limite do app, o
        // relatório já limita a lista de chamadas sem acerto (`limit`).
        let (texto, estruturado) = acerto::executar(&ctx.sessoes, args)?;
        return Ok(Saida {
            texto,
            estruturado: Some(estruturado),
        });
    }
    let resposta = match tool {
        "code_graph_status" => status(ctx, args),
        "code_impact" => impacto(ctx, args),
        "code_node" => detalhar_no(ctx, args),
        "code_path" => caminho_entre(ctx, args),
        "code_tauri_links" => pontes_tauri(ctx, args),
        "code_graph_update" => atualizar(ctx, args),
        outra => Err(format!(
            "tool desconhecida no módulo de grafo de código: {outra}"
        )),
    }?;
    Ok(Saida {
        texto: cortar(resposta, ctx.limite_resposta),
        estruturado: None,
    })
}

/// Executa a tool e devolve o texto da resposta (ou a mensagem de erro).
pub fn executar(ctx: &ContextoCodigo, tool: &str, args: &Value) -> Result<String, String> {
    executar_estruturado(ctx, tool, args).map(|saida| saida.texto)
}
