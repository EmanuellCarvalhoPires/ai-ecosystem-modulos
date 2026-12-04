//! Avalia cada chamada da `code_search` de uma sessão: o que o agente leu e editou depois dela,
//! dentro do mesmo repositório, comparado com o grupo editar.

use std::collections::BTreeSet;

use ai_ecosystem_logs::ferramentas_sessao::{ChamadaFerramenta, SessaoFerramentas};
use chrono::{DateTime, Utc};
use serde_json::Value;

use super::caminhos::{eh_codigo, normalizar, resolver};
use super::resultado::{argumentos_da_busca, ler_resultado, ResultadoBusca};

/// Máximo de caracteres do pedido guardado em cada chamada avaliada.
const LIMITE_PEDIDO: usize = 160;
/// Chave dos repositórios que a resposta não identificou.
pub const SEM_REPOSITORIO: &str = "(repositório não identificado)";

/// Resultado de uma chamada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Desfecho {
    /// O agente editou ao menos um arquivo do grupo editar.
    Acerto,
    /// Não editou nenhum candidato do editar, mas leu ao menos um.
    SoLeitura,
    /// Não leu nem editou nenhum candidato do editar.
    SemAcerto,
    /// A `code_search` devolveu erro (pedido vazio, repositório ambíguo...).
    ComErro,
    /// A sessão não guarda o resultado, ou o texto não é uma resposta da `code_search`.
    Ilegivel,
}

/// Uma chamada da `code_search` com o que veio depois dela.
#[derive(Debug, Clone, PartialEq)]
pub struct ChamadaAvaliada {
    pub agente: &'static str,
    pub sessao: String,
    pub subagente: Option<String>,
    pub momento: Option<DateTime<Utc>>,
    /// Raiz do repositório como a resposta a escreveu.
    pub repositorio: String,
    pub pedido: String,
    pub termos: usize,
    pub desfecho: Desfecho,
    /// Arquivos do grupo editar (relativos, minúsculos, com `/`).
    pub editar: Vec<String>,
    /// Quantos arquivos os outros grupos trouxeram.
    pub duvidosos: usize,
    pub testes: usize,
    pub referencia: usize,
    pub avisos: Vec<String>,
    /// Arquivos do repositório editados depois da chamada (todos os tipos).
    pub editados: Vec<String>,
    /// Editados de tipos que o índice de texto cobre (`texto::EXTENSOES_TEXTO`): a base do recall.
    pub editados_codigo: Vec<String>,
    /// Editados que estavam no editar.
    pub acertos: Vec<String>,
    /// Candidatos do editar que o agente leu (ou editou) depois da chamada.
    pub lidos_ou_editados: Vec<String>,
    /// Editados de código que a resposta trouxe em outro grupo (duvidosos, teste, referência).
    pub editados_em_outro_grupo: Vec<String>,
    /// Editados de código que a resposta não trouxe em nenhum grupo.
    pub faltaram: Vec<String>,
    /// Do Inspector, quando a chamada foi achada lá.
    pub duracao_ms: Option<u64>,
    pub erro_inspector: Option<String>,
}

impl ChamadaAvaliada {
    /// Chamada com edição de código no repositório depois dela: a que dá para medir recall.
    pub fn avaliavel(&self) -> bool {
        matches!(
            self.desfecho,
            Desfecho::Acerto | Desfecho::SoLeitura | Desfecho::SemAcerto
        ) && !self.editados_codigo.is_empty()
    }

    /// Chamada com resposta lida (acerto, só leitura ou sem acerto).
    pub fn valida(&self) -> bool {
        matches!(
            self.desfecho,
            Desfecho::Acerto | Desfecho::SoLeitura | Desfecho::SemAcerto
        )
    }

    /// O agente leu ou editou ao menos um candidato do editar.
    pub fn seguida_de_leitura_ou_edicao(&self) -> bool {
        matches!(self.desfecho, Desfecho::Acerto | Desfecho::SoLeitura)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Acao {
    Editar,
    Ler,
}

struct Evento {
    ordem: usize,
    acao: Acao,
    caminho: String,
}

const FERRAMENTAS_EDITAR_CLAUDE: &[&str] = &["Edit", "Write", "MultiEdit"];
const FERRAMENTAS_EDITAR_ANTIGRAVITY: &[&str] = &[
    "edit_file",
    "write_file",
    "write_to_file",
    "replace_file_content",
    "multi_replace_file_content",
];
const FERRAMENTAS_LER_ANTIGRAVITY: &[&str] = &["read_file", "view_file"];
const CHAVES_DE_CAMINHO: &[&str] = &["TargetFile", "Path", "AbsolutePath", "file_path", "path"];

fn texto<'a>(valor: &'a Value, chave: &str) -> Option<&'a str> {
    valor
        .get(chave)
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
}

fn primeiro_caminho(entrada: &Value) -> Option<&str> {
    CHAVES_DE_CAMINHO.iter().find_map(|c| texto(entrada, c))
}

/// Arquivos que o `get_section` leu (`file` e `batch[].file`).
fn arquivos_do_get_section(argumentos: &Value) -> Vec<&str> {
    let mut arquivos: Vec<&str> = texto(argumentos, "file").into_iter().collect();
    if let Some(lote) = argumentos.get("batch").and_then(Value::as_array) {
        arquivos.extend(lote.iter().filter_map(|item| texto(item, "file")));
    }
    arquivos
}

fn termina_com(nome: &str, fim: &str) -> bool {
    nome.to_lowercase().ends_with(fim)
}

/// Leitura ou edição de arquivo que a chamada faz, com os caminhos como o agente os escreveu.
fn acao_da_chamada(c: &ChamadaFerramenta) -> Option<(Acao, Vec<&str>)> {
    let nome = c.nome.as_str();
    let entrada = &c.entrada;
    if FERRAMENTAS_EDITAR_CLAUDE.contains(&nome) {
        return texto(entrada, "file_path").map(|p| (Acao::Editar, vec![p]));
    }
    if nome == "NotebookEdit" {
        return texto(entrada, "notebook_path").map(|p| (Acao::Editar, vec![p]));
    }
    if nome == "Read" {
        return texto(entrada, "file_path").map(|p| (Acao::Ler, vec![p]));
    }
    if FERRAMENTAS_EDITAR_ANTIGRAVITY.contains(&nome) {
        return primeiro_caminho(entrada).map(|p| (Acao::Editar, vec![p]));
    }
    if FERRAMENTAS_LER_ANTIGRAVITY.contains(&nome) {
        return primeiro_caminho(entrada).map(|p| (Acao::Ler, vec![p]));
    }
    if termina_com(nome, "get_section") {
        let arquivos = arquivos_do_get_section(entrada);
        return (!arquivos.is_empty()).then_some((Acao::Ler, arquivos));
    }
    if nome == "call_mcp_tool"
        && termina_com(
            texto(entrada, "ToolName").unwrap_or_default(),
            "get_section",
        )
    {
        let arquivos = entrada
            .get("Arguments")
            .map(arquivos_do_get_section)
            .unwrap_or_default();
        return (!arquivos.is_empty()).then_some((Acao::Ler, arquivos));
    }
    None
}

fn recortar(texto: &str) -> String {
    let uma_linha = texto.split_whitespace().collect::<Vec<_>>().join(" ");
    if uma_linha.chars().count() <= LIMITE_PEDIDO {
        return uma_linha;
    }
    let mut curto: String = uma_linha.chars().take(LIMITE_PEDIDO - 1).collect();
    curto.push('…');
    curto
}

fn chave_do_caminho(caminho: &str) -> String {
    normalizar(caminho)
}

/// Conjunto de caminhos já normalizados (relativos e minúsculos).
fn conjunto(caminhos: &[String]) -> BTreeSet<String> {
    caminhos.iter().map(|c| chave_do_caminho(c)).collect()
}

/// Avalia todas as chamadas da `code_search` de uma sessão.
pub fn avaliar_sessao(sessao: &SessaoFerramentas) -> Vec<ChamadaAvaliada> {
    struct Busca<'a> {
        chamada: &'a ChamadaFerramenta,
        pedido: String,
        termos: usize,
        resultado: Option<ResultadoBusca>,
        raiz: Option<String>,
    }

    let buscas: Vec<Busca> = sessao
        .chamadas
        .iter()
        .filter_map(|chamada| {
            let argumentos = argumentos_da_busca(chamada)?;
            let resultado = chamada
                .resultado
                .as_deref()
                .filter(|_| !chamada.erro)
                .and_then(ler_resultado);
            let raiz = resultado
                .as_ref()
                .and_then(|r| r.repositorio.as_deref())
                .map(normalizar)
                .filter(|r| !r.is_empty());
            let termos = match argumentos.get("terms") {
                Some(Value::Array(lista)) => lista.len(),
                Some(Value::String(t)) => t.split(',').filter(|p| !p.trim().is_empty()).count(),
                _ => 0,
            };
            Some(Busca {
                chamada,
                pedido: recortar(texto(&argumentos, "request").unwrap_or_default()),
                termos,
                resultado,
                raiz,
            })
        })
        .collect();
    if buscas.is_empty() {
        return Vec::new();
    }

    let com_busca: BTreeSet<Option<&str>> = buscas
        .iter()
        .map(|b| b.chamada.subagente.as_deref())
        .collect();
    let mut avaliadas = Vec::with_capacity(buscas.len());
    for (posicao, busca) in buscas.iter().enumerate() {
        let c = busca.chamada;
        let mut avaliada = ChamadaAvaliada {
            agente: sessao.agente,
            sessao: sessao.id.clone(),
            subagente: c.subagente.clone(),
            momento: c.momento,
            repositorio: busca
                .resultado
                .as_ref()
                .and_then(|r| r.repositorio.clone())
                .unwrap_or_else(|| SEM_REPOSITORIO.to_string()),
            pedido: busca.pedido.clone(),
            termos: busca.termos,
            desfecho: Desfecho::Ilegivel,
            editar: Vec::new(),
            duvidosos: 0,
            testes: 0,
            referencia: 0,
            avisos: Vec::new(),
            editados: Vec::new(),
            editados_codigo: Vec::new(),
            acertos: Vec::new(),
            lidos_ou_editados: Vec::new(),
            editados_em_outro_grupo: Vec::new(),
            faltaram: Vec::new(),
            duracao_ms: None,
            erro_inspector: None,
        };
        if c.erro {
            avaliada.desfecho = Desfecho::ComErro;
            avaliadas.push(avaliada);
            continue;
        }
        let (Some(resultado), Some(raiz)) = (&busca.resultado, &busca.raiz) else {
            avaliadas.push(avaliada);
            continue;
        };
        avaliada.editar = resultado
            .editar
            .iter()
            .map(|c| chave_do_caminho(c))
            .collect();
        avaliada.duvidosos = resultado.duvidosos.len();
        avaliada.testes = resultado.testes.len();
        avaliada.referencia = resultado.referencia.len();
        avaliada.avisos = resultado.avisos.clone();

        // A janela vai até a próxima busca do mesmo autor no mesmo repositório.
        let fim = buscas[posicao + 1..]
            .iter()
            .find(|outra| {
                outra.chamada.subagente == c.subagente
                    && outra.raiz.as_deref() == Some(raiz.as_str())
            })
            .map_or(usize::MAX, |outra| outra.chamada.ordem);

        let mut editados: BTreeSet<String> = BTreeSet::new();
        let mut lidos: BTreeSet<String> = BTreeSet::new();
        for evento in eventos_depois(
            sessao,
            c.subagente.as_deref(),
            &com_busca,
            c.ordem,
            fim,
            raiz,
        ) {
            match evento.acao {
                Acao::Editar => {
                    editados.insert(evento.caminho);
                }
                Acao::Ler => {
                    lidos.insert(evento.caminho);
                }
            }
        }

        let editar = conjunto(&avaliada.editar);
        let outros: BTreeSet<String> = conjunto(
            &[
                resultado.duvidosos.clone(),
                resultado.testes.clone(),
                resultado.referencia.clone(),
            ]
            .concat(),
        );
        let editados_codigo: BTreeSet<&String> = editados.iter().filter(|e| eh_codigo(e)).collect();
        avaliada.acertos = editados.intersection(&editar).cloned().collect();
        avaliada.lidos_ou_editados = lidos
            .union(&editados)
            .filter(|p| editar.contains(*p))
            .cloned()
            .collect();
        avaliada.editados_em_outro_grupo = editados_codigo
            .iter()
            .filter(|e| !editar.contains(**e) && outros.contains(**e))
            .map(|e| (*e).clone())
            .collect();
        avaliada.faltaram = editados_codigo
            .iter()
            .filter(|e| !editar.contains(**e) && !outros.contains(**e))
            .map(|e| (*e).clone())
            .collect();
        avaliada.editados_codigo = editados_codigo.into_iter().cloned().collect();
        avaliada.editados = editados.into_iter().collect();
        avaliada.desfecho = if !avaliada.acertos.is_empty() {
            Desfecho::Acerto
        } else if !avaliada.lidos_ou_editados.is_empty() {
            Desfecho::SoLeitura
        } else {
            Desfecho::SemAcerto
        };
        avaliadas.push(avaliada);
    }
    avaliadas
}

/// Leituras e edições de arquivos do repositório de `raiz` entre as ordens `depois_de` (exclusive)
/// e `ate` (exclusive), com o caminho relativo à raiz. Edições que falharam não contam. Valem as
/// ações do mesmo autor (`autor`, `None` é o agente principal) e as de quem não chamou a
/// `code_search` na sessão (`com_busca`): o subagente que só executa o que o principal buscou.
fn eventos_depois(
    sessao: &SessaoFerramentas,
    autor: Option<&str>,
    com_busca: &BTreeSet<Option<&str>>,
    depois_de: usize,
    ate: usize,
    raiz: &str,
) -> Vec<Evento> {
    let mut eventos = Vec::new();
    for c in sessao.chamadas.iter().filter(|c| {
        c.ordem > depois_de
            && c.ordem < ate
            && (c.subagente.as_deref() == autor || !com_busca.contains(&c.subagente.as_deref()))
    }) {
        let Some((acao, caminhos)) = acao_da_chamada(c) else {
            continue;
        };
        if acao == Acao::Editar && c.erro {
            continue;
        }
        for caminho in caminhos {
            if let Some(relativo) = resolver(caminho, sessao.cwd.as_deref(), raiz) {
                eventos.push(Evento {
                    ordem: c.ordem,
                    acao,
                    caminho: relativo,
                });
            }
        }
    }
    eventos.sort_by_key(|e| e.ordem);
    eventos
}

#[cfg(test)]
mod testes {
    use std::path::PathBuf;

    use serde_json::json;

    use super::*;

    fn chamada(
        ordem: usize,
        nome: &str,
        entrada: Value,
        resultado: Option<&str>,
    ) -> ChamadaFerramenta {
        ChamadaFerramenta {
            ordem,
            momento: None,
            nome: nome.to_string(),
            entrada,
            resultado: resultado.map(str::to_string),
            erro: false,
            subagente: None,
        }
    }

    fn sessao(chamadas: Vec<ChamadaFerramenta>) -> SessaoFerramentas {
        SessaoFerramentas {
            agente: "claude",
            id: "s1".into(),
            cwd: Some("C:\\app".into()),
            caminho: PathBuf::new(),
            chamadas,
            grande_demais: false,
        }
    }

    const RESPOSTA: &str = "Repositório: C:\\app (achado por .graphify)\nEditar (3):\n1. [alta] src/a.rs L1\n2. [média] src/b.rs L2\n3. [média] ui/c.tsx L3\nDuvidosos (1): src/d.rs\nTeste (1):\n- [média] tests/t.rs — termos: x\nLer como referência (1):\n- src/r.rs — liga ao 1º do editar\n";

    fn busca(ordem: usize, resposta: &str) -> ChamadaFerramenta {
        chamada(
            ordem,
            "mcp__AI-Ecosystem__code_search",
            json!({"request": "mexer  na\ntela", "terms": ["a", "b"]}),
            Some(resposta),
        )
    }

    #[test]
    fn acerto_mede_recall_e_precisao_com_o_que_foi_editado_depois() {
        let s = sessao(vec![
            // antes da busca: não conta
            chamada(
                0,
                "Edit",
                json!({"file_path": "C:\\app\\ui\\c.tsx"}),
                Some("ok"),
            ),
            busca(1, RESPOSTA),
            chamada(
                2,
                "Read",
                json!({"file_path": "C:\\app\\src\\b.rs"}),
                Some("x"),
            ),
            chamada(
                3,
                "Edit",
                json!({"file_path": "c:/APP/src/a.rs"}),
                Some("ok"),
            ),
            chamada(
                4,
                "Edit",
                json!({"file_path": "C:\\app\\src\\d.rs"}),
                Some("ok"),
            ),
            chamada(
                5,
                "Edit",
                json!({"file_path": "C:\\app\\src\\novo.rs"}),
                Some("ok"),
            ),
            chamada(
                6,
                "Edit",
                json!({"file_path": "C:\\app\\docs\\x.md"}),
                Some("ok"),
            ),
            // fora do repositório: ignorado
            chamada(
                7,
                "Edit",
                json!({"file_path": "C:\\outro\\z.rs"}),
                Some("ok"),
            ),
        ]);
        let avaliadas = avaliar_sessao(&s);
        assert_eq!(avaliadas.len(), 1);
        let a = &avaliadas[0];
        assert_eq!(a.desfecho, Desfecho::Acerto);
        assert_eq!(a.pedido, "mexer na tela");
        assert_eq!(a.termos, 2);
        assert_eq!(a.editar, ["src/a.rs", "src/b.rs", "ui/c.tsx"]);
        assert_eq!(a.acertos, ["src/a.rs"]);
        assert_eq!(a.lidos_ou_editados, ["src/a.rs", "src/b.rs"]);
        assert_eq!(
            a.editados,
            ["docs/x.md", "src/a.rs", "src/d.rs", "src/novo.rs"]
        );
        assert_eq!(a.editados_codigo, ["src/a.rs", "src/d.rs", "src/novo.rs"]);
        assert_eq!(a.editados_em_outro_grupo, ["src/d.rs"]);
        assert_eq!(a.faltaram, ["src/novo.rs"]);
        assert!(a.avaliavel());
        assert_eq!((a.duvidosos, a.testes, a.referencia), (1, 1, 1));
    }

    #[test]
    fn so_leitura_sem_acerto_e_busca_sem_edicao() {
        let leitura = sessao(vec![
            busca(0, RESPOSTA),
            chamada(
                1,
                "mcp__AI-Ecosystem__get_section",
                json!({"file": "C:\\app\\src\\a.rs"}),
                None,
            ),
        ]);
        let a = &avaliar_sessao(&leitura)[0];
        assert_eq!(a.desfecho, Desfecho::SoLeitura);
        assert!(!a.avaliavel());
        assert!(a.seguida_de_leitura_ou_edicao());

        let ignorada = sessao(vec![
            busca(0, RESPOSTA),
            chamada(
                1,
                "Read",
                json!({"file_path": "C:\\app\\src\\outro.rs"}),
                None,
            ),
            chamada(
                2,
                "Edit",
                json!({"file_path": "C:\\app\\src\\outro.rs"}),
                None,
            ),
        ]);
        let a = &avaliar_sessao(&ignorada)[0];
        assert_eq!(a.desfecho, Desfecho::SemAcerto);
        assert!(a.avaliavel());
        assert_eq!(a.faltaram, ["src/outro.rs"]);
    }

    #[test]
    fn a_janela_acaba_na_proxima_busca_do_mesmo_repositorio_e_edicao_que_falhou_nao_conta() {
        let mut falhou = chamada(
            2,
            "Edit",
            json!({"file_path": "C:\\app\\src\\a.rs"}),
            Some("erro"),
        );
        falhou.erro = true;
        let s = sessao(vec![
            busca(0, RESPOSTA),
            falhou,
            busca(3, RESPOSTA),
            chamada(4, "Edit", json!({"file_path": "C:\\app\\src\\b.rs"}), None),
        ]);
        let avaliadas = avaliar_sessao(&s);
        assert_eq!(avaliadas.len(), 2);
        assert_eq!(avaliadas[0].desfecho, Desfecho::SemAcerto);
        assert!(avaliadas[0].editados.is_empty());
        assert_eq!(avaliadas[1].acertos, ["src/b.rs"]);
    }

    #[test]
    fn busca_com_erro_ou_sem_resultado_nao_entra_nas_taxas() {
        let mut com_erro = busca(0, "Error: informe `request`");
        com_erro.erro = true;
        let sem_resultado = chamada(
            1,
            "mcp__AI-Ecosystem__code_search",
            json!({"request": "x"}),
            None,
        );
        let texto_estranho = busca(2, "outra coisa");
        let s = sessao(vec![com_erro, sem_resultado, texto_estranho]);
        let desfechos: Vec<Desfecho> = avaliar_sessao(&s).iter().map(|a| a.desfecho).collect();
        assert_eq!(
            desfechos,
            [Desfecho::ComErro, Desfecho::Ilegivel, Desfecho::Ilegivel]
        );
    }

    #[test]
    fn subagente_edita_depois_da_busca_do_principal_e_antigravity_usa_os_proprios_nomes() {
        let mut do_subagente = chamada(1, "Edit", json!({"file_path": "C:\\app\\src\\b.rs"}), None);
        do_subagente.subagente = Some("x1".into());
        let s = sessao(vec![
            busca(0, RESPOSTA),
            do_subagente,
            chamada(2, "edit_file", json!({"Path": "C:\\app\\src\\a.rs"}), None),
            chamada(
                3,
                "replace_file_content",
                json!({"TargetFile": "C:\\app\\ui\\c.tsx"}),
                None,
            ),
            chamada(
                4,
                "call_mcp_tool",
                json!({"ToolName": "get_section", "Arguments": {"batch": [{"file": "src/d.rs"}]}}),
                None,
            ),
            chamada(
                5,
                "view_file",
                json!({"AbsolutePath": "C:\\app\\src\\r.rs"}),
                None,
            ),
        ]);
        let a = &avaliar_sessao(&s)[0];
        assert_eq!(a.acertos, ["src/a.rs", "src/b.rs", "ui/c.tsx"]);
        assert_eq!(a.desfecho, Desfecho::Acerto);
    }
}
