//! Logs da IA local (AIE-71): o registro completo de cada conversa da busca com a IA local.
//!
//! Cada conversa vira dois arquivos ligados entre si:
//!
//! - o **JSONL** em `<dados>/busca/logs/<id>.jsonl`, com o detalhe (mensagens, chamadas ao modelo
//!   com o raciocínio, ferramentas com consulta e resposta completas e arquivos gerados), mais o
//!   `<id>.meta.json`, um resumo pequeno que a lista de logs lê sem abrir o JSONL;
//! - a **nota** em `Knowledge/Logs` do cofre (tags `log` e `ia-local`), com o resumo em Markdown.
//!
//! Antes de gravar qualquer texto, ele passa pela máscara de segredos ([`mascarar_contando`]): o
//! redator do cofre de segredos (valores de segredos e de grupos do Environment Keys, quando
//! destravado) e os padrões de token. Falha de gravação nunca derruba a resposta da busca: o
//! [`Registrador`] guarda o que não foi gravado e [`Registrador::tentar_de_novo`] grava de novo.
//! O log fica até a pessoa apagar ([`apagar`]).

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use ai_ecosystem_core::pastas;
use ai_ecosystem_logs::titulo::sanitizar_nome_arquivo;
use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::passos::mascarar;
use crate::pasta_busca;

/// Subpasta dos logs dentro de `<dados>/busca`.
pub const PASTA_LOGS_IA: &str = "logs";
/// Pasta das notas de log no cofre (a mesma dos logs do Claude Code e do Antigravity).
pub const PASTA_NOTAS: &str = "Knowledge/Logs";
/// Nome da origem na lista de sessões.
pub const ORIGEM_IA_LOCAL: &str = "ia-local";
/// Texto mostrado quando o modelo não devolve o raciocínio.
pub const SEM_EXPOSICAO: &str = "este modelo não expõe raciocínio";
/// Máximo de bytes do JSONL devolvido na visão Bruto.
pub const LIMITE_BRUTO: usize = 512 * 1024;
/// Uma pergunta "ao vivo" há mais que isto (ms) foi interrompida: o log pode ser apagado.
const IDADE_AO_VIVO_MS: u64 = 10 * 60 * 1000;

/// `<dados>/busca/logs`.
pub fn pasta_logs_ia(dados: &Path) -> PathBuf {
    pasta_busca(dados).join(PASTA_LOGS_IA)
}

/// Id de log seguro (vira nome de arquivo): só letras, números, `-` e `_`.
pub fn id_do_log(id_conversa: &str) -> Result<String, String> {
    let id: String = id_conversa
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(80)
        .collect();
    if id.is_empty() {
        return Err("Identificador de log inválido.".to_string());
    }
    Ok(id)
}

fn caminho_jsonl(dados: &Path, id: &str) -> PathBuf {
    pasta_logs_ia(dados).join(format!("{id}.jsonl"))
}

fn caminho_meta(dados: &Path, id: &str) -> PathBuf {
    pasta_logs_ia(dados).join(format!("{id}.meta.json"))
}

/// Situação de um log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EstadoLog {
    /// Uma pergunta está em andamento: o log é gravado a cada passo.
    AoVivo,
    #[default]
    Concluido,
    /// A última pergunta terminou em erro.
    Erro,
}

/// Arquivo que a IA gerou (ou propôs gerar) durante a conversa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArquivoGerado {
    pub caminho: String,
    /// `criado`, `editado` ou `proposto` (ainda esperando a aprovação).
    pub acao: String,
    pub tamanho: Option<u64>,
    pub momento: String,
}

/// Resumo de um log, guardado ao lado do JSONL (é o que a lista e o painel leem).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MetaLog {
    pub id: String,
    pub titulo: String,
    pub criado_ms: u64,
    pub atualizado_ms: u64,
    pub modelo_id: String,
    pub modelo_nome: String,
    /// Como o motor roda ("Vulkan, GPU Radeon RX 9070"): texto pronto para mostrar.
    pub motor: String,
    /// Pasta de onde a busca procurou (o escopo da pergunta).
    pub escopo: String,
    /// Limite de raciocínio por pergunta valendo na última pergunta (zero: desligado).
    pub raciocinio_limite: u32,
    /// Tokens de raciocínio gastos na conversa toda.
    pub raciocinio_usado: u32,
    pub chamadas_modelo: u32,
    pub chamadas_com_raciocinio: u32,
    /// O modelo devolveu raciocínio (`None`: ainda não se sabe ou não foi pedido).
    pub expoe_raciocinio: Option<bool>,
    pub cota_esgotada: bool,
    pub duracao_raciocinio_ms: u64,
    pub turnos: u32,
    pub ferramentas: u32,
    pub ferramentas_erro: u32,
    pub arquivos: Vec<ArquivoGerado>,
    /// Valores protegidos mascarados antes de gravar.
    pub mascarados: u32,
    pub duracao_ms: u64,
    pub estado: EstadoLog,
    /// Por que a última gravação falhou (a resposta da busca seguiu normal).
    pub erro_gravacao: Option<String>,
    /// Nota no cofre, relativa à raiz (com `/`).
    pub caminho_nota: Option<String>,
    pub caminho_jsonl: String,
    pub tamanho_jsonl: u64,
}

/// Chamada ao modelo dentro de uma pergunta.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ChamadaModelo {
    /// 1, 2, 3... dentro da pergunta.
    pub indice: u32,
    pub raciocinio: Option<String>,
    pub tokens_raciocinio: u32,
    /// Limite de raciocínio concedido a esta chamada (zero: sem raciocínio).
    pub limite_chamada: u32,
    pub cota_esgotada: bool,
    /// Justificativa curta que o agente escreveu para a chamada (campo `motivo` do JSON).
    pub justificativa: Option<String>,
    pub duracao_ms: u64,
    pub duracao_raciocinio_ms: u64,
    /// Cota da pergunta depois desta chamada.
    pub cota_total: u32,
    pub cota_usada: u32,
}

/// Tool chamada pelo agente, com a consulta e a resposta inteiras.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FerramentaChamada {
    /// "p1", "p2"... dentro da pergunta.
    pub id: String,
    pub tool: String,
    pub resumo: String,
    /// Argumentos da chamada, em JSON.
    pub consulta: String,
    /// AIE-88: o JSON bruto que a IA emitiu (`{"tool", "args"}`, com o motivo quando veio).
    /// Logs antigos não têm o campo.
    pub consulta_ia: String,
    /// AIE-88: o que o app de fato executou depois de preencher os padrões; vazio se nada rodou.
    pub consulta_app: String,
    pub resposta: String,
    pub erro: bool,
    pub duracao_ms: u64,
    /// Saiu do computador (internet, Atlassian).
    pub externo: bool,
    /// Valores protegidos mascarados nesta chamada.
    pub mascarados: u32,
}

/// Evento que o agente emite enquanto trabalha; o [`Registrador`] mascara e grava.
#[derive(Debug, Clone, PartialEq)]
pub enum EventoAgente {
    ChamadaModelo(ChamadaModelo),
    Ferramenta(FerramentaChamada),
    /// Arquivo que a chamada de uma tool gerou ou propôs gerar.
    Arquivo {
        caminho: String,
        acao: String,
    },
}

/// Uma linha do JSONL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "tipo", rename_all = "snake_case")]
pub enum LinhaLog {
    Pergunta {
        momento: String,
        turno: u32,
        texto: String,
        modelo: String,
        raciocinio_limite: u32,
    },
    ChamadaModelo {
        momento: String,
        turno: u32,
        #[serde(flatten)]
        dados: ChamadaModelo,
    },
    Ferramenta {
        momento: String,
        turno: u32,
        #[serde(flatten)]
        dados: FerramentaChamada,
    },
    Arquivo {
        momento: String,
        turno: u32,
        caminho: String,
        acao: String,
        tamanho: Option<u64>,
    },
    Resposta {
        momento: String,
        turno: u32,
        texto: String,
        avisos: Vec<String>,
        cancelada: bool,
    },
    Erro {
        momento: String,
        turno: u32,
        mensagem: String,
    },
}

/// Dados da pergunta que começa.
#[derive(Debug, Clone, Default)]
pub struct InfoPergunta {
    pub texto: String,
    pub modelo_id: String,
    pub modelo_nome: String,
    pub motor: String,
    pub escopo: String,
    pub raciocinio_limite: u32,
}

fn agora() -> String {
    Utc::now().to_rfc3339()
}

fn agora_ms() -> u64 {
    u64::try_from(Utc::now().timestamp_millis()).unwrap_or(0)
}

/// Mascara um texto antes de gravar e conta quantos valores protegidos foram trocados.
pub fn mascarar_contando(texto: &str) -> (String, u32) {
    let saida = mascarar(texto);
    let marcas = |t: &str| {
        t.matches(ai_ecosystem_core::protecao::MARCA_REDIGIDO)
            .count()
            + t.matches("[REDACTED]").count()
            + t.matches("***").count()
    };
    let n = marcas(&saida).saturating_sub(marcas(texto));
    (saida, u32::try_from(n).unwrap_or(u32::MAX))
}

/// Normaliza um caminho de arquivo gerado: se estiver dentro do `cofre` (absoluto ou relativo),
/// devolve o caminho relativo ao cofre com separador `/`; caso contrário, preserva o caminho
/// absoluto (ou relativo normalizado).
pub fn normalizar_caminho_arquivo(caminho: &str, cofre: Option<&Path>) -> String {
    let limpo = caminho.trim();
    if limpo.is_empty() {
        return String::new();
    }
    let barras = limpo.replace('\\', "/");
    if let Some(raiz) = cofre {
        let raiz_str = raiz.to_string_lossy().replace('\\', "/");
        let raiz_sem_barra = raiz_str.trim_end_matches('/');
        if !raiz_sem_barra.is_empty() {
            let prefixo = format!("{raiz_sem_barra}/");
            #[cfg(windows)]
            let bate = barras
                .get(..prefixo.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(&prefixo));
            #[cfg(not(windows))]
            let bate = barras.starts_with(&prefixo);
            if bate {
                return barras[prefixo.len()..].trim_start_matches('/').to_string();
            }
        }
    }
    let p = Path::new(limpo);
    if !p.is_absolute() && !barras.starts_with('/') {
        return barras.trim_start_matches("./").to_string();
    }
    limpo.to_string()
}

fn chave_arquivo(caminho: &str, cofre: Option<&Path>) -> String {
    let norm = normalizar_caminho_arquivo(caminho, cofre);
    #[cfg(windows)]
    {
        norm.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        norm
    }
}

/// Arquivo que a chamada de uma tool gera ou propõe gerar: `(caminho, ação)`. Só reconhece criação
/// e edição pela proposta de ação e pelas tools de nota do app.
pub fn arquivo_da_chamada(tool: &str, args: &Value) -> Option<(String, String)> {
    let texto = |v: &Value, chaves: &[&str]| {
        chaves.iter().find_map(|c| {
            v.get(*c)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
    };
    match tool {
        "propor_acao" => {
            let acao = match args.get("tipo").and_then(Value::as_str)? {
                "criar_arquivo" => "proposto",
                "editar_arquivo" => "proposto",
                _ => return None,
            };
            Some((texto(args, &["caminho"])?, acao.to_string()))
        }
        "tools_run" => {
            let id = args.get("id").and_then(Value::as_str)?;
            let criou = matches!(
                id,
                "create_note_from_template" | "criar_nota" | "create_note" | "propor_edicao_nota"
            );
            if !criou {
                return None;
            }
            let interno = args.get("args").unwrap_or(&Value::Null);
            let caminho = texto(interno, &["target_path", "caminho", "path"])?;
            let acao = if id == "propor_edicao_nota" {
                "proposto"
            } else {
                "criado"
            };
            Some((caminho, acao.to_string()))
        }
        _ => None,
    }
}

/// Hora local ("14:52") de um instante em RFC 3339.
fn hora_local(momento: &str) -> String {
    DateTime::parse_from_rfc3339(momento)
        .map(|d| d.with_timezone(&Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

fn data_hora_arquivo(ms: u64) -> String {
    DateTime::<Utc>::from_timestamp_millis(i64::try_from(ms).unwrap_or(0))
        .map(|d| d.with_timezone(&Local).format("%Y-%m-%d %Hh%M").to_string())
        .unwrap_or_default()
}

fn uma_linha(texto: &str) -> String {
    texto.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn celula(texto: &str, max: usize) -> String {
    crate::cortar(&uma_linha(texto), max).replace('|', "\\|")
}

fn citar(texto: &str) -> String {
    texto
        .lines()
        .map(|l| format!("> {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn duracao_curta(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        let s = ms as f64 / 1000.0;
        if s < 60.0 {
            format!("{s:.1} s").replace('.', ",")
        } else {
            format!("{} min {} s", ms / 60_000, (ms % 60_000) / 1000)
        }
    }
}

fn tamanho_texto(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{:.1} KB", bytes as f64 / 1024.0).replace('.', ",")
    }
}

/// Texto do limite de raciocínio ("1.500 tokens por pergunta", "completo (sem limite)" ou
/// "desligado").
pub fn texto_limite(tokens: u32) -> String {
    if tokens == 0 {
        return "desligado".to_string();
    }
    if crate::raciocinio::eh_ilimitado(tokens) {
        return "completo (sem limite)".to_string();
    }
    let s = tokens.to_string();
    let mut saida = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            saida.push('.');
        }
        saida.push(c);
    }
    format!("{saida} tokens por pergunta")
}

/// Nota do cofre: o resumo da conversa em Markdown.
pub fn renderizar_nota(meta: &MetaLog, linhas: &[LinhaLog]) -> String {
    let ativo = meta.estado == EstadoLog::AoVivo;
    let mut s = String::new();
    s.push_str("---\ntags:\n  - log\n  - ia-local\n");
    s.push_str(if ativo {
        "  - sessao/ativo\n"
    } else {
        "  - sessao/arquivado\n"
    });
    s.push_str(&format!("sessao: {}\n", meta.id));
    s.push_str(&format!(
        "Status da Sessão: {}\n",
        if ativo { "Ativo" } else { "Arquivado" }
    ));
    let json = |t: &str| serde_json::to_string(t).unwrap_or_else(|_| "\"\"".to_string());
    s.push_str(&format!("modelo: {}\n", json(&meta.modelo_nome)));
    if crate::raciocinio::eh_ilimitado(meta.raciocinio_limite) {
        s.push_str("raciocinio_tokens_por_pergunta: ilimitado\n");
    } else {
        s.push_str(&format!(
            "raciocinio_tokens_por_pergunta: {}\n",
            meta.raciocinio_limite
        ));
    }
    s.push_str(&format!("jsonl_caminho: {}\n", json(&meta.caminho_jsonl)));
    s.push_str("---\n");
    s.push_str(&format!("# {}\n\n", uma_linha(&meta.titulo)));
    s.push_str(&format!(
        "IA local, {} · raciocínio {} · {} {}\n",
        meta.modelo_nome,
        texto_limite(meta.raciocinio_limite),
        meta.turnos,
        if meta.turnos == 1 { "turno" } else { "turnos" }
    ));

    s.push_str("\n## Mensagens\n");
    for l in linhas {
        match l {
            LinhaLog::Pergunta { momento, texto, .. } => {
                s.push_str(&format!(
                    "\n**Você, {}:**\n\n{}\n",
                    hora_local(momento),
                    citar(texto)
                ));
            }
            LinhaLog::Resposta {
                momento,
                texto,
                cancelada,
                ..
            } => {
                let nota = if *cancelada { " (interrompida)" } else { "" };
                s.push_str(&format!(
                    "\n**IA local, {}{nota}:**\n\n{}\n",
                    hora_local(momento),
                    citar(texto)
                ));
            }
            LinhaLog::Erro {
                momento, mensagem, ..
            } => {
                s.push_str(&format!(
                    "\n**Erro, {}:** {}\n",
                    hora_local(momento),
                    uma_linha(mensagem)
                ));
            }
            _ => {}
        }
    }

    let ferramentas: Vec<&FerramentaChamada> = linhas
        .iter()
        .filter_map(|l| match l {
            LinhaLog::Ferramenta { dados, .. } => Some(dados),
            _ => None,
        })
        .collect();
    s.push_str("\n## Ferramentas usadas\n\n");
    if ferramentas.is_empty() {
        s.push_str("Nenhuma ferramenta foi usada.\n");
    } else {
        s.push_str(
            "| Ferramenta | Consulta da IA | Executado pelo app | Resposta | Tempo |\n| --- | --- | --- | --- | --- |\n",
        );
        for f in &ferramentas {
            let resposta = format!(
                "{} ({})",
                celula(&f.resposta, 100),
                tamanho_texto(f.resposta.len())
            );
            // Logs antigos não têm a consulta da IA: cai nos argumentos.
            let da_ia = if f.consulta_ia.is_empty() {
                &f.consulta
            } else {
                &f.consulta_ia
            };
            let do_app = if f.consulta_app.is_empty() {
                "-"
            } else {
                &f.consulta_app
            };
            s.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                celula(&f.tool, 40),
                celula(da_ia, 120),
                celula(do_app, 120),
                resposta,
                duracao_curta(f.duracao_ms)
            ));
        }
        s.push_str("\nO detalhe completo de cada consulta e resposta está no JSONL do app.\n");
    }

    s.push_str("\n## Arquivos gerados\n\n");
    if meta.arquivos.is_empty() {
        s.push_str("Nenhum arquivo foi gerado.\n");
    } else {
        for a in &meta.arquivos {
            let tam = a
                .tamanho
                .map(|t| format!(", {}", tamanho_texto(t as usize)))
                .unwrap_or_default();
            s.push_str(&format!(
                "- {} ({}{tam}, {})\n",
                a.caminho,
                a.acao,
                hora_local(&a.momento)
            ));
        }
    }

    s.push_str("\n## Raciocínio\n\n");
    let chamadas: Vec<(u32, &ChamadaModelo)> = linhas
        .iter()
        .filter_map(|l| match l {
            LinhaLog::ChamadaModelo { turno, dados, .. } => Some((*turno, dados)),
            _ => None,
        })
        .collect();
    if meta.raciocinio_limite == 0 && chamadas.iter().all(|(_, c)| c.raciocinio.is_none()) {
        s.push_str("Raciocínio desligado: o raciocínio estava desligado quando a conversa foi feita, então não há texto para mostrar.\n");
    } else if meta.expoe_raciocinio == Some(false) {
        s.push_str(&format!(
            "Este modelo não expõe raciocínio ({SEM_EXPOSICAO}). Só as justificativas curtas do agente ficam no log.\n"
        ));
        for (_, c) in &chamadas {
            if let Some(j) = &c.justificativa {
                s.push_str(&format!("\n- {}", uma_linha(j)));
            }
        }
        s.push('\n');
    } else {
        for (turno, c) in &chamadas {
            let extra = if c.cota_esgotada {
                ", limite atingido"
            } else {
                ""
            };
            s.push_str(&format!(
                "### Pergunta {turno}, chamada {}, {} tokens{extra}\n\n",
                c.indice, c.tokens_raciocinio
            ));
            match (&c.raciocinio, &c.justificativa) {
                (Some(r), _) => s.push_str(&format!("{}\n\n", citar(r))),
                (None, Some(j)) => {
                    s.push_str(&format!("Justificativa do agente: {}\n\n", uma_linha(j)))
                }
                (None, None) => s.push_str("Sem raciocínio nesta chamada.\n\n"),
            }
        }
    }
    s
}

/// Registro de uma conversa: grava o JSONL, o resumo e a nota a cada passo.
pub struct Registrador {
    dados: PathBuf,
    cofre: Option<PathBuf>,
    meta: MetaLog,
    linhas: Vec<LinhaLog>,
    gravadas: usize,
    turno: u32,
    inicio_turno: Instant,
    duracao_anterior_ms: u64,
}

impl Registrador {
    /// Abre (ou cria) o registro da conversa. Lê o que já foi gravado, para a pergunta seguinte
    /// continuar o mesmo log.
    pub fn abrir(dados: &Path, cofre: Option<&Path>, id_conversa: &str) -> Result<Self, String> {
        let id = id_do_log(id_conversa)?;
        let mut meta = ler_meta(dados, &id).unwrap_or_default();
        let linhas = if meta.id.is_empty() {
            Vec::new()
        } else {
            ler_linhas(dados, &id)
        };
        if meta.id.is_empty() {
            meta.id = id.clone();
            meta.criado_ms = agora_ms();
            meta.caminho_jsonl = caminho_jsonl(dados, &id).display().to_string();
        }
        let gravadas = linhas.len();
        let turno = meta.turnos;
        let duracao_anterior_ms = meta.duracao_ms;
        Ok(Self {
            dados: dados.to_path_buf(),
            cofre: cofre.map(Path::to_path_buf),
            meta,
            linhas,
            gravadas,
            turno,
            inicio_turno: Instant::now(),
            duracao_anterior_ms,
        })
    }

    pub fn meta(&self) -> &MetaLog {
        &self.meta
    }

    /// Snapshot em memória do log (resumo e linhas), usado inclusive quando a 1ª gravação falha.
    pub fn detalhe(&self) -> DetalheLog {
        DetalheLog {
            meta: self.meta.clone(),
            linhas: self.linhas.clone(),
        }
    }

    /// Há erro de gravação ou linhas ainda não gravadas em disco.
    pub fn tem_pendencia(&self) -> bool {
        self.meta.erro_gravacao.is_some() || self.gravadas < self.linhas.len()
    }

    /// Começa uma pergunta nova do mesmo log.
    pub fn iniciar_pergunta(&mut self, info: &InfoPergunta) -> Result<(), String> {
        self.turno += 1;
        self.inicio_turno = Instant::now();
        self.duracao_anterior_ms = self.meta.duracao_ms;
        let (texto, n) = mascarar_contando(&info.texto);
        self.meta.mascarados += n;
        self.meta.turnos = self.turno;
        if self.meta.titulo.is_empty() {
            self.meta.titulo = crate::cortar(&uma_linha(&texto), 80);
        }
        self.meta.modelo_id.clone_from(&info.modelo_id);
        self.meta.modelo_nome.clone_from(&info.modelo_nome);
        self.meta.motor.clone_from(&info.motor);
        self.meta.escopo.clone_from(&info.escopo);
        self.meta.raciocinio_limite = info.raciocinio_limite;
        self.meta.estado = EstadoLog::AoVivo;
        self.meta.atualizado_ms = agora_ms();
        self.linhas.push(LinhaLog::Pergunta {
            momento: agora(),
            turno: self.turno,
            texto,
            modelo: info.modelo_nome.clone(),
            raciocinio_limite: info.raciocinio_limite,
        });
        self.descarregar()
    }

    /// Grava um evento do agente (chamada ao modelo ou tool), já mascarado.
    pub fn evento(&mut self, evento: EventoAgente) -> Result<(), String> {
        match evento {
            EventoAgente::Arquivo { caminho, acao } => {
                let (caminho, n) = mascarar_contando(&caminho);
                self.meta.mascarados += n;
                return self.arquivo(&caminho, &acao, None);
            }
            EventoAgente::ChamadaModelo(mut c) => {
                if let Some(r) = c.raciocinio.take() {
                    let (r, n) = mascarar_contando(&r);
                    self.meta.mascarados += n;
                    c.raciocinio = Some(r);
                }
                if let Some(j) = c.justificativa.take() {
                    let (j, n) = mascarar_contando(&j);
                    self.meta.mascarados += n;
                    c.justificativa = Some(j);
                }
                self.meta.chamadas_modelo += 1;
                self.meta.raciocinio_usado += c.tokens_raciocinio;
                self.meta.duracao_raciocinio_ms += c.duracao_raciocinio_ms;
                if c.raciocinio.is_some() {
                    self.meta.chamadas_com_raciocinio += 1;
                    self.meta.expoe_raciocinio = Some(true);
                } else if c.limite_chamada > 0 && self.meta.expoe_raciocinio.is_none() {
                    self.meta.expoe_raciocinio = Some(false);
                }
                if c.cota_esgotada {
                    self.meta.cota_esgotada = true;
                }
                self.linhas.push(LinhaLog::ChamadaModelo {
                    momento: agora(),
                    turno: self.turno,
                    dados: c,
                });
            }
            EventoAgente::Ferramenta(mut f) => {
                let (consulta, n1) = mascarar_contando(&f.consulta);
                let (resposta, n2) = mascarar_contando(&f.resposta);
                let (resumo, n3) = mascarar_contando(&f.resumo);
                let (consulta_ia, n4) = mascarar_contando(&f.consulta_ia);
                let (consulta_app, n5) = mascarar_contando(&f.consulta_app);
                f.consulta = consulta;
                f.consulta_ia = consulta_ia;
                f.consulta_app = consulta_app;
                f.resposta = resposta;
                f.resumo = resumo;
                // A consulta da IA e a executada repetem os valores dos argumentos: conta uma vez.
                f.mascarados = n1.max(n4).max(n5) + n2 + n3;
                self.meta.mascarados += f.mascarados;
                self.meta.ferramentas += 1;
                if f.erro {
                    self.meta.ferramentas_erro += 1;
                }
                self.linhas.push(LinhaLog::Ferramenta {
                    momento: agora(),
                    turno: self.turno,
                    dados: f,
                });
            }
        }
        self.atualizar_duracao();
        self.descarregar()
    }

    /// Registra um arquivo gerado (ou proposto) e o mantém no resumo.
    /// Caminhos dentro do cofre são normalizados para relativo com `/`, substituindo
    /// entradas anteriores (ex.: `"proposto"` -> `"criado"`/`"editado"`) sem duplicar.
    pub fn arquivo(
        &mut self,
        caminho: &str,
        acao: &str,
        tamanho: Option<u64>,
    ) -> Result<(), String> {
        let momento = agora();
        let cofre = self.cofre.as_deref();
        let normalizado = normalizar_caminho_arquivo(caminho, cofre);
        let chave_nova = chave_arquivo(&normalizado, cofre);
        self.meta
            .arquivos
            .retain(|a| chave_arquivo(&a.caminho, cofre) != chave_nova);
        self.meta.arquivos.push(ArquivoGerado {
            caminho: normalizado.clone(),
            acao: acao.to_string(),
            tamanho,
            momento: momento.clone(),
        });
        self.linhas.push(LinhaLog::Arquivo {
            momento,
            turno: self.turno,
            caminho: normalizado,
            acao: acao.to_string(),
            tamanho,
        });
        self.descarregar()
    }

    /// Fecha a pergunta com a resposta que a pessoa recebeu.
    pub fn concluir(
        &mut self,
        texto: &str,
        avisos: &[String],
        cancelada: bool,
    ) -> Result<(), String> {
        let (texto, n) = mascarar_contando(texto);
        self.meta.mascarados += n;
        self.linhas.push(LinhaLog::Resposta {
            momento: agora(),
            turno: self.turno,
            texto,
            avisos: avisos.iter().map(|a| mascarar(a)).collect(),
            cancelada,
        });
        self.meta.estado = EstadoLog::Concluido;
        self.atualizar_duracao();
        self.descarregar()
    }

    /// Fecha a pergunta que terminou em erro.
    pub fn falhar(&mut self, mensagem: &str) -> Result<(), String> {
        self.linhas.push(LinhaLog::Erro {
            momento: agora(),
            turno: self.turno,
            mensagem: mascarar(mensagem),
        });
        self.meta.estado = EstadoLog::Erro;
        self.atualizar_duracao();
        self.descarregar()
    }

    /// Grava de novo o que ficou pendente (a pessoa clicou em "Tentar de novo").
    pub fn tentar_de_novo(&mut self) -> Result<(), String> {
        self.descarregar()
    }

    fn atualizar_duracao(&mut self) {
        let t = u64::try_from(self.inicio_turno.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.meta.duracao_ms = self.duracao_anterior_ms.saturating_add(t);
    }

    /// Grava o que falta: linhas novas no JSONL, resumo e nota. Em falha guarda o motivo no
    /// resumo em memória e mantém as linhas para a próxima tentativa.
    fn descarregar(&mut self) -> Result<(), String> {
        // O erro nunca vai para o disco: só vive em memória até a próxima gravação dar certo.
        self.meta.erro_gravacao = None;
        self.meta.atualizado_ms = agora_ms();
        match self.gravar() {
            Ok(()) => Ok(()),
            Err(e) => {
                let msg = format!("Não foi possível gravar o log desta pergunta: {e}");
                self.meta.erro_gravacao = Some(msg.clone());
                Err(msg)
            }
        }
    }

    fn gravar(&mut self) -> Result<(), String> {
        let pasta = pasta_logs_ia(&self.dados);
        fs::create_dir_all(&pasta).map_err(|e| e.to_string())?;
        let jsonl = caminho_jsonl(&self.dados, &self.meta.id);
        if self.gravadas < self.linhas.len() {
            let mut texto = String::new();
            for l in &self.linhas[self.gravadas..] {
                texto.push_str(&serde_json::to_string(l).map_err(|e| e.to_string())?);
                texto.push('\n');
            }
            let mut arquivo = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&jsonl)
                .map_err(|e| e.to_string())?;
            arquivo
                .write_all(texto.as_bytes())
                .map_err(|e| e.to_string())?;
            self.gravadas = self.linhas.len();
        }
        self.meta.tamanho_jsonl = fs::metadata(&jsonl).map(|m| m.len()).unwrap_or(0);
        self.meta.atualizado_ms = agora_ms();
        if let Some(cofre) = self.cofre.clone() {
            if self.meta.caminho_nota.is_none() {
                self.meta.caminho_nota = Some(nome_da_nota(&self.meta, &cofre));
            }
            if let Some(rel) = &self.meta.caminho_nota {
                let destino = cofre.join(rel);
                if let Some(pai) = destino.parent() {
                    fs::create_dir_all(pai).map_err(|e| e.to_string())?;
                }
                let nota = renderizar_nota(&self.meta, &self.linhas);
                pastas::gravar_atomico(&destino, nota.as_bytes()).map_err(|e| e.to_string())?;
            }
        }
        let json = serde_json::to_vec_pretty(&self.meta).map_err(|e| e.to_string())?;
        pastas::gravar_atomico(&caminho_meta(&self.dados, &self.meta.id), &json)
            .map_err(|e| e.to_string())
    }
}

/// Caminho da nota (relativo ao cofre): data, hora e título, sem repetir um nome já usado.
fn nome_da_nota(meta: &MetaLog, cofre: &Path) -> String {
    let titulo = sanitizar_nome_arquivo(&uma_linha(&meta.titulo));
    let titulo = crate::cortar(titulo.trim(), 60);
    let base = format!(
        "{PASTA_NOTAS}/IA local - {} - {}",
        data_hora_arquivo(meta.criado_ms),
        if titulo.is_empty() {
            "conversa"
        } else {
            &titulo
        }
    );
    let mut candidato = format!("{base}.md");
    let mut n = 2;
    while cofre.join(&candidato).exists() {
        candidato = format!("{base} ({n}).md");
        n += 1;
    }
    candidato
}

fn ler_meta(dados: &Path, id: &str) -> Option<MetaLog> {
    let bytes = fs::read(caminho_meta(dados, id)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Lê as linhas do JSONL (as que não forem válidas são puladas).
pub fn ler_linhas(dados: &Path, id: &str) -> Vec<LinhaLog> {
    let Ok(texto) = fs::read_to_string(caminho_jsonl(dados, id)) else {
        return Vec::new();
    };
    texto
        .lines()
        .filter_map(|l| serde_json::from_str::<LinhaLog>(l).ok())
        .collect()
}

/// Lista os logs da IA local, do mais recente ao mais antigo.
pub fn listar(dados: &Path) -> Vec<MetaLog> {
    let Ok(entradas) = fs::read_dir(pasta_logs_ia(dados)) else {
        return Vec::new();
    };
    let mut metas: Vec<MetaLog> = entradas
        .flatten()
        .filter_map(|e| {
            let nome = e.file_name().to_string_lossy().to_string();
            let id = nome.strip_suffix(".meta.json")?.to_string();
            ler_meta(dados, &id)
        })
        .collect();
    metas.sort_by_key(|m| std::cmp::Reverse(m.atualizado_ms));
    metas
}

/// Log lido por inteiro: o resumo e as linhas do JSONL.
#[derive(Debug, Clone, Serialize)]
pub struct DetalheLog {
    pub meta: MetaLog,
    pub linhas: Vec<LinhaLog>,
}

pub fn ler(dados: &Path, id: &str) -> Result<DetalheLog, String> {
    let id = id_do_log(id)?;
    let meta = ler_meta(dados, &id).ok_or("Log da IA local não encontrado.")?;
    Ok(DetalheLog {
        linhas: ler_linhas(dados, &id),
        meta,
    })
}

/// JSONL cru, como a visão Bruto dos outros logs.
#[derive(Debug, Clone, Serialize)]
pub struct BrutoLog {
    pub formato: String,
    pub caminho: String,
    pub conteudo: String,
    pub tamanho: u64,
    pub truncado: bool,
}

pub fn bruto(dados: &Path, id: &str) -> Result<BrutoLog, String> {
    let id = id_do_log(id)?;
    let caminho = caminho_jsonl(dados, &id);
    let bytes = fs::read(&caminho).map_err(|_| "Arquivo JSONL do log não encontrado.")?;
    let tamanho = bytes.len() as u64;
    let truncado = bytes.len() > LIMITE_BRUTO;
    let parte = if truncado {
        let corte = bytes[..LIMITE_BRUTO]
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(LIMITE_BRUTO, |p| p + 1);
        &bytes[..corte]
    } else {
        &bytes[..]
    };
    Ok(BrutoLog {
        formato: "jsonl".to_string(),
        caminho: caminho.display().to_string(),
        conteudo: String::from_utf8_lossy(parte).into_owned(),
        tamanho,
        truncado,
    })
}

/// Caminho absoluto do JSONL (sem ler o conteúdo).
pub fn caminho_do_log(dados: &Path, id: &str) -> Result<String, String> {
    let id = id_do_log(id)?;
    let c = caminho_jsonl(dados, &id);
    if !c.exists() {
        return Err("Arquivo JSONL do log não encontrado.".to_string());
    }
    Ok(c.display().to_string())
}

/// Apaga o log: o JSONL e o resumo somem; a nota vai para a lixeira do cofre (`.trash`). Recusa
/// um log com pergunta em andamento. É o único jeito de um log da IA local sair do disco.
pub fn apagar(dados: &Path, cofre: Option<&Path>, id: &str) -> Result<(), String> {
    let id = id_do_log(id)?;
    let meta = ler_meta(dados, &id).ok_or("Log da IA local não encontrado.")?;
    if meta.estado == EstadoLog::AoVivo
        && agora_ms().saturating_sub(meta.atualizado_ms) < IDADE_AO_VIVO_MS
    {
        return Err("A pergunta ainda está em andamento. Apague o log quando ela terminar.".into());
    }
    if let (Some(cofre), Some(rel)) = (cofre, &meta.caminho_nota) {
        let nota = cofre.join(rel);
        if nota.exists() {
            let lixeira = cofre.join(".trash");
            fs::create_dir_all(&lixeira).map_err(|e| e.to_string())?;
            let nome = nota
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("{id}.md"));
            let mut destino = lixeira.join(&nome);
            let mut n = 2;
            while destino.exists() {
                destino = lixeira.join(format!("{n} {nome}"));
                n += 1;
            }
            fs::rename(&nota, &destino)
                .map_err(|e| format!("Não foi possível apagar a nota do log: {e}"))?;
        }
    }
    for c in [caminho_jsonl(dados, &id), caminho_meta(dados, &id)] {
        if c.exists() {
            fs::remove_file(&c).map_err(|e| format!("Não foi possível apagar o log: {e}"))?;
        }
    }
    Ok(())
}

/// Logs em memória com falha de gravação (incluindo falha na 1ª pergunta, antes de criar
/// `<id>.meta.json` em disco). Mescla com o disco em `listar` e `ler` para que apareçam
/// em Logs de Sessão com a opção "Tentar de novo".
#[derive(Default)]
pub struct PendentesLog {
    itens: Mutex<HashMap<String, Registrador>>,
}

impl PendentesLog {
    fn travar(&self) -> std::sync::MutexGuard<'_, HashMap<String, Registrador>> {
        self.itens.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Guarda o registrador se tiver falha/linhas pendentes; remove se já foi gravado com sucesso.
    pub fn guardar(&self, reg: Registrador) {
        let mut g = self.travar();
        let id = reg.meta().id.clone();
        if reg.tem_pendencia() {
            g.insert(id, reg);
        } else {
            g.remove(&id);
        }
    }

    /// Lista logs do disco mesclados com os pendentes em memória (do mais recente ao mais antigo).
    pub fn listar(&self, dados: &Path) -> Vec<MetaLog> {
        let mut por_id: HashMap<String, MetaLog> = listar(dados)
            .into_iter()
            .map(|m| (m.id.clone(), m))
            .collect();
        {
            let g = self.travar();
            for (id, reg) in g.iter() {
                por_id.insert(id.clone(), reg.meta().clone());
            }
        }
        let mut metas: Vec<MetaLog> = por_id.into_values().collect();
        metas.sort_by_key(|m| std::cmp::Reverse(m.atualizado_ms));
        metas
    }

    /// Lê um log priorizando o estado em memória se houver pendência de gravação.
    pub fn ler(&self, dados: &Path, id: &str) -> Result<DetalheLog, String> {
        let id = id_do_log(id)?;
        {
            let g = self.travar();
            if let Some(reg) = g.get(&id) {
                return Ok(reg.detalhe());
            }
        }
        ler(dados, &id)
    }

    /// Regrava o que ficou pendente ("Tentar de novo"). Remove da memória se a gravação passar.
    pub fn tentar_de_novo(&self, id: &str) -> Result<MetaLog, String> {
        let id = id_do_log(id)?;
        let mut g = self.travar();
        let Some(reg) = g.get_mut(&id) else {
            return Err("Nenhum log pendente de gravação com este identificador.".to_string());
        };
        let _ = reg.tentar_de_novo();
        let meta = reg.meta().clone();
        if !reg.tem_pendencia() {
            g.remove(&id);
        }
        Ok(meta)
    }

    /// Apaga o log do disco e/ou da memória de pendentes.
    pub fn apagar(&self, dados: &Path, cofre: Option<&Path>, id: &str) -> Result<(), String> {
        let id = id_do_log(id)?;
        let removido_memoria = {
            let mut g = self.travar();
            if let Some(reg) = g.get(&id) {
                if reg.meta().estado == EstadoLog::AoVivo
                    && agora_ms().saturating_sub(reg.meta().atualizado_ms) < IDADE_AO_VIVO_MS
                {
                    return Err(
                        "A pergunta ainda está em andamento. Apague o log quando ela terminar."
                            .into(),
                    );
                }
            }
            g.remove(&id).is_some()
        };
        if caminho_meta(dados, &id).exists() || caminho_jsonl(dados, &id).exists() {
            apagar(dados, cofre, &id)?;
        } else if !removido_memoria {
            return Err("Log da IA local não encontrado.".to_string());
        }
        Ok(())
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use serde_json::json;

    fn info() -> InfoPergunta {
        InfoPergunta {
            texto: "Resuma os arquivos do Cliente A".into(),
            modelo_id: "qwen3.5-9b".into(),
            modelo_nome: "Qwen3.5 9B".into(),
            motor: "Vulkan".into(),
            escopo: "Pastas do app".into(),
            raciocinio_limite: 1500,
        }
    }

    fn ferramenta(resposta: &str) -> EventoAgente {
        EventoAgente::Ferramenta(FerramentaChamada {
            id: "p1".into(),
            tool: "search".into(),
            resumo: "Cliente A".into(),
            consulta: "{\"terms\":[\"Cliente A\"]}".into(),
            consulta_ia: "{\"tool\":\"search\",\"args\":{\"terms\":[\"Cliente A\"]},\"motivo\":\"achar o cliente\"}".into(),
            consulta_app: "{\"tool\":\"search\",\"args\":{\"terms\":[\"Cliente A\"],\"scope\":\"vault\",\"compact\":false}}".into(),
            resposta: resposta.into(),
            erro: false,
            duracao_ms: 400,
            externo: false,
            mascarados: 0,
        })
    }

    fn chamada(raciocinio: Option<&str>, tokens: u32) -> EventoAgente {
        EventoAgente::ChamadaModelo(ChamadaModelo {
            indice: 1,
            raciocinio: raciocinio.map(str::to_string),
            tokens_raciocinio: tokens,
            limite_chamada: 562,
            justificativa: Some("Vou buscar pelo nome do cliente.".into()),
            ..ChamadaModelo::default()
        })
    }

    #[test]
    fn id_so_aceita_caracteres_seguros() {
        assert_eq!(id_do_log("c-1_a").unwrap(), "c-1_a");
        assert_eq!(id_do_log("../x\\y").unwrap(), "xy");
        assert!(id_do_log("..//").is_err());
    }

    #[test]
    fn mascara_token_e_conta() {
        let (t, n) = mascarar_contando("use ghp_0123456789abcdef0123456789abcdef e senha=hunter2");
        assert!(!t.contains("ghp_0123") && !t.contains("hunter2"), "{t}");
        assert!(n >= 1, "{n}");
        let (t, n) = mascarar_contando("texto comum");
        assert_eq!(t, "texto comum");
        assert_eq!(n, 0);
    }

    #[test]
    fn reconhece_arquivo_gerado() {
        assert_eq!(
            arquivo_da_chamada(
                "propor_acao",
                &json!({"tipo": "criar_arquivo", "caminho": "A/B.md"})
            ),
            Some(("A/B.md".into(), "proposto".into()))
        );
        assert_eq!(
            arquivo_da_chamada(
                "tools_run",
                &json!({"id": "create_note_from_template", "args": {"target_path": "X/Y.md"}})
            ),
            Some(("X/Y.md".into(), "criado".into()))
        );
        assert_eq!(
            arquivo_da_chamada("propor_acao", &json!({"tipo": "apagar", "caminho": "A"})),
            None
        );
        assert_eq!(arquivo_da_chamada("search", &json!({})), None);
    }

    #[test]
    fn grava_jsonl_resumo_e_nota_com_mascara() {
        let dados = tempfile::tempdir().unwrap();
        let cofre = tempfile::tempdir().unwrap();
        let mut r = Registrador::abrir(dados.path(), Some(cofre.path()), "conv-1").unwrap();
        r.iniciar_pergunta(&info()).unwrap();
        r.evento(chamada(Some("Preciso achar os arquivos."), 312))
            .unwrap();
        r.evento(ferramenta("contrato.md: token=abc123segredo e CNPJ 12"))
            .unwrap();
        r.arquivo("Clientes/Resumo.md", "criado", Some(2400))
            .unwrap();
        r.concluir("Resumi os arquivos.", &[], false).unwrap();

        let meta = r.meta();
        assert_eq!(meta.turnos, 1);
        assert_eq!(meta.ferramentas, 1);
        assert_eq!(meta.raciocinio_usado, 312);
        assert_eq!(meta.expoe_raciocinio, Some(true));
        assert_eq!(meta.estado, EstadoLog::Concluido);
        assert!(meta.mascarados >= 1);
        assert_eq!(meta.arquivos.len(), 1);

        let jsonl = fs::read_to_string(&meta.caminho_jsonl).unwrap();
        assert!(!jsonl.contains("abc123segredo"), "{jsonl}");
        assert_eq!(jsonl.lines().count(), 5);

        let nota =
            fs::read_to_string(cofre.path().join(meta.caminho_nota.as_ref().unwrap())).unwrap();
        assert!(
            nota.contains("  - log\n  - ia-local\n  - sessao/arquivado"),
            "{nota}"
        );
        assert!(nota.contains("## Mensagens") && nota.contains("## Ferramentas usadas"));
        assert!(nota.contains("## Arquivos gerados") && nota.contains("Clientes/Resumo.md"));
        assert!(nota.contains("## Raciocínio") && nota.contains("Preciso achar os arquivos."));
        assert!(nota.contains("sessao: conv-1"));
        assert!(!nota.contains("abc123segredo"));
        // AIE-88: a consulta da IA e a executada pelo app ficam no JSONL e na nota.
        assert!(
            jsonl.contains("achar o cliente") && jsonl.contains("\\\"scope\\\":\\\"vault\\\""),
            "{jsonl}"
        );
        assert!(nota.contains("Consulta da IA") && nota.contains("Executado pelo app"));
        assert!(nota.contains("achar o cliente"), "{nota}");
    }

    #[test]
    fn consulta_da_ia_e_do_app_saem_mascaradas_no_log() {
        let dados = tempfile::tempdir().unwrap();
        let mut r = Registrador::abrir(dados.path(), None, "conv-m").unwrap();
        r.iniciar_pergunta(&info()).unwrap();
        r.evento(EventoAgente::Ferramenta(FerramentaChamada {
            id: "p1".into(),
            tool: "tools_run".into(),
            consulta_ia: "{\"tool\":\"tools_run\",\"args\":{\"senha\":\"hunter2x\"}}".into(),
            consulta_app: "{\"tool\":\"tools_run\",\"args\":{\"token\":\"ghp_0123456789abcdef0123456789abcdef\"}}".into(),
            ..FerramentaChamada::default()
        }))
        .unwrap();
        let jsonl = fs::read_to_string(&r.meta().caminho_jsonl).unwrap();
        assert!(
            !jsonl.contains("hunter2x") && !jsonl.contains("ghp_0123"),
            "{jsonl}"
        );
        assert!(
            jsonl.contains(ai_ecosystem_core::protecao::MARCA_REDIGIDO),
            "{jsonl}"
        );
        assert!(r.meta().mascarados >= 1);
    }

    #[test]
    fn pergunta_seguinte_continua_o_mesmo_log() {
        let dados = tempfile::tempdir().unwrap();
        let mut r = Registrador::abrir(dados.path(), None, "c").unwrap();
        r.iniciar_pergunta(&info()).unwrap();
        r.concluir("um", &[], false).unwrap();
        let mut r2 = Registrador::abrir(dados.path(), None, "c").unwrap();
        r2.iniciar_pergunta(&info()).unwrap();
        r2.concluir("dois", &[], false).unwrap();
        let detalhe = ler(dados.path(), "c").unwrap();
        assert_eq!(detalhe.meta.turnos, 2);
        assert_eq!(detalhe.linhas.len(), 4);
        assert_eq!(listar(dados.path()).len(), 1);
        assert!(bruto(dados.path(), "c")
            .unwrap()
            .conteudo
            .contains("\"dois\""));
    }

    #[test]
    fn modelo_sem_exposicao_guarda_so_a_justificativa() {
        let dados = tempfile::tempdir().unwrap();
        let cofre = tempfile::tempdir().unwrap();
        let mut r = Registrador::abrir(dados.path(), Some(cofre.path()), "g").unwrap();
        r.iniciar_pergunta(&info()).unwrap();
        r.evento(chamada(None, 0)).unwrap();
        r.concluir("ok", &[], false).unwrap();
        assert_eq!(r.meta().expoe_raciocinio, Some(false));
        let nota =
            fs::read_to_string(cofre.path().join(r.meta().caminho_nota.as_ref().unwrap())).unwrap();
        assert!(nota.contains(SEM_EXPOSICAO), "{nota}");
        assert!(nota.contains("Vou buscar pelo nome do cliente."));
    }

    #[test]
    fn raciocinio_desligado_aparece_como_tal() {
        let dados = tempfile::tempdir().unwrap();
        let mut r = Registrador::abrir(dados.path(), None, "d").unwrap();
        let mut i = info();
        i.raciocinio_limite = 0;
        r.iniciar_pergunta(&i).unwrap();
        r.evento(EventoAgente::ChamadaModelo(ChamadaModelo::default()))
            .unwrap();
        assert_eq!(r.meta().expoe_raciocinio, None);
        let nota = renderizar_nota(r.meta(), &r.linhas);
        assert!(nota.contains("Raciocínio desligado"), "{nota}");
    }

    #[test]
    fn falha_de_gravacao_guarda_o_que_falta_e_tenta_de_novo() {
        let dados = tempfile::tempdir().unwrap();
        // Um arquivo no lugar da pasta de logs faz toda gravação falhar.
        fs::create_dir_all(pasta_busca(dados.path())).unwrap();
        fs::write(pasta_logs_ia(dados.path()), "bloqueio").unwrap();
        let mut r = Registrador::abrir(dados.path(), None, "f").unwrap();
        let e = r.iniciar_pergunta(&info()).unwrap_err();
        assert!(e.contains("Não foi possível gravar o log"), "{e}");
        assert!(r.meta().erro_gravacao.is_some());
        assert!(r.evento(ferramenta("x")).is_err());
        // Libera o caminho: a tentativa grava tudo o que ficou pendente, sem duplicar.
        fs::remove_file(pasta_logs_ia(dados.path())).unwrap();
        r.tentar_de_novo().unwrap();
        assert!(r.meta().erro_gravacao.is_none());
        let linhas = ler_linhas(dados.path(), "f");
        assert_eq!(linhas.len(), 2);
        r.tentar_de_novo().unwrap();
        assert_eq!(ler_linhas(dados.path(), "f").len(), 2);
    }

    #[test]
    fn apagar_remove_arquivos_e_manda_a_nota_para_a_lixeira_do_cofre() {
        let dados = tempfile::tempdir().unwrap();
        let cofre = tempfile::tempdir().unwrap();
        let mut r = Registrador::abrir(dados.path(), Some(cofre.path()), "a").unwrap();
        r.iniciar_pergunta(&info()).unwrap();
        // Em andamento: não apaga.
        assert!(apagar(dados.path(), Some(cofre.path()), "a").is_err());
        r.concluir("fim", &[], false).unwrap();
        let nota = cofre.path().join(r.meta().caminho_nota.clone().unwrap());
        assert!(nota.exists());
        apagar(dados.path(), Some(cofre.path()), "a").unwrap();
        assert!(!nota.exists());
        assert!(cofre.path().join(".trash").read_dir().unwrap().count() == 1);
        assert!(listar(dados.path()).is_empty());
        assert!(ler(dados.path(), "a").is_err());
    }

    #[test]
    fn limite_em_texto() {
        assert_eq!(texto_limite(0), "desligado");
        assert_eq!(texto_limite(500), "500 tokens por pergunta");
        assert_eq!(texto_limite(1500), "1.500 tokens por pergunta");
    }

    #[test]
    fn normaliza_caminhos_do_cofre_e_substitui_proposto_sem_duplicar() {
        let dados = tempfile::tempdir().unwrap();
        let cofre = tempfile::tempdir().unwrap();
        let mut r = Registrador::abrir(dados.path(), Some(cofre.path()), "norm-1").unwrap();
        r.iniciar_pergunta(&info()).unwrap();

        // propor_acao grava caminho relativo como "proposto".
        r.arquivo("Notas\\Nova.md", "proposto", None).unwrap();
        // Aprovação envia caminho absoluto dentro do cofre como "criado".
        let absoluto_no_cofre = cofre.path().join("Notas").join("Nova.md");
        r.arquivo(
            &absoluto_no_cofre.display().to_string(),
            "criado",
            Some(128),
        )
        .unwrap();

        assert_eq!(r.meta().arquivos.len(), 1);
        assert_eq!(r.meta().arquivos[0].caminho, "Notas/Nova.md");
        assert_eq!(r.meta().arquivos[0].acao, "criado");
        assert_eq!(r.meta().arquivos[0].tamanho, Some(128));

        // Arquivo fora do cofre mantém caminho absoluto e também não duplica.
        let fora = dados.path().join("script.py").display().to_string();
        r.arquivo(&fora, "proposto", None).unwrap();
        r.arquivo(&fora, "editado", Some(64)).unwrap();
        assert_eq!(r.meta().arquivos.len(), 2);
        assert_eq!(r.meta().arquivos[1].caminho, fora);
        assert_eq!(r.meta().arquivos[1].acao, "editado");
    }

    #[test]
    fn falha_na_primeira_pergunta_aparece_em_listar_e_ler_e_regravar_salva() {
        let dados = tempfile::tempdir().unwrap();
        fs::create_dir_all(pasta_busca(dados.path())).unwrap();
        // Bloqueia criação da pasta de logs antes de existir qualquer .meta.json.
        fs::write(pasta_logs_ia(dados.path()), "bloqueio").unwrap();

        let pendentes = PendentesLog::default();
        let mut r = Registrador::abrir(dados.path(), None, "falha-1").unwrap();
        assert!(r.iniciar_pergunta(&info()).is_err());
        assert!(r
            .concluir("Resposta visível mesmo sem log.", &[], false)
            .is_err());
        assert!(!caminho_meta(dados.path(), "falha-1").exists());
        pendentes.guardar(r);

        // Deve aparecer em listar() e ler() com erro_gravacao preenchido.
        let lista = pendentes.listar(dados.path());
        assert_eq!(lista.len(), 1);
        assert_eq!(lista[0].id, "falha-1");
        assert!(lista[0].erro_gravacao.is_some());
        assert!(lista[0].atualizado_ms > 0);

        let detalhe = pendentes.ler(dados.path(), "falha-1").unwrap();
        assert_eq!(detalhe.linhas.len(), 2);
        assert!(detalhe.meta.erro_gravacao.is_some());

        // Libera o disco e aciona "Tentar de novo".
        fs::remove_file(pasta_logs_ia(dados.path())).unwrap();
        let meta = pendentes.tentar_de_novo("falha-1").unwrap();
        assert!(meta.erro_gravacao.is_none());
        assert!(caminho_meta(dados.path(), "falha-1").exists());
        assert_eq!(ler(dados.path(), "falha-1").unwrap().linhas.len(), 2);
        // Após gravar com sucesso, não há mais pendência em memória.
        assert!(pendentes.tentar_de_novo("falha-1").is_err());
    }
}
