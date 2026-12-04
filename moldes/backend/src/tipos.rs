//! Tipos públicos, schemas e erros estruturados do módulo de moldes.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};
use thiserror::Error;

/// Regras válidas de resolução de colisão ao criar notas.
pub const COLLISION_RULES: [&str; 3] = ["incremental", "overwrite", "error"];

/// Tipos aceitos para os campos declarados no frontmatter dos moldes.
pub const FIELD_TYPES: [&str; 8] = [
    "string", "number", "boolean", "date", "table", "image", "list", "object",
];

/// Regra aplicada quando a nota de destino já existe no cofre (`CollisionRule` no TS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RegraDeColisao {
    #[default]
    Incremental,
    Overwrite,
    Error,
}

impl RegraDeColisao {
    /// Nome serializado da regra em inglês, igual ao plugin.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Incremental => "incremental",
            Self::Overwrite => "overwrite",
            Self::Error => "error",
        }
    }

    /// Converte uma string exata para [`RegraDeColisao`], se válida.
    pub fn de_str(valor: &str) -> Option<Self> {
        match valor {
            "incremental" => Some(Self::Incremental),
            "overwrite" => Some(Self::Overwrite),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

impl fmt::Display for RegraDeColisao {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Tipo declarado de um campo no frontmatter do molde (`FieldType` no TS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TipoDeCampo {
    String,
    Number,
    Boolean,
    Date,
    Table,
    Image,
    List,
    Object,
}

impl TipoDeCampo {
    /// Nome serializado do tipo em inglês, igual ao plugin.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Date => "date",
            Self::Table => "table",
            Self::Image => "image",
            Self::List => "list",
            Self::Object => "object",
        }
    }

    /// Converte uma string exata para [`TipoDeCampo`], se válida.
    pub fn de_str(valor: &str) -> Option<Self> {
        match valor {
            "string" => Some(Self::String),
            "number" => Some(Self::Number),
            "boolean" => Some(Self::Boolean),
            "date" => Some(Self::Date),
            "table" => Some(Self::Table),
            "image" => Some(Self::Image),
            "list" => Some(Self::List),
            "object" => Some(Self::Object),
            _ => None,
        }
    }
}

impl fmt::Display for TipoDeCampo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Especificação de um campo declarado em `fields` (`FieldSpec` no TS).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EspecDeCampo {
    pub name: String,
    #[serde(rename = "type")]
    pub tipo: TipoDeCampo,
    pub required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub columns: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<Json>,
}

/// Definição analisada de uma nota de molde (`TemplateDefinition` no TS).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DefinicaoDeMolde {
    pub id: String,
    pub description: String,
    #[serde(rename = "targetPath", skip_serializing_if = "Option::is_none")]
    pub target_path: Option<String>,
    #[serde(rename = "collisionRule", skip_serializing_if = "Option::is_none")]
    pub collision_rule: Option<RegraDeColisao>,
    pub fields: Vec<EspecDeCampo>,
    #[serde(rename = "appendBlock", skip_serializing_if = "Option::is_none")]
    pub append_block: Option<String>,
    #[serde(rename = "indexBlock", skip_serializing_if = "Option::is_none")]
    pub index_block: Option<String>,
    #[serde(rename = "indexHeading", skip_serializing_if = "Option::is_none")]
    pub index_heading: Option<String>,
    pub body: String,
    #[serde(rename = "sourcePath")]
    pub source_path: String,
}

/// Resumo retornado em `list_templates` (`TemplateSummary` no TS).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumoDeMolde {
    pub id: String,
    pub description: String,
}

/// Schema completo retornado por `get_template_schema` (`TemplateSchema` no TS).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SchemaDeMolde {
    pub id: String,
    pub description: String,
    #[serde(rename = "targetPath", skip_serializing_if = "Option::is_none")]
    pub target_path: Option<String>,
    #[serde(rename = "collisionRule")]
    pub collision_rule: RegraDeColisao,
    pub fields: Vec<EspecDeCampo>,
    pub example: Map<String, Json>,
    pub notes: Vec<String>,
}

/// Nível de severidade de um problema encontrado ao carregar moldes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NivelProblema {
    Error,
    Warning,
}

/// Problema encontrado durante a análise ou carregamento de uma nota de molde (`TemplateProblem` no TS).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProblemaDeMolde {
    pub level: NivelProblema,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template_id: Option<String>,
    pub message: String,
}

/// Formato de problema retornado em `list_templates` (`templates-module.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProblemaNaLista {
    pub level: NivelProblema,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template_id: Option<String>,
    pub note: String,
    pub message: String,
}

/// Payload retornado por `list_templates` (`listResult` em `templates-module.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultadoLista {
    pub templates: Vec<ResumoDeMolde>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<ProblemaNaLista>,
}

/// Códigos semânticos dos erros corrigíveis pela IA (`UserErrorCode` no TS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodigoErro {
    InvalidInput,
    NotFound,
    Conflict,
    Forbidden,
    TooLarge,
}

impl CodigoErro {
    /// Status HTTP correspondente ao código (`HTTP_STATUS_BY_CODE` no TS).
    pub fn status_http(&self) -> u16 {
        match self {
            Self::InvalidInput => 400,
            Self::Forbidden => 403,
            Self::NotFound => 404,
            Self::Conflict => 409,
            Self::TooLarge => 413,
        }
    }
}

/// Erro acionável retornado à IA ou às rotas HTTP (`UserError` / `PathError` / `TemplateNotFoundError` no TS).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{mensagem}")]
pub struct ErroDeUsuario {
    pub mensagem: String,
    pub codigo: CodigoErro,
}

impl ErroDeUsuario {
    /// Cria um erro com código explícito.
    pub fn novo(mensagem: impl Into<String>, codigo: CodigoErro) -> Self {
        Self {
            mensagem: mensagem.into(),
            codigo,
        }
    }

    /// Erro de entrada inválida (`invalid_input`, HTTP 400).
    pub fn entrada_invalida(mensagem: impl Into<String>) -> Self {
        Self::novo(mensagem, CodigoErro::InvalidInput)
    }

    /// Erro de recurso não encontrado (`not_found`, HTTP 404).
    pub fn nao_encontrado(mensagem: impl Into<String>) -> Self {
        Self::novo(mensagem, CodigoErro::NotFound)
    }

    /// Erro de conflito (`conflict`, HTTP 409).
    pub fn conflito(mensagem: impl Into<String>) -> Self {
        Self::novo(mensagem, CodigoErro::Conflict)
    }

    /// Erro de caminho ou acesso proibido (`forbidden`, HTTP 403, equivalente a `PathError`).
    pub fn proibido(mensagem: impl Into<String>) -> Self {
        Self::novo(mensagem, CodigoErro::Forbidden)
    }

    /// Erro de tamanho acima do limite (`too_large`, HTTP 413).
    pub fn grande_demais(mensagem: impl Into<String>) -> Self {
        Self::novo(mensagem, CodigoErro::TooLarge)
    }

    /// Erro literal emitido por `TemplateNotFoundError` no TypeScript.
    pub fn molde_nao_encontrado(template_id: &str, disponiveis: &[&str]) -> Self {
        let lista = if disponiveis.is_empty() {
            " There are no templates yet.".to_string()
        } else {
            format!(" Available templates: {}.", disponiveis.join(", "))
        };
        Self::nao_encontrado(format!("Template \"{template_id}\" was not found.{lista}"))
    }
}
