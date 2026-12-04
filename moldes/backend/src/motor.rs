//! Motor Liquid sobre `liquid-core` e `liquid-lib` compatível com o plugin AI Templates.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, SecondsFormat};
use liquid_core::error::{Error as LiquidError, Result as LiquidResult};
#[allow(deprecated)]
use liquid_core::model::{
    try_find, DisplayCow, KString, KStringCow, KStringRef, Object, ScalarCow, State, Value,
    ValueCow, ValueView,
};
use liquid_core::parser::{parse, Language, ParseBlock, ParseFilter, ParseTag};
use liquid_core::runtime::{PartialStore, Registers, Renderable, Runtime, Template};
use liquid_lib::stdlib;
use regex::Regex;
use serde_json::{Map, Value as Json};
use thiserror::Error;

use crate::filtros::{
    formatar_data, BlocoForPermissivo, ControleExecucao, FiltroBulletList, FiltroDateFmt,
    FiltroMarkdownTable, FiltroMdEscape, FiltroObsidianImage, FiltroRaw, FiltroSafeFilename,
    FiltroSaidaCanal, FiltroSizeChars, FiltroSlug, FiltroWikilink, IdiomaData, TagEcho, TagNow,
    FILTRO_INTERNO_OBSIDIAN, FILTRO_INTERNO_TELEGRAM, FORMATO_DATA_PADRAO, IDIOMA_PT_BR,
    MOTIVO_LIMITE_RENDER, MOTIVO_LIMITE_SAIDA,
};

/// Variáveis globais preenchidas automaticamente pelo motor a cada renderização.
pub const BUILTIN_VARIABLES: [&str; 2] = ["today", "now_iso"];

const LIMITE_PARSE_PADRAO: usize = 200_000;
const LIMITE_RENDER_PADRAO_MS: u64 = 2_000;
const LIMITE_SAIDA_PADRAO: usize = 32_000_000;
const PREFIXO_LIMITE: &str = "The template used too many resources and was stopped: ";

/// Categoria do erro retornado pelo motor (`TemplateErrorKind` no TS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TipoErroMolde {
    Sintaxe,
    Renderizacao,
    Limite,
}

/// Erro estruturado retornado ao validar ou renderizar um molde (`TemplateError` no TS).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{mensagem}")]
pub struct ErroMolde {
    pub mensagem: String,
    pub tipo: TipoErroMolde,
    pub linha: Option<u32>,
    pub coluna: Option<u32>,
}

impl ErroMolde {
    fn novo(texto: &str, tipo: TipoErroMolde, linha: Option<u32>, coluna: Option<u32>) -> Self {
        let onde = linha
            .map(|l| format!(" (line {}, column {})", l, coluna.unwrap_or(1)))
            .unwrap_or_default();
        let prefixo = if matches!(tipo, TipoErroMolde::Limite) {
            PREFIXO_LIMITE
        } else {
            ""
        };
        Self {
            mensagem: format!("{prefixo}{}{onde}", texto.trim()),
            tipo,
            linha,
            coluna,
        }
    }
}

/// Canal de destino usado para renderizar um molde (`RenderChannel` no TS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Canal {
    #[default]
    Obsidian,
    Telegram,
}

/// Configurações e callbacks do [`Motor`] (`EngineOptions` no TS).
#[derive(Clone)]
pub struct OpcoesMotor {
    pub agora: Arc<dyn Fn() -> DateTime<Local> + Send + Sync>,
    pub links_markdown_classicos: Arc<dyn Fn() -> bool + Send + Sync>,
    /// Formato de `date_fmt` e `{% now %}` quando o molde não informa um.
    pub formato_data_padrao: String,
    /// Idioma dos nomes de mês e de dia nas datas formatadas.
    pub idioma_datas: &'static IdiomaData,
    pub limite_parse: usize,
    pub limite_render: Duration,
    pub limite_saida: usize,
}

impl Default for OpcoesMotor {
    fn default() -> Self {
        Self {
            agora: Arc::new(Local::now),
            links_markdown_classicos: Arc::new(|| false),
            formato_data_padrao: FORMATO_DATA_PADRAO.to_string(),
            idioma_datas: &IDIOMA_PT_BR,
            limite_parse: LIMITE_PARSE_PADRAO,
            limite_render: Duration::from_millis(LIMITE_RENDER_PADRAO_MS),
            limite_saida: LIMITE_SAIDA_PADRAO,
        }
    }
}

/// Resultado da validação sintática e extração de variáveis globais (`ValidationResult` no TS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResultadoValidacao {
    Ok { variaveis: Vec<String> },
    Erro(ErroMolde),
}

/// Motor Liquid do plugin AI Templates.
pub struct Motor {
    opcoes: OpcoesMotor,
    linguagem_obsidian: Arc<Language>,
    linguagem_telegram: Arc<Language>,
}

impl Motor {
    /// Cria uma nova instância do motor com os limites, relógio e opção de links informados.
    pub fn novo(opcoes: OpcoesMotor) -> Self {
        let linguagem_obsidian = Arc::new(construir_linguagem(&opcoes, Canal::Obsidian));
        let linguagem_telegram = Arc::new(construir_linguagem(&opcoes, Canal::Telegram));
        Self {
            opcoes,
            linguagem_obsidian,
            linguagem_telegram,
        }
    }

    /// Renderiza o molde com os dados fornecidos para o canal escolhido.
    pub fn renderizar(
        &self,
        fonte: &str,
        dados: &Map<String, Json>,
        canal: Canal,
    ) -> Result<String, ErroMolde> {
        if fonte.chars().count() > self.opcoes.limite_parse {
            return Err(ErroMolde::novo(
                "parse limit exceeded",
                TipoErroMolde::Limite,
                None,
                None,
            ));
        }

        let tokens = varrer_tokens(fonte);
        let filtro_saida = match canal {
            Canal::Obsidian => FILTRO_INTERNO_OBSIDIAN,
            Canal::Telegram => FILTRO_INTERNO_TELEGRAM,
        };
        let fonte_reescrita = reescrever_para_render(fonte, &tokens, Some(filtro_saida));
        let linguagem = match canal {
            Canal::Obsidian => Arc::clone(&self.linguagem_obsidian),
            Canal::Telegram => Arc::clone(&self.linguagem_telegram),
        };

        // Pré-valida na thread chamadora e usa a fonte original (apenas com tabs normalizados)
        // caso haja erro de sintaxe, preservando linha e coluna exatas.
        if let Err(err_reescrita) = parse(&fonte_reescrita, &linguagem) {
            let fonte_sem_filtro = reescrever_para_render(fonte, &tokens, None);
            let erro_original = parse(&fonte_sem_filtro, &linguagem)
                .err()
                .unwrap_or(err_reescrita);
            return Err(converter_erro_liquid(
                &erro_original,
                true,
                fonte,
                &fonte_sem_filtro,
                &tokens,
            ));
        }

        let agora_dt = (self.opcoes.agora)();
        // `today` e `now_iso` são sempre ISO, independentes do formato e do idioma configurados:
        // entram em frontmatter e consultas.
        let today = formatar_data(agora_dt, "YYYY-MM-DD");
        let now_iso = agora_dt
            .to_utc()
            .to_rfc3339_opts(SecondsFormat::Millis, true);
        let dados_ordenados = ValorOrdenado::de_mapa(dados);
        let limite_saida = self.opcoes.limite_saida;
        let limite_render = self.opcoes.limite_render;
        let cancelado = Arc::new(AtomicBool::new(false));
        let cancelado_worker = Arc::clone(&cancelado);
        let motivo_limite = Arc::new(AtomicU8::new(0));
        let motivo_worker = Arc::clone(&motivo_limite);

        let fonte_owned = fonte.to_string();
        let tokens_clone = tokens.clone();
        let (tx, rx) = mpsc::sync_channel::<Result<String, ErroMolde>>(1);

        let fonte_sem_filtro_worker = fonte_reescrita.clone();
        let handle = std::thread::spawn(move || {
            let res = (|| {
                let elementos = parse(&fonte_reescrita, &linguagem).map_err(|e| {
                    converter_erro_liquid(
                        &e,
                        true,
                        &fonte_owned,
                        &fonte_sem_filtro_worker,
                        &tokens_clone,
                    )
                })?;
                let template = Template::new(elementos);
                let deadline = Instant::now() + limite_render;
                let runtime = RuntimePermissivo::novo(
                    dados_ordenados,
                    today,
                    now_iso,
                    Arc::clone(&cancelado_worker),
                    deadline,
                    Arc::clone(&motivo_worker),
                );
                let mut escritor = EscritorComLimite {
                    buf: Vec::new(),
                    caracteres: 0,
                    limite_caracteres: limite_saida,
                    cancelado: cancelado_worker,
                    deadline,
                    motivo_limite: Arc::clone(&motivo_worker),
                };
                if let Err(err) = template.render_to(&mut escritor, &runtime) {
                    return match motivo_worker.load(Ordering::Acquire) {
                        MOTIVO_LIMITE_RENDER => Err(ErroMolde::novo(
                            "render limit exceeded",
                            TipoErroMolde::Limite,
                            None,
                            None,
                        )),
                        MOTIVO_LIMITE_SAIDA => Err(ErroMolde::novo(
                            "output limit exceeded",
                            TipoErroMolde::Limite,
                            None,
                            None,
                        )),
                        _ => Err(converter_erro_liquid(
                            &err,
                            false,
                            &fonte_owned,
                            &fonte_sem_filtro_worker,
                            &tokens_clone,
                        )),
                    };
                }
                String::from_utf8(escritor.buf).map_err(|e| {
                    ErroMolde::novo(
                        &format!("Invalid UTF-8 output: {e}"),
                        TipoErroMolde::Renderizacao,
                        None,
                        None,
                    )
                })
            })();
            let _ = tx.send(res);
        });

        match rx.recv_timeout(limite_render) {
            Ok(resultado) => resultado,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                cancelado.store(true, Ordering::Release);
                Err(ErroMolde::novo(
                    "render limit exceeded",
                    TipoErroMolde::Limite,
                    None,
                    None,
                ))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Err(payload) = handle.join() {
                    std::panic::resume_unwind(payload);
                }
                match motivo_limite.load(Ordering::Acquire) {
                    MOTIVO_LIMITE_SAIDA => Err(ErroMolde::novo(
                        "output limit exceeded",
                        TipoErroMolde::Limite,
                        None,
                        None,
                    )),
                    _ => Err(ErroMolde::novo(
                        "render limit exceeded",
                        TipoErroMolde::Limite,
                        None,
                        None,
                    )),
                }
            }
        }
    }

    /// Valida a sintaxe do molde e extrai as variáveis de nível superior que ele lê.
    pub fn validar(&self, fonte: &str) -> ResultadoValidacao {
        if fonte.chars().count() > self.opcoes.limite_parse {
            return ResultadoValidacao::Erro(ErroMolde::novo(
                "parse limit exceeded",
                TipoErroMolde::Limite,
                None,
                None,
            ));
        }

        let tokens = varrer_tokens(fonte);
        let fonte_normalizada = reescrever_para_render(fonte, &tokens, None);
        match parse(&fonte_normalizada, &self.linguagem_obsidian) {
            Ok(_) => ResultadoValidacao::Ok {
                variaveis: analisar_variaveis_com_fonte(fonte, &tokens),
            },
            Err(err) => ResultadoValidacao::Erro(converter_erro_liquid(
                &err,
                true,
                fonte,
                &fonte_normalizada,
                &tokens,
            )),
        }
    }
}

// ---------------------------------------------------------------------------
// Registro do dialeto Liquid sem `include`, `render`, `layout` nem `block`
// ---------------------------------------------------------------------------

fn registrar_tag<T: ParseTag + 'static>(lang: &mut Language, tag: T) {
    lang.tags
        .register(tag.reflection().tag().to_string(), Box::new(tag));
}

fn registrar_bloco<B: ParseBlock + 'static>(lang: &mut Language, bloco: B) {
    lang.blocks
        .register(bloco.reflection().start_tag().to_string(), Box::new(bloco));
}

fn registrar_filtro<F: ParseFilter + 'static>(lang: &mut Language, filtro: F) {
    lang.filters
        .register(filtro.reflection().name().to_string(), Box::new(filtro));
}

fn construir_linguagem(opcoes: &OpcoesMotor, canal: Canal) -> Language {
    let mut lang = Language::empty();

    // Tags padrão do Liquid (propositalmente sem `include` e `render`; `layout` e `block` não existem).
    registrar_tag(&mut lang, stdlib::AssignTag);
    registrar_tag(&mut lang, stdlib::BreakTag);
    registrar_tag(&mut lang, stdlib::ContinueTag);
    registrar_tag(&mut lang, stdlib::CycleTag);
    registrar_tag(&mut lang, stdlib::IncrementTag);
    registrar_tag(&mut lang, stdlib::DecrementTag);
    registrar_tag(
        &mut lang,
        TagNow {
            agora: Arc::clone(&opcoes.agora),
            formato_padrao: opcoes.formato_data_padrao.clone(),
            idioma: opcoes.idioma_datas,
        },
    );
    registrar_tag(&mut lang, TagEcho { canal });

    // Blocos padrão (`for` substituído por versão permissiva para strictVariables=false).
    registrar_bloco(&mut lang, stdlib::RawBlock);
    registrar_bloco(&mut lang, stdlib::IfBlock);
    registrar_bloco(&mut lang, stdlib::UnlessBlock);
    registrar_bloco(&mut lang, stdlib::IfChangedBlock);
    registrar_bloco(&mut lang, BlocoForPermissivo);
    registrar_bloco(&mut lang, stdlib::TableRowBlock);
    registrar_bloco(&mut lang, stdlib::CommentBlock);
    registrar_bloco(&mut lang, stdlib::CaptureBlock);
    registrar_bloco(&mut lang, stdlib::CaseBlock);

    // Filtros padrão do Liquid.
    registrar_filtro(&mut lang, stdlib::Abs);
    registrar_filtro(&mut lang, stdlib::Append);
    registrar_filtro(&mut lang, stdlib::AtLeast);
    registrar_filtro(&mut lang, stdlib::AtMost);
    registrar_filtro(&mut lang, stdlib::Capitalize);
    registrar_filtro(&mut lang, stdlib::Ceil);
    registrar_filtro(&mut lang, stdlib::Compact);
    registrar_filtro(&mut lang, stdlib::Concat);
    registrar_filtro(&mut lang, stdlib::Date);
    registrar_filtro(&mut lang, stdlib::Default);
    registrar_filtro(&mut lang, stdlib::DividedBy);
    registrar_filtro(&mut lang, stdlib::Downcase);
    registrar_filtro(&mut lang, stdlib::Escape);
    registrar_filtro(&mut lang, stdlib::EscapeOnce);
    registrar_filtro(&mut lang, stdlib::First);
    registrar_filtro(&mut lang, stdlib::Floor);
    registrar_filtro(&mut lang, stdlib::Join);
    registrar_filtro(&mut lang, stdlib::Last);
    registrar_filtro(&mut lang, stdlib::Lstrip);
    registrar_filtro(&mut lang, stdlib::Map);
    registrar_filtro(&mut lang, stdlib::Minus);
    registrar_filtro(&mut lang, stdlib::Modulo);
    registrar_filtro(&mut lang, stdlib::NewlineToBr);
    registrar_filtro(&mut lang, stdlib::Plus);
    registrar_filtro(&mut lang, stdlib::Prepend);
    registrar_filtro(&mut lang, stdlib::Remove);
    registrar_filtro(&mut lang, stdlib::RemoveFirst);
    registrar_filtro(&mut lang, stdlib::Replace);
    registrar_filtro(&mut lang, stdlib::ReplaceFirst);
    registrar_filtro(&mut lang, stdlib::Reverse);
    registrar_filtro(&mut lang, stdlib::Round);
    registrar_filtro(&mut lang, stdlib::Rstrip);
    registrar_filtro(&mut lang, FiltroSizeChars);
    registrar_filtro(&mut lang, stdlib::Slice);
    registrar_filtro(&mut lang, stdlib::Sort);
    registrar_filtro(&mut lang, stdlib::SortNatural);
    registrar_filtro(&mut lang, stdlib::Split);
    registrar_filtro(&mut lang, stdlib::Strip);
    registrar_filtro(&mut lang, stdlib::StripHtml);
    registrar_filtro(&mut lang, stdlib::StripNewlines);
    registrar_filtro(&mut lang, stdlib::Times);
    registrar_filtro(&mut lang, stdlib::Truncate);
    registrar_filtro(&mut lang, stdlib::TruncateWords);
    registrar_filtro(&mut lang, stdlib::Uniq);
    registrar_filtro(&mut lang, stdlib::Upcase);
    registrar_filtro(&mut lang, stdlib::UrlDecode);
    registrar_filtro(&mut lang, stdlib::UrlEncode);
    registrar_filtro(&mut lang, stdlib::Where);
    registrar_filtro(&mut lang, FiltroRaw);

    // Filtros específicos do plugin AI Templates.
    registrar_filtro(&mut lang, FiltroSlug);
    registrar_filtro(&mut lang, FiltroSafeFilename);
    registrar_filtro(&mut lang, FiltroMdEscape);
    registrar_filtro(&mut lang, FiltroWikilink);
    registrar_filtro(&mut lang, FiltroBulletList);
    registrar_filtro(&mut lang, FiltroMarkdownTable { canal });
    registrar_filtro(
        &mut lang,
        FiltroObsidianImage {
            canal,
            links_markdown_classicos: Arc::clone(&opcoes.links_markdown_classicos),
        },
    );
    registrar_filtro(
        &mut lang,
        FiltroDateFmt {
            agora: Arc::clone(&opcoes.agora),
            formato_padrao: opcoes.formato_data_padrao.clone(),
            idioma: opcoes.idioma_datas,
        },
    );
    registrar_filtro(&mut lang, FiltroSaidaCanal { canal });

    lang
}

// ---------------------------------------------------------------------------
// `ValorOrdenado` + `RuntimePermissivo` + `EscritorComLimite`
// ---------------------------------------------------------------------------

/// Espelho de [`serde_json::Value`] que implementa [`ValueView`]/[`ObjectView`] preservando
/// a ordem original de inserção das chaves em objetos JSON.
#[derive(Debug, Clone)]
enum ValorOrdenado {
    Nulo,
    Bool(bool),
    Inteiro(i64),
    Flutuante(f64),
    Texto(String),
    Lista(Vec<ValorOrdenado>),
    Objeto(Vec<(String, ValorOrdenado)>),
}

impl ValorOrdenado {
    fn de_json(v: &Json) -> Self {
        match v {
            Json::Null => Self::Nulo,
            Json::Bool(b) => Self::Bool(*b),
            Json::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Self::Inteiro(i)
                } else if let Some(u) = n.as_u64().and_then(|u| i64::try_from(u).ok()) {
                    Self::Inteiro(u)
                } else {
                    Self::Flutuante(n.as_f64().unwrap_or(0.0))
                }
            }
            Json::String(s) => Self::Texto(s.clone()),
            Json::Array(arr) => Self::Lista(arr.iter().map(Self::de_json).collect()),
            Json::Object(mapa) => Self::Objeto(
                mapa.iter()
                    .map(|(k, v)| (k.clone(), Self::de_json(v)))
                    .collect(),
            ),
        }
    }

    fn de_mapa(mapa: &Map<String, Json>) -> Vec<(String, Self)> {
        mapa.iter()
            .map(|(k, v)| (k.clone(), Self::de_json(v)))
            .collect()
    }
}

struct ExibicaoOrdenada<'a>(&'a ValorOrdenado);

impl fmt::Display for ExibicaoOrdenada<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            ValorOrdenado::Nulo => Ok(()),
            ValorOrdenado::Bool(b) => write!(f, "{b}"),
            ValorOrdenado::Inteiro(i) => write!(f, "{i}"),
            ValorOrdenado::Flutuante(fl) => write!(f, "{fl}"),
            ValorOrdenado::Texto(s) => f.write_str(s),
            ValorOrdenado::Lista(arr) => {
                for item in arr {
                    write!(f, "{}", ExibicaoOrdenada(item))?;
                }
                Ok(())
            }
            ValorOrdenado::Objeto(entries) => {
                for (k, v) in entries {
                    write!(f, "{k}{}", ExibicaoOrdenada(v))?;
                }
                Ok(())
            }
        }
    }
}

#[allow(deprecated)]
impl ValueView for ValorOrdenado {
    fn as_debug(&self) -> &dyn fmt::Debug {
        self
    }

    fn render(&self) -> DisplayCow<'_> {
        DisplayCow::Owned(Box::new(ExibicaoOrdenada(self)))
    }

    fn source(&self) -> DisplayCow<'_> {
        DisplayCow::Owned(Box::new(ExibicaoOrdenada(self)))
    }

    fn type_name(&self) -> &'static str {
        match self {
            Self::Nulo => "nil",
            Self::Bool(_) => "boolean",
            Self::Inteiro(_) => "whole number",
            Self::Flutuante(_) => "fractional number",
            Self::Texto(_) => "string",
            Self::Lista(_) => "array",
            Self::Objeto(_) => "object",
        }
    }

    fn query_state(&self, state: State) -> bool {
        match self {
            Self::Nulo => matches!(state, State::DefaultValue | State::Empty | State::Blank),
            Self::Bool(b) => match state {
                State::Truthy => *b,
                State::DefaultValue => !*b,
                State::Empty | State::Blank => false,
            },
            Self::Inteiro(_) | Self::Flutuante(_) => matches!(state, State::Truthy),
            Self::Texto(s) => match state {
                State::Truthy => true,
                State::DefaultValue | State::Empty => s.is_empty(),
                State::Blank => s.trim().is_empty(),
            },
            Self::Lista(arr) => match state {
                State::Truthy => true,
                State::DefaultValue | State::Empty | State::Blank => arr.is_empty(),
            },
            Self::Objeto(entries) => match state {
                State::Truthy => true,
                State::DefaultValue | State::Empty | State::Blank => entries.is_empty(),
            },
        }
    }

    fn to_kstr(&self) -> KStringCow<'_> {
        match self {
            Self::Nulo => KStringCow::from_static(""),
            Self::Texto(s) => KStringCow::from_ref(s.as_str()),
            outro => KStringCow::from_string(ExibicaoOrdenada(outro).to_string()),
        }
    }

    fn to_value(&self) -> Value {
        match self {
            Self::Nulo => Value::Nil,
            Self::Bool(b) => Value::scalar(*b),
            Self::Inteiro(i) => Value::scalar(*i),
            Self::Flutuante(fl) => Value::scalar(*fl),
            Self::Texto(s) => Value::scalar(s.clone()),
            Self::Lista(arr) => Value::Array(arr.iter().map(Self::to_value).collect()),
            Self::Objeto(entries) => {
                let mut obj = Object::new();
                for (k, v) in entries {
                    obj.insert(KString::from_ref(k), v.to_value());
                }
                Value::Object(obj)
            }
        }
    }

    fn as_scalar(&self) -> Option<ScalarCow<'_>> {
        match self {
            Self::Bool(b) => Some(ScalarCow::new(*b)),
            Self::Inteiro(i) => Some(ScalarCow::new(*i)),
            Self::Flutuante(fl) => Some(ScalarCow::new(*fl)),
            Self::Texto(s) => Some(ScalarCow::new(s.as_str())),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&dyn liquid_core::model::ArrayView> {
        matches!(self, Self::Lista(_)).then_some(self)
    }

    fn as_object(&self) -> Option<&dyn liquid_core::model::ObjectView> {
        matches!(self, Self::Objeto(_)).then_some(self)
    }

    fn is_nil(&self) -> bool {
        matches!(self, Self::Nulo)
    }
}

impl liquid_core::model::ArrayView for ValorOrdenado {
    fn as_value(&self) -> &dyn ValueView {
        self
    }

    fn size(&self) -> i64 {
        match self {
            Self::Lista(arr) => arr.len() as i64,
            _ => 0,
        }
    }

    fn values<'k>(&'k self) -> Box<dyn Iterator<Item = &'k dyn ValueView> + 'k> {
        match self {
            Self::Lista(arr) => Box::new(arr.iter().map(|v| v as &dyn ValueView)),
            _ => Box::new(std::iter::empty()),
        }
    }

    fn contains_key(&self, index: i64) -> bool {
        match self {
            Self::Lista(arr) => resolver_indice(index, arr.len()).is_some(),
            _ => false,
        }
    }

    fn get(&self, index: i64) -> Option<&dyn ValueView> {
        match self {
            Self::Lista(arr) => {
                let pos = resolver_indice(index, arr.len())?;
                <[ValorOrdenado]>::get(arr, pos).map(|v| v as &dyn ValueView)
            }
            _ => None,
        }
    }
}

#[allow(deprecated)]
impl liquid_core::model::ObjectView for ValorOrdenado {
    fn as_value(&self) -> &dyn ValueView {
        self
    }

    fn size(&self) -> i64 {
        match self {
            Self::Objeto(entries) => entries.len() as i64,
            _ => 0,
        }
    }

    fn keys<'k>(&'k self) -> Box<dyn Iterator<Item = KStringCow<'k>> + 'k> {
        match self {
            Self::Objeto(entries) => Box::new(
                entries
                    .iter()
                    .map(|(k, _)| KStringCow::from_ref(k.as_str())),
            ),
            _ => Box::new(std::iter::empty()),
        }
    }

    fn values<'k>(&'k self) -> Box<dyn Iterator<Item = &'k dyn ValueView> + 'k> {
        match self {
            Self::Objeto(entries) => Box::new(entries.iter().map(|(_, v)| v as &dyn ValueView)),
            _ => Box::new(std::iter::empty()),
        }
    }

    fn iter<'k>(&'k self) -> Box<dyn Iterator<Item = (KStringCow<'k>, &'k dyn ValueView)> + 'k> {
        match self {
            Self::Objeto(entries) => Box::new(
                entries
                    .iter()
                    .map(|(k, v)| (KStringCow::from_ref(k.as_str()), v as &dyn ValueView)),
            ),
            _ => Box::new(std::iter::empty()),
        }
    }

    fn contains_key(&self, index: &str) -> bool {
        match self {
            Self::Objeto(entries) => entries.iter().any(|(k, _)| k == index),
            _ => false,
        }
    }

    fn get<'s>(&'s self, index: &str) -> Option<&'s dyn ValueView> {
        match self {
            Self::Objeto(entries) => entries
                .iter()
                .rev()
                .find(|(k, _)| k == index)
                .map(|(_, v)| v as &dyn ValueView),
            _ => None,
        }
    }
}

fn resolver_indice(index: i64, len: usize) -> Option<usize> {
    let len_i64 = len as i64;
    let ajustado = if index < 0 { len_i64 + index } else { index };
    if ajustado >= 0 && ajustado < len_i64 {
        Some(ajustado as usize)
    } else {
        None
    }
}

#[derive(Debug, Default)]
struct SemPartials;

impl PartialStore for SemPartials {
    fn contains(&self, _name: &str) -> bool {
        false
    }

    fn names(&self) -> Vec<&str> {
        Vec::new()
    }

    fn try_get(&self, _name: &str) -> Option<Arc<dyn Renderable>> {
        None
    }

    fn get(&self, name: &str) -> LiquidResult<Arc<dyn Renderable>> {
        Err(LiquidError::with_msg("Partials não são suportados")
            .context("partial", name.to_owned()))
    }
}

#[allow(deprecated)]
struct RuntimePermissivo {
    dados: Vec<(String, ValorOrdenado)>,
    today: Value,
    now_iso: Value,
    assigns: RefCell<Object>,
    indexes: RefCell<HashMap<KString, Value>>,
    registers: Registers,
    partials: SemPartials,
}

impl RuntimePermissivo {
    fn novo(
        dados: Vec<(String, ValorOrdenado)>,
        today: String,
        now_iso: String,
        cancelado: Arc<AtomicBool>,
        deadline: Instant,
        motivo_limite: Arc<AtomicU8>,
    ) -> Self {
        let registers = Registers::default();
        {
            let mut ctrl = registers.get_mut::<ControleExecucao>();
            ctrl.cancelado = Some(cancelado);
            ctrl.limite_instante = Some(deadline);
            ctrl.motivo_limite = Some(motivo_limite);
        }
        Self {
            dados,
            today: Value::scalar(today),
            now_iso: Value::scalar(now_iso),
            assigns: RefCell::new(Object::new()),
            indexes: RefCell::new(HashMap::new()),
            registers,
            partials: SemPartials,
        }
    }
}

const PREFIXO_ID_RESERVADO: &str = "__aie_id_";

fn desmascarar_ident(chave: &str) -> &str {
    chave.strip_prefix(PREFIXO_ID_RESERVADO).unwrap_or(chave)
}

#[allow(deprecated)]
impl Runtime for RuntimePermissivo {
    fn partials(&self) -> &dyn PartialStore {
        &self.partials
    }

    fn name(&self) -> Option<KStringRef<'_>> {
        None
    }

    fn roots(&self) -> BTreeSet<KStringCow<'_>> {
        let mut r = BTreeSet::new();
        for (k, _) in &self.dados {
            r.insert(KStringCow::from_ref(k.as_str()));
        }
        for k in self.assigns.borrow().keys() {
            r.insert(KStringCow::from_string(k.to_string()));
        }
        r.insert(KStringCow::from_static("today"));
        r.insert(KStringCow::from_static("now_iso"));
        r
    }

    fn try_get(&self, path: &[ScalarCow<'_>]) -> Option<ValueCow<'_>> {
        let chave = path.first()?.to_kstr();
        let chave_str = desmascarar_ident(chave.as_str());

        if let Some(encontrado) = {
            let assigns = self.assigns.borrow();
            assigns
                .get(chave_str)
                .and_then(|v| try_find(v.as_view(), &path[1..]).map(|r| r.into_owned()))
        } {
            return Some(ValueCow::Owned(encontrado));
        }

        if let Some((_, v)) = self.dados.iter().rev().find(|(k, _)| k == chave_str) {
            return try_find(v, &path[1..]);
        }

        match chave_str {
            "today" => try_find(self.today.as_view(), &path[1..]),
            "now_iso" => try_find(self.now_iso.as_view(), &path[1..]),
            _ => None,
        }
    }

    fn get(&self, path: &[ScalarCow<'_>]) -> LiquidResult<ValueCow<'_>> {
        // `strictVariables: false`: variáveis ou campos ausentes viram `nil` sem falhar.
        Ok(self
            .try_get(path)
            .unwrap_or_else(|| ValueCow::Owned(Value::Nil)))
    }

    fn set_global(&self, name: KString, val: Value) -> Option<Value> {
        let limpa = desmascarar_ident(name.as_str());
        let chave = if limpa.len() != name.len() {
            KString::from_string(limpa.to_string())
        } else {
            name
        };
        self.assigns.borrow_mut().insert(chave, val)
    }

    fn set_index(&self, name: KString, val: Value) -> Option<Value> {
        let limpa = desmascarar_ident(name.as_str());
        let chave = if limpa.len() != name.len() {
            KString::from_string(limpa.to_string())
        } else {
            name
        };
        self.indexes.borrow_mut().insert(chave, val)
    }

    fn get_index<'a>(&'a self, name: &str) -> Option<ValueCow<'a>> {
        self.indexes
            .borrow()
            .get(desmascarar_ident(name))
            .map(|v| ValueCow::Owned(v.clone()))
    }

    fn registers(&self) -> &Registers {
        &self.registers
    }
}

struct EscritorComLimite {
    buf: Vec<u8>,
    caracteres: usize,
    limite_caracteres: usize,
    cancelado: Arc<AtomicBool>,
    deadline: Instant,
    motivo_limite: Arc<AtomicU8>,
}

impl Write for EscritorComLimite {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.cancelado.load(Ordering::Relaxed) || Instant::now() > self.deadline {
            let _ = self.motivo_limite.compare_exchange(
                0,
                MOTIVO_LIMITE_RENDER,
                Ordering::AcqRel,
                Ordering::Relaxed,
            );
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "render limit exceeded",
            ));
        }
        // Conta pontos de código UTF-8 (bytes iniciais != 10xxxxxx) sem alocar nem quebrar em fronteiras.
        let novos_chars = data.iter().filter(|&&b| (b & 0xC0) != 0x80).count();
        self.caracteres = self.caracteres.saturating_add(novos_chars);
        if self.caracteres > self.limite_caracteres {
            let _ = self.motivo_limite.compare_exchange(
                0,
                MOTIVO_LIMITE_SAIDA,
                Ordering::AcqRel,
                Ordering::Relaxed,
            );
            return Err(io::Error::other("output limit exceeded"));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Scanner léxico Liquid, reescrita por canal e analisador de variáveis
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum TipoSegmento {
    Bruto,
    Saida,
    Tag,
}

#[derive(Debug, Clone)]
struct Segmento {
    tipo: TipoSegmento,
    inicio_byte: usize,
    fim_byte: usize,
    inicio_conteudo: usize,
    fim_conteudo: usize,
    fechado: bool,
    trim_esq: bool,
    trim_dir: bool,
    linha_conteudo: u32,
    coluna_conteudo: u32,
}

fn avancar_posicao(texto: &str, linha: &mut u32, coluna: &mut u32) {
    for ch in texto.chars() {
        if ch == '\n' {
            *linha += 1;
            *coluna = 1;
        } else {
            *coluna += 1;
        }
    }
}

fn tag_eh_palavra(conteudo: &str, palavra: &str) -> bool {
    let primeira = conteudo.split_whitespace().next().unwrap_or("");
    primeira == palavra
}

fn varrer_tokens(fonte: &str) -> Vec<Segmento> {
    let mut segmentos = Vec::new();
    let bytes = fonte.as_bytes();
    let mut i = 0usize;
    let mut linha = 1u32;
    let mut coluna = 1u32;
    let mut inicio_bruto = 0usize;
    let mut linha_bruto = 1u32;
    let mut col_bruto = 1u32;
    let mut em_raw = false;
    let mut profundidade_comment = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'{' && i + 1 < bytes.len() && (bytes[i + 1] == b'{' || bytes[i + 1] == b'%')
        {
            let eh_tag = bytes[i + 1] == b'%';
            if em_raw && !eh_tag {
                // Dentro de `{% raw %}`, `{{ ... }}` não abre expressão Liquid.
                i += 1;
                coluna += 1;
                continue;
            }

            let delim_ini = i;
            let mut cur = i + 2;
            let mut trim_esq = false;
            let mut lin_c = linha;
            let mut col_c = coluna + 2;

            if cur < bytes.len() && bytes[cur] == b'-' {
                trim_esq = true;
                cur += 1;
                col_c += 1;
            }
            let inicio_conteudo = cur;
            let linha_conteudo = lin_c;
            let coluna_conteudo = col_c;

            let mut fim_conteudo = None;
            let mut fim_delim = None;
            let mut trim_dir = false;
            let mut aspa: Option<u8> = None;

            while cur < bytes.len() {
                let b = bytes[cur];
                if let Some(q) = aspa {
                    if b == q {
                        aspa = None;
                    }
                    let ch = fonte[cur..].chars().next().expect("UTF-8 válido");
                    avancar_posicao(&fonte[cur..cur + ch.len_utf8()], &mut lin_c, &mut col_c);
                    cur += ch.len_utf8();
                    continue;
                }

                if !em_raw && profundidade_comment == 0 && (b == b'"' || b == b'\'') {
                    aspa = Some(b);
                    cur += 1;
                    col_c += 1;
                    continue;
                }

                let fecha_esperado = if eh_tag { b'%' } else { b'}' };
                if b == b'-'
                    && cur + 2 < bytes.len()
                    && bytes[cur + 1] == fecha_esperado
                    && bytes[cur + 2] == b'}'
                {
                    fim_conteudo = Some(cur);
                    fim_delim = Some(cur + 3);
                    trim_dir = true;
                    avancar_posicao(&fonte[cur..cur + 3], &mut lin_c, &mut col_c);
                    break;
                }
                if b == fecha_esperado && cur + 1 < bytes.len() && bytes[cur + 1] == b'}' {
                    fim_conteudo = Some(cur);
                    fim_delim = Some(cur + 2);
                    avancar_posicao(&fonte[cur..cur + 2], &mut lin_c, &mut col_c);
                    break;
                }

                let ch = fonte[cur..].chars().next().expect("UTF-8 válido");
                avancar_posicao(&fonte[cur..cur + ch.len_utf8()], &mut lin_c, &mut col_c);
                cur += ch.len_utf8();
            }

            let conteudo_str = &fonte[inicio_conteudo..fim_conteudo.unwrap_or(bytes.len())];
            if em_raw {
                if !(eh_tag && fim_delim.is_some() && tag_eh_palavra(conteudo_str, "endraw")) {
                    i += 1;
                    coluna += 1;
                    continue;
                }
                em_raw = false;
            } else if profundidade_comment > 0 {
                if eh_tag && fim_delim.is_some() {
                    if tag_eh_palavra(conteudo_str, "comment") {
                        profundidade_comment += 1;
                    } else if tag_eh_palavra(conteudo_str, "endcomment") {
                        profundidade_comment -= 1;
                    } else {
                        i += 1;
                        coluna += 1;
                        continue;
                    }
                } else {
                    i += 1;
                    coluna += 1;
                    continue;
                }
            }

            if delim_ini > inicio_bruto {
                segmentos.push(Segmento {
                    tipo: TipoSegmento::Bruto,
                    inicio_byte: inicio_bruto,
                    fim_byte: delim_ini,
                    inicio_conteudo: inicio_bruto,
                    fim_conteudo: delim_ini,
                    fechado: true,
                    trim_esq: false,
                    trim_dir: false,
                    linha_conteudo: linha_bruto,
                    coluna_conteudo: col_bruto,
                });
            }

            let fechado = fim_delim.is_some();
            let end_byte = fim_delim.unwrap_or(bytes.len());
            let end_content = fim_conteudo.unwrap_or(bytes.len());

            if eh_tag && fechado {
                if tag_eh_palavra(conteudo_str, "raw") {
                    em_raw = true;
                } else if tag_eh_palavra(conteudo_str, "comment") && profundidade_comment == 0 {
                    profundidade_comment = 1;
                }
            }

            segmentos.push(Segmento {
                tipo: if eh_tag {
                    TipoSegmento::Tag
                } else {
                    TipoSegmento::Saida
                },
                inicio_byte: delim_ini,
                fim_byte: end_byte,
                inicio_conteudo,
                fim_conteudo: end_content,
                fechado,
                trim_esq,
                trim_dir,
                linha_conteudo,
                coluna_conteudo,
            });

            i = end_byte;
            linha = lin_c;
            coluna = col_c;
            inicio_bruto = i;
            linha_bruto = linha;
            col_bruto = coluna;
            continue;
        }

        let ch = fonte[i..].chars().next().expect("UTF-8 válido");
        avancar_posicao(&fonte[i..i + ch.len_utf8()], &mut linha, &mut coluna);
        i += ch.len_utf8();
    }

    if inicio_bruto < bytes.len() {
        segmentos.push(Segmento {
            tipo: TipoSegmento::Bruto,
            inicio_byte: inicio_bruto,
            fim_byte: bytes.len(),
            inicio_conteudo: inicio_bruto,
            fim_conteudo: bytes.len(),
            fechado: true,
            trim_esq: false,
            trim_dir: false,
            linha_conteudo: linha_bruto,
            coluna_conteudo: col_bruto,
        });
    }

    segmentos
}

fn normalizar_tabs_fora_de_aspas(texto: &str) -> String {
    let mut out = String::with_capacity(texto.len());
    let mut aspa: Option<char> = None;
    for ch in texto.chars() {
        if let Some(q) = aspa {
            if ch == q {
                aspa = None;
            }
            out.push(ch);
        } else if ch == '"' || ch == '\'' {
            aspa = Some(ch);
            out.push(ch);
        } else if ch == '\t' {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

fn eh_char_ident_liquid_core(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn eh_inicio_ident_liquid_core(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn comeca_com_palavra_literal(ident: &str) -> bool {
    const LITERAL_PREFIXES: [&str; 6] = ["nil", "null", "empty", "blank", "true", "false"];
    LITERAL_PREFIXES
        .iter()
        .any(|kw| ident.len() > kw.len() && ident.starts_with(kw))
}

/// Evita bug da gramática `pest` do `liquid-core`: `blank_val`, `empty_row`, `true_flag` etc.
/// são casados parcialmente como literais (`blank`/`empty`/`true`/`false`/`nil`/`null`).
fn reescrever_identificadores_prefixo_reservado(texto: &str, eh_tag: bool) -> String {
    let bytes = texto.as_bytes();
    let mut out = String::with_capacity(texto.len());
    let mut i = 0usize;
    let mut aspa: Option<char> = None;
    let mut primeiro_ident_tag = eh_tag;

    while i < bytes.len() {
        let ch = texto[i..].chars().next().expect("UTF-8 válido");
        if let Some(q) = aspa {
            if ch == q {
                aspa = None;
            }
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if ch == '"' || ch == '\'' {
            aspa = Some(ch);
            out.push(ch);
            i += ch.len_utf8();
            primeiro_ident_tag = false;
            continue;
        }

        let prev_char = texto[..i].chars().next_back();
        let bloqueado_antes = prev_char
            .map(|c| eh_char_ident_liquid_core(c) || c == '.')
            .unwrap_or(false);
        if !bloqueado_antes && eh_inicio_ident_liquid_core(ch) {
            let ini = i;
            i += ch.len_utf8();
            while i < bytes.len() {
                let c = texto[i..].chars().next().expect("UTF-8 válido");
                if eh_char_ident_liquid_core(c) {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            let ident = &texto[ini..i];
            let restante_trim = texto[i..].trim_start();
            let seguido_dois_pontos = restante_trim.starts_with(':');
            if !primeiro_ident_tag && !seguido_dois_pontos && comeca_com_palavra_literal(ident) {
                out.push_str(PREFIXO_ID_RESERVADO);
            }
            primeiro_ident_tag = false;
            out.push_str(ident);
            continue;
        }

        if !ch.is_whitespace() {
            primeiro_ident_tag = false;
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn ajustar_coluna_prefixo_reservado(
    fonte_original: &str,
    fonte_reescrita: &str,
    linha: u32,
    coluna: u32,
) -> u32 {
    if fonte_original.contains(PREFIXO_ID_RESERVADO) {
        return coluna;
    }
    let Some(texto_linha) = fonte_reescrita
        .lines()
        .nth(linha.saturating_sub(1) as usize)
    else {
        return coluna;
    };
    let limite_chars = coluna.saturating_sub(1) as usize;
    let trecho: String = texto_linha.chars().take(limite_chars).collect();
    let qtd = trecho.matches(PREFIXO_ID_RESERVADO).count() as u32;
    coluna.saturating_sub(qtd * PREFIXO_ID_RESERVADO.len() as u32)
}

fn ultimo_filtro_eh_raw(inner: &str) -> bool {
    let partes = dividir_top_level(inner, '|');
    if partes.len() < 2 {
        return false;
    }
    let ultimo = partes.last().map(|s| s.trim()).unwrap_or("");
    let nome = ultimo
        .split(|c: char| c.is_whitespace() || c == ':')
        .next()
        .unwrap_or("");
    nome == "raw"
}

fn reescrever_para_render(
    fonte: &str,
    segmentos: &[Segmento],
    filtro_saida: Option<&str>,
) -> String {
    let mut out = String::with_capacity(fonte.len() + 64);
    for seg in segmentos {
        match seg.tipo {
            TipoSegmento::Bruto => out.push_str(&fonte[seg.inicio_byte..seg.fim_byte]),
            TipoSegmento::Tag => {
                if !seg.fechado {
                    out.push_str(&fonte[seg.inicio_byte..seg.fim_byte]);
                    continue;
                }
                let inner_tabs =
                    normalizar_tabs_fora_de_aspas(&fonte[seg.inicio_conteudo..seg.fim_conteudo]);
                let abre = if seg.trim_esq { "{%-" } else { "{%" };
                let fecha = if seg.trim_dir { "-%}" } else { "%}" };
                let trimmed = inner_tabs.trim_start();
                if let Some(resto_comentario) = trimmed.strip_prefix('#') {
                    // Comentário inline do LiquidJS (`{% # ... %}`) convertido para bloco comment do Liquid.
                    let conteudo_esc = resto_comentario.replace("{%", "{ %").replace("%}", "% }");
                    out.push_str(&format!(
                        "{abre} comment {fecha}{conteudo_esc}{abre} endcomment {fecha}"
                    ));
                } else {
                    let inner = reescrever_identificadores_prefixo_reservado(&inner_tabs, true);
                    out.push_str(abre);
                    out.push_str(&inner);
                    out.push_str(fecha);
                }
            }
            TipoSegmento::Saida => {
                if !seg.fechado {
                    out.push_str(&fonte[seg.inicio_byte..seg.fim_byte]);
                    continue;
                }
                let inner_tabs =
                    normalizar_tabs_fora_de_aspas(&fonte[seg.inicio_conteudo..seg.fim_conteudo]);
                let inner = reescrever_identificadores_prefixo_reservado(&inner_tabs, false);
                let abre = if seg.trim_esq { "{{-" } else { "{{" };
                let fecha = if seg.trim_dir { "-}}" } else { "}}" };
                out.push_str(abre);
                out.push_str(&inner);
                if let Some(filtro) = filtro_saida {
                    let trimmed = inner.trim();
                    let pode_anexar = !trimmed.is_empty() && !trimmed.ends_with('|');
                    if pode_anexar {
                        if filtro == FILTRO_INTERNO_TELEGRAM && ultimo_filtro_eh_raw(&inner) {
                            out.push_str(&format!(" | {FILTRO_INTERNO_OBSIDIAN} "));
                        } else {
                            out.push_str(&format!(" | {filtro} "));
                        }
                    }
                }
                out.push_str(fecha);
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Extração de erro Liquid -> `ErroMolde`
// ---------------------------------------------------------------------------

fn extrair_posicao_pest(msg: &str) -> Option<(u32, u32)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"-->\s*(\d+):(\d+)").expect("regex válido"));
    let caps = re.captures(msg)?;
    let linha = caps.get(1)?.as_str().parse::<u32>().ok()?;
    let coluna = caps.get(2)?.as_str().parse::<u32>().ok()?;
    Some((linha, coluna))
}

fn extrair_contexto(msg: &str, chave: &str) -> Option<String> {
    let prefixo = format!("{chave}=");
    for line in msg.lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix(&prefixo) {
            return Some(val.to_string());
        }
    }
    None
}

fn localizar_filtro_em_tokens(
    fonte: &str,
    segmentos: &[Segmento],
    filtro: &str,
) -> Option<(u32, u32)> {
    for seg in segmentos {
        if matches!(seg.tipo, TipoSegmento::Bruto) {
            continue;
        }
        let inner = &fonte[seg.inicio_conteudo..seg.fim_conteudo];
        let mut lin = seg.linha_conteudo;
        let mut col = seg.coluna_conteudo;
        let mut aspa: Option<char> = None;
        let mut apos_pipe = false;
        let chars: Vec<(usize, char)> = inner.char_indices().collect();
        let mut idx = 0usize;

        while idx < chars.len() {
            let (byte_pos, ch) = chars[idx];
            if let Some(q) = aspa {
                if ch == q {
                    aspa = None;
                }
                if ch == '\n' {
                    lin += 1;
                    col = 1;
                } else {
                    col += 1;
                }
                idx += 1;
                continue;
            }
            if ch == '"' || ch == '\'' {
                aspa = Some(ch);
                apos_pipe = false;
                col += 1;
                idx += 1;
                continue;
            }
            if ch == '|' {
                apos_pipe = true;
                col += 1;
                idx += 1;
                continue;
            }
            if apos_pipe {
                if ch.is_whitespace() {
                    if ch == '\n' {
                        lin += 1;
                        col = 1;
                    } else {
                        col += 1;
                    }
                    idx += 1;
                    continue;
                }
                let resto = &inner[byte_pos..];
                if let Some(depois) = resto.strip_prefix(filtro) {
                    let delim_ok = depois
                        .chars()
                        .next()
                        .map(|c| c.is_whitespace() || c == ':' || c == '|' || c == ']' || c == ')')
                        .unwrap_or(true);
                    if delim_ok {
                        return Some((lin, col));
                    }
                }
                apos_pipe = false;
            }
            if ch == '\n' {
                lin += 1;
                col = 1;
            } else {
                col += 1;
            }
            idx += 1;
        }
    }
    None
}

fn extrair_texto_erro_pest(completo: &str) -> String {
    let sem_prefixo = completo.strip_prefix("liquid: ").unwrap_or(completo);
    let mut ultima_linha_igual: Option<&str> = None;
    for line in sem_prefixo.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("= ") {
            ultima_linha_igual = Some(rest.trim());
        }
    }
    if let Some(msg) = ultima_linha_igual {
        return msg.to_string();
    }
    sem_prefixo
        .lines()
        .next()
        .unwrap_or(sem_prefixo)
        .trim()
        .to_string()
}

fn converter_erro_liquid(
    erro: &LiquidError,
    eh_parse: bool,
    fonte: &str,
    fonte_reescrita: &str,
    segmentos: &[Segmento],
) -> ErroMolde {
    let completo = erro.to_string();
    let primeira_linha = completo
        .lines()
        .next()
        .unwrap_or("")
        .strip_prefix("liquid: ")
        .unwrap_or_else(|| completo.lines().next().unwrap_or(""))
        .trim()
        .to_string();

    if completo.to_ascii_lowercase().contains("limit exceeded") {
        let texto = if primeira_linha
            .to_ascii_lowercase()
            .contains("limit exceeded")
        {
            primeira_linha
        } else {
            "render limit exceeded".to_string()
        };
        return ErroMolde::novo(&texto, TipoErroMolde::Limite, None, None);
    }

    if eh_parse {
        if let Some((linha, coluna_raw)) = extrair_posicao_pest(&completo) {
            let coluna =
                ajustar_coluna_prefixo_reservado(fonte, fonte_reescrita, linha, coluna_raw);
            let base = extrair_texto_erro_pest(&completo);
            let texto = if let Some(tag) = extrair_contexto(&completo, "requested") {
                format!("{base} ({tag})")
            } else {
                base
            };
            return ErroMolde::novo(&texto, TipoErroMolde::Sintaxe, Some(linha), Some(coluna));
        }

        if let Some(filtro) = extrair_contexto(&completo, "requested filter") {
            let pos = localizar_filtro_em_tokens(fonte, segmentos, &filtro);
            let (linha, coluna) = match pos {
                Some((l, c)) => (Some(l), Some(c)),
                None => (Some(1), Some(1)),
            };
            return ErroMolde::novo(
                &format!("undefined filter: {filtro}"),
                TipoErroMolde::Sintaxe,
                linha,
                coluna,
            );
        }

        return ErroMolde::novo(&primeira_linha, TipoErroMolde::Sintaxe, None, None);
    }

    ErroMolde::novo(&primeira_linha, TipoErroMolde::Renderizacao, None, None)
}

// ---------------------------------------------------------------------------
// Analisador estático de variáveis globais (paridade com `globalVariablesSync`)
// ---------------------------------------------------------------------------

fn dividir_top_level(texto: &str, separador: char) -> Vec<&str> {
    let mut partes = Vec::new();
    let mut inicio = 0usize;
    let mut aspa: Option<char> = None;
    let mut par = 0usize;
    let mut colchete = 0usize;

    for (idx, ch) in texto.char_indices() {
        if let Some(q) = aspa {
            if ch == q {
                aspa = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => aspa = Some(ch),
            '(' => par += 1,
            ')' => par = par.saturating_sub(1),
            '[' => colchete += 1,
            ']' => colchete = colchete.saturating_sub(1),
            c if c == separador && par == 0 && colchete == 0 => {
                partes.push(&texto[inicio..idx]);
                inicio = idx + c.len_utf8();
            }
            _ => {}
        }
    }
    partes.push(&texto[inicio..]);
    partes
}

fn eh_char_ident(ch: char) -> bool {
    ch.is_alphabetic() || ch.is_numeric() || ch == '_' || ch == '-' || (ch as u32) >= 0x80
}

fn eh_inicio_ident(ch: char) -> bool {
    ch.is_alphabetic() || ch == '_' || (ch as u32) >= 0x80
}

fn eh_palavra_reservada(ident: &str) -> bool {
    matches!(
        ident,
        "nil" | "null" | "true" | "false" | "empty" | "blank" | "and" | "or" | "contains"
    )
}

#[derive(Debug)]
enum TokenExpr<'a> {
    Ident(&'a str),
    Texto,
    Numero,
    Ponto,
    AbreColchete,
    FechaColchete,
    AbreParen,
    FechaParen,
    DoisPontos,
    Virgula,
    Outro,
}

fn tokenizar_expressao(expr: &str) -> Vec<TokenExpr<'_>> {
    let mut tokens = Vec::new();
    let bytes = expr.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let ch = expr[i..].chars().next().expect("UTF-8 válido");
        if ch.is_whitespace() {
            i += ch.len_utf8();
            continue;
        }
        if ch == '"' || ch == '\'' {
            let quote = ch;
            i += quote.len_utf8();
            while i < bytes.len() {
                let c = expr[i..].chars().next().expect("UTF-8 válido");
                i += c.len_utf8();
                if c == quote {
                    break;
                }
            }
            tokens.push(TokenExpr::Texto);
            continue;
        }
        if ch == '.' && expr[i..].starts_with("..") {
            tokens.push(TokenExpr::Outro);
            i += 2;
            continue;
        }
        if ch == '.' {
            tokens.push(TokenExpr::Ponto);
            i += 1;
            continue;
        }
        if ch == '[' {
            tokens.push(TokenExpr::AbreColchete);
            i += 1;
            continue;
        }
        if ch == ']' {
            tokens.push(TokenExpr::FechaColchete);
            i += 1;
            continue;
        }
        if ch == '(' {
            tokens.push(TokenExpr::AbreParen);
            i += 1;
            continue;
        }
        if ch == ')' {
            tokens.push(TokenExpr::FechaParen);
            i += 1;
            continue;
        }
        if ch == ':' {
            tokens.push(TokenExpr::DoisPontos);
            i += 1;
            continue;
        }
        if ch == ',' {
            tokens.push(TokenExpr::Virgula);
            i += 1;
            continue;
        }
        if ch.is_ascii_digit()
            || ((ch == '-' || ch == '+')
                && expr[i + 1..]
                    .chars()
                    .next()
                    .map(|n| n.is_ascii_digit())
                    .unwrap_or(false))
        {
            i += 1;
            while i < bytes.len() {
                let c = expr[i..].chars().next().expect("UTF-8 válido");
                if c.is_ascii_digit() || (c == '.' && !expr[i..].starts_with("..")) {
                    i += 1;
                } else {
                    break;
                }
            }
            tokens.push(TokenExpr::Numero);
            continue;
        }
        if eh_inicio_ident(ch) {
            let ini = i;
            i += ch.len_utf8();
            while i < bytes.len() {
                let c = expr[i..].chars().next().expect("UTF-8 válido");
                if eh_char_ident(c) {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            tokens.push(TokenExpr::Ident(&expr[ini..i]));
            continue;
        }

        tokens.push(TokenExpr::Outro);
        i += ch.len_utf8();
    }
    tokens
}

struct AnalisadorEscopo {
    locais_raiz: HashSet<String>,
    blocos: Vec<HashSet<String>>,
    variaveis: Vec<String>,
    vistas: HashSet<String>,
}

impl AnalisadorEscopo {
    fn novo() -> Self {
        Self {
            locais_raiz: HashSet::new(),
            blocos: Vec::new(),
            variaveis: Vec::new(),
            vistas: HashSet::new(),
        }
    }

    fn em_escopo(&self, nome: &str) -> bool {
        self.locais_raiz.contains(nome) || self.blocos.iter().any(|b| b.contains(nome))
    }

    fn registrar(&mut self, nome: &str) {
        if !self.em_escopo(nome) && self.vistas.insert(nome.to_string()) {
            self.variaveis.push(nome.to_string());
        }
    }

    fn extrair_tokens_expr(&mut self, tokens: &[TokenExpr<'_>]) {
        let mut i = 0usize;
        while i < tokens.len() {
            match &tokens[i] {
                TokenExpr::Ident(ident) if !eh_palavra_reservada(ident) => {
                    self.registrar(ident);
                    i += 1;
                    // Pula propriedades `.prop` e avalia subexpressões `[...]`.
                    while i < tokens.len() {
                        match &tokens[i] {
                            TokenExpr::Ponto => {
                                i += 1;
                                if matches!(tokens.get(i), Some(TokenExpr::Ident(_))) {
                                    i += 1;
                                }
                            }
                            TokenExpr::AbreColchete => {
                                let fim = encontrar_fechamento_colchete(tokens, i);
                                if fim > i + 1 {
                                    self.extrair_tokens_expr(&tokens[i + 1..fim]);
                                }
                                i = fim + 1;
                            }
                            _ => break,
                        }
                    }
                }
                _ => i += 1,
            }
        }
    }

    fn extrair_expressao(&mut self, expr: &str) {
        let tokens = tokenizar_expressao(expr);
        self.extrair_tokens_expr(&tokens);
    }

    fn extrair_cadeia_filtros(&mut self, cadeia: &str) {
        let partes = dividir_top_level(cadeia, '|');
        if let Some(inicial) = partes.first() {
            self.extrair_expressao(inicial);
        }
        for filtro in partes.iter().skip(1) {
            let tokens = tokenizar_expressao(filtro);
            // O primeiro token é o nome do filtro; após `:` vêm os argumentos.
            let mut apos_dois_pontos = false;
            let mut idx = 0usize;
            while idx < tokens.len() {
                if !apos_dois_pontos {
                    if matches!(tokens[idx], TokenExpr::DoisPontos) {
                        apos_dois_pontos = true;
                    }
                    idx += 1;
                    continue;
                }
                // Divide argumentos por vírgula no nível superior dentro do filtro.
                let mut fim_arg = idx;
                let mut colchete = 0usize;
                let mut paren = 0usize;
                while fim_arg < tokens.len() {
                    match tokens[fim_arg] {
                        TokenExpr::AbreColchete => colchete += 1,
                        TokenExpr::FechaColchete => colchete = colchete.saturating_sub(1),
                        TokenExpr::AbreParen => paren += 1,
                        TokenExpr::FechaParen => paren = paren.saturating_sub(1),
                        TokenExpr::Virgula if colchete == 0 && paren == 0 => break,
                        _ => {}
                    }
                    fim_arg += 1;
                }
                let slice_arg = &tokens[idx..fim_arg];
                if slice_arg.len() >= 2
                    && matches!(slice_arg[0], TokenExpr::Ident(_))
                    && matches!(slice_arg[1], TokenExpr::DoisPontos)
                {
                    self.extrair_tokens_expr(&slice_arg[2..]);
                } else {
                    self.extrair_tokens_expr(slice_arg);
                }
                idx = fim_arg + 1;
            }
        }
    }
}

fn encontrar_fechamento_colchete(tokens: &[TokenExpr<'_>], inicio: usize) -> usize {
    let mut nivel = 0usize;
    for (idx, tok) in tokens.iter().enumerate().skip(inicio) {
        match tok {
            TokenExpr::AbreColchete => nivel += 1,
            TokenExpr::FechaColchete => {
                nivel = nivel.saturating_sub(1);
                if nivel == 0 {
                    return idx;
                }
            }
            _ => {}
        }
    }
    tokens.len().saturating_sub(1)
}

fn extrair_nome_tag(conteudo: &str) -> (&str, &str) {
    let trimmed = conteudo.trim_start();
    if let Some(pos) = trimmed.find(char::is_whitespace) {
        (&trimmed[..pos], trimmed[pos..].trim())
    } else {
        (trimmed, "")
    }
}

fn extrair_primeiro_ident(texto: &str) -> Option<(&str, &str)> {
    let trimmed = texto.trim_start();
    let mut fim = 0usize;
    for (idx, ch) in trimmed.char_indices() {
        if (idx == 0 && eh_inicio_ident(ch)) || (idx > 0 && eh_char_ident(ch)) {
            fim = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    if fim == 0 {
        None
    } else {
        Some((&trimmed[..fim], trimmed[fim..].trim_start()))
    }
}

fn analisar_variaveis_com_fonte(fonte: &str, segmentos: &[Segmento]) -> Vec<String> {
    let mut ctx = AnalisadorEscopo::novo();

    for seg in segmentos {
        match seg.tipo {
            TipoSegmento::Bruto => {}
            TipoSegmento::Saida => {
                let inner = &fonte[seg.inicio_conteudo..seg.fim_conteudo];
                ctx.extrair_cadeia_filtros(inner);
            }
            TipoSegmento::Tag => {
                let inner = &fonte[seg.inicio_conteudo..seg.fim_conteudo];
                if inner.trim_start().starts_with('#') {
                    continue;
                }
                let (tag, resto) = extrair_nome_tag(inner);
                match tag {
                    "assign" => {
                        if let Some((destino, apos)) = extrair_primeiro_ident(resto) {
                            let rhs = apos.strip_prefix('=').unwrap_or(apos).trim();
                            ctx.extrair_cadeia_filtros(rhs);
                            ctx.locais_raiz.insert(destino.to_string());
                        }
                    }
                    "capture" => {
                        if let Some((destino, _)) = extrair_primeiro_ident(resto) {
                            ctx.locais_raiz.insert(destino.to_string());
                        }
                    }
                    "increment" | "decrement" => {
                        if let Some((contador, _)) = extrair_primeiro_ident(resto) {
                            ctx.locais_raiz.insert(contador.to_string());
                        }
                    }
                    "echo" => {
                        ctx.extrair_cadeia_filtros(resto);
                    }
                    "if" | "unless" | "elsif" | "case" | "when" | "now" => {
                        ctx.extrair_expressao(resto);
                    }
                    "for" | "tablerow" => {
                        if let Some((var_loop, apos_var)) = extrair_primeiro_ident(resto) {
                            let apos_in = apos_var
                                .strip_prefix("in")
                                .map(str::trim_start)
                                .unwrap_or(apos_var);
                            let tokens = tokenizar_expressao(apos_in);
                            let mut idx = 0usize;
                            while idx < tokens.len() {
                                match (&tokens[idx], tokens.get(idx + 1)) {
                                    (TokenExpr::Ident(k), Some(TokenExpr::DoisPontos))
                                        if matches!(*k, "limit" | "offset" | "cols") =>
                                    {
                                        idx += 2;
                                    }
                                    (TokenExpr::Ident(k), _) if *k == "reversed" => {
                                        idx += 1;
                                    }
                                    _ => {
                                        let ini = idx;
                                        idx += 1;
                                        while idx < tokens.len() {
                                            if matches!(
                                                (&tokens[idx], tokens.get(idx + 1)),
                                                (TokenExpr::Ident(k), Some(TokenExpr::DoisPontos))
                                                    if matches!(*k, "limit" | "offset" | "cols")
                                            ) || matches!(
                                                tokens[idx],
                                                TokenExpr::Ident("reversed")
                                            ) {
                                                break;
                                            }
                                            idx += 1;
                                        }
                                        ctx.extrair_tokens_expr(&tokens[ini..idx]);
                                    }
                                }
                            }
                            let mut bloco = HashSet::new();
                            bloco.insert(var_loop.to_string());
                            bloco.insert(
                                if tag == "for" {
                                    "forloop"
                                } else {
                                    "tablerowloop"
                                }
                                .to_string(),
                            );
                            ctx.blocos.push(bloco);
                        }
                    }
                    "endfor" | "endtablerow" => {
                        ctx.blocos.pop();
                    }
                    "cycle" => {
                        let tokens = tokenizar_expressao(resto);
                        if tokens.len() >= 2 && matches!(tokens[1], TokenExpr::DoisPontos) {
                            ctx.extrair_tokens_expr(&tokens[2..]);
                        } else {
                            ctx.extrair_tokens_expr(&tokens);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    ctx.variaveis
}
