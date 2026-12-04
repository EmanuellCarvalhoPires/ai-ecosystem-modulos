//! Fontes da busca: cofre e pastas indexadas (índice do app, AIE-9), índice do computador
//! ([`crate::indice_pc`]), SharePoint e Teams pela CLI `twg` e internet (DuckDuckGo sem cadastro ou Brave
//! com chave). Toda fonte filtra arquivos de credenciais e diz o que mandou para fora.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use ai_ecosystem_index::servico::AlcaBusca;
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};

use crate::credenciais::{eh_sensivel, eh_sensivel_texto};
use crate::processo::rodar;

/// De onde veio um achado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Origem {
    Cofre,
    Indexadas,
    Computador,
    Atlassian,
    Internet,
}

impl Origem {
    pub fn rotulo(self) -> &'static str {
        match self {
            Origem::Cofre => "cofre",
            Origem::Indexadas => "pastas indexadas",
            Origem::Computador => "computador",
            Origem::Atlassian => "Atlassian",
            Origem::Internet => "internet",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TipoLink {
    Nota,
    Arquivo,
    Url,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Link {
    pub tipo: TipoLink,
    pub alvo: String,
}

/// Um resultado de uma fonte.
#[derive(Debug, Clone, PartialEq)]
pub struct Achado {
    pub origem: Origem,
    pub titulo: String,
    pub trecho: String,
    pub link: Link,
    /// Linha do trecho no arquivo (para ler em volta), quando houver.
    pub linha: Option<u64>,
}

impl Achado {
    /// Chave de deduplicação (o mesmo arquivo ou URL aparece uma vez).
    pub fn chave(&self) -> String {
        format!("{:?}:{}", self.link.tipo, self.link.alvo.to_lowercase())
    }
}

/// O que saiu do computador (mostrado à pessoa).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EnvioExterno {
    pub destino: String,
    pub conteudo: String,
}

/// Uma fonte de busca.
pub trait Fonte: Send + Sync {
    fn origem(&self) -> Origem;
    /// Busca `consulta`, devolvendo até `limite` achados.
    fn buscar(&self, consulta: &str, limite: usize) -> Result<Vec<Achado>, String>;
    /// Lê mais texto do achado (aprofundamento), até `max` caracteres.
    fn ler(&self, _achado: &Achado, _max: usize) -> Option<(String, Option<EnvioExterno>)> {
        None
    }
    /// Busca numa parte da fonte (`teams`, `sharepoint`...); quem não tem partes ignora.
    fn buscar_em(
        &self,
        consulta: &str,
        limite: usize,
        _parte: &str,
    ) -> Result<Vec<Achado>, String> {
        self.buscar(consulta, limite)
    }
    /// Texto inteiro do achado, para a leitura em partes.
    fn ler_tudo(&self, achado: &Achado) -> Option<(String, Option<EnvioExterno>)> {
        self.ler(achado, usize::MAX)
    }
    /// O que a busca manda para fora do computador (nulo: nada sai).
    fn envio(&self, _consulta: &str) -> Option<EnvioExterno> {
        None
    }
}

/// Lê o JSON de uma resposta de tool do índice (`{"content":[{"text":"<json>"}]}`).
pub fn json_da_tool(valor: &Value) -> Option<Value> {
    if valor.get("resultados").is_some() {
        return Some(valor.clone());
    }
    let texto = valor.pointer("/content/0/text")?.as_str()?;
    serde_json::from_str(texto).ok()
}

/// Cofre ou pastas indexadas, pelo índice aberto do app.
pub struct FonteIndice {
    alca: Arc<AlcaBusca>,
    origem: Origem,
}

impl FonteIndice {
    pub fn cofre(alca: Arc<AlcaBusca>) -> Self {
        Self {
            alca,
            origem: Origem::Cofre,
        }
    }
    pub fn indexadas(alca: Arc<AlcaBusca>) -> Self {
        Self {
            alca,
            origem: Origem::Indexadas,
        }
    }
    fn escopo(&self) -> &'static str {
        if self.origem == Origem::Cofre {
            "vault"
        } else {
            "indexed"
        }
    }
}

/// Converte um caminho do índice em link: relativo `.md` vira nota; o resto vira arquivo absoluto.
pub fn link_de_caminho(caminho: &str, cofre: Option<&Path>) -> Link {
    let normal = caminho.replace('\\', "/");
    let absoluto = Path::new(&normal).is_absolute() || normal.chars().nth(1) == Some(':');
    if !absoluto && normal.to_lowercase().ends_with(".md") {
        return Link {
            tipo: TipoLink::Nota,
            alvo: normal,
        };
    }
    let alvo = if absoluto {
        PathBuf::from(&normal)
    } else {
        cofre
            .map(|c| c.join(&normal))
            .unwrap_or_else(|| PathBuf::from(&normal))
    };
    Link {
        tipo: TipoLink::Arquivo,
        alvo: alvo.display().to_string().replace('/', "\\"),
    }
}

pub(crate) fn titulo_de_caminho(caminho: &str) -> String {
    let normal = caminho.replace('\\', "/");
    let nome = normal.rsplit('/').next().unwrap_or(&normal);
    nome.strip_suffix(".md").unwrap_or(nome).to_string()
}

impl Fonte for FonteIndice {
    fn origem(&self) -> Origem {
        self.origem
    }

    fn buscar(&self, consulta: &str, limite: usize) -> Result<Vec<Achado>, String> {
        let args = json!({
            "termos": consulta,
            "limite": limite,
            "escopo": self.escopo(),
            "compacto": false,
        });
        let bruto = self
            .alca
            .executar_tool("search", &args)
            .ok_or("O índice do cofre está fechado. Destrave o app.")?;
        let valor = json_da_tool(&bruto).unwrap_or(Value::Null);
        let cofre = self.alca.pasta_cofre();
        let mut achados = Vec::new();
        for r in valor
            .get("resultados")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(caminho) = r.get("caminho").and_then(Value::as_str) else {
                continue;
            };
            if eh_sensivel_texto(caminho) {
                continue;
            }
            let trecho = r
                .get("trecho")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let secao = r.get("secao_titulo").and_then(Value::as_str);
            let titulo = match secao {
                Some(s) if !s.is_empty() => format!("{} › {s}", titulo_de_caminho(caminho)),
                _ => titulo_de_caminho(caminho),
            };
            achados.push(Achado {
                origem: self.origem,
                titulo,
                trecho,
                link: link_de_caminho(caminho, cofre.as_deref()),
                linha: r.get("linha").and_then(Value::as_u64),
            });
        }
        Ok(achados)
    }

    fn ler(&self, achado: &Achado, max: usize) -> Option<(String, Option<EnvioExterno>)> {
        let linha = achado.linha.unwrap_or(1);
        self.ler_linhas(achado, linha.saturating_sub(15).max(1), linha + 60, max)
    }

    fn ler_tudo(&self, achado: &Achado) -> Option<(String, Option<EnvioExterno>)> {
        self.ler_linhas(achado, 1, 1_000_000, usize::MAX)
    }
}

impl FonteIndice {
    fn ler_linhas(
        &self,
        achado: &Achado,
        inicio: u64,
        fim: u64,
        max: usize,
    ) -> Option<(String, Option<EnvioExterno>)> {
        let arquivo = match achado.link.tipo {
            TipoLink::Url => return None,
            _ => achado.link.alvo.clone(),
        };
        let args = json!({
            "arquivo": arquivo,
            "linha_inicio": inicio,
            "linha_fim": fim,
            "compacto": false,
            "escopo": "all",
        });
        let bruto = self.alca.executar_tool("get_section", &args)?;
        let valor = json_da_tool(&bruto)?;
        let texto = valor
            .pointer("/resultados/0/conteudo")
            .and_then(Value::as_str)?;
        Some((crate::cortar(texto, max), None))
    }
}

/// SharePoint (com o OneDrive) e Teams pelo Teamwork Graph, na CLI `twg`, com o login já feito
/// nela. Jira, Confluence e Bitbucket ficam com as tools de API do app (`tools_run`).
pub struct FonteAtlassian {
    pub caminho_twg: PathBuf,
}

/// Lê os itens do `twg rovo search -o json`.
pub fn ler_itens_twg(stdout: &str) -> Vec<Achado> {
    let Ok(valor) = serde_json::from_str::<Value>(stdout.trim()) else {
        return Vec::new();
    };
    let itens = valor
        .get("items")
        .or_else(|| valor.pointer("/data/items"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    itens
        .iter()
        .filter_map(|i| {
            let url = i.get("url").and_then(Value::as_str)?;
            if !url.starts_with("https://") {
                return None;
            }
            let fonte = i
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("Atlassian");
            // Mensagens do Teams vêm sem título: o endereço não diz nada a quem lê.
            let titulo = i
                .get("title")
                .and_then(Value::as_str)
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(if url.contains("teams.microsoft.com") {
                    "Conversa do Teams"
                } else {
                    url
                });
            let trecho = i
                .get("snippet")
                .or_else(|| i.get("text"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            Some(Achado {
                origem: Origem::Atlassian,
                titulo: format!("{titulo} ({fonte})"),
                trecho: crate::cortar(trecho, 600),
                link: Link {
                    tipo: TipoLink::Url,
                    alvo: url.to_string(),
                },
                linha: None,
            })
        })
        .collect()
}

impl Fonte for FonteAtlassian {
    fn origem(&self) -> Origem {
        Origem::Atlassian
    }

    fn buscar(&self, consulta: &str, limite: usize) -> Result<Vec<Achado>, String> {
        self.pesquisar(consulta, limite, &PARTES_DO_TWG)
    }

    fn buscar_em(&self, consulta: &str, limite: usize, parte: &str) -> Result<Vec<Achado>, String> {
        self.pesquisar(consulta, limite, &[parte])
    }

    fn envio(&self, consulta: &str) -> Option<EnvioExterno> {
        Some(EnvioExterno {
            destino: "SharePoint e Teams (twg rovo search, com o seu login)".to_string(),
            conteudo: consulta.to_string(),
        })
    }
}

/// O que só o `twg` alcança.
const PARTES_DO_TWG: [&str; 2] = ["sharepoint", "teams"];

/// Argumentos do `twg rovo search`; cada parte vira um filtro `--app`.
pub fn argumentos_twg(consulta: &str, limite: usize, partes: &[&str]) -> Vec<String> {
    let limite = limite.clamp(1, 20).to_string();
    let mut args: Vec<String> = [
        "rovo",
        "search",
        consulta,
        "-n",
        &limite,
        "-o",
        "json",
        "--output-summary",
        "none",
    ]
    .iter()
    .map(|a| a.to_string())
    .collect();
    for p in partes {
        args.push("--app".to_string());
        args.push(p.to_string());
    }
    args
}

impl FonteAtlassian {
    fn pesquisar(
        &self,
        consulta: &str,
        limite: usize,
        partes: &[&str],
    ) -> Result<Vec<Achado>, String> {
        let saida = rodar(
            Command::new(&self.caminho_twg)
                .args(argumentos_twg(consulta, limite, partes))
                .env("TWG_AGENT_DEFAULTS", "1"),
            None,
            Duration::from_secs(60),
            None,
        )?;
        if saida.estourou_tempo {
            return Err("A busca no SharePoint e no Teams (twg) demorou mais de 60 s.".to_string());
        }
        let achados = ler_itens_twg(&saida.stdout);
        if achados.is_empty() && !saida.sucesso() {
            // O motivo (conector sem liberação, por exemplo) pode vir só no JSON da saída.
            let motivo = match saida.stderr.trim() {
                "" => saida.stdout.trim(),
                erro => erro,
            };
            return Err(format!(
                "A busca no SharePoint e no Teams (twg) falhou: {}",
                crate::cortar(motivo, 300)
            ));
        }
        Ok(achados)
    }
}

/// Serviço de busca na internet.
pub enum ServicoWeb {
    DuckDuckGo,
    Brave { chave: String },
}

/// Busca na internet.
pub struct FonteInternet {
    pub servico: ServicoWeb,
    cliente: reqwest::blocking::Client,
}

impl FonteInternet {
    pub fn nova(servico: ServicoWeb) -> Result<Self, String> {
        let cliente = reqwest::blocking::Client::builder()
            .user_agent(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko)",
            )
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { servico, cliente })
    }
}

/// Decodifica `%XX` de uma URL.
pub fn decodificar_url(texto: &str) -> String {
    let bytes = texto.as_bytes();
    let mut saida = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let hexa = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(a), Some(b)) = (hexa(bytes[i + 1]), hexa(bytes[i + 2])) {
                saida.push(a * 16 + b);
                i += 3;
                continue;
            }
        }
        saida.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&saida).into_owned()
}

/// Tira tags e decodifica as entidades HTML mais comuns.
pub fn texto_de_html(html: &str) -> String {
    let sem_blocos = Regex::new(
        r"(?is)<(script|style|noscript|svg|head)[^>]*>.*?</(script|style|noscript|svg|head)>",
    )
    .map(|r| r.replace_all(html, " ").into_owned())
    .unwrap_or_else(|_| html.to_string());
    let sem_tags = Regex::new(r"(?s)<[^>]+>")
        .map(|r| r.replace_all(&sem_blocos, " ").into_owned())
        .unwrap_or(sem_blocos);
    let texto = sem_tags
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    texto.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Lê os resultados da página HTML do DuckDuckGo.
pub fn ler_duckduckgo(html: &str, limite: usize) -> Vec<Achado> {
    let Ok(re_titulo) = Regex::new(r#"(?s)class="result__a" href="([^"]+)"[^>]*>(.*?)</a>"#) else {
        return Vec::new();
    };
    let Ok(re_trecho) = Regex::new(r#"(?s)class="result__snippet"[^>]*>(.*?)</a>"#) else {
        return Vec::new();
    };
    let trechos: Vec<String> = re_trecho
        .captures_iter(html)
        .map(|c| texto_de_html(&c[1]))
        .collect();
    re_titulo
        .captures_iter(html)
        .enumerate()
        .filter_map(|(i, c)| {
            let href = c[1].replace("&amp;", "&");
            let url = match href.split("uddg=").nth(1) {
                Some(resto) => decodificar_url(resto.split('&').next().unwrap_or(resto)),
                None => href.clone(),
            };
            if !url.starts_with("https://") && !url.starts_with("http://") {
                return None;
            }
            Some(Achado {
                origem: Origem::Internet,
                titulo: texto_de_html(&c[2]),
                trecho: trechos.get(i).cloned().unwrap_or_default(),
                link: Link {
                    tipo: TipoLink::Url,
                    alvo: url,
                },
                linha: None,
            })
        })
        .take(limite)
        .collect()
}

/// A URL pode ser lida pelo app (https, sem endereço local ou de rede interna).
pub fn url_publica(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else {
        return false;
    };
    if u.scheme() != "https" {
        return false;
    }
    match u.host() {
        Some(url::Host::Domain(d)) => {
            let d = d.to_lowercase();
            !(d == "localhost"
                || d.ends_with(".localhost")
                || d.ends_with(".local")
                || d.ends_with(".internal"))
        }
        Some(url::Host::Ipv4(ip)) => {
            !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified())
        }
        Some(url::Host::Ipv6(_)) | None => false,
    }
}

impl Fonte for FonteInternet {
    fn origem(&self) -> Origem {
        Origem::Internet
    }

    fn buscar(&self, consulta: &str, limite: usize) -> Result<Vec<Achado>, String> {
        match &self.servico {
            ServicoWeb::DuckDuckGo => {
                let html = self
                    .cliente
                    .get("https://html.duckduckgo.com/html/")
                    .query(&[("q", consulta)])
                    .send()
                    .and_then(|r| r.text())
                    .map_err(|e| format!("A busca na internet falhou: {e}"))?;
                Ok(ler_duckduckgo(&html, limite))
            }
            ServicoWeb::Brave { chave } => {
                let valor: Value = self
                    .cliente
                    .get("https://api.search.brave.com/res/v1/web/search")
                    .query(&[("q", consulta), ("count", &limite.min(20).to_string())])
                    .header("X-Subscription-Token", chave)
                    .header("Accept", "application/json")
                    .send()
                    .and_then(|r| r.error_for_status())
                    .and_then(|r| r.json())
                    .map_err(|e| format!("A busca no Brave falhou: {e}"))?;
                Ok(valor
                    .pointer("/web/results")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|r| {
                        let url = r.get("url")?.as_str()?.to_string();
                        Some(Achado {
                            origem: Origem::Internet,
                            titulo: texto_de_html(r.get("title")?.as_str()?),
                            trecho: texto_de_html(
                                r.get("description").and_then(Value::as_str).unwrap_or(""),
                            ),
                            link: Link {
                                tipo: TipoLink::Url,
                                alvo: url,
                            },
                            linha: None,
                        })
                    })
                    .take(limite)
                    .collect())
            }
        }
    }

    fn ler(&self, achado: &Achado, max: usize) -> Option<(String, Option<EnvioExterno>)> {
        if achado.link.tipo != TipoLink::Url || !url_publica(&achado.link.alvo) {
            return None;
        }
        let resposta = self.cliente.get(&achado.link.alvo).send().ok()?;
        let tipo = resposta
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_lowercase();
        if !tipo.contains("text/") {
            return None;
        }
        let corpo = resposta.text().ok()?;
        let texto = if tipo.contains("html") {
            texto_de_html(&corpo)
        } else {
            corpo
        };
        Some((
            crate::cortar(&texto, max),
            Some(EnvioExterno {
                destino: achado.link.alvo.clone(),
                conteudo: "Leitura da página (GET, sem dados seus)".to_string(),
            }),
        ))
    }

    fn envio(&self, consulta: &str) -> Option<EnvioExterno> {
        let destino = match self.servico {
            ServicoWeb::DuckDuckGo => "DuckDuckGo (html.duckduckgo.com)",
            ServicoWeb::Brave { .. } => "Brave Search (api.search.brave.com)",
        };
        Some(EnvioExterno {
            destino: destino.to_string(),
            conteudo: consulta.to_string(),
        })
    }
}

/// O caminho absoluto está liberado para leitura pela busca (existe e não é credencial).
pub fn arquivo_liberado(caminho: &Path) -> bool {
    caminho.is_absolute() && caminho.is_file() && !eh_sensivel(caminho)
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn twg_recebe_a_fonte_e_nomeia_conversas_sem_titulo() {
        let duas = argumentos_twg("x", 5, &PARTES_DO_TWG).join(" ");
        assert!(duas.ends_with("--app sharepoint --app teams"));
        assert_eq!(
            argumentos_twg("x", 50, &["teams"])[3..],
            [
                "-n",
                "20",
                "-o",
                "json",
                "--output-summary",
                "none",
                "--app",
                "teams"
            ]
        );
        let itens = ler_itens_twg(
            r#"{"items": [{"url": "https://teams.microsoft.com/l/message/1", "text": "oi"}]}"#,
        );
        assert!(itens[0].titulo.starts_with("Conversa do Teams"));
    }

    #[test]
    fn links_de_caminho() {
        let cofre = Path::new("C:/Cofre");
        assert_eq!(
            link_de_caminho("Notas/a.md", Some(cofre)).tipo,
            TipoLink::Nota
        );
        let pdf = link_de_caminho("Anexos/b.pdf", Some(cofre));
        assert_eq!(pdf.tipo, TipoLink::Arquivo);
        assert!(pdf.alvo.ends_with("Anexos\\b.pdf"));
        let abs = link_de_caminho("C:/proj/README.md", Some(cofre));
        assert_eq!(abs.tipo, TipoLink::Arquivo);
        assert_eq!(abs.alvo, "C:\\proj\\README.md");
    }

    #[test]
    fn json_da_tool_desembrulha() {
        let v = json!({"content": [{"type": "text", "text": "{\"resultados\": [1]}"}]});
        assert_eq!(json_da_tool(&v).unwrap()["resultados"][0], 1);
    }

    #[test]
    fn le_twg() {
        let s = r#"{"items":[{"title":"Kanban","snippet":"O que é","source":"confluence","url":"https://x.atlassian.net/wiki/1"},{"title":"sem url"}]}"#;
        let a = ler_itens_twg(s);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].titulo, "Kanban (confluence)");
        assert_eq!(a[0].link.tipo, TipoLink::Url);
    }

    #[test]
    fn le_duckduckgo() {
        let html = r#"<a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fgithub.com%2Fggml%2Dorg%2Fllama.cpp&amp;rut=1">GitHub - <b>llama</b>.cpp</a>
        <a class="result__snippet" href="x">LLM <b>inference</b> &amp; mais</a>"#;
        let a = ler_duckduckgo(html, 5);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].link.alvo, "https://github.com/ggml-org/llama.cpp");
        assert_eq!(a[0].titulo, "GitHub - llama .cpp");
        assert_eq!(a[0].trecho, "LLM inference & mais");
    }

    #[test]
    fn so_le_urls_publicas() {
        assert!(url_publica("https://github.com/x"));
        assert!(!url_publica("http://github.com/x"));
        assert!(!url_publica("https://127.0.0.1:8080/"));
        assert!(!url_publica("https://192.168.0.1/"));
        assert!(!url_publica("https://localhost/"));
        assert!(!url_publica("file:///C:/x"));
    }

    #[test]
    fn html_vira_texto() {
        assert_eq!(
            texto_de_html("<html><head><title>x</title></head><body><script>a()</script><p>Oi &amp; tchau</p></body></html>"),
            "Oi & tchau"
        );
    }
}
