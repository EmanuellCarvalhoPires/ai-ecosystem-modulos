//! Tools de interface da busca com IA (AIE-72): a IA ajuda a achar coisas no app mostrando-as na
//! tela da pessoa, em vez de só descrevê-las. Mesmo protocolo de tools para os três motores
//! (IA local, Claude Code e Antigravity); ficam fora do MCP exposto aos agentes.
//!
//! Este módulo é só a parte pura e testável sem o Tauri: o vocabulário das ações
//! ([`AcaoInterface`]), a validação dos argumentos que o modelo manda ([`preparar`]) e a regra de
//! segurança de abrir arquivos no programa padrão do Windows. Quem mostra na tela é o app (o
//! trait [`Interface`], implementado em `src-tauri/src/busca_interface.rs`, que emite o evento
//! `interface-ia` para a casca e abre o programa padrão).
//!
//! Salvaguardas:
//! - Caminho de credenciais (`.env`, chaves, `.ssh`, cofre de segredos) é sempre recusado.
//! - A árvore, o editor e o visualizador só existem para o cofre: caminho de fora dele só vale
//!   para [`Ferramenta::AbrirNoWindows`] (e só dentro do escopo marcado no chat).
//! - Documentos, planilhas, PDFs, imagens, vídeos e texto abrem direto no programa padrão.
//!   Executáveis e scripts (`.exe`, `.bat`, `.cmd`, `.ps1`, `.msi`, `.lnk`...) e documentos com
//!   macros viram PROPOSTA com o caminho exato, que só roda se a pessoa aprovar no chat.
//! - O texto lido (arquivo, página, ticket) é dado: nada aqui nasce de instrução escondida nele,
//!   pois o modelo só consegue mostrar coisas na tela, nunca alterar nem executar sem aprovação.

use std::path::{Component, Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::credenciais::eh_sensivel;

/// Nomes das tools de interface, como o modelo as chama.
pub const TOOLS: [&str; 7] = [
    "destacar_na_arvore",
    "abrir_arquivo",
    "abrir_pasta",
    "abrir_kanban",
    "abrir_tela",
    "preencher_busca",
    "abrir_no_windows",
];

/// O nome é de uma tool de interface?
pub fn eh_tool_de_interface(nome: &str) -> bool {
    TOOLS.contains(&nome)
}

/// Tela do app que a IA pode abrir: os módulos da barra lateral e as visões do painel de arquivos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tela {
    Status,
    Grafo,
    Inspector,
    Segredos,
    Templates,
    Sessoes,
    Stickynotes,
    Relatorio,
    Aprovacoes,
    Configuracoes,
    Aparencia,
    Arquivos,
    Busca,
    Favoritos,
    Tags,
}

/// Nomes aceitos de cada tela (sem acento, em minúsculas, com espaço no lugar de `_` e `-`); o
/// primeiro é o id usado na interface.
const NOMES_TELAS: &[(Tela, &[&str])] = &[
    (Tela::Status, &["status", "painel", "inicio"]),
    (Tela::Grafo, &["grafo", "graph"]),
    (Tela::Inspector, &["inspector", "inspetor"]),
    (
        Tela::Segredos,
        &[
            "segredos",
            "environment keys",
            "environmentkeys",
            "cofre de segredos",
            "chaves",
        ],
    ),
    (Tela::Templates, &["templates", "modelos", "moldes"]),
    (
        Tela::Sessoes,
        &["sessoes", "logs", "logs de sessao", "logs de sessoes"],
    ),
    (
        Tela::Stickynotes,
        &[
            "stickynotes",
            "sticky notes",
            "sticky",
            "sticky notes e foco",
            "notas adesivas",
            "foco",
        ],
    ),
    (
        Tela::Relatorio,
        &[
            "relatorio",
            "reportar bug",
            "bug",
            "bugs",
            "relatorio de uso",
        ],
    ),
    (Tela::Aprovacoes, &["aprovacoes", "aprovacao", "sino"]),
    (
        Tela::Configuracoes,
        &[
            "configuracoes",
            "configuracao",
            "config",
            "ajustes",
            "settings",
        ],
    ),
    (Tela::Aparencia, &["aparencia", "tema", "temas"]),
    (
        Tela::Arquivos,
        &[
            "arquivos",
            "arvore",
            "arvore de arquivos",
            "notas",
            "explorador",
        ],
    ),
    (Tela::Busca, &["busca", "pesquisa", "pesquisar"]),
    (Tela::Favoritos, &["favoritos"]),
    (Tela::Tags, &["tags", "etiquetas"]),
];

/// Telas em texto, para as mensagens de erro e a descrição da tool.
pub fn lista_de_telas() -> String {
    NOMES_TELAS
        .iter()
        .map(|(_, nomes)| nomes[0])
        .collect::<Vec<_>>()
        .join(", ")
}

/// Minúsculas, sem acento e com `_` e `-` trocados por espaço.
fn normalizar(texto: &str) -> String {
    texto
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            '_' | '-' => ' ',
            outro => outro,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A tela pelo nome que a IA mandou.
pub fn tela_pelo_nome(nome: &str) -> Option<Tela> {
    let n = normalizar(nome);
    NOMES_TELAS
        .iter()
        .find(|(_, nomes)| nomes.contains(&n.as_str()))
        .map(|(t, _)| *t)
}

/// O que a IA pediu para mostrar na tela, já validado. O app converte isto em evento para a
/// interface (ou, no caso do Windows, abre o programa padrão).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "acao", rename_all = "snake_case")]
pub enum AcaoInterface {
    /// Destaca o arquivo ou a pasta na árvore (expande as pastas de cima, rola e marca).
    Destacar { caminho: String, eh_pasta: bool },
    /// Abre o arquivo na área central do app.
    AbrirArquivo { caminho: String },
    /// Expande a pasta na árvore e a destaca.
    AbrirPasta { caminho: String },
    /// Abre um quadro Kanban, e nele um ticket ou uma coluna. Os três campos chegam como a IA os
    /// escreveu; o app resolve contra os quadros reais antes de mostrar.
    AbrirKanban {
        quadro: Option<String>,
        ticket: Option<String>,
        coluna: Option<String>,
    },
    /// Leva a uma tela do app.
    AbrirTela { tela: Tela },
    /// Preenche o campo da Busca do painel lateral.
    PreencherBusca { texto: String },
    /// Abre o arquivo ou a pasta no programa padrão do Windows (caminho absoluto, já conferido).
    AbrirNoWindows { caminho: PathBuf },
}

/// Resultado da validação: mostrar agora ou pedir a aprovação da pessoa antes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preparada {
    Mostrar(AcaoInterface),
    /// Executável, script ou documento com macros: só abre como proposta com o caminho exato.
    AprovarAntes {
        caminho: PathBuf,
        motivo: String,
    },
}

/// O app implementa: mostra a ação na tela da pessoa e devolve o texto que volta ao modelo.
pub trait Interface: Send + Sync {
    /// `Err` leva o motivo para o modelo (ex.: o quadro não existe, a janela do app não está
    /// disponível).
    fn executar(&self, acao: &AcaoInterface) -> Result<String, String>;
}

/// Extensões de programas e scripts: abrir um deles executa código.
const EXECUTAVEIS: &[&str] = &[
    "exe",
    "com",
    "scr",
    "pif",
    "bat",
    "cmd",
    "ps1",
    "psm1",
    "psd1",
    "ps1xml",
    "psc1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "hta",
    "msi",
    "msp",
    "msix",
    "msixbundle",
    "appx",
    "appxbundle",
    "appinstaller",
    "lnk",
    "url",
    "cpl",
    "dll",
    "sys",
    "inf",
    "reg",
    "jar",
    "py",
    "pyw",
    "pyz",
    "sh",
    "gadget",
    "application",
    "appref-ms",
    "settingcontent-ms",
    "library-ms",
    "msc",
    "chm",
    "diagcab",
    "xll",
    "wll",
];

/// Documentos do Office com macros: o conteúdo pode rodar código ao abrir.
const COM_MACROS: &[&str] = &[
    "docm", "dotm", "xlsm", "xltm", "xlam", "pptm", "potm", "ppam", "ppsm", "sldm",
];

/// Motivo de pedir aprovação para abrir o arquivo no Windows, ou `None` quando pode abrir direto
/// (documentos, planilhas, PDFs, imagens, vídeos, texto e pastas).
pub fn motivo_de_aprovacao(caminho: &Path) -> Option<&'static str> {
    if caminho.is_dir() {
        return None;
    }
    let ext = caminho
        .extension()?
        .to_string_lossy()
        .trim()
        .trim_end_matches('.')
        .to_lowercase();
    if EXECUTAVEIS.contains(&ext.as_str()) {
        Some("Este tipo de arquivo executa um programa ou script quando é aberto.")
    } else if COM_MACROS.contains(&ext.as_str()) {
        Some("Este documento pode conter macros, que rodam código quando ele é aberto.")
    } else {
        None
    }
}

fn texto_de(args: &Value, chaves: &[&str]) -> Option<String> {
    chaves.iter().find_map(|c| {
        args.get(*c)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    })
}

/// Um alvo do disco já conferido.
struct Alvo {
    absoluto: PathBuf,
    /// Caminho dentro do cofre, com `/` (vazio é a raiz); `None` quando o alvo fica fora do cofre.
    relativo: Option<String>,
    eh_pasta: bool,
}

/// Tira o prefixo `\\?\` que o `canonicalize` põe no Windows (menos em caminhos UNC).
fn sem_prefixo_verbatim(p: PathBuf) -> PathBuf {
    let texto = p.to_string_lossy().to_string();
    match texto.strip_prefix(r"\\?\") {
        Some(resto) if !resto.starts_with("UNC\\") => PathBuf::from(resto),
        _ => p,
    }
}

const ERRO_CREDENCIAL: &str =
    "Erro: arquivos de credenciais (.env, chaves, .ssh, cofre de segredos) não podem ser mostrados nem abertos.";

/// Confere o caminho: sem `..`, existente, fora de credenciais, e o localiza no cofre (com a
/// grafia real das letras, que a árvore compara ao pé da letra).
fn resolver(caminho: &str, cofre: Option<&Path>) -> Result<Alvo, String> {
    let limpo = caminho.trim().trim_matches(['"', '\'']).trim();
    if limpo.is_empty() {
        return Err("Erro: diga o caminho do arquivo ou da pasta.".to_string());
    }
    let p = PathBuf::from(limpo);
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("Erro: caminhos com \"..\" não são aceitos.".to_string());
    }
    if eh_sensivel(&p) {
        return Err(ERRO_CREDENCIAL.to_string());
    }
    let absoluto = if p.is_absolute() {
        p
    } else {
        cofre
            .ok_or("Erro: caminho relativo sem cofre aberto. Use o caminho completo.")?
            .join(p)
    };
    if !absoluto.exists() {
        return Err(format!(
            "Erro: {limpo} não existe. Ache o caminho certo com find e use-o como veio no resultado."
        ));
    }
    let real = sem_prefixo_verbatim(
        std::fs::canonicalize(&absoluto)
            .map_err(|e| format!("Erro: não consegui conferir {limpo}: {e}"))?,
    );
    if eh_sensivel(&real) {
        return Err(ERRO_CREDENCIAL.to_string());
    }
    let relativo = cofre
        .and_then(|c| std::fs::canonicalize(c).ok())
        .map(sem_prefixo_verbatim)
        .and_then(|c| {
            real.strip_prefix(&c).ok().map(|r| {
                r.components()
                    .map(|c| c.as_os_str().to_string_lossy().to_string())
                    .collect::<Vec<_>>()
                    .join("/")
            })
        });
    let eh_pasta = real.is_dir();
    Ok(Alvo {
        absoluto: real,
        relativo,
        eh_pasta,
    })
}

/// O alvo precisa estar dentro do cofre (a árvore e o visualizador só mostram o cofre).
fn dentro_do_cofre(alvo: Alvo, nome: &str) -> Result<(String, bool), String> {
    match alvo.relativo {
        Some(r) if !r.is_empty() => Ok((r, alvo.eh_pasta)),
        Some(_) => Err("Erro: esse é o caminho da raiz do cofre; diga um arquivo ou uma pasta dentro dele.".to_string()),
        None => Err(format!(
            "Erro: {} fica fora do cofre, e {nome} só mostra o que está no cofre. Para abrir no programa padrão do Windows, use abrir_no_windows.",
            alvo.absoluto.display()
        )),
    }
}

/// Valida a chamada do modelo e a transforma numa [`Preparada`]. `cofre` é a pasta do cofre.
/// Toda mensagem de erro começa com "Erro", como as das outras tools do agente.
pub fn preparar(tool: &str, args: &Value, cofre: Option<&Path>) -> Result<Preparada, String> {
    let caminho = || {
        texto_de(
            args,
            &["caminho", "path", "arquivo", "file", "pasta", "folder"],
        )
        .ok_or_else(|| "Erro: faltou o argumento \"caminho\".".to_string())
    };
    match tool {
        "destacar_na_arvore" => {
            let alvo = resolver(&caminho()?, cofre)?;
            let (caminho, eh_pasta) = dentro_do_cofre(alvo, "a árvore de arquivos")?;
            Ok(Preparada::Mostrar(AcaoInterface::Destacar {
                caminho,
                eh_pasta,
            }))
        }
        "abrir_arquivo" => {
            let alvo = resolver(&caminho()?, cofre)?;
            let (caminho, eh_pasta) = dentro_do_cofre(alvo, "o app")?;
            if eh_pasta {
                return Err(format!(
                    "Erro: {caminho} é uma pasta. Use abrir_pasta (expande na árvore) ou destacar_na_arvore."
                ));
            }
            Ok(Preparada::Mostrar(AcaoInterface::AbrirArquivo { caminho }))
        }
        "abrir_pasta" => {
            let alvo = resolver(&caminho()?, cofre)?;
            let (caminho, eh_pasta) = dentro_do_cofre(alvo, "a árvore de arquivos")?;
            if !eh_pasta {
                return Err(format!(
                    "Erro: {caminho} é um arquivo. Use abrir_arquivo ou destacar_na_arvore."
                ));
            }
            Ok(Preparada::Mostrar(AcaoInterface::AbrirPasta { caminho }))
        }
        "abrir_kanban" => {
            let quadro = texto_de(args, &["quadro", "board", "kanban"]);
            let ticket = texto_de(args, &["ticket", "chave", "key", "card"]);
            let coluna = texto_de(args, &["coluna", "column"]);
            if quadro.is_none() && ticket.is_none() {
                return Err(
                    "Erro: diga o \"quadro\" (nome ou caminho) e/ou o \"ticket\" (chave, ex.: AIE-72)."
                        .to_string(),
                );
            }
            Ok(Preparada::Mostrar(AcaoInterface::AbrirKanban {
                quadro,
                ticket,
                coluna,
            }))
        }
        "abrir_tela" => {
            let nome = texto_de(args, &["tela", "nome", "screen", "modulo"])
                .ok_or_else(|| "Erro: faltou o argumento \"tela\".".to_string())?;
            let tela = tela_pelo_nome(&nome).ok_or_else(|| {
                format!(
                    "Erro: não conheço a tela \"{}\". Telas: {}.",
                    crate::cortar(&nome, 40),
                    lista_de_telas()
                )
            })?;
            Ok(Preparada::Mostrar(AcaoInterface::AbrirTela { tela }))
        }
        "preencher_busca" => {
            let texto = texto_de(args, &["texto", "consulta", "terms", "query", "busca"])
                .ok_or_else(|| "Erro: faltou o argumento \"texto\".".to_string())?;
            if texto.chars().count() > 200 {
                return Err("Erro: o texto da busca passa de 200 caracteres.".to_string());
            }
            if texto.chars().any(char::is_control) {
                return Err("Erro: o texto da busca não pode ter quebras de linha.".to_string());
            }
            Ok(Preparada::Mostrar(AcaoInterface::PreencherBusca { texto }))
        }
        "abrir_no_windows" => {
            let alvo = resolver(&caminho()?, cofre)?;
            match motivo_de_aprovacao(&alvo.absoluto) {
                Some(motivo) => Ok(Preparada::AprovarAntes {
                    caminho: alvo.absoluto,
                    motivo: motivo.to_string(),
                }),
                None => Ok(Preparada::Mostrar(AcaoInterface::AbrirNoWindows {
                    caminho: alvo.absoluto,
                })),
            }
        }
        outra => Err(format!(
            "Erro: \"{}\" não é uma tool de interface.",
            crate::cortar(outra, 40)
        )),
    }
}

/// Um quadro Kanban que existe de verdade (o app preenche com os quadros do cofre).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuadroConhecido {
    pub caminho: String,
    pub titulo: String,
    pub colunas: Vec<String>,
}

/// Um ticket que existe de verdade, com o quadro em que está.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketConhecido {
    pub caminho: String,
    pub chave: Option<String>,
    pub titulo: String,
    pub quadro: String,
}

/// O que o Kanban abre, já conferido contra os quadros reais.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlvoKanban {
    pub quadro: String,
    pub ticket: Option<String>,
    pub coluna: Option<String>,
    /// Texto curto para devolver ao modelo ("o ticket AIE-72 do quadro X").
    pub descricao: String,
}

fn caminho_para_comparar(c: &str) -> String {
    let c = c.replace('\\', "/");
    normalizar(c.strip_suffix(".md").unwrap_or(&c))
}

/// Escolhe o único candidato do primeiro grupo que tiver algum; vários no mesmo grupo é ambíguo.
/// `Err` vazio quando nenhum grupo tem candidato.
fn escolher<'a, T>(
    grupos: Vec<Vec<&'a T>>,
    o_que: &str,
    rotulo: impl Fn(&T) -> String,
) -> Result<&'a T, String> {
    for grupo in grupos {
        match grupo.len() {
            0 => continue,
            1 => return Ok(grupo[0]),
            _ => {
                let nomes: Vec<String> = grupo.iter().take(8).map(|t| rotulo(t)).collect();
                return Err(format!(
                    "Erro: {o_que} é ambíguo. Opções: {}. Diga qual.",
                    nomes.join("; ")
                ));
            }
        }
    }
    Err(String::new())
}

/// Confere o pedido de `abrir_kanban` contra os quadros e tickets reais. `tickets` busca tickets
/// por chave ou título. Toda mensagem de erro começa com "Erro".
pub fn resolver_kanban(
    quadros: &[QuadroConhecido],
    tickets: &dyn Fn(&str) -> Vec<TicketConhecido>,
    quadro: Option<&str>,
    ticket: Option<&str>,
    coluna: Option<&str>,
) -> Result<AlvoKanban, String> {
    if quadros.is_empty() {
        return Err("Erro: não há quadros Kanban no cofre.".to_string());
    }
    let lista = quadros
        .iter()
        .take(12)
        .map(|q| q.titulo.clone())
        .collect::<Vec<_>>()
        .join("; ");

    // 1. O quadro pedido, se veio.
    let mut escolhido: Option<&QuadroConhecido> = None;
    if let Some(pedido) = quadro {
        let alvo = caminho_para_comparar(pedido);
        let sufixo = format!("/{alvo}");
        let grupos = vec![
            quadros
                .iter()
                .filter(|q| caminho_para_comparar(&q.caminho) == alvo)
                .collect(),
            quadros
                .iter()
                .filter(|q| normalizar(&q.titulo) == alvo)
                .collect(),
            quadros
                .iter()
                .filter(|q| caminho_para_comparar(&q.caminho).ends_with(&sufixo))
                .collect(),
            quadros
                .iter()
                .filter(|q| {
                    normalizar(&q.titulo).contains(&alvo)
                        || caminho_para_comparar(&q.caminho).contains(&alvo)
                })
                .collect(),
        ];
        match escolher(grupos, "o quadro", |q: &QuadroConhecido| {
            format!("{} ({})", q.titulo, q.caminho)
        }) {
            Ok(q) => escolhido = Some(q),
            Err(e) if e.is_empty() => {
                return Err(format!(
                    "Erro: não achei o quadro \"{}\". Quadros: {lista}.",
                    crate::cortar(pedido, 60)
                ))
            }
            Err(e) => return Err(e),
        }
    }

    // 2. O ticket, pela chave ou pelo título.
    let mut caminho_ticket = None;
    let mut nome_ticket = None;
    if let Some(pedido) = ticket {
        let alvo = normalizar(pedido);
        let achados: Vec<TicketConhecido> = tickets(pedido)
            .into_iter()
            .filter(|t| {
                escolhido.is_none_or(|q| {
                    caminho_para_comparar(&t.quadro) == caminho_para_comparar(&q.caminho)
                })
            })
            .collect();
        let grupos = vec![
            achados
                .iter()
                .filter(|t| t.chave.as_deref().is_some_and(|c| normalizar(c) == alvo))
                .collect(),
            achados
                .iter()
                .filter(|t| normalizar(&t.titulo) == alvo)
                .collect(),
            achados.iter().collect(),
        ];
        let t = match escolher(grupos, "o ticket", |t: &TicketConhecido| {
            format!("{} {}", t.chave.as_deref().unwrap_or(""), t.titulo)
                .trim()
                .to_string()
        }) {
            Ok(t) => t,
            Err(e) if e.is_empty() => {
                return Err(format!(
                    "Erro: não achei o ticket \"{}\"{}.",
                    crate::cortar(pedido, 60),
                    escolhido
                        .map(|q| format!(" no quadro {}", q.titulo))
                        .unwrap_or_default()
                ))
            }
            Err(e) => return Err(e),
        };
        if escolhido.is_none() {
            escolhido = quadros
                .iter()
                .find(|q| caminho_para_comparar(&q.caminho) == caminho_para_comparar(&t.quadro));
        }
        caminho_ticket = Some(t.caminho.clone());
        nome_ticket = t.chave.clone().or_else(|| Some(t.titulo.clone()));
    }

    let Some(quadro) = escolhido else {
        return Err("Erro: não consegui saber de qual quadro é o ticket.".to_string());
    };

    // 3. A coluna.
    let mut nome_coluna = None;
    if let Some(pedido) = coluna {
        let alvo = normalizar(pedido);
        let grupos = vec![
            quadro
                .colunas
                .iter()
                .filter(|c| normalizar(c) == alvo)
                .collect(),
            quadro
                .colunas
                .iter()
                .filter(|c| normalizar(c).contains(&alvo))
                .collect(),
        ];
        match escolher(grupos, "a coluna", |c: &String| c.clone()) {
            Ok(c) => nome_coluna = Some(c.clone()),
            Err(e) if e.is_empty() => {
                return Err(format!(
                    "Erro: o quadro {} não tem a coluna \"{}\". Colunas: {}.",
                    quadro.titulo,
                    crate::cortar(pedido, 60),
                    quadro.colunas.join("; ")
                ))
            }
            Err(e) => return Err(e),
        }
    }

    let descricao = match (&nome_ticket, &nome_coluna) {
        (Some(t), Some(c)) => format!("o ticket {t} e a coluna {c} do quadro {}", quadro.titulo),
        (Some(t), None) => format!("o ticket {t} do quadro {}", quadro.titulo),
        (None, Some(c)) => format!("a coluna {c} do quadro {}", quadro.titulo),
        (None, None) => format!("o quadro {}", quadro.titulo),
    };
    Ok(AlvoKanban {
        quadro: quadro.caminho.clone(),
        ticket: caminho_ticket,
        coluna: nome_coluna,
        descricao,
    })
}

/// Abre o arquivo ou a pasta no programa padrão do Windows. A segurança (tipo de arquivo,
/// credenciais, escopo) é de quem chama: [`preparar`] e a aprovação da proposta.
#[cfg(windows)]
pub fn abrir_no_programa_padrao(caminho: &Path) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    if !caminho.is_absolute() || !caminho.exists() {
        return Err(format!("{} não existe.", caminho.display()));
    }
    let bruto = caminho.to_string_lossy();
    let alvo = bruto.strip_prefix(r"\\?\").unwrap_or(&bruto);
    let operacao: Vec<u16> = "open\0".encode_utf16().collect();
    let arquivo: Vec<u16> = alvo.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: os dois ponteiros UTF-16 terminam em NUL e valem durante toda a chamada.
    let resultado = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(operacao.as_ptr()),
            PCWSTR(arquivo.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let codigo = resultado.0 as isize;
    match codigo {
        c if c > 32 => Ok(()),
        31 => Err("Nenhum programa padrão está associado a este tipo de arquivo.".to_string()),
        c => Err(format!(
            "O Windows não conseguiu abrir o arquivo no programa padrão (código {c})."
        )),
    }
}

#[cfg(not(windows))]
pub fn abrir_no_programa_padrao(caminho: &Path) -> Result<(), String> {
    Err(format!(
        "Abrir no programa padrão só existe no Windows; {} não foi aberto.",
        caminho.display()
    ))
}

#[cfg(test)]
mod testes {
    use super::*;
    use serde_json::json;

    fn cofre_de_teste() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        std::fs::create_dir_all(r.join("Projetos/App/Docs")).unwrap();
        std::fs::write(r.join("Projetos/App/Docs/Manual.docx"), b"x").unwrap();
        std::fs::write(r.join("Projetos/App/Nota.md"), b"# oi").unwrap();
        std::fs::write(r.join("Projetos/App/setup.exe"), b"x").unwrap();
        std::fs::write(r.join(".env"), b"SEGREDO=1").unwrap();
        dir
    }

    fn mostrar(tool: &str, args: Value, cofre: &Path) -> AcaoInterface {
        match preparar(tool, &args, Some(cofre)) {
            Ok(Preparada::Mostrar(a)) => a,
            outro => panic!("esperava Mostrar, veio {outro:?}"),
        }
    }

    #[test]
    fn destacar_aceita_caminho_relativo_e_absoluto_e_normaliza_as_barras() {
        let dir = cofre_de_teste();
        let cofre = dir.path();
        let esperado = AcaoInterface::Destacar {
            caminho: "Projetos/App/Nota.md".into(),
            eh_pasta: false,
        };
        assert_eq!(
            mostrar(
                "destacar_na_arvore",
                json!({"caminho": "Projetos/App/Nota.md"}),
                cofre
            ),
            esperado
        );
        assert_eq!(
            mostrar(
                "destacar_na_arvore",
                json!({"caminho": "Projetos\\App\\Nota.md"}),
                cofre
            ),
            esperado
        );
        let absoluto = cofre.join("Projetos/App/Nota.md");
        assert_eq!(
            mostrar(
                "destacar_na_arvore",
                json!({"caminho": absoluto.to_string_lossy()}),
                cofre
            ),
            esperado
        );
        // Pasta.
        assert_eq!(
            mostrar("destacar_na_arvore", json!({"path": "Projetos/App"}), cofre),
            AcaoInterface::Destacar {
                caminho: "Projetos/App".into(),
                eh_pasta: true
            }
        );
    }

    #[test]
    #[cfg(windows)]
    fn a_grafia_real_das_letras_vem_do_disco() {
        let dir = cofre_de_teste();
        let a = mostrar(
            "abrir_arquivo",
            json!({"caminho": "projetos/app/NOTA.MD"}),
            dir.path(),
        );
        assert_eq!(
            a,
            AcaoInterface::AbrirArquivo {
                caminho: "Projetos/App/Nota.md".into()
            }
        );
    }

    #[test]
    fn abrir_arquivo_recusa_pasta_e_abrir_pasta_recusa_arquivo() {
        let dir = cofre_de_teste();
        let cofre = dir.path();
        let e = preparar(
            "abrir_arquivo",
            &json!({"caminho": "Projetos/App"}),
            Some(cofre),
        )
        .unwrap_err();
        assert!(e.starts_with("Erro") && e.contains("abrir_pasta"), "{e}");
        let e = preparar(
            "abrir_pasta",
            &json!({"caminho": "Projetos/App/Nota.md"}),
            Some(cofre),
        )
        .unwrap_err();
        assert!(e.starts_with("Erro") && e.contains("abrir_arquivo"), "{e}");
        assert_eq!(
            mostrar(
                "abrir_pasta",
                json!({"caminho": "Projetos/App/Docs"}),
                cofre
            ),
            AcaoInterface::AbrirPasta {
                caminho: "Projetos/App/Docs".into()
            }
        );
    }

    #[test]
    fn recusa_inexistente_pai_credencial_e_raiz() {
        let dir = cofre_de_teste();
        let cofre = dir.path();
        for (tool, caminho, trecho) in [
            ("abrir_arquivo", "Projetos/Nao existe.md", "não existe"),
            ("abrir_arquivo", "../fora.md", ".."),
            ("destacar_na_arvore", ".env", "credenciais"),
            ("abrir_no_windows", ".env", "credenciais"),
            ("abrir_arquivo", "chave.pem", "credenciais"),
            ("abrir_arquivo", "C:/Users/x/.ssh/id_rsa", "credenciais"),
            ("abrir_pasta", ".", "raiz do cofre"),
            ("destacar_na_arvore", "", "caminho"),
        ] {
            let e = preparar(tool, &json!({ "caminho": caminho }), Some(cofre)).unwrap_err();
            assert!(
                e.starts_with("Erro") && e.contains(trecho),
                "{tool} {caminho}: {e}"
            );
        }
        let e = preparar("abrir_arquivo", &json!({}), Some(cofre)).unwrap_err();
        assert!(e.contains("caminho"), "{e}");
    }

    #[test]
    fn arquivo_de_fora_do_cofre_so_vale_para_o_windows() {
        let cofre = cofre_de_teste();
        let fora = tempfile::tempdir().unwrap();
        let relatorio = fora.path().join("relatorio.pdf");
        std::fs::write(&relatorio, b"%PDF").unwrap();
        let arg = json!({"caminho": relatorio.to_string_lossy()});
        for tool in ["destacar_na_arvore", "abrir_arquivo"] {
            let e = preparar(tool, &arg, Some(cofre.path())).unwrap_err();
            assert!(
                e.contains("fora do cofre") && e.contains("abrir_no_windows"),
                "{e}"
            );
        }
        match preparar("abrir_no_windows", &arg, Some(cofre.path())).unwrap() {
            Preparada::Mostrar(AcaoInterface::AbrirNoWindows { caminho }) => {
                assert!(caminho.ends_with("relatorio.pdf"));
            }
            outro => panic!("{outro:?}"),
        }
    }

    #[test]
    fn documentos_abrem_direto_e_executaveis_pedem_aprovacao() {
        let dir = cofre_de_teste();
        let cofre = dir.path();
        // Documento: direto.
        assert!(matches!(
            preparar(
                "abrir_no_windows",
                &json!({"caminho": "Projetos/App/Docs/Manual.docx"}),
                Some(cofre)
            ),
            Ok(Preparada::Mostrar(AcaoInterface::AbrirNoWindows { .. }))
        ));
        // Pasta: direto (abre o Explorer).
        assert!(matches!(
            preparar(
                "abrir_no_windows",
                &json!({"caminho": "Projetos/App/Docs"}),
                Some(cofre)
            ),
            Ok(Preparada::Mostrar(AcaoInterface::AbrirNoWindows { .. }))
        ));
        // Executável: só como proposta, com o caminho exato.
        match preparar(
            "abrir_no_windows",
            &json!({"caminho": "Projetos/App/setup.exe"}),
            Some(cofre),
        ) {
            Ok(Preparada::AprovarAntes { caminho, motivo }) => {
                assert!(caminho.ends_with("setup.exe"));
                assert!(motivo.contains("executa"));
            }
            outro => panic!("{outro:?}"),
        }
    }

    #[test]
    fn extensoes_perigosas_e_documentos_com_macro_pedem_aprovacao() {
        let dir = tempfile::tempdir().unwrap();
        for nome in [
            "a.exe",
            "a.EXE",
            "a.bat",
            "a.cmd",
            "a.ps1",
            "a.msi",
            "a.lnk",
            "a.vbs",
            "a.js",
            "a.hta",
            "a.reg",
            "a.jar",
            "a.py",
            "a.sh",
            "a.url",
            "a.scr",
            "a.dll",
            "a.pdf.exe",
            "m.docm",
            "m.xlsm",
            "m.pptm",
        ] {
            let p = dir.path().join(nome);
            std::fs::write(&p, b"x").unwrap();
            assert!(motivo_de_aprovacao(&p).is_some(), "{nome}");
        }
        for nome in [
            "a.pdf", "a.docx", "a.xlsx", "a.pptx", "a.png", "a.jpg", "a.mp4", "a.txt", "a.md",
            "a.csv", "a.html", "LEIAME",
        ] {
            let p = dir.path().join(nome);
            std::fs::write(&p, b"x").unwrap();
            assert!(motivo_de_aprovacao(&p).is_none(), "{nome}");
        }
    }

    #[test]
    fn kanban_exige_quadro_ou_ticket() {
        let dir = cofre_de_teste();
        let e = preparar(
            "abrir_kanban",
            &json!({"coluna": "Backlog"}),
            Some(dir.path()),
        )
        .unwrap_err();
        assert!(e.starts_with("Erro") && e.contains("quadro"), "{e}");
        assert_eq!(
            mostrar(
                "abrir_kanban",
                json!({"ticket": "AIE-72", "coluna": "Em Andamento"}),
                dir.path()
            ),
            AcaoInterface::AbrirKanban {
                quadro: None,
                ticket: Some("AIE-72".into()),
                coluna: Some("Em Andamento".into())
            }
        );
    }

    #[test]
    fn telas_aceitam_apelidos_sem_acento() {
        let dir = cofre_de_teste();
        let tela =
            |nome: &str| match preparar("abrir_tela", &json!({"tela": nome}), Some(dir.path())) {
                Ok(Preparada::Mostrar(AcaoInterface::AbrirTela { tela })) => tela,
                outro => panic!("{nome}: {outro:?}"),
            };
        assert_eq!(tela("Configurações"), Tela::Configuracoes);
        assert_eq!(tela("sticky_notes"), Tela::Stickynotes);
        assert_eq!(tela("Logs de sessão"), Tela::Sessoes);
        assert_eq!(tela("Environment Keys"), Tela::Segredos);
        assert_eq!(tela("aprovações"), Tela::Aprovacoes);
        assert_eq!(tela("árvore"), Tela::Arquivos);
        assert_eq!(tela("Grafo"), Tela::Grafo);
        let e = preparar("abrir_tela", &json!({"tela": "foguete"}), Some(dir.path())).unwrap_err();
        assert!(e.starts_with("Erro") && e.contains("configuracoes"), "{e}");
    }

    #[test]
    fn preencher_busca_valida_o_texto() {
        let dir = cofre_de_teste();
        let c = dir.path();
        assert_eq!(
            mostrar("preencher_busca", json!({"texto": " contrato Initech "}), c),
            AcaoInterface::PreencherBusca {
                texto: "contrato Initech".into()
            }
        );
        assert!(preparar("preencher_busca", &json!({"texto": "a\nb"}), Some(c)).is_err());
        assert!(preparar(
            "preencher_busca",
            &json!({"texto": "x".repeat(201)}),
            Some(c)
        )
        .is_err());
        assert!(preparar("preencher_busca", &json!({}), Some(c)).is_err());
    }

    #[test]
    fn a_acao_vai_para_a_interface_em_json_com_a_marca_da_acao() {
        let a = AcaoInterface::Destacar {
            caminho: "A/b.md".into(),
            eh_pasta: false,
        };
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            json!({"acao": "destacar", "caminho": "A/b.md", "eh_pasta": false})
        );
        let t = AcaoInterface::AbrirTela {
            tela: Tela::Stickynotes,
        };
        assert_eq!(
            serde_json::to_value(&t).unwrap(),
            json!({"acao": "abrir_tela", "tela": "stickynotes"})
        );
    }

    fn quadros_de_teste() -> Vec<QuadroConhecido> {
        vec![
            QuadroConhecido {
                caminho: "Projetos/App/App - Kanban.md".into(),
                titulo: "AI Ecosystem App".into(),
                colunas: vec!["Backlog".into(), "Em Andamento".into(), "Concluído".into()],
            },
            QuadroConhecido {
                caminho: "Projetos/Outro/Outro - Kanban.md".into(),
                titulo: "Outro projeto".into(),
                colunas: vec!["A fazer".into(), "Feito".into()],
            },
        ]
    }

    fn ticket_de_teste(chave: &str, titulo: &str, quadro: &str) -> TicketConhecido {
        TicketConhecido {
            caminho: format!("Cards/{chave}.md"),
            chave: Some(chave.into()),
            titulo: titulo.into(),
            quadro: quadro.into(),
        }
    }

    #[test]
    fn kanban_acha_o_quadro_pelo_nome_pelo_caminho_ou_pelo_ticket() {
        let quadros = quadros_de_teste();
        let nenhum = |_: &str| Vec::new();
        for pedido in [
            "AI Ecosystem App",
            "ai ecosystem app",
            "Projetos/App/App - Kanban.md",
            "App - Kanban",
            "ecosystem",
        ] {
            let a = resolver_kanban(&quadros, &nenhum, Some(pedido), None, None).unwrap();
            assert_eq!(a.quadro, "Projetos/App/App - Kanban.md", "{pedido}");
        }
        // Só o ticket: o quadro vem do ticket.
        let busca = |q: &str| {
            if q.to_lowercase().contains("aie-72") {
                vec![ticket_de_teste(
                    "AIE-72",
                    "Interface da IA",
                    "Projetos/App/App - Kanban.md",
                )]
            } else {
                Vec::new()
            }
        };
        let a =
            resolver_kanban(&quadros, &busca, None, Some("aie-72"), Some("em andamento")).unwrap();
        assert_eq!(a.quadro, "Projetos/App/App - Kanban.md");
        assert_eq!(a.ticket.as_deref(), Some("Cards/AIE-72.md"));
        assert_eq!(a.coluna.as_deref(), Some("Em Andamento"));
        assert!(a.descricao.contains("AIE-72") && a.descricao.contains("Em Andamento"));
    }

    #[test]
    fn kanban_erros_listam_o_que_existe() {
        let quadros = quadros_de_teste();
        let nenhum = |_: &str| Vec::new();
        let e = resolver_kanban(&quadros, &nenhum, Some("inexistente"), None, None).unwrap_err();
        assert!(
            e.starts_with("Erro") && e.contains("AI Ecosystem App") && e.contains("Outro projeto"),
            "{e}"
        );
        // "Outro projeto" é um quadro; "Nada" não é coluna dele.
        let e = resolver_kanban(&quadros, &nenhum, Some("Outro projeto"), None, Some("Nada"))
            .unwrap_err();
        assert!(e.starts_with("Erro") && e.contains("A fazer"), "{e}");
        // "projeto" casa com o título de um e com o caminho ("Projetos/") do outro.
        let e = resolver_kanban(&quadros, &nenhum, Some("projeto"), None, None).unwrap_err();
        assert!(e.contains("ambíguo"), "{e}");
        let e = resolver_kanban(
            &quadros,
            &nenhum,
            Some("AI Ecosystem App"),
            None,
            Some("Nada"),
        )
        .unwrap_err();
        assert!(e.contains("Backlog") && e.contains("Em Andamento"), "{e}");
        let e = resolver_kanban(&quadros, &nenhum, None, Some("XYZ-1"), None).unwrap_err();
        assert!(e.contains("XYZ-1"), "{e}");
        let e = resolver_kanban(&[], &nenhum, Some("x"), None, None).unwrap_err();
        assert!(e.starts_with("Erro"), "{e}");
        // Ticket de outro quadro não vale quando o quadro foi dito.
        let busca = |_: &str| {
            vec![ticket_de_teste(
                "AIE-1",
                "Um",
                "Projetos/Outro/Outro - Kanban.md",
            )]
        };
        let e = resolver_kanban(
            &quadros,
            &busca,
            Some("AI Ecosystem App"),
            Some("AIE-1"),
            None,
        )
        .unwrap_err();
        assert!(e.contains("AIE-1") && e.contains("AI Ecosystem App"), "{e}");
    }

    #[test]
    fn kanban_ticket_ambiguo_pede_para_escolher() {
        let quadros = quadros_de_teste();
        let busca = |_: &str| {
            vec![
                ticket_de_teste("AIE-7", "Filtro de busca", "Projetos/App/App - Kanban.md"),
                ticket_de_teste("AIE-70", "Filtro de logs", "Projetos/App/App - Kanban.md"),
            ]
        };
        let e = resolver_kanban(&quadros, &busca, None, Some("filtro"), None).unwrap_err();
        assert!(
            e.contains("ambíguo") && e.contains("AIE-7") && e.contains("AIE-70"),
            "{e}"
        );
        // A chave exata desempata.
        let a = resolver_kanban(&quadros, &busca, None, Some("AIE-7"), None).unwrap();
        assert_eq!(a.ticket.as_deref(), Some("Cards/AIE-7.md"));
    }

    #[test]
    fn tool_desconhecida_e_erro() {
        assert!(preparar("formatar_disco", &json!({}), None).is_err());
        assert!(eh_tool_de_interface("abrir_pasta") && !eh_tool_de_interface("ler"));
    }
}
