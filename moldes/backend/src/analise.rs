//! Análise de frontmatter/corpo de notas de molde e validação estática da definição.

use std::collections::HashSet;
use std::sync::OnceLock;

use ai_ecosystem_core::yaml::{para_json, parsear};
use regex::Regex;
use serde_json::{Map, Value as Json};

use crate::dados::verificar_caminho_do_cofre;
use crate::motor::{Motor, ResultadoValidacao, BUILTIN_VARIABLES};
use crate::tipos::{
    DefinicaoDeMolde, EspecDeCampo, NivelProblema, ProblemaDeMolde, RegraDeColisao, TipoDeCampo,
    COLLISION_RULES, FIELD_TYPES,
};

const MENSAGEM_FIELDS_NAO_MAPA: &str =
    "\"fields\" must be a map of field name to { type, required, description, columns, default }.";

fn regex_template_id() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$").expect("regex template_id"))
}

fn regex_nome_campo() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]{0,63}$").expect("regex nome campo"))
}

fn regex_frontmatter() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?s)^\u{FEFF}?---[ \t]*\r?\n(.*?)\r?\n---[ \t]*(?:\r?\n|$)")
            .expect("regex frontmatter")
    })
}

pub(crate) fn formatar_numero_js(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        return i.to_string();
    }
    if let Some(u) = n.as_u64() {
        return u.to_string();
    }
    if let Some(f) = n.as_f64() {
        if f.is_finite() && f.fract() == 0.0 && f.abs() <= 9_007_199_254_740_991.0 {
            return (f as i64).to_string();
        }
        return f.to_string();
    }
    n.to_string()
}

fn formatar_escalar(valor: &Json) -> String {
    match valor {
        Json::String(s) => s.clone(),
        Json::Number(n) => formatar_numero_js(n),
        Json::Bool(b) => b.to_string(),
        Json::Null | Json::Array(_) | Json::Object(_) => "object".to_string(),
    }
}

/// Resultado da separação entre frontmatter YAML e corpo Markdown (`splitFrontmatter` no TS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontmatterDividido {
    pub yaml: Option<String>,
    pub corpo: String,
}

/// Separa o frontmatter YAML inicial (aceitando BOM UTF-8) do restante da nota.
pub fn dividir_frontmatter(conteudo: &str) -> FrontmatterDividido {
    let Some(capturas) = regex_frontmatter().captures(conteudo) else {
        return FrontmatterDividido {
            yaml: None,
            corpo: conteudo.to_string(),
        };
    };
    let bloco = capturas.get(0).expect("grupo 0 sempre existe");
    let yaml = capturas
        .get(1)
        .map(|m| m.as_str().to_string())
        .unwrap_or_default();
    let corpo = conteudo[bloco.end()..].to_string();
    FrontmatterDividido {
        yaml: Some(yaml),
        corpo,
    }
}

/// Normaliza quebras de linha para `\n` e remove linhas em branco iniciais após o frontmatter (`cleanBody` no TS).
pub fn limpar_corpo(corpo: &str) -> String {
    let normalizado = corpo.replace("\r\n", "\n").replace('\r', "\n");
    let mut resto = normalizado.as_str();
    while let Some(pos_nl) = resto.find('\n') {
        if resto[..pos_nl].chars().all(|c| c == ' ' || c == '\t') {
            resto = &resto[pos_nl + 1..];
        } else {
            break;
        }
    }
    resto.to_string()
}

/// Resultado da análise do mapa `fields` do frontmatter (`FieldsParse` no TS).
#[derive(Debug, Clone, PartialEq)]
pub struct CamposAnalisados {
    pub campos: Vec<EspecDeCampo>,
    pub erros: Vec<String>,
}

/// Lê o mapa `fields` (`campo: tipo` ou `campo: { type, required, description, columns, default }`).
pub fn analisar_campos(bruto: Option<&Json>) -> CamposAnalisados {
    let mut campos = Vec::new();
    let mut erros = Vec::new();

    let Some(valor) = bruto else {
        return CamposAnalisados { campos, erros };
    };
    if valor.is_null() {
        return CamposAnalisados { campos, erros };
    }
    let Some(mapa) = valor.as_object() else {
        erros.push(MENSAGEM_FIELDS_NAO_MAPA.to_string());
        return CamposAnalisados { campos, erros };
    };

    for (nome, entrada) in mapa {
        if !regex_nome_campo().is_match(nome) {
            erros.push(format!(
                "Field name \"{nome}\" is not valid: use letters, digits and \"_\", starting with a letter or \"_\"."
            ));
            continue;
        }

        let mapa_vazio = Map::new();
        let mut mapa_shorthand = Map::new();
        let spec: &Map<String, Json> = match entrada {
            Json::String(s) => {
                mapa_shorthand.insert("type".to_string(), Json::String(s.clone()));
                &mapa_shorthand
            }
            Json::Object(obj) => obj,
            Json::Null => &mapa_vazio,
            Json::Bool(_) | Json::Number(_) | Json::Array(_) => {
                erros.push(format!(
                    "Field \"{nome}\" must be an object such as {{ type: string, required: true }}."
                ));
                continue;
            }
        };

        let valor_tipo = spec.get("type");
        let tipo_str_ou_erro = match valor_tipo {
            None => Some("string"),
            Some(Json::String(s)) => Some(s.as_str()),
            Some(_) => None,
        };
        let Some(tipo) = tipo_str_ou_erro.and_then(TipoDeCampo::de_str) else {
            let tipo_fmt = valor_tipo
                .map(formatar_escalar)
                .unwrap_or_else(|| "undefined".to_string());
            erros.push(format!(
                "Field \"{nome}\" has the type \"{tipo_fmt}\". Valid types: {}.",
                FIELD_TYPES.join(", ")
            ));
            continue;
        };

        let mut colunas: Option<Vec<String>> = None;
        if let Some(raw_colunas) = spec.get("columns") {
            let Some(arr) = raw_colunas.as_array() else {
                erros.push(format!(
                    "Field \"{nome}\": \"columns\" must be a list of column names."
                ));
                continue;
            };
            let mut lista = Vec::with_capacity(arr.len());
            let mut invalida = false;
            for item in arr {
                match item.as_str() {
                    Some(s) if !s.is_empty() => lista.push(s.to_string()),
                    _ => {
                        invalida = true;
                        break;
                    }
                }
            }
            if invalida {
                erros.push(format!(
                    "Field \"{nome}\": \"columns\" must be a list of column names."
                ));
                continue;
            }
            if tipo != TipoDeCampo::Table {
                erros.push(format!(
                    "Field \"{nome}\": \"columns\" only applies to fields of type table."
                ));
                continue;
            }
            colunas = Some(lista);
        }

        campos.push(EspecDeCampo {
            name: nome.clone(),
            tipo,
            required: spec.get("required") == Some(&Json::Bool(true)),
            description: spec
                .get("description")
                .and_then(Json::as_str)
                .map(str::to_string),
            columns: colunas,
            default: spec.get("default").cloned(),
        });
    }

    CamposAnalisados { campos, erros }
}

/// Resultado da análise completa de uma nota potencial de molde (`ParsedNote` no TS).
#[derive(Debug, Clone, PartialEq)]
pub struct NotaAnalisada {
    pub e_molde: bool,
    pub template_id: Option<String>,
    pub definicao: Option<DefinicaoDeMolde>,
    pub problemas: Vec<ProblemaDeMolde>,
}

/// Analisa uma nota Markdown e extrai sua [`DefinicaoDeMolde`] se ela possuir `template_id` (`parseTemplateNote` no TS).
pub fn analisar_nota_de_molde(caminho: &str, conteudo: &str) -> NotaAnalisada {
    let dividido = dividir_frontmatter(conteudo);
    let Some(yaml) = dividido.yaml else {
        return NotaAnalisada {
            e_molde: false,
            template_id: None,
            definicao: None,
            problemas: Vec::new(),
        };
    };

    let front_json = match parsear(&yaml) {
        Ok(valor_yaml) => para_json(&valor_yaml),
        Err(motivo) => {
            if !yaml.contains("template_id") {
                return NotaAnalisada {
                    e_molde: false,
                    template_id: None,
                    definicao: None,
                    problemas: Vec::new(),
                };
            }
            return NotaAnalisada {
                e_molde: true,
                template_id: None,
                definicao: None,
                problemas: vec![ProblemaDeMolde {
                    level: NivelProblema::Error,
                    path: caminho.to_string(),
                    template_id: None,
                    message: format!("The frontmatter is not valid YAML: {motivo}"),
                }],
            };
        }
    };

    let Some(front) = front_json.as_object() else {
        return NotaAnalisada {
            e_molde: false,
            template_id: None,
            definicao: None,
            problemas: Vec::new(),
        };
    };
    let Some(valor_id) = front.get("template_id") else {
        return NotaAnalisada {
            e_molde: false,
            template_id: None,
            definicao: None,
            problemas: Vec::new(),
        };
    };
    if valor_id.is_null() {
        return NotaAnalisada {
            e_molde: false,
            template_id: None,
            definicao: None,
            problemas: Vec::new(),
        };
    }

    let raw_id = match valor_id {
        Json::String(s) => s.trim().to_string(),
        Json::Number(n) => formatar_numero_js(n).trim().to_string(),
        _ => String::new(),
    };
    let mut problemas = Vec::new();
    let id_opt = if raw_id.is_empty() {
        None
    } else {
        Some(raw_id.clone())
    };
    let registrar_erro = |problemas: &mut Vec<ProblemaDeMolde>, mensagem: String| {
        problemas.push(ProblemaDeMolde {
            level: NivelProblema::Error,
            path: caminho.to_string(),
            template_id: id_opt.clone(),
            message: mensagem,
        });
    };

    if !regex_template_id().is_match(&raw_id) {
        registrar_erro(
            &mut problemas,
            format!(
                "template_id \"{}\" is not valid: use letters, digits, \"_\" and \"-\" (up to 64 characters).",
                formatar_escalar(valor_id)
            ),
        );
        return NotaAnalisada {
            e_molde: true,
            template_id: None,
            definicao: None,
            problemas,
        };
    }

    let description = front
        .get("description")
        .and_then(Json::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if description.is_empty() {
        problemas.push(ProblemaDeMolde {
            level: NivelProblema::Warning,
            path: caminho.to_string(),
            template_id: Some(raw_id.clone()),
            message: "The template has no description. Agents choose templates by it.".to_string(),
        });
    }

    let mut target_path: Option<String> = None;
    if let Some(tp) = front.get("target_path") {
        if !tp.is_null() {
            match tp.as_str().map(str::trim) {
                Some(s) if !s.is_empty() => target_path = Some(s.to_string()),
                _ => registrar_erro(
                    &mut problemas,
                    "target_path must be a non-empty text.".to_string(),
                ),
            }
        }
    }

    let mut collision_rule: Option<RegraDeColisao> = None;
    if let Some(cr) = front.get("collision_rule") {
        if !cr.is_null() {
            match cr.as_str().and_then(RegraDeColisao::de_str) {
                Some(regra) => collision_rule = Some(regra),
                None => registrar_erro(
                    &mut problemas,
                    format!(
                        "collision_rule \"{}\" is not valid. Use: {}.",
                        formatar_escalar(cr),
                        COLLISION_RULES.join(", ")
                    ),
                ),
            }
        }
    }

    let mut ler_bloco_texto = |chave: &str| -> Option<String> {
        let valor = front.get(chave)?;
        if valor.is_null() {
            return None;
        }
        let Some(texto) = valor.as_str() else {
            registrar_erro(&mut problemas, format!("{chave} must be a non-empty text."));
            return None;
        };
        if texto.trim().is_empty() {
            registrar_erro(&mut problemas, format!("{chave} must be a non-empty text."));
            return None;
        }
        let normalizado = texto.replace("\r\n", "\n").replace('\r', "\n");
        Some(normalizado.trim_end().to_string())
    };

    let append_block = ler_bloco_texto("append_block");
    let index_block = ler_bloco_texto("index_block");
    let index_heading = ler_bloco_texto("index_heading").map(|s| s.trim().to_string());
    if index_block.is_some() != index_heading.is_some() {
        registrar_erro(
            &mut problemas,
            "index_block and index_heading go together: set both (the line to insert and the heading it goes under) or neither."
                .to_string(),
        );
    }

    let campos_analisados = analisar_campos(front.get("fields"));
    for msg in campos_analisados.erros {
        registrar_erro(&mut problemas, msg);
    }

    if problemas.iter().any(|p| p.level == NivelProblema::Error) {
        return NotaAnalisada {
            e_molde: true,
            template_id: Some(raw_id),
            definicao: None,
            problemas,
        };
    }

    NotaAnalisada {
        e_molde: true,
        template_id: Some(raw_id.clone()),
        problemas,
        definicao: Some(DefinicaoDeMolde {
            id: raw_id,
            description,
            target_path,
            collision_rule,
            fields: campos_analisados.campos,
            append_block,
            index_block,
            index_heading,
            body: limpar_corpo(&dividido.corpo),
            source_path: caminho.to_string(),
        }),
    }
}

/// Opções para [`verificar_definicao`] (`DefinitionCheckOptions` no TS).
#[derive(Debug, Clone, Copy)]
pub struct OpcoesVerificacaoDefinicao<'a> {
    /// Quando verdadeiro (`create_template`), variável não declarada vira erro em vez de aviso.
    pub exigir_declaradas: bool,
    /// Pasta de configuração do Obsidian (padrão `.obsidian`).
    pub pasta_de_config: &'a str,
}

/// Resultado da verificação estática de uma definição de molde (`DefinitionCheck` no TS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificacaoDefinicao {
    pub erros: Vec<String>,
    pub avisos: Vec<String>,
    pub variaveis: Vec<String>,
}

fn adicionar_variavel_unica(
    lista: &mut Vec<String>,
    conjunto: &mut HashSet<String>,
    variavel: String,
) {
    if conjunto.insert(variavel.clone()) {
        lista.push(variavel);
    }
}

/// Verifica se corpo, blocos e `target_path` compilam em Liquid e cruza variáveis lidas com `fields` (`checkDefinition` no TS).
pub fn verificar_definicao(
    def: &DefinicaoDeMolde,
    motor: &Motor,
    opcoes: OpcoesVerificacaoDefinicao<'_>,
) -> VerificacaoDefinicao {
    let mut erros = Vec::new();
    let mut avisos = Vec::new();
    let mut usadas = Vec::new();
    let mut usadas_set = HashSet::new();

    match motor.validar(&def.body) {
        ResultadoValidacao::Ok { variaveis } => {
            for v in variaveis {
                adicionar_variavel_unica(&mut usadas, &mut usadas_set, v);
            }
        }
        ResultadoValidacao::Erro(erro) => {
            erros.push(format!(
                "The template body does not compile: {}",
                erro.mensagem
            ));
        }
    }

    for (rotulo, texto_opt) in [
        ("append_block", def.append_block.as_deref()),
        ("index_block", def.index_block.as_deref()),
    ] {
        let Some(texto) = texto_opt else {
            continue;
        };
        match motor.validar(texto) {
            ResultadoValidacao::Ok { variaveis } => {
                for v in variaveis {
                    adicionar_variavel_unica(&mut usadas, &mut usadas_set, v);
                }
            }
            ResultadoValidacao::Erro(erro) => {
                erros.push(format!("{rotulo} does not compile: {}", erro.mensagem));
            }
        }
    }

    if let Some(target_path) = &def.target_path {
        match motor.validar(target_path) {
            ResultadoValidacao::Ok { variaveis } => {
                for v in variaveis {
                    adicionar_variavel_unica(&mut usadas, &mut usadas_set, v);
                }
            }
            ResultadoValidacao::Erro(erro) => {
                erros.push(format!("target_path does not compile: {}", erro.mensagem));
            }
        }
        if !target_path.contains("{{") && !target_path.contains("{%") {
            if let Err(erro) =
                verificar_caminho_do_cofre(target_path, opcoes.pasta_de_config, "target_path")
            {
                erros.push(erro.mensagem);
            }
        }
    }

    let declaradas: HashSet<&str> = def.fields.iter().map(|f| f.name.as_str()).collect();
    let builtins: HashSet<&str> = BUILTIN_VARIABLES.iter().copied().collect();
    for nome in &usadas {
        if declaradas.contains(nome.as_str()) || builtins.contains(nome.as_str()) {
            continue;
        }
        let msg = format!(
            "The template reads \"{nome}\" but no field with that name is declared in \"fields\". Declare it, or fix the name."
        );
        if opcoes.exigir_declaradas {
            erros.push(msg);
        } else {
            avisos.push(msg);
        }
    }
    for spec in &def.fields {
        if !usadas_set.contains(spec.name.as_str()) {
            avisos.push(format!(
                "Field \"{}\" is declared but the template never uses it.",
                spec.name
            ));
        }
    }

    VerificacaoDefinicao {
        erros,
        avisos,
        variaveis: usadas,
    }
}
