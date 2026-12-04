//! Formatação determinística de tabelas (Markdown e Telegram) e valores especiais (`imagem` / `html`).

use std::fmt;
use std::sync::OnceLock;

use liquid_core::model::Object;
use liquid_core::{Value, ValueView};
use regex::Regex;
use serde_json::{Map, Value as Json};
use thiserror::Error;

/// Nome do campo JSON usado para identificar valores especiais montados pelo motor.
pub const CAMPO_MARCADOR: &str = "__aie";
/// Valor de [`CAMPO_MARCADOR`] para objetos que representam uma imagem resolvida (`ImageValue`).
pub const MARCADOR_IMAGEM: &str = "imagem";
/// Valor de [`CAMPO_MARCADOR`] para objetos que representam HTML seguro (`SafeHtml`).
pub const MARCADOR_HTML_SEGURO: &str = "html";

const LARGURA_MINIMA_COLUNA: usize = 3;

/// Valor de imagem resolvido no fluxo do plugin (`ImageValue` no TS).
///
/// Representado no contexto JSON com marcador para a etapa de criação de notas e os filtros
/// preservarem `vaultPath` e `linkText`:
/// `{"__aie":"imagem","vaultPath":"...","linkText":"..."}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValorImagem {
    pub caminho_cofre: String,
    pub texto_link: String,
}

impl ValorImagem {
    /// Cria um novo valor de imagem a partir do caminho relativo ao cofre e do texto do link.
    pub fn novo(caminho_cofre: impl Into<String>, texto_link: impl Into<String>) -> Self {
        Self {
            caminho_cofre: caminho_cofre.into(),
            texto_link: texto_link.into(),
        }
    }

    /// Converte o valor para a representação JSON com marcador reconhecida pelo motor e filtros.
    pub fn para_json(&self) -> Json {
        criar_json_imagem(&self.caminho_cofre, &self.texto_link)
    }
}

impl fmt::Display for ValorImagem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "![[{}]]", self.texto_link)
    }
}

/// HTML montado pelo próprio motor e isento do escape automático no canal Telegram (`SafeHtml` no TS).
///
/// Representado em JSON/Liquid como `{"__aie":"html","html":"..."}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HtmlSeguro {
    pub html: String,
}

impl HtmlSeguro {
    /// Cria um marcador de HTML seguro.
    pub fn novo(html: impl Into<String>) -> Self {
        Self { html: html.into() }
    }

    /// Converte para objeto JSON com marcador.
    pub fn para_json(&self) -> Json {
        criar_json_html_seguro(&self.html)
    }

    /// Converte para [`liquid_core::Value`] com marcador.
    pub fn para_liquid(&self) -> Value {
        html_seguro_para_liquid(&self.html)
    }
}

/// Constrói o objeto JSON marcador de `ImageValue`.
pub fn criar_json_imagem(caminho_cofre: &str, texto_link: &str) -> Json {
    let mut mapa = Map::new();
    mapa.insert(
        CAMPO_MARCADOR.to_string(),
        Json::String(MARCADOR_IMAGEM.to_string()),
    );
    mapa.insert(
        "vaultPath".to_string(),
        Json::String(caminho_cofre.to_string()),
    );
    mapa.insert("linkText".to_string(), Json::String(texto_link.to_string()));
    Json::Object(mapa)
}

/// Constrói o objeto JSON marcador de `SafeHtml`.
pub fn criar_json_html_seguro(html: &str) -> Json {
    let mut mapa = Map::new();
    mapa.insert(
        CAMPO_MARCADOR.to_string(),
        Json::String(MARCADOR_HTML_SEGURO.to_string()),
    );
    mapa.insert("html".to_string(), Json::String(html.to_string()));
    Json::Object(mapa)
}

/// Constrói o objeto [`Value`] do Liquid com marcador de `SafeHtml`.
pub fn html_seguro_para_liquid(html: &str) -> Value {
    let mut obj = Object::new();
    obj.insert(CAMPO_MARCADOR.into(), Value::scalar(MARCADOR_HTML_SEGURO));
    obj.insert("html".into(), Value::scalar(html.to_string()));
    Value::Object(obj)
}

/// Extrai [`ValorImagem`] se o JSON possuir o marcador de imagem.
pub fn ler_imagem_json(valor: &Json) -> Option<ValorImagem> {
    let obj = valor.as_object()?;
    if obj.get(CAMPO_MARCADOR)?.as_str()? != MARCADOR_IMAGEM {
        return None;
    }
    let caminho_cofre = obj.get("vaultPath")?.as_str()?.to_string();
    let texto_link = obj.get("linkText")?.as_str()?.to_string();
    Some(ValorImagem {
        caminho_cofre,
        texto_link,
    })
}

/// Extrai [`HtmlSeguro`] se o JSON possuir o marcador de HTML seguro.
pub fn ler_html_seguro_json(valor: &Json) -> Option<HtmlSeguro> {
    let obj = valor.as_object()?;
    if obj.get(CAMPO_MARCADOR)?.as_str()? != MARCADOR_HTML_SEGURO {
        return None;
    }
    let html = obj.get("html")?.as_str()?.to_string();
    Some(HtmlSeguro { html })
}

/// Extrai [`ValorImagem`] de um [`ValueView`] do Liquid quando marcado como imagem.
pub fn ler_imagem_liquid(valor: &dyn ValueView) -> Option<ValorImagem> {
    let obj = valor.as_object()?;
    let marcador = obj.get(CAMPO_MARCADOR)?.as_scalar()?;
    if marcador.to_kstr() != MARCADOR_IMAGEM {
        return None;
    }
    let caminho_cofre = obj
        .get("vaultPath")
        .and_then(|v| v.as_scalar())
        .map(|s| s.to_kstr().into_string())
        .unwrap_or_default();
    let texto_link = obj
        .get("linkText")
        .and_then(|v| v.as_scalar())
        .map(|s| s.to_kstr().into_string())
        .unwrap_or_default();
    Some(ValorImagem {
        caminho_cofre,
        texto_link,
    })
}

/// Extrai [`HtmlSeguro`] de um [`ValueView`] do Liquid quando marcado como HTML seguro.
pub fn ler_html_seguro_liquid(valor: &dyn ValueView) -> Option<HtmlSeguro> {
    let obj = valor.as_object()?;
    let marcador = obj.get(CAMPO_MARCADOR)?.as_scalar()?;
    if marcador.to_kstr() != MARCADOR_HTML_SEGURO {
        return None;
    }
    let html = obj.get("html")?.as_scalar()?.to_kstr().into_string();
    Some(HtmlSeguro { html })
}

/// Converte um [`ValueView`] do Liquid para [`serde_json::Value`], preservando tipos e ordem de chaves.
pub fn valor_liquid_para_json(valor: &dyn ValueView) -> Json {
    if valor.is_nil() || valor.is_state() {
        return Json::Null;
    }
    if let Some(arr) = valor.as_array() {
        return Json::Array(arr.values().map(valor_liquid_para_json).collect());
    }
    if let Some(obj) = valor.as_object() {
        let mut mapa = Map::new();
        for (k, v) in obj.iter() {
            mapa.insert(k.into_owned().into_string(), valor_liquid_para_json(v));
        }
        return Json::Object(mapa);
    }
    if let Some(escalar) = valor.as_scalar() {
        // Evita coerção de strings numéricas ("42" -> 42) observando o tipo original do Scalar.
        return match valor.type_name() {
            "whole number" => escalar
                .to_integer()
                .map(|i| Json::Number(i.into()))
                .unwrap_or(Json::Null),
            "fractional number" => escalar
                .to_float()
                .and_then(serde_json::Number::from_f64)
                .map(Json::Number)
                .unwrap_or(Json::Null),
            "boolean" => escalar.to_bool().map(Json::Bool).unwrap_or(Json::Null),
            _ => Json::String(escalar.to_kstr().into_string()),
        };
    }
    Json::Null
}

/// Erro ao interpretar um valor como tabela (`TableError` no TS).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct ErroTabela(pub String);

/// Opções para normalização e formatação de tabela (`TableOptions` no TS).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpcoesTabela {
    /// Ordem de colunas declarada pelo molde.
    pub colunas: Vec<String>,
}

/// Matriz normalizada de cabeçalhos e linhas (`TableMatrix` no TS).
#[derive(Debug, Clone, PartialEq)]
pub struct MatrizTabela {
    pub cabecalhos: Vec<String>,
    pub linhas: Vec<Vec<Json>>,
}

/// Texto de uma célula antes do escape; `null` viram vazio e números imitam `String(n)` do JS.
pub fn celula_para_texto(valor: &Json) -> String {
    match valor {
        Json::Null => String::new(),
        Json::String(s) => s.clone(),
        Json::Bool(b) => b.to_string(),
        Json::Number(n) => numero_para_texto_js(n),
        Json::Array(_) | Json::Object(_) => serde_json::to_string(valor).unwrap_or_default(),
    }
}

pub(crate) fn numero_para_texto_js(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        return i.to_string();
    }
    if let Some(u) = n.as_u64() {
        return u.to_string();
    }
    if let Some(f) = n.as_f64() {
        if f.is_finite() && f.fract() == 0.0 && f.abs() < 9_007_199_254_740_991.0 {
            return (f as i64).to_string();
        }
        return f.to_string();
    }
    n.to_string()
}

fn escapar_texto_celula(texto: &str) -> String {
    texto
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "<br>")
        .replace('|', "\\|")
}

/// Escapa uma célula para tabela Markdown: quebras de linha viram `<br>` e `|` vira `\|`.
pub fn escapar_celula(valor: &Json) -> String {
    escapar_texto_celula(&celula_para_texto(valor))
}

fn zero_width_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[\p{Cc}\p{Cf}\p{M}]$").expect("regex Unicode válido"))
}

fn eh_caractere_largo(cp: u32) -> bool {
    (0x1100..=0x115F).contains(&cp)
        || cp == 0x2329
        || cp == 0x232A
        || (0x2E80..=0x303E).contains(&cp)
        || (0x3041..=0x33FF).contains(&cp)
        || (0x3400..=0x4DBF).contains(&cp)
        || (0x4E00..=0xA4CF).contains(&cp)
        || (0xA960..=0xA97F).contains(&cp)
        || (0xAC00..=0xD7A3).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
        || (0xFE30..=0xFE6F).contains(&cp)
        || (0xFF00..=0xFF60).contains(&cp)
        || (0xFFE0..=0xFFE6).contains(&cp)
        || (0x1F300..=0x1F64F).contains(&cp)
        || (0x1F680..=0x1F6FF).contains(&cp)
        || (0x1F900..=0x1F9FF).contains(&cp)
        || (0x20000..=0x3FFFD).contains(&cp)
}

/// Largura de exibição em colunas de terminal: marcas combinantes/controle contam 0,
/// ASCII e acentuados contam 1, e CJK/emoji contam 2.
pub fn largura_exibicao(texto: &str) -> usize {
    let re = zero_width_regex();
    let mut buf = [0u8; 4];
    let mut largura = 0usize;
    for ch in texto.chars() {
        let slice = ch.encode_utf8(&mut buf);
        if re.is_match(slice) {
            continue;
        }
        largura += if eh_caractere_largo(ch as u32) { 2 } else { 1 };
    }
    largura
}

/// Preenche com espaços à direita até alcançar a largura de exibição informada.
pub fn preencher_largura(texto: &str, largura: usize) -> String {
    let atual = largura_exibicao(texto);
    if largura > atual {
        let mut out = String::with_capacity(texto.len() + (largura - atual));
        out.push_str(texto);
        for _ in 0..(largura - atual) {
            out.push(' ');
        }
        out
    } else {
        texto.to_string()
    }
}

fn cabecalho_generico(indice: usize) -> String {
    format!("Column {}", indice + 1)
}

fn texto_cabecalho(valor: &Json, indice: usize) -> String {
    let texto = celula_para_texto(valor).trim().to_string();
    if texto.is_empty() {
        cabecalho_generico(indice)
    } else {
        texto
    }
}

fn descrever_tipo_js(valor: &Json) -> &'static str {
    match valor {
        Json::Null => "null",
        Json::Bool(_) => "boolean",
        Json::Number(_) => "number",
        Json::String(_) => "string",
        Json::Array(_) => "an array",
        Json::Object(_) => "object",
    }
}

fn matriz_a_partir_de_linhas(cabecalhos: Vec<String>, linhas: Vec<Vec<Json>>) -> MatrizTabela {
    let largura = linhas
        .iter()
        .map(Vec::len)
        .fold(cabecalhos.len(), usize::max);
    let mut cabecalhos_completos = cabecalhos;
    for i in cabecalhos_completos.len()..largura {
        cabecalhos_completos.push(cabecalho_generico(i));
    }
    let linhas_completas = linhas
        .into_iter()
        .map(|mut linha| {
            while linha.len() < largura {
                linha.push(Json::String(String::new()));
            }
            linha
        })
        .collect();
    MatrizTabela {
        cabecalhos: cabecalhos_completos,
        linhas: linhas_completas,
    }
}

fn linhas_a_partir_de_objetos(
    cabecalhos: &[String],
    linhas_brutas: &[Json],
) -> Result<Vec<Vec<Json>>, ErroTabela> {
    linhas_brutas
        .iter()
        .enumerate()
        .map(|(indice, linha)| match linha {
            Json::Array(arr) => Ok(arr.clone()),
            Json::Object(obj) => Ok(cabecalhos
                .iter()
                .map(|h| obj.get(h).cloned().unwrap_or(Json::Null))
                .collect()),
            outro => Err(ErroTabela(format!(
                "Row {} must be an array or an object, got {}.",
                indice + 1,
                descrever_tipo_js(outro)
            ))),
        })
        .collect()
}

/// Normaliza `{ headers, rows }`, listas de objetos ou listas de arrays em [`MatrizTabela`].
pub fn normalizar_tabela(
    entrada: &Json,
    opcoes: &OpcoesTabela,
) -> Result<MatrizTabela, ErroTabela> {
    let declaradas = &opcoes.colunas;

    if let Some(arr) = entrada.as_array() {
        if arr.is_empty() {
            return Ok(MatrizTabela {
                cabecalhos: declaradas.clone(),
                linhas: Vec::new(),
            });
        }
        if arr.iter().all(Json::is_object) {
            let mut cabecalhos = declaradas.clone();
            for linha in arr {
                if let Some(obj) = linha.as_object() {
                    for chave in obj.keys() {
                        if !cabecalhos.contains(chave) {
                            cabecalhos.push(chave.clone());
                        }
                    }
                }
            }
            let linhas = arr
                .iter()
                .map(|linha| {
                    let obj = linha.as_object().expect("verificado como objeto");
                    cabecalhos
                        .iter()
                        .map(|h| obj.get(h).cloned().unwrap_or(Json::Null))
                        .collect()
                })
                .collect();
            return Ok(MatrizTabela { cabecalhos, linhas });
        }
        if !declaradas.is_empty() && arr.iter().all(Json::is_array) {
            let matriz = arr
                .iter()
                .map(|r| r.as_array().cloned().expect("verificado como array"))
                .collect();
            return Ok(matriz_a_partir_de_linhas(declaradas.clone(), matriz));
        }
        return Err(ErroTabela(
            "A table must be { headers, rows } or a list of objects (one object per row, one key per column)."
                .to_string(),
        ));
    }

    if let Some(obj) = entrada.as_object() {
        let bruto_linhas = obj.get("rows");
        if let Some(v) = bruto_linhas {
            if !v.is_array() {
                return Err(ErroTabela(format!(
                    "\"rows\" must be an array, got {}.",
                    descrever_tipo_js(v)
                )));
            }
        }
        let bruto_cabecalhos = obj.get("headers");
        if let Some(v) = bruto_cabecalhos {
            if !v.is_array() {
                return Err(ErroTabela(format!(
                    "\"headers\" must be an array, got {}.",
                    descrever_tipo_js(v)
                )));
            }
        }
        if bruto_linhas.is_none() && bruto_cabecalhos.is_none() {
            return Err(ErroTabela(
                "A table must have \"headers\" and \"rows\".".to_string(),
            ));
        }

        let mut cabecalhos: Vec<String> = bruto_cabecalhos
            .and_then(Json::as_array)
            .map(|h| {
                h.iter()
                    .enumerate()
                    .map(|(i, v)| texto_cabecalho(v, i))
                    .collect()
            })
            .unwrap_or_default();

        if cabecalhos.is_empty() {
            cabecalhos = declaradas.clone();
        }
        let linhas_slice = bruto_linhas
            .and_then(Json::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        if cabecalhos.is_empty()
            && !linhas_slice.is_empty()
            && linhas_slice.iter().all(Json::is_object)
        {
            for linha in linhas_slice {
                if let Some(linha_obj) = linha.as_object() {
                    for chave in linha_obj.keys() {
                        if !cabecalhos.contains(chave) {
                            cabecalhos.push(chave.clone());
                        }
                    }
                }
            }
        }

        let linhas = linhas_a_partir_de_objetos(&cabecalhos, linhas_slice)?;
        return Ok(matriz_a_partir_de_linhas(cabecalhos, linhas));
    }

    Err(ErroTabela(format!(
        "A table must be {{ headers, rows }} or a list of objects, got {}.",
        descrever_tipo_js(entrada)
    )))
}

fn linha_markdown(celulas: &[String], larguras: &[usize]) -> String {
    let corpo = celulas
        .iter()
        .enumerate()
        .map(|(i, celula)| preencher_largura(celula, larguras.get(i).copied().unwrap_or(0)))
        .collect::<Vec<_>>()
        .join(" | ");
    format!("| {corpo} |")
}

/// Renderiza uma [`MatrizTabela`] em Markdown alinhado (`| :--- |`).
pub fn renderizar_tabela_markdown(matriz: &MatrizTabela) -> String {
    let cabecalhos: Vec<String> = matriz
        .cabecalhos
        .iter()
        .map(|h| escapar_texto_celula(h))
        .collect();
    if cabecalhos.is_empty() {
        return String::new();
    }
    let linhas: Vec<Vec<String>> = matriz
        .linhas
        .iter()
        .map(|linha| {
            (0..cabecalhos.len())
                .map(|i| linha.get(i).map(escapar_celula).unwrap_or_default())
                .collect()
        })
        .collect();

    let larguras: Vec<usize> = cabecalhos
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let max_linha = linhas
                .iter()
                .map(|r| r.get(i).map(|s| largura_exibicao(s)).unwrap_or(0))
                .max()
                .unwrap_or(0);
            LARGURA_MINIMA_COLUNA
                .max(largura_exibicao(h))
                .max(max_linha)
        })
        .collect();

    let separador_corpo = larguras
        .iter()
        .map(|&w| format!(":{}", "-".repeat(w.saturating_sub(1))))
        .collect::<Vec<_>>()
        .join(" | ");
    let separador = format!("| {separador_corpo} |");

    let mut saida = Vec::with_capacity(2 + linhas.len());
    saida.push(linha_markdown(&cabecalhos, &larguras));
    saida.push(separador);
    for linha in &linhas {
        saida.push(linha_markdown(linha, &larguras));
    }
    saida.join("\n")
}

/// Normaliza a entrada e renderiza como tabela Markdown alinhada.
pub fn formatar_tabela_markdown(
    entrada: &Json,
    opcoes: &OpcoesTabela,
) -> Result<String, ErroTabela> {
    let matriz = normalizar_tabela(entrada, opcoes)?;
    Ok(renderizar_tabela_markdown(&matriz))
}

/// Escapa `&`, `<` e `>` para HTML aceito pelo Telegram.
pub fn escapar_html_telegram(texto: &str) -> String {
    let mut out = String::with_capacity(texto.len());
    for ch in texto.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn achatar_texto_telegram(texto: &str) -> String {
    texto
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', " ")
}

fn celula_plana_telegram(valor: &Json) -> String {
    achatar_texto_telegram(&celula_para_texto(valor))
}

/// Renderiza uma [`MatrizTabela`] como bloco monoespaçado `<pre>...</pre>` escapado para Telegram.
pub fn renderizar_tabela_telegram(matriz: &MatrizTabela) -> String {
    let cabecalhos: Vec<String> = matriz
        .cabecalhos
        .iter()
        .map(|h| achatar_texto_telegram(h))
        .collect();
    if cabecalhos.is_empty() {
        return String::new();
    }
    let linhas: Vec<Vec<String>> = matriz
        .linhas
        .iter()
        .map(|linha| {
            (0..cabecalhos.len())
                .map(|i| linha.get(i).map(celula_plana_telegram).unwrap_or_default())
                .collect()
        })
        .collect();

    let larguras: Vec<usize> = cabecalhos
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let max_linha = linhas
                .iter()
                .map(|r| r.get(i).map(|s| largura_exibicao(s)).unwrap_or(0))
                .max()
                .unwrap_or(0);
            1usize.max(largura_exibicao(h)).max(max_linha)
        })
        .collect();

    let montar_linha = |celulas: &[String]| -> String {
        celulas
            .iter()
            .enumerate()
            .map(|(i, celula)| preencher_largura(celula, larguras.get(i).copied().unwrap_or(0)))
            .collect::<Vec<_>>()
            .join(" | ")
            .trim_end()
            .to_string()
    };

    let separador = larguras
        .iter()
        .map(|&w| "-".repeat(w))
        .collect::<Vec<_>>()
        .join(" | ");

    let mut bloco = Vec::with_capacity(2 + linhas.len());
    bloco.push(montar_linha(&cabecalhos));
    bloco.push(separador);
    for linha in &linhas {
        bloco.push(montar_linha(linha));
    }
    format!("<pre>{}</pre>", escapar_html_telegram(&bloco.join("\n")))
}

/// Normaliza a entrada e renderiza como bloco `<pre>...</pre>` para Telegram.
pub fn formatar_tabela_telegram(
    entrada: &Json,
    opcoes: &OpcoesTabela,
) -> Result<String, ErroTabela> {
    let matriz = normalizar_tabela(entrada, opcoes)?;
    Ok(renderizar_tabela_telegram(&matriz))
}
