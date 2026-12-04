//! Validação e normalização dos dados de entrada (`field-data.ts`) e proteção de caminhos do cofre (`path-guard.ts`).

use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

use chrono::{DateTime, Local};
use regex::Regex;
use serde_json::{Map, Value as Json};

use crate::analise::formatar_numero_js;
use crate::filtros::formatar_valor_data;
use crate::tabela::{normalizar_tabela, OpcoesTabela};
use crate::tipos::{ErroDeUsuario, EspecDeCampo, TipoDeCampo};

const CHAVES_PROIBIDAS: [&str; 3] = ["__proto__", "constructor", "prototype"];

fn regex_reservado_windows() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^(con|prn|aux|nul|com[1-9]|lpt[1-9])(\..*)?$")
            .expect("regex reservado windows")
    })
}

/// Hook usado por [`OpcoesDeDados`] para validar um campo `image` antes da escrita.
pub type VerificadorDeImagem = Arc<dyn Fn(&Json) -> Option<String> + Send + Sync>;

/// Opções para [`validar_dados`] (`DataCheckOptions` no TS).
#[derive(Clone)]
pub struct OpcoesDeDados {
    /// Relógio usado ao validar valores de data como `"now"` ou `""`.
    pub agora: Arc<dyn Fn() -> DateTime<Local> + Send + Sync>,
    /// Hook opcional (usado na etapa 10 pelo serviço de anexos) para validar entradas de imagem.
    pub verificar_imagem: Option<VerificadorDeImagem>,
}

impl Default for OpcoesDeDados {
    fn default() -> Self {
        Self {
            agora: Arc::new(Local::now),
            verificar_imagem: None,
        }
    }
}

/// Resultado de [`validar_dados`] (`DataCheck` no TS).
#[derive(Debug, Clone, PartialEq)]
pub struct ResultadoDeDados {
    pub dados: Map<String, Json>,
    pub erros: Vec<String>,
    pub avisos: Vec<String>,
}

fn descrever(valor: &Json) -> &'static str {
    match valor {
        Json::Null => "null",
        Json::Array(_) => "a list",
        Json::Object(_) => "an object",
        Json::String(_) => "a string",
        Json::Number(_) => "a number",
        Json::Bool(_) => "a boolean",
    }
}

fn eh_ausente(spec: &EspecDeCampo, valor: Option<&Json>) -> bool {
    let Some(v) = valor else {
        return true;
    };
    if v.is_null() {
        return true;
    }
    matches!(
        spec.tipo,
        TipoDeCampo::String | TipoDeCampo::Date | TipoDeCampo::Image
    ) && v.as_str() == Some("")
}

fn numero_json_finito(num: f64) -> Option<Json> {
    if !num.is_finite() {
        return None;
    }
    if num == 0.0 {
        return Some(Json::Number(0.into()));
    }
    if num.fract() == 0.0 && num.abs() <= 9_007_199_254_740_991.0 {
        return Some(Json::Number((num as i64).into()));
    }
    serde_json::Number::from_f64(num).map(Json::Number)
}

fn converter_valor(
    spec: &EspecDeCampo,
    valor: &Json,
    opcoes: &OpcoesDeDados,
    avisos: &mut Vec<String>,
) -> Result<Json, String> {
    match spec.tipo {
        TipoDeCampo::String => match valor {
            Json::String(s) => Ok(Json::String(s.clone())),
            Json::Number(n) => Ok(Json::String(formatar_numero_js(n))),
            Json::Bool(b) => Ok(Json::String(b.to_string())),
            outro => Err(format!("must be text, got {}", descrever(outro))),
        },
        TipoDeCampo::Number => match valor {
            Json::Number(n) if n.as_f64().is_some_and(f64::is_finite) => Ok(valor.clone()),
            Json::String(s) => {
                let aparado = s.trim();
                if !aparado.is_empty() {
                    if let Ok(num) = aparado.parse::<f64>() {
                        if let Some(json_num) = numero_json_finito(num) {
                            return Ok(json_num);
                        }
                    }
                }
                Err(format!("must be a number, got \"{s}\""))
            }
            outro => Err(format!("must be a number, got {}", descrever(outro))),
        },
        TipoDeCampo::Boolean => match valor {
            Json::Bool(b) => Ok(Json::Bool(*b)),
            Json::String(s) if s == "true" => Ok(Json::Bool(true)),
            Json::String(s) if s == "false" => Ok(Json::Bool(false)),
            Json::String(s) => Err(format!("must be true or false, got \"{s}\"")),
            outro => Err(format!("must be true or false, got {}", descrever(outro))),
        },
        TipoDeCampo::Date => {
            let agora = (opcoes.agora)();
            formatar_valor_data(valor, "YYYY-MM-DD", agora, None)
                .map(|_| valor.clone())
                .map_err(|e| e.0)
        }
        TipoDeCampo::Table => {
            let matriz = normalizar_tabela(
                valor,
                &OpcoesTabela {
                    colunas: spec.columns.clone().unwrap_or_default(),
                },
            )
            .map_err(|e| e.0)?;
            if let Some(declaradas) = &spec.columns {
                if !declaradas.is_empty() && !matriz.linhas.is_empty() {
                    let faltantes: Vec<&str> = declaradas
                        .iter()
                        .filter(|c| !matriz.cabecalhos.contains(c))
                        .map(String::as_str)
                        .collect();
                    if !faltantes.is_empty() {
                        avisos.push(format!(
                            "Field \"{}\": the table has the columns [{}] but the template declares [{}] (missing: {}).",
                            spec.name,
                            matriz.cabecalhos.join(", "),
                            declaradas.join(", "),
                            faltantes.join(", "),
                        ));
                    }
                }
            }
            let mut obj = Map::new();
            obj.insert(
                "headers".to_string(),
                Json::Array(matriz.cabecalhos.into_iter().map(Json::String).collect()),
            );
            obj.insert(
                "rows".to_string(),
                Json::Array(matriz.linhas.into_iter().map(Json::Array).collect()),
            );
            Ok(Json::Object(obj))
        }
        TipoDeCampo::Image => {
            if let Some(verificar) = &opcoes.verificar_imagem {
                if let Some(problema) = verificar(valor) {
                    return Err(problema);
                }
            }
            Ok(valor.clone())
        }
        TipoDeCampo::List => match valor {
            Json::Array(_) => Ok(valor.clone()),
            Json::String(s) => Ok(Json::Array(vec![Json::String(s.clone())])),
            outro => Err(format!("must be a list, got {}", descrever(outro))),
        },
        TipoDeCampo::Object => match valor {
            Json::Object(_) => Ok(valor.clone()),
            outro => Err(format!("must be an object, got {}", descrever(outro))),
        },
    }
}

/// Valida e normaliza `entrada` contra os campos declarados do molde (`validateData` no TS).
pub fn validar_dados(
    campos: &[EspecDeCampo],
    entrada: &Json,
    opcoes: OpcoesDeDados,
) -> ResultadoDeDados {
    let mut erros = Vec::new();
    let mut avisos = Vec::new();
    let mut dados = Map::new();

    let Some(bruto) = entrada.as_object() else {
        erros.push(format!(
            "\"data\" must be a JSON object with the template fields, got {}.",
            descrever(entrada)
        ));
        return ResultadoDeDados {
            dados,
            erros,
            avisos,
        };
    };

    for spec in campos {
        let mut valor = bruto.get(&spec.name);
        if eh_ausente(spec, valor) {
            if let Some(padrao) = &spec.default {
                valor = Some(padrao);
            }
        }
        if eh_ausente(spec, valor) {
            if spec.required {
                let sufixo = spec
                    .description
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|desc| format!(": {desc}"))
                    .unwrap_or_else(|| ".".to_string());
                erros.push(format!(
                    "Field \"{}\" ({}) is required{sufixo}",
                    spec.name, spec.tipo
                ));
            }
            continue;
        }

        let valor_presente = valor.expect("não ausente já verificado");
        match converter_valor(spec, valor_presente, &opcoes, &mut avisos) {
            Ok(convertido) => {
                dados.insert(spec.name.clone(), convertido);
            }
            Err(motivo) => {
                erros.push(format!(
                    "Field \"{}\" ({}): {motivo}.",
                    spec.name, spec.tipo
                ));
            }
        }
    }

    let declarados: HashSet<&str> = campos.iter().map(|f| f.name.as_str()).collect();
    for (chave, valor) in bruto {
        if declarados.contains(chave.as_str()) {
            continue;
        }
        if CHAVES_PROIBIDAS.contains(&chave.as_str()) {
            avisos.push(format!("Field \"{chave}\" was ignored."));
            continue;
        }
        avisos.push(format!(
            "Field \"{chave}\" is not declared in the template; it was passed as is."
        ));
        dados.insert(chave.clone(), valor.clone());
    }

    ResultadoDeDados {
        dados,
        erros,
        avisos,
    }
}

/// Formata a mensagem literal emitida por `TemplateService.check` quando há erros nos dados.
pub fn montar_mensagem_de_dados_invalidos(id: &str, erros: &[String]) -> String {
    format!(
        "The data does not match the template \"{id}\". Fix and try again:\n- {}\nCall get_template_schema for the fields and an example.",
        erros.join("\n- ")
    )
}

/// Normaliza barras, colapsa barras repetidas e remove barras nas extremidades (`normalizePath` do Obsidian).
pub(crate) fn normalizar_caminho_obsidian(caminho: &str) -> String {
    let com_barras = caminho.replace('\\', "/");
    let mut saida = String::with_capacity(com_barras.len());
    let mut anterior_barra = false;
    for ch in com_barras.chars() {
        if ch == '/' {
            if !anterior_barra {
                saida.push('/');
            }
            anterior_barra = true;
        } else {
            saida.push(ch);
            anterior_barra = false;
        }
    }
    saida.trim_matches('/').to_string()
}

/// Valida um caminho relativo ao cofre e retorna sua forma normalizada (`checkVaultPath` no TS).
pub fn verificar_caminho_do_cofre(
    entrada: &str,
    pasta_de_config: &str,
    rotulo: &str,
) -> Result<String, ErroDeUsuario> {
    if entrada.trim().is_empty() {
        return Err(ErroDeUsuario::proibido(format!(
            "{rotulo} must be a non-empty path relative to the vault."
        )));
    }
    if entrada.chars().any(char::is_control) {
        return Err(ErroDeUsuario::proibido(format!(
            "{rotulo} contains control characters (line breaks or tabs). Use a single-line path."
        )));
    }
    let unificado = entrada.trim().replace('\\', "/");
    if unificado.starts_with("//") {
        return Err(ErroDeUsuario::proibido(format!(
            "{rotulo} \"{entrada}\" is a network (UNC) path. Use a path relative to the vault."
        )));
    }
    let mut chars_unificado = unificado.chars();
    if matches!(
        (chars_unificado.next(), chars_unificado.next()),
        (Some(letra), Some(':')) if letra.is_ascii_alphabetic()
    ) {
        return Err(ErroDeUsuario::proibido(format!(
            "{rotulo} \"{entrada}\" starts with a drive letter. Use a path relative to the vault."
        )));
    }
    if unificado.starts_with('/') {
        return Err(ErroDeUsuario::proibido(format!(
            "{rotulo} \"{entrada}\" is an absolute path. Use a path relative to the vault."
        )));
    }
    if unificado.starts_with('~') {
        return Err(ErroDeUsuario::proibido(format!(
            "{rotulo} \"{entrada}\" starts with \"~\". Use a path relative to the vault."
        )));
    }

    let segmentos: Vec<&str> = unificado
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    if segmentos.is_empty() {
        return Err(ErroDeUsuario::proibido(format!(
            "{rotulo} must name a file inside the vault."
        )));
    }
    if segmentos.contains(&"..") {
        return Err(ErroDeUsuario::proibido(format!(
            "{rotulo} \"{entrada}\" contains \"..\". The path must stay inside the vault."
        )));
    }

    for segmento in &segmentos {
        if segmento
            .chars()
            .any(|c| matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        {
            return Err(ErroDeUsuario::proibido(format!(
                "{rotulo} \"{entrada}\" has a character that file names cannot contain (one of : * ? \" < > |) in \"{segmento}\". If it comes from a field, pass the value through the slug or safe_filename filter."
            )));
        }
        if segmento.ends_with('.') || segmento.ends_with(' ') {
            return Err(ErroDeUsuario::proibido(format!(
                "{rotulo} \"{entrada}\": \"{segmento}\" ends with a dot or a space, which Windows does not allow."
            )));
        }
        if regex_reservado_windows().is_match(segmento) {
            return Err(ErroDeUsuario::proibido(format!(
                "{rotulo} \"{entrada}\": \"{segmento}\" is a reserved name on Windows."
            )));
        }
    }

    let normalizado = normalizar_caminho_obsidian(&segmentos.join("/"));
    let minusculo = normalizado.to_lowercase();
    let config = normalizar_caminho_obsidian(pasta_de_config).to_lowercase();
    if !config.is_empty() && (minusculo == config || minusculo.starts_with(&format!("{config}/"))) {
        return Err(ErroDeUsuario::proibido(format!(
            "{rotulo} \"{entrada}\" points into the Obsidian configuration folder, which is off limits."
        )));
    }

    Ok(normalizado)
}

/// Garante que o caminho termine em `.md`, preservando `.MD` ou outra caixa já existente (`toMarkdownPath` no TS).
pub fn para_caminho_markdown(caminho: &str) -> String {
    if caminho.to_lowercase().ends_with(".md") {
        caminho.to_string()
    } else {
        format!("{caminho}.md")
    }
}
