//! Filtros Liquid do plugin AI Templates, formatador de datas e tag `{% now %}`.

use std::fmt;
use std::io::Write;
use std::sync::{Arc, OnceLock};

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, Timelike};
use liquid_core::error::{Error as LiquidError, Result as LiquidResult, ResultLiquidExt};
use liquid_core::model::ScalarCow;
use liquid_core::parser::{
    BlockElement, FilterArguments, FilterReflection, Language, ParameterReflection, ParseFilter,
    ParseTag, TagBlock, TagReflection, TagTokenIter,
};
use liquid_core::{BlockReflection, Expression, Filter, Renderable, Runtime, Value, ValueView};
use regex::Regex;
use serde_json::Value as Json;
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;

use crate::motor::Canal;
use crate::tabela::{
    celula_para_texto, escapar_html_telegram, formatar_tabela_markdown, formatar_tabela_telegram,
    html_seguro_para_liquid, ler_html_seguro_liquid, ler_imagem_json, ler_imagem_liquid,
    numero_para_texto_js, valor_liquid_para_json, ErroTabela, OpcoesTabela,
};

/// Formato padrão de data usado em `date_fmt` e `{% now %}` (`DEFAULT_DATE_FORMAT` no TS).
pub const FORMATO_DATA_PADRAO: &str = "YYYY-MM-DD";

const POSICIONAIS_VAZIOS: &[ParameterReflection] = &[];
const KEYWORDS_VAZIOS: &[ParameterReflection] = &[];
const POSICIONAIS_OPCIONAIS_WIDTH: &[ParameterReflection] = &[ParameterReflection {
    name: "width",
    description: "Largura opcional em pixels.",
    is_optional: true,
}];
const KEYWORDS_WIDTH: &[ParameterReflection] = &[ParameterReflection {
    name: "width",
    description: "Largura opcional em pixels.",
    is_optional: true,
}];
const POSICIONAIS_DATE_FMT: &[ParameterReflection] = &[
    ParameterReflection {
        name: "format",
        description: "Formato de saída estilo moment.",
        is_optional: true,
    },
    ParameterReflection {
        name: "inputFormat",
        description: "Formato de entrada esperado.",
        is_optional: true,
    },
];

/// Erro ao interpretar ou formatar uma data (`DateError` no TS).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct ErroData(pub String);

// ---------------------------------------------------------------------------
// Datas (`clock.ts`)
// ---------------------------------------------------------------------------

/// Nomes de meses, de dias da semana e marcadores de manhã e tarde de um idioma de datas.
///
/// Para acrescentar um idioma, crie uma constante `IDIOMA_*` e inclua-a em [`IDIOMAS`].
#[derive(Debug, PartialEq, Eq)]
pub struct IdiomaData {
    /// Código do idioma gravado na configuração (por exemplo `pt-BR`).
    pub codigo: &'static str,
    /// Nomes dos meses, de janeiro a dezembro.
    pub meses: [&'static str; 12],
    /// Abreviações dos meses, de janeiro a dezembro.
    pub meses_abreviados: [&'static str; 12],
    /// Nomes dos dias da semana, começando no domingo.
    pub dias_da_semana: [&'static str; 7],
    /// Abreviações dos dias da semana, começando no domingo.
    pub dias_abreviados: [&'static str; 7],
    /// Marcador de antes do meio-dia (`AM`).
    pub manha: &'static str,
    /// Marcador de depois do meio-dia (`PM`).
    pub tarde: &'static str,
}

/// Português do Brasil.
pub const IDIOMA_PT_BR: IdiomaData = IdiomaData {
    codigo: "pt-BR",
    meses: [
        "janeiro",
        "fevereiro",
        "março",
        "abril",
        "maio",
        "junho",
        "julho",
        "agosto",
        "setembro",
        "outubro",
        "novembro",
        "dezembro",
    ],
    meses_abreviados: [
        "jan", "fev", "mar", "abr", "mai", "jun", "jul", "ago", "set", "out", "nov", "dez",
    ],
    dias_da_semana: [
        "domingo",
        "segunda-feira",
        "terça-feira",
        "quarta-feira",
        "quinta-feira",
        "sexta-feira",
        "sábado",
    ],
    dias_abreviados: ["dom", "seg", "ter", "qua", "qui", "sex", "sáb"],
    manha: "AM",
    tarde: "PM",
};

/// Inglês.
pub const IDIOMA_EN: IdiomaData = IdiomaData {
    codigo: "en",
    meses: [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ],
    meses_abreviados: [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ],
    dias_da_semana: [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ],
    dias_abreviados: ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"],
    manha: "AM",
    tarde: "PM",
};

/// Tabela de idiomas de datas conhecidos (o primeiro é o padrão).
pub const IDIOMAS: [&IdiomaData; 2] = [&IDIOMA_PT_BR, &IDIOMA_EN];

/// Código do idioma usado quando a configuração não define um.
pub const CODIGO_IDIOMA_PADRAO: &str = "pt-BR";

/// Devolve o idioma de datas do código informado (`pt-BR` ou `en`), sem aceitar variações.
pub fn idioma_por_codigo(codigo: &str) -> Option<&'static IdiomaData> {
    IDIOMAS
        .iter()
        .copied()
        .find(|idioma| idioma.codigo == codigo)
}

/// Tokens do formatador, do maior para o menor, para escolher sempre o maior token possível.
const TOKENS_DE_DATA: [&str; 20] = [
    "YYYY", "MMMM", "dddd", "MMM", "ddd", "YY", "MM", "DD", "HH", "hh", "mm", "ss", "M", "D", "H",
    "h", "m", "s", "A", "a",
];

fn hora_de_12(hora: u32) -> u32 {
    match hora % 12 {
        0 => 12,
        resto => resto,
    }
}

fn valor_do_token(token: &str, data: &DateTime<Local>, idioma: &IdiomaData) -> String {
    let indice_mes = data.month0() as usize;
    let indice_dia = data.weekday().num_days_from_sunday() as usize;
    let tarde = data.hour() >= 12;
    match token {
        "YYYY" => format!("{:04}", data.year()),
        "YY" => format!("{:02}", data.year().rem_euclid(100)),
        "MMMM" => idioma.meses[indice_mes].to_string(),
        "MMM" => idioma.meses_abreviados[indice_mes].to_string(),
        "MM" => format!("{:02}", data.month()),
        "M" => data.month().to_string(),
        "DD" => format!("{:02}", data.day()),
        "D" => data.day().to_string(),
        "dddd" => idioma.dias_da_semana[indice_dia].to_string(),
        "ddd" => idioma.dias_abreviados[indice_dia].to_string(),
        "HH" => format!("{:02}", data.hour()),
        "H" => data.hour().to_string(),
        "hh" => format!("{:02}", hora_de_12(data.hour())),
        "h" => hora_de_12(data.hour()).to_string(),
        "mm" => format!("{:02}", data.minute()),
        "m" => data.minute().to_string(),
        "ss" => format!("{:02}", data.second()),
        "s" => data.second().to_string(),
        "A" => (if tarde { idioma.tarde } else { idioma.manha }).to_string(),
        "a" => (if tarde { idioma.tarde } else { idioma.manha }).to_lowercase(),
        outro => outro.to_string(),
    }
}

/// Formata um [`DateTime<Local>`] com tokens estilo moment.js e o idioma pt-BR.
///
/// Atalho de [`formatar_data_com_idioma`] para quem não escolhe o idioma.
pub fn formatar_data(data: DateTime<Local>, formato: &str) -> String {
    formatar_data_com_idioma(data, formato, &IDIOMA_PT_BR)
}

/// Formata um [`DateTime<Local>`] com tokens estilo moment.js (sensíveis a maiúsculas):
/// `YYYY`, `YY`, `MMMM`, `MMM`, `MM`, `M`, `DD`, `D`, `dddd`, `ddd`, `HH`, `H`, `hh`, `h`,
/// `mm`, `m`, `ss`, `s`, `A` e `a`. Texto entre colchetes (`[texto]`) sai literal.
///
/// O formato é lido da esquerda para a direita, sempre com o maior token possível na posição,
/// e o texto já produzido nunca é reprocessado. Nomes de mês e de dia usam `idioma`.
pub fn formatar_data_com_idioma(
    data: DateTime<Local>,
    formato: &str,
    idioma: &IdiomaData,
) -> String {
    let mut saida = String::with_capacity(formato.len() + 8);
    let mut resto = formato;
    while let Some(primeiro) = resto.chars().next() {
        if primeiro == '[' {
            if let Some(fim) = resto[1..].find(']') {
                saida.push_str(&resto[1..1 + fim]);
                resto = &resto[fim + 2..];
                continue;
            }
        }
        if let Some(token) = TOKENS_DE_DATA
            .iter()
            .find(|token| resto.starts_with(**token))
        {
            saida.push_str(&valor_do_token(token, &data, idioma));
            resto = &resto[token.len()..];
        } else {
            saida.push(primeiro);
            resto = &resto[primeiro.len_utf8()..];
        }
    }
    saida
}

fn moment_para_chrono_input(formato: &str) -> String {
    let mut out = String::with_capacity(formato.len() + 8);
    let mut rest = formato;
    while !rest.is_empty() {
        if let Some(next) = rest.strip_prefix("YYYY") {
            out.push_str("%Y");
            rest = next;
        } else if let Some(next) = rest.strip_prefix("MM") {
            out.push_str("%m");
            rest = next;
        } else if let Some(next) = rest.strip_prefix("DD") {
            out.push_str("%d");
            rest = next;
        } else if let Some(next) = rest.strip_prefix("HH") {
            out.push_str("%H");
            rest = next;
        } else if let Some(next) = rest.strip_prefix("mm") {
            out.push_str("%M");
            rest = next;
        } else if let Some(next) = rest.strip_prefix("ss") {
            out.push_str("%S");
            rest = next;
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    out
}

fn converter_naive_para_local(dt: NaiveDateTime) -> Option<DateTime<Local>> {
    dt.and_local_timezone(Local)
        .earliest()
        .or_else(|| dt.and_local_timezone(Local).latest())
}

fn interpretar_com_formato_entrada(texto: &str, formato_entrada: &str) -> Option<DateTime<Local>> {
    let fmt = moment_para_chrono_input(formato_entrada);
    if let Ok(dt) = NaiveDateTime::parse_from_str(texto, &fmt) {
        return converter_naive_para_local(dt);
    }
    if let Ok(d) = NaiveDate::parse_from_str(texto, &fmt) {
        let dt = d.and_hms_opt(0, 0, 0)?;
        return converter_naive_para_local(dt);
    }
    None
}

fn eh_data_iso_pura(texto: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^\d{4}-\d{2}-\d{2}$").expect("regex válido"));
    re.is_match(texto)
}

fn interpretar_data_js(texto: &str) -> Option<DateTime<Local>> {
    let trimmed = texto.trim();
    if trimmed.is_empty() {
        return None;
    }
    // 1. ISO 8601 completo com timezone (`Z` ou `+hh:mm`)
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Local));
    }
    // 2. Data pura `YYYY-MM-DD`: `new Date("YYYY-MM-DD")` no JS interpreta em UTC meia-noite
    if eh_data_iso_pura(trimmed) {
        if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
            if let Some(dt) = d.and_hms_opt(0, 0, 0) {
                return Some(dt.and_utc().with_timezone(&Local));
            }
        }
    }
    // 3. `YYYY-MM-DDTHH:mm(:ss(.sss)?)` ou com espaço sem fuso: JS usa horário local
    for fmt in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(trimmed, fmt) {
            return converter_naive_para_local(dt);
        }
    }
    // 4. `YYYY/MM/DD` ou `MM/DD/YYYY` aceitos por V8 `new Date(...)` em horário local
    for fmt in ["%Y/%m/%d %H:%M:%S", "%Y/%m/%d", "%m/%d/%Y"] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(trimmed, fmt) {
            return converter_naive_para_local(dt);
        }
        if let Ok(d) = NaiveDate::parse_from_str(trimmed, fmt) {
            if let Some(dt) = d.and_hms_opt(0, 0, 0) {
                return converter_naive_para_local(dt);
            }
        }
    }
    // 5. RFC 2822
    if let Ok(dt) = DateTime::parse_from_rfc2822(trimmed) {
        return Some(dt.with_timezone(&Local));
    }
    None
}

/// Interpreta um valor (`null`, `""`, `"now"`, epoch ms ou texto ISO/`inputFormat`) e formata a data.
pub fn formatar_valor_data(
    valor: &Json,
    formato: &str,
    agora: DateTime<Local>,
    formato_entrada: Option<&str>,
) -> Result<String, ErroData> {
    formatar_valor_data_com_idioma(valor, formato, agora, formato_entrada, &IDIOMA_PT_BR)
}

/// Igual a [`formatar_valor_data`], com os nomes de mês e de dia no `idioma` informado.
pub fn formatar_valor_data_com_idioma(
    valor: &Json,
    formato: &str,
    agora: DateTime<Local>,
    formato_entrada: Option<&str>,
    idioma: &IdiomaData,
) -> Result<String, ErroData> {
    match valor {
        Json::Null => Ok(formatar_data_com_idioma(agora, formato, idioma)),
        Json::String(s) if s.is_empty() || s == "now" => {
            Ok(formatar_data_com_idioma(agora, formato, idioma))
        }
        Json::Number(n) => {
            let ms = n
                .as_f64()
                .filter(|f| f.is_finite())
                .map(|f| f as i64)
                .ok_or_else(|| ErroData("the date is invalid".to_string()))?;
            let dt = DateTime::from_timestamp_millis(ms)
                .ok_or_else(|| ErroData("the date is invalid".to_string()))?;
            Ok(formatar_data_com_idioma(
                dt.with_timezone(&Local),
                formato,
                idioma,
            ))
        }
        Json::Bool(_) => Err(ErroData("cannot read a boolean as a date".to_string())),
        Json::Array(_) | Json::Object(_) => {
            Err(ErroData("cannot read a object as a date".to_string()))
        }
        Json::String(s) => {
            if let Some(inp) = formato_entrada {
                if let Some(dt) = interpretar_com_formato_entrada(s, inp) {
                    return Ok(formatar_data_com_idioma(dt, formato, idioma));
                }
                if let Some(dt) = interpretar_data_js(s) {
                    return Ok(formatar_data_com_idioma(dt, formato, idioma));
                }
                return Err(ErroData(format!(
                    "\"{s}\" does not match the input format \"{inp}\""
                )));
            }
            if let Some(dt) = interpretar_data_js(s) {
                return Ok(formatar_data_com_idioma(dt, formato, idioma));
            }
            Err(ErroData(format!("cannot read \"{s}\" as a date")))
        }
    }
}

// ---------------------------------------------------------------------------
// Funções de texto (`filters/string.ts`)
// ---------------------------------------------------------------------------

/// Minúsculas, sem acentos, qualquer coisa que não seja letra ou dígito vira `"-"`.
pub fn slug(texto: &str) -> String {
    static MARCAS: OnceLock<Regex> = OnceLock::new();
    static NAO_ALFANUM: OnceLock<Regex> = OnceLock::new();

    let re_marcas = MARCAS.get_or_init(|| Regex::new(r"\p{M}").expect("regex válido"));
    let re_sep = NAO_ALFANUM.get_or_init(|| Regex::new(r"[^\p{L}\p{N}]+").expect("regex válido"));

    let nfd: String = texto.nfd().collect();
    let sem_acentos = re_marcas.replace_all(&nfd, "");
    let minusculas = sem_acentos.to_lowercase();
    let com_tracos = re_sep.replace_all(&minusculas, "-");
    com_tracos.trim_matches('-').to_string()
}

/// Torna um texto seguro para nome de arquivo em qualquer SO e para links do Obsidian.
pub fn nome_arquivo_seguro(texto: &str) -> String {
    static PROIBIDOS: OnceLock<Regex> = OnceLock::new();
    static ESPACOS: OnceLock<Regex> = OnceLock::new();

    let re_proibidos =
        PROIBIDOS.get_or_init(|| Regex::new(r#"[\\/:*?"<>|#^\[\]]|\p{Cc}"#).expect("regex válido"));
    let re_espacos = ESPACOS.get_or_init(|| Regex::new(r"\s+").expect("regex válido"));

    let substituido = re_proibidos.replace_all(texto, " ");
    let colapsado = re_espacos.replace_all(&substituido, " ");
    let limpo = colapsado.trim().trim_matches('.').trim();
    limpo
        .chars()
        .take(120)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Escapa caracteres que alteram o sentido do Markdown.
pub fn escapar_markdown(texto: &str) -> String {
    let mut out = String::with_capacity(texto.len());
    for ch in texto.chars() {
        if matches!(
            ch,
            '\\' | '`'
                | '*'
                | '_'
                | '{'
                | '}'
                | '['
                | ']'
                | '('
                | ')'
                | '#'
                | '+'
                | '!'
                | '|'
                | '<'
                | '>'
                | '~'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Equivalente a `encodeURI(path).replace(/\(/g, "%28").replace(/\)/g, "%29")`.
pub fn codificar_uri_classica(caminho: &str) -> String {
    let mut out = String::with_capacity(caminho.len());
    for byte in caminho.as_bytes() {
        let preserva = byte.is_ascii_alphanumeric()
            || matches!(
                *byte,
                b';' | b'/'
                    | b'?'
                    | b':'
                    | b'@'
                    | b'&'
                    | b'='
                    | b'+'
                    | b'$'
                    | b','
                    | b'-'
                    | b'_'
                    | b'.'
                    | b'!'
                    | b'~'
                    | b'*'
                    | b'\''
                    | b'#'
            );
        if preserva {
            out.push(*byte as char);
        } else {
            out.push('%');
            out.push(
                char::from_digit((*byte >> 4) as u32, 16)
                    .unwrap_or('0')
                    .to_ascii_uppercase(),
            );
            out.push(
                char::from_digit((*byte & 0x0f) as u32, 16)
                    .unwrap_or('0')
                    .to_ascii_uppercase(),
            );
        }
    }
    out
}

fn erro_filtro(nome_filtro: &str, mensagem: &str) -> LiquidError {
    LiquidError::with_msg(format!("{nome_filtro}: {mensagem}"))
}

// ---------------------------------------------------------------------------
// Filtros de texto (`slug`, `safe_filename`, `md_escape`, `wikilink`, `bullet_list`)
// ---------------------------------------------------------------------------

macro_rules! definir_filtro_simples {
    ($struct_parser:ident, $struct_filtro:ident, $nome:expr, $desc:expr, $corpo:expr) => {
        #[derive(Clone, Default)]
        pub struct $struct_parser;

        impl FilterReflection for $struct_parser {
            fn name(&self) -> &str {
                $nome
            }
            fn description(&self) -> &str {
                $desc
            }
            fn positional_parameters(&self) -> &'static [ParameterReflection] {
                POSICIONAIS_VAZIOS
            }
            fn keyword_parameters(&self) -> &'static [ParameterReflection] {
                KEYWORDS_VAZIOS
            }
        }

        impl ParseFilter for $struct_parser {
            fn parse(&self, mut arguments: FilterArguments<'_>) -> LiquidResult<Box<dyn Filter>> {
                if arguments.positional.next().is_some() || arguments.keyword.next().is_some() {
                    return Err(LiquidError::with_msg(format!(
                        "O filtro `{}` não aceita argumentos.",
                        $nome
                    )));
                }
                Ok(Box::new($struct_filtro))
            }

            fn reflection(&self) -> &dyn FilterReflection {
                self
            }
        }

        #[derive(Debug, Default)]
        struct $struct_filtro;

        impl fmt::Display for $struct_filtro {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str($nome)
            }
        }

        impl Filter for $struct_filtro {
            fn evaluate(
                &self,
                input: &dyn ValueView,
                _runtime: &dyn Runtime,
            ) -> LiquidResult<Value> {
                let func: fn(&dyn ValueView) -> String = $corpo;
                Ok(Value::scalar(func(input)))
            }
        }
    };
}

fn avaliar_slug(input: &dyn ValueView) -> String {
    slug(&celula_para_texto(&valor_liquid_para_json(input)))
}

fn avaliar_safe_filename(input: &dyn ValueView) -> String {
    nome_arquivo_seguro(&celula_para_texto(&valor_liquid_para_json(input)))
}

fn avaliar_md_escape(input: &dyn ValueView) -> String {
    escapar_markdown(&celula_para_texto(&valor_liquid_para_json(input)))
}

fn avaliar_wikilink(input: &dyn ValueView) -> String {
    let bruto = celula_para_texto(&valor_liquid_para_json(input));
    let limpo: String = bruto
        .chars()
        .filter(|&c| c != '[' && c != ']' && c != '|')
        .collect();
    let texto = limpo.trim();
    if texto.is_empty() {
        String::new()
    } else {
        format!("[[{texto}]]")
    }
}

fn avaliar_bullet_list(input: &dyn ValueView) -> String {
    let json = valor_liquid_para_json(input);
    let itens: Vec<Json> = match json {
        Json::Array(arr) => arr,
        Json::Null => Vec::new(),
        Json::String(ref s) if s.is_empty() => Vec::new(),
        outro => vec![outro],
    };
    itens
        .iter()
        .map(|item| {
            let linha = celula_para_texto(item)
                .replace("\r\n", "\n")
                .replace('\r', "\n")
                .replace('\n', " ");
            format!("- {linha}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

definir_filtro_simples!(
    FiltroSlug,
    FiltroSlugExec,
    "slug",
    "Normaliza para identificador ASCII em minúsculas.",
    avaliar_slug
);
definir_filtro_simples!(
    FiltroSafeFilename,
    FiltroSafeFilenameExec,
    "safe_filename",
    "Remove caracteres proibidos para nomes de arquivo.",
    avaliar_safe_filename
);
definir_filtro_simples!(
    FiltroMdEscape,
    FiltroMdEscapeExec,
    "md_escape",
    "Escapa caracteres com significado especial em Markdown.",
    avaliar_md_escape
);
definir_filtro_simples!(
    FiltroWikilink,
    FiltroWikilinkExec,
    "wikilink",
    "Formata como wikilink do Obsidian [[...]].",
    avaliar_wikilink
);
definir_filtro_simples!(
    FiltroBulletList,
    FiltroBulletListExec,
    "bullet_list",
    "Formata lista ou valor único como lista com marcadores.",
    avaliar_bullet_list
);

// ---------------------------------------------------------------------------
// Filtro `markdown_table`
// ---------------------------------------------------------------------------

/// Filtro Liquid `markdown_table`, sensível ao canal (`Obsidian` ou `Telegram`).
#[derive(Clone)]
pub struct FiltroMarkdownTable {
    pub canal: Canal,
}

impl FilterReflection for FiltroMarkdownTable {
    fn name(&self) -> &str {
        "markdown_table"
    }
    fn description(&self) -> &str {
        "Formata uma tabela como Markdown alinhado (Obsidian) ou <pre> (Telegram)."
    }
    fn positional_parameters(&self) -> &'static [ParameterReflection] {
        POSICIONAIS_VAZIOS
    }
    fn keyword_parameters(&self) -> &'static [ParameterReflection] {
        KEYWORDS_VAZIOS
    }
}

impl ParseFilter for FiltroMarkdownTable {
    fn parse(&self, arguments: FilterArguments<'_>) -> LiquidResult<Box<dyn Filter>> {
        let colunas: Vec<Expression> = arguments.positional.collect();
        Ok(Box::new(FiltroMarkdownTableExec {
            canal: self.canal,
            colunas,
        }))
    }

    fn reflection(&self) -> &dyn FilterReflection {
        self
    }
}

#[derive(Debug)]
struct FiltroMarkdownTableExec {
    canal: Canal,
    colunas: Vec<Expression>,
}

impl fmt::Display for FiltroMarkdownTableExec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("markdown_table")
    }
}

impl Filter for FiltroMarkdownTableExec {
    fn evaluate(&self, input: &dyn ValueView, runtime: &dyn Runtime) -> LiquidResult<Value> {
        let mut colunas = Vec::with_capacity(self.colunas.len());
        for expr in &self.colunas {
            let v = expr.evaluate(runtime)?;
            colunas.push(celula_para_texto(&valor_liquid_para_json(v.as_view())));
        }
        let opcoes = OpcoesTabela { colunas };
        let entrada_json = valor_liquid_para_json(input);

        let resultado = match self.canal {
            Canal::Telegram => formatar_tabela_telegram(&entrada_json, &opcoes)
                .map(|html| html_seguro_para_liquid(&html)),
            Canal::Obsidian => formatar_tabela_markdown(&entrada_json, &opcoes).map(Value::scalar),
        };
        resultado.map_err(|ErroTabela(msg)| erro_filtro("markdown_table", &msg))
    }
}

// ---------------------------------------------------------------------------
// Filtro `obsidian_image`
// ---------------------------------------------------------------------------

/// Filtro Liquid `obsidian_image`, sensível ao canal e à preferência de links clássicos.
#[derive(Clone)]
pub struct FiltroObsidianImage {
    pub canal: Canal,
    pub links_markdown_classicos: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl FilterReflection for FiltroObsidianImage {
    fn name(&self) -> &str {
        "obsidian_image"
    }
    fn description(&self) -> &str {
        "Formata um valor de imagem como embed wikilink, link Markdown clássico ou texto no Telegram."
    }
    fn positional_parameters(&self) -> &'static [ParameterReflection] {
        POSICIONAIS_OPCIONAIS_WIDTH
    }
    fn keyword_parameters(&self) -> &'static [ParameterReflection] {
        KEYWORDS_WIDTH
    }
}

impl ParseFilter for FiltroObsidianImage {
    fn parse(&self, mut arguments: FilterArguments<'_>) -> LiquidResult<Box<dyn Filter>> {
        let mut expr_largura = arguments.positional.next();
        for (nome, expr) in arguments.keyword {
            if nome == "width" && expr_largura.is_none() {
                expr_largura = Some(expr);
            }
        }
        Ok(Box::new(FiltroObsidianImageExec {
            canal: self.canal,
            links_markdown_classicos: Arc::clone(&self.links_markdown_classicos),
            expr_largura,
        }))
    }

    fn reflection(&self) -> &dyn FilterReflection {
        self
    }
}

struct FiltroObsidianImageExec {
    canal: Canal,
    links_markdown_classicos: Arc<dyn Fn() -> bool + Send + Sync>,
    expr_largura: Option<Expression>,
}

impl fmt::Debug for FiltroObsidianImageExec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FiltroObsidianImageExec")
            .field("canal", &self.canal)
            .field("expr_largura", &self.expr_largura)
            .finish()
    }
}

impl fmt::Display for FiltroObsidianImageExec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("obsidian_image")
    }
}

fn extrair_wikilink_manual(texto: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re =
        RE.get_or_init(|| Regex::new(r"^!?\[\[([^\]|]+)(?:\|[^\]]*)?\]\]$").expect("regex válido"));
    let trimmed = texto.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(caps) = re.captures(trimmed) {
        if let Some(m) = caps.get(1) {
            return Some(m.as_str().trim().to_string());
        }
    }
    Some(trimmed.to_string())
}

fn texto_link_de_entrada(valor: &Json) -> Option<(String, Option<String>)> {
    if let Some(img) = ler_imagem_json(valor) {
        return Some((img.texto_link, Some(img.caminho_cofre)));
    }
    if let Some(s) = valor.as_str() {
        return extrair_wikilink_manual(s).map(|t| (t, None));
    }
    if let Some(obj) = valor.as_object() {
        if let Some(texto) = obj.get("linkText").and_then(Json::as_str) {
            if !texto.is_empty() {
                return Some((texto.to_string(), None));
            }
        }
    }
    None
}

fn ler_largura_pixels(valor: &dyn ValueView) -> LiquidResult<Option<i64>> {
    if valor.is_nil() || valor.is_state() {
        return Ok(None);
    }
    let json = valor_liquid_para_json(valor);
    let (numero, rotulo): (Option<f64>, String) = match &json {
        Json::Null => return Ok(None),
        Json::String(s) if s.is_empty() => return Ok(None),
        Json::String(s) => {
            let trimmed = s.trim();
            let parsed = if trimmed.is_empty() {
                Some(0.0)
            } else {
                trimmed.parse::<f64>().ok()
            };
            (parsed, s.clone())
        }
        Json::Number(n) => (n.as_f64(), numero_para_texto_js(n)),
        Json::Bool(b) => (Some(if *b { 1.0 } else { 0.0 }), b.to_string()),
        Json::Array(_) | Json::Object(_) => (None, "object".to_string()),
    };

    match numero {
        Some(w) if w.is_finite() && w > 0.0 && w <= 10000.0 => Ok(Some(w.round() as i64)),
        _ => Err(erro_filtro(
            "obsidian_image",
            &format!("the width must be a positive number of pixels, got \"{rotulo}\""),
        )),
    }
}

impl Filter for FiltroObsidianImageExec {
    fn evaluate(&self, input: &dyn ValueView, runtime: &dyn Runtime) -> LiquidResult<Value> {
        let json_input = valor_liquid_para_json(input);
        let Some((texto_link, caminho_cofre)) = texto_link_de_entrada(&json_input) else {
            return Ok(Value::scalar(""));
        };

        let largura = match &self.expr_largura {
            Some(expr) => {
                let raw = expr.evaluate(runtime)?;
                ler_largura_pixels(raw.as_view())?
            }
            None => None,
        };

        if matches!(self.canal, Canal::Telegram) {
            return Ok(Value::scalar(texto_link));
        }

        let sufixo = largura.map(|w| format!("|{w}")).unwrap_or_default();
        if (self.links_markdown_classicos)() {
            let alvo = caminho_cofre.as_deref().unwrap_or(&texto_link);
            return Ok(Value::scalar(format!(
                "![{}]({})",
                sufixo,
                codificar_uri_classica(alvo)
            )));
        }

        Ok(Value::scalar(format!("![[{texto_link}{sufixo}]]")))
    }
}

// ---------------------------------------------------------------------------
// Filtro `date_fmt`
// ---------------------------------------------------------------------------

/// Filtro Liquid `date_fmt` conectado ao relógio injetado no motor.
#[derive(Clone)]
pub struct FiltroDateFmt {
    pub agora: Arc<dyn Fn() -> DateTime<Local> + Send + Sync>,
    /// Formato usado quando o filtro não recebe um (ou recebe texto vazio).
    pub formato_padrao: String,
    /// Idioma dos nomes de mês e de dia.
    pub idioma: &'static IdiomaData,
}

impl FilterReflection for FiltroDateFmt {
    fn name(&self) -> &str {
        "date_fmt"
    }
    fn description(&self) -> &str {
        "Formata uma data com o formato de saída e formato de entrada opcional."
    }
    fn positional_parameters(&self) -> &'static [ParameterReflection] {
        POSICIONAIS_DATE_FMT
    }
    fn keyword_parameters(&self) -> &'static [ParameterReflection] {
        KEYWORDS_VAZIOS
    }
}

impl ParseFilter for FiltroDateFmt {
    fn parse(&self, mut arguments: FilterArguments<'_>) -> LiquidResult<Box<dyn Filter>> {
        let formato = arguments.positional.next();
        let formato_entrada = arguments.positional.next();
        Ok(Box::new(FiltroDateFmtExec {
            agora: Arc::clone(&self.agora),
            formato_padrao: self.formato_padrao.clone(),
            idioma: self.idioma,
            formato,
            formato_entrada,
        }))
    }

    fn reflection(&self) -> &dyn FilterReflection {
        self
    }
}

struct FiltroDateFmtExec {
    agora: Arc<dyn Fn() -> DateTime<Local> + Send + Sync>,
    formato_padrao: String,
    idioma: &'static IdiomaData,
    formato: Option<Expression>,
    formato_entrada: Option<Expression>,
}

impl fmt::Debug for FiltroDateFmtExec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FiltroDateFmtExec")
            .field("formato", &self.formato)
            .field("formato_entrada", &self.formato_entrada)
            .finish()
    }
}

impl fmt::Display for FiltroDateFmtExec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("date_fmt")
    }
}

impl Filter for FiltroDateFmtExec {
    fn evaluate(&self, input: &dyn ValueView, runtime: &dyn Runtime) -> LiquidResult<Value> {
        let formato = match &self.formato {
            Some(expr) => {
                let v = expr.evaluate(runtime)?;
                match valor_liquid_para_json(v.as_view()) {
                    Json::String(s) if !s.is_empty() => s,
                    _ => self.formato_padrao.clone(),
                }
            }
            None => self.formato_padrao.clone(),
        };

        let formato_entrada = match &self.formato_entrada {
            Some(expr) => {
                let v = expr.evaluate(runtime)?;
                match valor_liquid_para_json(v.as_view()) {
                    Json::String(s) if !s.is_empty() => Some(s),
                    _ => None,
                }
            }
            None => None,
        };

        let valor_json = valor_liquid_para_json(input);
        match formatar_valor_data_com_idioma(
            &valor_json,
            &formato,
            (self.agora)(),
            formato_entrada.as_deref(),
            self.idioma,
        ) {
            Ok(s) => Ok(Value::scalar(s)),
            Err(ErroData(msg)) => Err(erro_filtro("date_fmt", &msg)),
        }
    }
}

// ---------------------------------------------------------------------------
// Tag `{% now "..." %}`
// ---------------------------------------------------------------------------

/// Tag Liquid `{% now "FORMATO" %}` que escreve a data/hora do relógio do motor.
#[derive(Clone)]
pub struct TagNow {
    pub agora: Arc<dyn Fn() -> DateTime<Local> + Send + Sync>,
    /// Formato usado quando a tag não recebe um (ou recebe texto vazio).
    pub formato_padrao: String,
    /// Idioma dos nomes de mês e de dia.
    pub idioma: &'static IdiomaData,
}

impl TagReflection for TagNow {
    fn tag(&self) -> &str {
        "now"
    }
    fn description(&self) -> &str {
        "Emite a data/hora atual do relógio formatada."
    }
}

impl ParseTag for TagNow {
    fn parse(
        &self,
        mut arguments: TagTokenIter<'_>,
        _options: &Language,
    ) -> LiquidResult<Box<dyn Renderable>> {
        let formato = match arguments.next() {
            Some(tok) => Some(tok.expect_value().into_result()?),
            None => None,
        };
        arguments.expect_nothing()?;
        Ok(Box::new(NowRender {
            agora: Arc::clone(&self.agora),
            formato_padrao: self.formato_padrao.clone(),
            idioma: self.idioma,
            formato,
        }))
    }

    fn reflection(&self) -> &dyn TagReflection {
        self
    }
}

struct NowRender {
    agora: Arc<dyn Fn() -> DateTime<Local> + Send + Sync>,
    formato_padrao: String,
    idioma: &'static IdiomaData,
    formato: Option<Expression>,
}

impl fmt::Debug for NowRender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NowRender")
            .field("formato", &self.formato)
            .finish()
    }
}

impl Renderable for NowRender {
    fn render_to(&self, writer: &mut dyn Write, runtime: &dyn Runtime) -> LiquidResult<()> {
        let mut formato = self.formato_padrao.clone();
        if let Some(expr) = &self.formato {
            let val = expr.evaluate(runtime)?;
            if let Json::String(s) = valor_liquid_para_json(val.as_view()) {
                if !s.is_empty() {
                    formato = s;
                }
            }
        }
        let texto = formatar_data_com_idioma((self.agora)(), &formato, self.idioma);
        writer
            .write_all(texto.as_bytes())
            .map_err(|e| LiquidError::with_msg(format!("Failed to write now tag: {e}")))?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Tag `{% echo ... %}` (compatível com LiquidJS)
// ---------------------------------------------------------------------------

/// Tag LiquidJS `echo` (equivalente a `{{ ... }}`).
#[derive(Clone, Copy)]
pub struct TagEcho {
    pub canal: Canal,
}

impl TagReflection for TagEcho {
    fn tag(&self) -> &str {
        "echo"
    }
    fn description(&self) -> &str {
        "Avalia uma expressão com filtros e escreve o resultado."
    }
}

impl ParseTag for TagEcho {
    fn parse(
        &self,
        mut arguments: TagTokenIter<'_>,
        options: &Language,
    ) -> LiquidResult<Box<dyn Renderable>> {
        let chain = arguments
            .expect_next("Expression expected.")?
            .expect_filter_chain(options)
            .into_result()?;
        arguments.expect_nothing()?;
        Ok(Box::new(EchoRender {
            canal: self.canal,
            chain,
        }))
    }

    fn reflection(&self) -> &dyn TagReflection {
        self
    }
}

#[derive(Debug)]
struct EchoRender {
    canal: Canal,
    chain: liquid_core::parser::FilterChain,
}

impl Renderable for EchoRender {
    fn render_to(&self, writer: &mut dyn Write, runtime: &dyn Runtime) -> LiquidResult<()> {
        let val = self.chain.evaluate(runtime)?;
        let out = match self.canal {
            Canal::Obsidian => formatar_saida_obsidian(val.as_view()),
            Canal::Telegram => formatar_saida_telegram(val.as_view()),
        };
        writer
            .write_all(out.as_bytes())
            .map_err(|e| LiquidError::with_msg(format!("Failed to render echo: {e}")))?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Filtros internos de saída por canal (`__aie_saida_obsidian` / `__aie_saida_telegram`)
// ---------------------------------------------------------------------------

pub(crate) const FILTRO_INTERNO_OBSIDIAN: &str = "__aie_saida_obsidian";
pub(crate) const FILTRO_INTERNO_TELEGRAM: &str = "__aie_saida_telegram";

pub(crate) fn formatar_saida_obsidian(valor: &dyn ValueView) -> String {
    if valor.is_nil() || valor.is_state() {
        return String::new();
    }
    if let Some(img) = ler_imagem_liquid(valor) {
        return img.to_string();
    }
    if let Some(safe) = ler_html_seguro_liquid(valor) {
        return safe.html;
    }
    if let Some(arr) = valor.as_array() {
        return arr
            .values()
            .map(formatar_saida_obsidian)
            .collect::<Vec<_>>()
            .join("");
    }
    if let Some(escalar) = valor.as_scalar() {
        if let Json::Number(n) = valor_liquid_para_json(valor) {
            return numero_para_texto_js(&n);
        }
        return escalar.to_kstr().into_string();
    }
    if valor.as_object().is_some() {
        return "[object Object]".to_string();
    }
    valor.render().to_string()
}

pub(crate) fn formatar_saida_telegram(valor: &dyn ValueView) -> String {
    if let Some(safe) = ler_html_seguro_liquid(valor) {
        return safe.html;
    }
    if valor.is_nil() || valor.is_state() {
        return String::new();
    }
    if let Some(arr) = valor.as_array() {
        let concatenado = arr
            .values()
            .map(|item| celula_para_texto(&valor_liquid_para_json(item)))
            .collect::<Vec<_>>()
            .join("");
        return escapar_html_telegram(&concatenado);
    }
    let json = valor_liquid_para_json(valor);
    escapar_html_telegram(&celula_para_texto(&json))
}

#[derive(Clone, Default)]
pub(crate) struct FiltroSaidaCanal {
    pub(crate) canal: Canal,
}

impl FilterReflection for FiltroSaidaCanal {
    fn name(&self) -> &str {
        match self.canal {
            Canal::Obsidian => FILTRO_INTERNO_OBSIDIAN,
            Canal::Telegram => FILTRO_INTERNO_TELEGRAM,
        }
    }
    fn description(&self) -> &str {
        "Formatação interna de saída do motor por canal."
    }
    fn positional_parameters(&self) -> &'static [ParameterReflection] {
        POSICIONAIS_VAZIOS
    }
    fn keyword_parameters(&self) -> &'static [ParameterReflection] {
        KEYWORDS_VAZIOS
    }
}

impl ParseFilter for FiltroSaidaCanal {
    fn parse(&self, _arguments: FilterArguments<'_>) -> LiquidResult<Box<dyn Filter>> {
        Ok(Box::new(FiltroSaidaCanalExec { canal: self.canal }))
    }

    fn reflection(&self) -> &dyn FilterReflection {
        self
    }
}

#[derive(Debug)]
struct FiltroSaidaCanalExec {
    canal: Canal,
}

impl fmt::Display for FiltroSaidaCanalExec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.canal {
            Canal::Obsidian => FILTRO_INTERNO_OBSIDIAN,
            Canal::Telegram => FILTRO_INTERNO_TELEGRAM,
        })
    }
}

impl Filter for FiltroSaidaCanalExec {
    fn evaluate(&self, input: &dyn ValueView, _runtime: &dyn Runtime) -> LiquidResult<Value> {
        let texto = match self.canal {
            Canal::Obsidian => formatar_saida_obsidian(input),
            Canal::Telegram => formatar_saida_telegram(input),
        };
        Ok(Value::scalar(texto))
    }
}

// ---------------------------------------------------------------------------
// Controle de execução, filtros `size` (chars) / `raw` e bloco `for` permissivo
// ---------------------------------------------------------------------------

/// Código armazenado em `ControleExecucao::motivo_limite` quando um limite estoura.
pub(crate) const MOTIVO_LIMITE_RENDER: u8 = 1;
pub(crate) const MOTIVO_LIMITE_SAIDA: u8 = 2;

/// Registro compartilhado no `Runtime` para interromper laços em caso de timeout.
#[derive(Debug, Default, Clone)]
pub(crate) struct ControleExecucao {
    pub(crate) cancelado: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub(crate) limite_instante: Option<std::time::Instant>,
    pub(crate) motivo_limite: Option<std::sync::Arc<std::sync::atomic::AtomicU8>>,
}

impl ControleExecucao {
    pub(crate) fn deve_parar(&self) -> bool {
        if let Some(flag) = &self.cancelado {
            if flag.load(std::sync::atomic::Ordering::Relaxed) {
                return true;
            }
        }
        if let Some(deadline) = self.limite_instante {
            if std::time::Instant::now() > deadline {
                return true;
            }
        }
        false
    }

    pub(crate) fn registrar_limite_render(&self) {
        if let Some(motivo) = &self.motivo_limite {
            let _ = motivo.compare_exchange(
                0,
                MOTIVO_LIMITE_RENDER,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Relaxed,
            );
        }
    }
}

/// Filtro `size` que conta caracteres Unicode (`chars().count()`) em strings, como o JS.
#[derive(Clone, Default)]
pub(crate) struct FiltroSizeChars;

impl FilterReflection for FiltroSizeChars {
    fn name(&self) -> &str {
        "size"
    }
    fn description(&self) -> &str {
        "Retorna o tamanho em caracteres (string) ou elementos (array/objeto)."
    }
    fn positional_parameters(&self) -> &'static [ParameterReflection] {
        POSICIONAIS_VAZIOS
    }
    fn keyword_parameters(&self) -> &'static [ParameterReflection] {
        KEYWORDS_VAZIOS
    }
}

impl ParseFilter for FiltroSizeChars {
    fn parse(&self, mut arguments: FilterArguments<'_>) -> LiquidResult<Box<dyn Filter>> {
        if arguments.positional.next().is_some() || arguments.keyword.next().is_some() {
            return Err(LiquidError::with_msg(
                "O filtro `size` não aceita argumentos.",
            ));
        }
        Ok(Box::new(FiltroSizeCharsExec))
    }
    fn reflection(&self) -> &dyn FilterReflection {
        self
    }
}

#[derive(Debug, Default)]
struct FiltroSizeCharsExec;

impl fmt::Display for FiltroSizeCharsExec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("size")
    }
}

impl Filter for FiltroSizeCharsExec {
    fn evaluate(&self, input: &dyn ValueView, _runtime: &dyn Runtime) -> LiquidResult<Value> {
        if let Some(x) = input.as_scalar() {
            Ok(Value::scalar(x.to_kstr().chars().count() as i64))
        } else if let Some(x) = input.as_array() {
            Ok(Value::scalar(x.size()))
        } else if let Some(x) = input.as_object() {
            Ok(Value::scalar(x.size()))
        } else {
            Ok(Value::scalar(0i64))
        }
    }
}

/// Filtro `raw` compatível com o marcador de saída sem escape do LiquidJS.
#[derive(Clone, Default)]
pub(crate) struct FiltroRaw;

impl FilterReflection for FiltroRaw {
    fn name(&self) -> &str {
        "raw"
    }
    fn description(&self) -> &str {
        "Preserva a saída sem escape HTML adicional."
    }
    fn positional_parameters(&self) -> &'static [ParameterReflection] {
        POSICIONAIS_VAZIOS
    }
    fn keyword_parameters(&self) -> &'static [ParameterReflection] {
        KEYWORDS_VAZIOS
    }
}

impl ParseFilter for FiltroRaw {
    fn parse(&self, mut arguments: FilterArguments<'_>) -> LiquidResult<Box<dyn Filter>> {
        if arguments.positional.next().is_some() || arguments.keyword.next().is_some() {
            return Err(LiquidError::with_msg(
                "O filtro `raw` não aceita argumentos.",
            ));
        }
        Ok(Box::new(FiltroRawExec))
    }
    fn reflection(&self) -> &dyn FilterReflection {
        self
    }
}

#[derive(Debug, Default)]
struct FiltroRawExec;

impl fmt::Display for FiltroRawExec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("raw")
    }
}

impl Filter for FiltroRawExec {
    fn evaluate(&self, input: &dyn ValueView, _runtime: &dyn Runtime) -> LiquidResult<Value> {
        Ok(input.to_value())
    }
}

/// `StackFrame` permissivo que retorna `Nil` quando uma chave interna não existe em um objeto.
struct StackFramePermissivo<P, O> {
    inner: liquid_core::runtime::StackFrame<P, O>,
}

#[allow(deprecated)]
impl<P: Runtime, O: liquid_core::model::ObjectView> Runtime for StackFramePermissivo<P, O> {
    fn partials(&self) -> &dyn liquid_core::runtime::PartialStore {
        self.inner.partials()
    }
    fn name(&self) -> Option<liquid_core::model::KStringRef<'_>> {
        self.inner.name()
    }
    fn roots(&self) -> std::collections::BTreeSet<liquid_core::model::KStringCow<'_>> {
        self.inner.roots()
    }
    fn try_get(&self, path: &[ScalarCow<'_>]) -> Option<liquid_core::model::ValueCow<'_>> {
        self.inner.try_get(path)
    }
    fn get(&self, path: &[ScalarCow<'_>]) -> LiquidResult<liquid_core::model::ValueCow<'_>> {
        match self.inner.try_get(path) {
            Some(v) => Ok(v),
            None => Ok(liquid_core::model::ValueCow::Owned(Value::Nil)),
        }
    }
    fn set_global(&self, name: liquid_core::model::KString, val: Value) -> Option<Value> {
        self.inner.set_global(name, val)
    }
    fn set_index(&self, name: liquid_core::model::KString, val: Value) -> Option<Value> {
        self.inner.set_index(name, val)
    }
    fn get_index<'a>(&'a self, name: &str) -> Option<liquid_core::model::ValueCow<'a>> {
        self.inner.get_index(name)
    }
    fn registers(&self) -> &liquid_core::runtime::Registers {
        self.inner.registers()
    }
}

/// Bloco `for` que aceita strings como coleções unitárias e chaves ausentes sem erro.
#[derive(Copy, Clone, Debug, Default)]
pub(crate) struct BlocoForPermissivo;

impl BlockReflection for BlocoForPermissivo {
    fn start_tag(&self) -> &str {
        "for"
    }
    fn end_tag(&self) -> &str {
        "endfor"
    }
    fn description(&self) -> &str {
        "Itera sobre uma coleção com strictVariables falso."
    }
}

fn parse_attr_for(arguments: &mut TagTokenIter<'_>) -> LiquidResult<Expression> {
    arguments
        .expect_next("\":\" expected.")?
        .expect_str(":")
        .into_result_custom_msg("\":\" expected.")?;

    arguments
        .expect_next("Value expected.")?
        .expect_value()
        .into_result()
}

impl liquid_core::parser::ParseBlock for BlocoForPermissivo {
    fn parse(
        &self,
        mut arguments: TagTokenIter<'_>,
        mut tokens: TagBlock<'_, '_>,
        options: &Language,
    ) -> LiquidResult<Box<dyn Renderable>> {
        use liquid_core::parser::TryMatchToken;
        use liquid_lib::stdlib::RangeExpression;

        let var_name = arguments
            .expect_next("Identifier expected.")?
            .expect_identifier()
            .into_result()?;

        arguments
            .expect_next("\"in\" expected.")?
            .expect_str("in")
            .into_result_custom_msg("\"in\" expected.")?;

        let range = arguments.expect_next("Array or range expected.")?;
        let range = match range.expect_value() {
            TryMatchToken::Matches(array) => RangeExpression::Array(array),
            TryMatchToken::Fails(range) => match range.expect_range() {
                TryMatchToken::Matches((start, stop)) => RangeExpression::Counted(start, stop),
                TryMatchToken::Fails(range) => return range.raise_error().into_err(),
            },
        };

        let mut limit = None;
        let mut offset = None;
        let mut reversed = false;

        while let Some(token) = arguments.next() {
            match token.as_str() {
                "limit" => limit = Some(parse_attr_for(&mut arguments)?),
                "offset" => offset = Some(parse_attr_for(&mut arguments)?),
                "reversed" => reversed = true,
                _ => {
                    return token
                        .raise_custom_error("\"limit\", \"offset\" or \"reversed\" expected.")
                        .into_err();
                }
            }
        }
        arguments.expect_nothing()?;

        let mut item_elements = Vec::new();
        let mut else_block = None;

        while let Some(element) = tokens.next()? {
            match element {
                BlockElement::Tag(mut tag) => match tag.name() {
                    "else" => {
                        tag.tokens().expect_nothing()?;
                        else_block = Some(tokens.parse_all(options)?);
                        break;
                    }
                    _ => item_elements.push(tag.parse(&mut tokens, options)?),
                },
                element => item_elements.push(element.parse(&mut tokens, options)?),
            }
        }

        tokens.assert_empty();

        #[allow(deprecated)]
        let var_kstr = liquid_core::model::KString::from_ref(var_name);

        Ok(Box::new(ForPermissivoRender {
            var_name: var_kstr,
            range,
            item_template: liquid_core::runtime::Template::new(item_elements),
            else_template: else_block.map(liquid_core::runtime::Template::new),
            limit,
            offset,
            reversed,
        }))
    }

    fn reflection(&self) -> &dyn BlockReflection {
        self
    }
}

#[allow(deprecated)]
#[derive(Debug)]
struct ForPermissivoRender {
    var_name: liquid_core::model::KString,
    range: liquid_lib::stdlib::RangeExpression,
    item_template: liquid_core::runtime::Template,
    else_template: Option<liquid_core::runtime::Template>,
    limit: Option<Expression>,
    offset: Option<Expression>,
    reversed: bool,
}

fn eval_attr_for(attr: &Option<Expression>, runtime: &dyn Runtime) -> LiquidResult<Option<usize>> {
    match attr {
        Some(expr) => {
            let val = expr.evaluate(runtime)?;
            if val.is_nil() || val.is_state() {
                return Ok(None);
            }
            let num = val
                .as_scalar()
                .and_then(|s| s.to_integer())
                .ok_or_else(|| LiquidError::with_msg("whole number expected"))?;
            Ok(Some(num.max(0) as usize))
        }
        None => Ok(None),
    }
}

#[derive(Debug, Clone)]
struct ObjetoForloop<'p> {
    length: Value,
    parentloop: Option<&'p dyn ValueView>,
    index0: Value,
    index: Value,
    rindex0: Value,
    rindex: Value,
    first: Value,
    last: Value,
}

impl<'p> ObjetoForloop<'p> {
    fn novo(i: usize, len: usize, parentloop: Option<&'p dyn ValueView>) -> Self {
        let idx = i as i64;
        let total = len as i64;
        Self {
            length: Value::scalar(total),
            parentloop,
            index0: Value::scalar(idx),
            index: Value::scalar(idx + 1),
            rindex0: Value::scalar(total - idx - 1),
            rindex: Value::scalar(total - idx),
            first: Value::scalar(idx == 0),
            last: Value::scalar(idx == total - 1),
        }
    }

    #[allow(deprecated)]
    fn para_objeto(&self) -> liquid_core::model::Object {
        use liquid_core::model::{KString, Object};
        let mut obj = Object::new();
        obj.insert(KString::from_static("length"), self.length.clone());
        if let Some(parent) = self.parentloop {
            obj.insert(KString::from_static("parentloop"), parent.to_value());
        }
        obj.insert(KString::from_static("index0"), self.index0.clone());
        obj.insert(KString::from_static("index"), self.index.clone());
        obj.insert(KString::from_static("rindex0"), self.rindex0.clone());
        obj.insert(KString::from_static("rindex"), self.rindex.clone());
        obj.insert(KString::from_static("first"), self.first.clone());
        obj.insert(KString::from_static("last"), self.last.clone());
        obj
    }
}

#[derive(Debug)]
struct TextoSimples(String);

impl fmt::Display for TextoSimples {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[allow(deprecated)]
impl<'p> ValueView for ObjetoForloop<'p> {
    fn as_debug(&self) -> &dyn fmt::Debug {
        self
    }

    fn render(&self) -> liquid_core::model::DisplayCow<'_> {
        let s = Value::Object(self.para_objeto()).render().to_string();
        liquid_core::model::DisplayCow::Owned(Box::new(TextoSimples(s)))
    }

    fn source(&self) -> liquid_core::model::DisplayCow<'_> {
        let s = Value::Object(self.para_objeto()).source().to_string();
        liquid_core::model::DisplayCow::Owned(Box::new(TextoSimples(s)))
    }

    fn type_name(&self) -> &'static str {
        "object"
    }

    fn query_state(&self, state: liquid_core::model::State) -> bool {
        matches!(state, liquid_core::model::State::Truthy)
    }

    fn to_kstr(&self) -> liquid_core::model::KStringCow<'_> {
        let s = Value::Object(self.para_objeto()).render().to_string();
        liquid_core::model::KStringCow::from_string(s)
    }

    fn to_value(&self) -> Value {
        Value::Object(self.para_objeto())
    }

    fn as_object(&self) -> Option<&dyn liquid_core::model::ObjectView> {
        Some(self)
    }
}

#[allow(deprecated)]
impl<'p> liquid_core::model::ObjectView for ObjetoForloop<'p> {
    fn as_value(&self) -> &dyn ValueView {
        self
    }

    fn size(&self) -> i64 {
        if self.parentloop.is_some() {
            8
        } else {
            7
        }
    }

    fn keys<'k>(&'k self) -> Box<dyn Iterator<Item = liquid_core::model::KStringCow<'k>> + 'k> {
        use liquid_core::model::KStringCow;
        let mut chs = vec![KStringCow::from_static("length")];
        if self.parentloop.is_some() {
            chs.push(KStringCow::from_static("parentloop"));
        }
        chs.extend([
            KStringCow::from_static("index0"),
            KStringCow::from_static("index"),
            KStringCow::from_static("rindex0"),
            KStringCow::from_static("rindex"),
            KStringCow::from_static("first"),
            KStringCow::from_static("last"),
        ]);
        Box::new(chs.into_iter())
    }

    fn values<'k>(&'k self) -> Box<dyn Iterator<Item = &'k dyn ValueView> + 'k> {
        let mut vals: Vec<&'k dyn ValueView> = vec![self.length.as_view()];
        if let Some(parent) = self.parentloop {
            vals.push(parent);
        }
        vals.extend([
            self.index0.as_view(),
            self.index.as_view(),
            self.rindex0.as_view(),
            self.rindex.as_view(),
            self.first.as_view(),
            self.last.as_view(),
        ]);
        Box::new(vals.into_iter())
    }

    fn iter<'k>(
        &'k self,
    ) -> Box<dyn Iterator<Item = (liquid_core::model::KStringCow<'k>, &'k dyn ValueView)> + 'k>
    {
        use liquid_core::model::KStringCow;
        let mut pairs: Vec<(KStringCow<'k>, &'k dyn ValueView)> =
            vec![(KStringCow::from_static("length"), self.length.as_view())];
        if let Some(parent) = self.parentloop {
            pairs.push((KStringCow::from_static("parentloop"), parent));
        }
        pairs.extend([
            (KStringCow::from_static("index0"), self.index0.as_view()),
            (KStringCow::from_static("index"), self.index.as_view()),
            (KStringCow::from_static("rindex0"), self.rindex0.as_view()),
            (KStringCow::from_static("rindex"), self.rindex.as_view()),
            (KStringCow::from_static("first"), self.first.as_view()),
            (KStringCow::from_static("last"), self.last.as_view()),
        ]);
        Box::new(pairs.into_iter())
    }

    fn contains_key(&self, index: &str) -> bool {
        match index {
            "length" | "index0" | "index" | "rindex0" | "rindex" | "first" | "last" => true,
            "parentloop" => self.parentloop.is_some(),
            _ => false,
        }
    }

    fn get<'s>(&'s self, index: &str) -> Option<&'s dyn ValueView> {
        match index {
            "length" => Some(self.length.as_view()),
            "parentloop" => self.parentloop,
            "index0" => Some(self.index0.as_view()),
            "index" => Some(self.index.as_view()),
            "rindex0" => Some(self.rindex0.as_view()),
            "rindex" => Some(self.rindex.as_view()),
            "first" => Some(self.first.as_view()),
            "last" => Some(self.last.as_view()),
            _ => None,
        }
    }
}

#[allow(deprecated)]
impl Renderable for ForPermissivoRender {
    fn render_to(&self, writer: &mut dyn Write, runtime: &dyn Runtime) -> LiquidResult<()> {
        use liquid_core::runtime::{Interrupt, InterruptRegister, StackFrame};
        use liquid_lib::stdlib::RangeExpression;

        let offset = eval_attr_for(&self.offset, runtime)?.unwrap_or(0);
        let limit = eval_attr_for(&self.limit, runtime)?;
        let controle = runtime.registers().get_mut::<ControleExecucao>().clone();
        let parentloop = runtime.try_get(&[ScalarCow::new("forloop")]);
        let parentloop_ref = parentloop.as_ref().map(|v| v.as_view());

        let executar_item = |i: usize,
                             len: usize,
                             item: &dyn ValueView,
                             writer: &mut dyn Write|
         -> LiquidResult<bool> {
            if controle.deve_parar() {
                controle.registrar_limite_render();
                return Err(LiquidError::with_msg("render limit exceeded"));
            }
            let forloop = ObjetoForloop::novo(i, len, parentloop_ref);
            let mut root = std::collections::HashMap::<
                liquid_core::model::KStringRef<'_>,
                &dyn ValueView,
            >::new();
            root.insert("forloop".into(), &forloop);
            root.insert(self.var_name.as_ref(), item);

            let scope = StackFramePermissivo {
                inner: StackFrame::new(runtime, &root),
            };
            self.item_template
                .render_to(writer, &scope)
                .context_key("index")
                .value_with(|| format!("{}", i + 1).into())?;

            let current_interrupt = scope.registers().get_mut::<InterruptRegister>().reset();
            Ok(matches!(current_interrupt, Some(Interrupt::Break)))
        };

        match &self.range {
            RangeExpression::Counted(start, stop) => {
                let s = start
                    .evaluate(runtime)?
                    .as_scalar()
                    .and_then(|v| v.to_integer())
                    .unwrap_or(0);
                let e = stop
                    .evaluate(runtime)?
                    .as_scalar()
                    .and_then(|v| v.to_integer())
                    .unwrap_or(0);
                if s > e {
                    if let Some(else_tpl) = &self.else_template {
                        else_tpl.render_to(writer, runtime)?;
                    }
                    return Ok(());
                }
                let total = (e as i128 - s as i128 + 1).max(0) as usize;
                let skip = offset.min(total);
                let restante = total - skip;
                let pegar = limit.map(|l| l.min(restante)).unwrap_or(restante);
                if pegar == 0 {
                    if let Some(else_tpl) = &self.else_template {
                        else_tpl.render_to(writer, runtime)?;
                    }
                    return Ok(());
                }
                let ini = s as i128 + skip as i128;
                let fim = ini + pegar as i128 - 1;
                for idx in 0..pegar {
                    let valor_num = if self.reversed {
                        (fim - idx as i128) as i64
                    } else {
                        (ini + idx as i128) as i64
                    };
                    let val = Value::scalar(valor_num);
                    if executar_item(idx, pegar, val.as_view(), writer)? {
                        break;
                    }
                }
            }
            RangeExpression::Array(expr) => {
                let val = expr.evaluate(runtime)?;
                // Mantém `val` vivo para emprestar itens do array preservando a ordem das chaves JSON.
                enum ItemFor<'a> {
                    Emprestado(&'a dyn ValueView),
                    Proprio(Value),
                }
                impl ItemFor<'_> {
                    fn as_view(&self) -> &dyn ValueView {
                        match self {
                            ItemFor::Emprestado(v) => *v,
                            ItemFor::Proprio(v) => v.as_view(),
                        }
                    }
                }

                let mut itens: Vec<ItemFor<'_>> = if let Some(arr) = val.as_array() {
                    arr.values().map(ItemFor::Emprestado).collect()
                } else if let Some(obj) = val.as_object() {
                    obj.iter()
                        .map(|(k, v)| {
                            ItemFor::Proprio(Value::Array(vec![
                                Value::scalar(k.into_owned()),
                                v.to_value(),
                            ]))
                        })
                        .collect()
                } else if let Some(escalar) = val.as_scalar() {
                    let s = escalar.to_kstr();
                    if s.is_empty() {
                        Vec::new()
                    } else {
                        vec![ItemFor::Proprio(Value::scalar(s.into_owned()))]
                    }
                } else {
                    Vec::new()
                };

                let skip = offset.min(itens.len());
                let restante = itens.len() - skip;
                let pegar = limit.map(|l| l.min(restante)).unwrap_or(restante);
                itens.drain(0..skip);
                itens.truncate(pegar);
                if self.reversed {
                    itens.reverse();
                }

                if itens.is_empty() {
                    if let Some(else_tpl) = &self.else_template {
                        else_tpl.render_to(writer, runtime)?;
                    }
                    return Ok(());
                }

                let len = itens.len();
                for (i, item) in itens.iter().enumerate() {
                    if executar_item(i, len, item.as_view(), writer)? {
                        break;
                    }
                }
            }
        }
        Ok(())
    }
}
