//! Relatório de acerto da `code_search` (AIE-225): cruza, nos logs das sessões (Claude Code e
//! Antigravity), os arquivos que a `code_search` sugeriu em cada chamada com os que o agente leu e
//! editou depois, e dá a taxa de acerto real por período e por repositório.
//!
//! Só leitura: lê os transcripts das sessões e, para o tempo e o erro de cada chamada, o banco do
//! Inspector (`uso.sqlite`); nada é gravado nem alterado. O Inspector não guarda a resposta das
//! tools, por isso a lista de candidatos de cada chamada vem do transcript da sessão.

pub mod avaliar;
pub mod caminhos;
pub mod inspector;
pub mod relatorio;
pub mod resultado;

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use ai_ecosystem_logs::ferramentas_sessao::{
    ler_sessao_ferramentas, listar_fontes, ChamadaFerramenta, FonteSessao, AGENTE_ANTIGRAVITY,
    AGENTE_CLAUDE,
};
use chrono::{DateTime, Utc};

pub use avaliar::{ChamadaAvaliada, Desfecho};
pub use inspector::ResumoInspector;
pub use relatorio::{Agrupamento, Contagens, FontesLidas, Relatorio};

use caminhos::normalizar;
use resultado::argumentos_da_busca;

/// Onde ficam as sessões e o Inspector.
#[derive(Debug, Clone, Default)]
pub struct FontesSessoes {
    /// Pasta do Claude Code (`~/.claude`), onde ficam os transcripts em `projects/`.
    pub pasta_claude: Option<PathBuf>,
    /// Homes do Antigravity (`~/.gemini/antigravity`), onde ficam as conversas em `brain/`.
    pub homes_antigravity: Vec<PathBuf>,
    /// Banco do Inspector (`uso.sqlite`), para o tempo e o erro das chamadas.
    pub banco_uso: Option<PathBuf>,
}

/// Filtros e formato do relatório.
#[derive(Debug, Clone)]
pub struct OpcoesRelatorio {
    pub desde: Option<DateTime<Utc>>,
    pub ate: Option<DateTime<Utc>>,
    pub agrupar: Agrupamento,
    /// Trecho do caminho do repositório (sem diferenciar maiúsculas nem a direção das barras).
    pub repositorio: Option<String>,
    /// `claude` ou `antigravity`.
    pub agente: Option<String>,
    /// Chamadas sem acerto que o texto lista.
    pub limite_lista: usize,
}

impl Default for OpcoesRelatorio {
    fn default() -> Self {
        Self {
            desde: None,
            ate: None,
            agrupar: Agrupamento::Semana,
            repositorio: None,
            agente: None,
            limite_lista: 20,
        }
    }
}

/// O transcript (ou um dos subagentes) cita a `code_search`: barato de checar e evita interpretar
/// sessões que nunca chamaram a tool.
fn cita_a_busca(fonte: &FonteSessao) -> bool {
    std::iter::once(fonte.caminho.as_path())
        .chain(fonte.subagentes.iter().map(|(_, c)| c.as_path()))
        .any(|caminho| arquivo_contem(caminho, b"code_search"))
}

fn arquivo_contem(caminho: &Path, agulha: &[u8]) -> bool {
    let Ok(mut arquivo) = File::open(caminho) else {
        return false;
    };
    let mut bloco = vec![0u8; 1 << 20];
    let mut resto: Vec<u8> = Vec::new();
    loop {
        let Ok(lidos) = arquivo.read(&mut bloco) else {
            return false;
        };
        if lidos == 0 {
            return false;
        }
        resto.extend_from_slice(&bloco[..lidos]);
        if resto.windows(agulha.len()).any(|janela| janela == agulha) {
            return true;
        }
        // Guarda a ponta, para a agulha que atravessa dois blocos.
        let corte = resto.len().saturating_sub(agulha.len() - 1);
        resto.drain(..corte);
    }
}

/// Resultado da leitura de todas as fontes: chamadas avaliadas e o que foi lido.
struct Leitura {
    chamadas: Vec<ChamadaAvaliada>,
    fontes: FontesLidas,
}

fn ler_fontes(fontes: &[FonteSessao]) -> Leitura {
    let proximo = AtomicUsize::new(0);
    let saida: Mutex<Leitura> = Mutex::new(Leitura {
        chamadas: Vec::new(),
        fontes: FontesLidas::default(),
    });
    let trabalhadores = std::thread::available_parallelism()
        .map_or(2, |n| n.get())
        .clamp(1, 8)
        .min(fontes.len().max(1));
    // As saídas grandes do Antigravity só importam nas chamadas da `code_search`.
    let seguir_saida = |c: &ChamadaFerramenta| argumentos_da_busca(c).is_some();
    std::thread::scope(|escopo| {
        for _ in 0..trabalhadores {
            escopo.spawn(|| loop {
                let indice = proximo.fetch_add(1, Ordering::Relaxed);
                let Some(fonte) = fontes.get(indice) else {
                    break;
                };
                let (avaliadas, grande) = if cita_a_busca(fonte) {
                    match ler_sessao_ferramentas(fonte, &seguir_saida) {
                        Some(sessao) => (
                            if sessao.grande_demais {
                                Vec::new()
                            } else {
                                avaliar::avaliar_sessao(&sessao)
                            },
                            sessao.grande_demais,
                        ),
                        None => (Vec::new(), false),
                    }
                } else {
                    (Vec::new(), false)
                };
                let Ok(mut saida) = saida.lock() else {
                    break;
                };
                saida.fontes.sessoes += 1;
                if fonte.agente == AGENTE_ANTIGRAVITY {
                    saida.fontes.antigravity += 1;
                } else {
                    saida.fontes.claude += 1;
                }
                if grande {
                    saida.fontes.grandes_demais += 1;
                }
                if !avaliadas.is_empty() {
                    saida.fontes.com_busca += 1;
                    saida.chamadas.extend(avaliadas);
                }
            });
        }
    });
    saida.into_inner().unwrap_or_else(|e| e.into_inner())
}

fn dentro_do_periodo(
    momento: Option<DateTime<Utc>>,
    desde: Option<DateTime<Utc>>,
    ate: Option<DateTime<Utc>>,
) -> bool {
    match momento {
        Some(m) => desde.is_none_or(|d| m >= d) && ate.is_none_or(|a| m <= a),
        None => desde.is_none() && ate.is_none(),
    }
}

/// Dias do período quando o pedido não traz `since` nem `days`.
pub const DIAS_PADRAO: i64 = 30;
/// Máximo de chamadas sem acerto que o texto lista.
const LIMITE_MAXIMO_LISTA: usize = 200;

/// Data do pedido: `AAAA-MM-DD` (começo do dia em UTC, ou o fim dele em `until`) ou RFC 3339.
fn ler_data(texto: &str, fim_do_dia: bool) -> Result<DateTime<Utc>, String> {
    let texto = texto.trim();
    if let Ok(momento) = DateTime::parse_from_rfc3339(texto) {
        return Ok(momento.with_timezone(&Utc));
    }
    let dia = chrono::NaiveDate::parse_from_str(texto, "%Y-%m-%d")
        .map_err(|_| format!("data inválida: \"{texto}\" (use AAAA-MM-DD ou RFC 3339)"))?;
    let hora = if fim_do_dia {
        dia.and_hms_opt(23, 59, 59)
    } else {
        dia.and_hms_opt(0, 0, 0)
    };
    hora.map(|h| h.and_utc())
        .ok_or_else(|| format!("data inválida: \"{texto}\""))
}

fn texto_do_argumento(args: &serde_json::Value, chave: &str) -> Option<String> {
    args.get(chave)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// Opções do relatório a partir dos argumentos da tool `code_search_report`.
pub fn opcoes_dos_argumentos(
    args: &serde_json::Value,
    agora: DateTime<Utc>,
) -> Result<OpcoesRelatorio, String> {
    let ate = texto_do_argumento(args, "until")
        .map(|t| ler_data(&t, true))
        .transpose()?;
    let desde = match texto_do_argumento(args, "since") {
        Some(texto) => Some(ler_data(&texto, false)?),
        None => {
            let dias = args
                .get("days")
                .and_then(serde_json::Value::as_i64)
                .filter(|d| *d > 0)
                .unwrap_or(DIAS_PADRAO);
            Some(ate.unwrap_or(agora) - chrono::Duration::days(dias))
        }
    };
    if let (Some(d), Some(a)) = (desde, ate) {
        if d > a {
            return Err("`since` vem depois de `until`".to_string());
        }
    }
    let agrupar = match texto_do_argumento(args, "group_by") {
        Some(texto) => Agrupamento::do_texto(&texto)
            .ok_or_else(|| format!("`group_by` inválido: \"{texto}\" (day, week ou month)"))?,
        None => Agrupamento::Semana,
    };
    let agente = texto_do_argumento(args, "agent");
    if let Some(a) = agente.as_deref() {
        let a = a.to_lowercase();
        if a != AGENTE_CLAUDE && a != AGENTE_ANTIGRAVITY {
            return Err(format!(
                "`agent` inválido: \"{a}\" ({AGENTE_CLAUDE} ou {AGENTE_ANTIGRAVITY})"
            ));
        }
    }
    let limite_lista = args
        .get("limit")
        .and_then(serde_json::Value::as_u64)
        .map_or(OpcoesRelatorio::default().limite_lista, |n| {
            usize::try_from(n).unwrap_or(LIMITE_MAXIMO_LISTA)
        })
        .clamp(1, LIMITE_MAXIMO_LISTA);
    Ok(OpcoesRelatorio {
        desde,
        ate,
        agrupar,
        repositorio: texto_do_argumento(args, "repository"),
        agente,
        limite_lista,
    })
}

/// Executa a tool `code_search_report`: devolve o texto do relatório e o conteúdo estruturado.
pub fn executar(
    fontes: &FontesSessoes,
    args: &serde_json::Value,
) -> Result<(String, serde_json::Value), String> {
    let opcoes = opcoes_dos_argumentos(args, Utc::now())?;
    let relatorio = gerar(fontes, &opcoes);
    Ok((relatorio.texto(), relatorio.estruturado()))
}

/// Gera o relatório a partir das sessões em `fontes`. Nunca altera sessões, logs nem o Inspector.
pub fn gerar(fontes: &FontesSessoes, opcoes: &OpcoesRelatorio) -> Relatorio {
    let desde_ms = opcoes
        .desde
        .map_or(0, |d| u64::try_from(d.timestamp_millis()).unwrap_or(0));
    let pasta_claude = fontes.pasta_claude.clone().unwrap_or_default();
    let listadas: Vec<FonteSessao> =
        if fontes.pasta_claude.is_none() && fontes.homes_antigravity.is_empty() {
            Vec::new()
        } else {
            listar_fontes(&pasta_claude, &fontes.homes_antigravity, desde_ms)
        };
    let agente = opcoes
        .agente
        .as_deref()
        .map(|a| a.trim().to_lowercase())
        .filter(|a| !a.is_empty());
    let listadas: Vec<FonteSessao> = listadas
        .into_iter()
        .filter(|f| match agente.as_deref() {
            Some(a) if a == AGENTE_CLAUDE || a == AGENTE_ANTIGRAVITY => f.agente == a,
            _ => true,
        })
        .collect();

    let leitura = ler_fontes(&listadas);
    let filtro_repositorio = opcoes
        .repositorio
        .as_deref()
        .map(normalizar)
        .filter(|r| !r.is_empty());
    let mut chamadas: Vec<ChamadaAvaliada> = leitura
        .chamadas
        .into_iter()
        .filter(|c| dentro_do_periodo(c.momento, opcoes.desde, opcoes.ate))
        .filter(|c| {
            filtro_repositorio
                .as_deref()
                .is_none_or(|filtro| normalizar(&c.repositorio).contains(filtro))
        })
        .collect();
    chamadas.sort_by_key(|c| c.momento);

    let mut resumo = ResumoInspector::default();
    if let Some(banco) = fontes.banco_uso.as_deref().filter(|b| b.is_file()) {
        let linhas = inspector::linhas_da_busca(banco, opcoes.desde, opcoes.ate);
        inspector::juntar(&mut chamadas, &linhas, &mut resumo);
    }

    let mut lidas = leitura.fontes;
    lidas.com_busca = lidas.com_busca.min(lidas.sessoes);
    Relatorio::montar(
        &chamadas,
        opcoes.desde,
        opcoes.ate,
        opcoes.agrupar,
        opcoes.repositorio.clone(),
        agente,
        lidas,
        resumo,
        opcoes.limite_lista,
    )
}
