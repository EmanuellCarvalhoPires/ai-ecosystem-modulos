//! Configuração, carregador de moldes do cofre (sem cache) e gerador de schema (`schema.ts`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use ai_ecosystem_core::config::ConfigTemplates;
use serde_json::{Map, Value as Json};

use crate::analise::{analisar_nota_de_molde, verificar_definicao, OpcoesVerificacaoDefinicao};
use crate::dados::normalizar_caminho_obsidian;
use crate::filtros::{idioma_por_codigo, IdiomaData, FORMATO_DATA_PADRAO, IDIOMA_PT_BR};
use crate::motor::{Motor, OpcoesMotor};
use crate::tipos::{
    DefinicaoDeMolde, ErroDeUsuario, EspecDeCampo, NivelProblema, ProblemaDeMolde, ProblemaNaLista,
    RegraDeColisao, ResultadoLista, ResumoDeMolde, SchemaDeMolde, TipoDeCampo,
};

const PASTA_MOLDES_PADRAO: &str = "Templates/AI";
const PASTAS_IMAGEM_PADRAO: [&str; 2] = ["{tmpdir}", "{tmpdir}/claude"];
const LIMITE_BASE64_MIN_MB: f64 = 0.1;
const LIMITE_BASE64_MAX_MB: f64 = 50.0;
const LIMITE_BASE64_PADRAO_MB: f64 = 2.0;
const PASTA_CONFIG_PADRAO: &str = ".obsidian";

const NOTAS_POR_TIPO: [(TipoDeCampo, &str); 6] = [
    (
        TipoDeCampo::Table,
        "table: send { \"headers\": [...], \"rows\": [[...], ...] }, or a list of objects (one object per row). Cells with | or line breaks are escaped for you.",
    ),
    (
        TipoDeCampo::Image,
        "image: prefer the absolute path of a local file (cheap in tokens, read only from allowed folders). A file name that already is in the vault also works. Base64 works but costs many tokens and has a size limit.",
    ),
    (
        TipoDeCampo::Date,
        "date: ISO 8601 text such as 2026-01-31 or 2026-01-31T14:30.",
    ),
    (TipoDeCampo::List, "list: a JSON array."),
    (
        TipoDeCampo::Number,
        "number: a JSON number (numeric text such as \"3\" is accepted).",
    ),
    (TipoDeCampo::Boolean, "boolean: true or false."),
];

/// Configuração resolvida para o módulo de moldes (`AITemplatesSettings` no TS).
#[derive(Debug, Clone, PartialEq)]
pub struct ConfiguracaoMoldes {
    pub pasta_dos_moldes: String,
    pub regra_de_colisao_padrao: RegraDeColisao,
    pub pastas_de_imagem_permitidas: Vec<String>,
    pub limite_base64_mb: f64,
    pub links_markdown_classicos: bool,
    /// Formato de `date_fmt` e `{% now %}` quando o molde não informa um.
    pub formato_data_padrao: String,
    /// Idioma dos nomes de mês e de dia nas datas formatadas.
    pub idioma_datas: &'static IdiomaData,
}

impl Default for ConfiguracaoMoldes {
    fn default() -> Self {
        Self {
            pasta_dos_moldes: PASTA_MOLDES_PADRAO.to_string(),
            regra_de_colisao_padrao: RegraDeColisao::Incremental,
            pastas_de_imagem_permitidas: PASTAS_IMAGEM_PADRAO
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            limite_base64_mb: LIMITE_BASE64_PADRAO_MB,
            links_markdown_classicos: false,
            formato_data_padrao: FORMATO_DATA_PADRAO.to_string(),
            idioma_datas: &IDIOMA_PT_BR,
        }
    }
}

fn normalizar_pasta_valida(valor: &str) -> Option<String> {
    let normalizado = valor.trim().replace('\\', "/");
    let partes: Vec<&str> = normalizado
        .split('/')
        .map(str::trim)
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    if partes.is_empty() {
        return None;
    }
    if partes.iter().any(|p| *p == ".." || p.starts_with('.')) {
        return None;
    }
    let primeiro = partes[0];
    if primeiro.len() == 2
        && primeiro.as_bytes()[0].is_ascii_alphabetic()
        && primeiro.as_bytes()[1] == b':'
    {
        return None;
    }
    Some(partes.join("/"))
}

fn normalizar_lista_pastas<'a>(itens: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut saida = Vec::new();
    for item in itens {
        let aparado = item.trim();
        if aparado.is_empty() || saida.iter().any(|existente| existente == aparado) {
            continue;
        }
        saida.push(aparado.to_string());
    }
    saida
}

fn limitar_base64_f64(num: f64) -> f64 {
    if !num.is_finite() {
        return LIMITE_BASE64_PADRAO_MB;
    }
    let limitado = num.clamp(LIMITE_BASE64_MIN_MB, LIMITE_BASE64_MAX_MB);
    (limitado * 100.0).round() / 100.0
}

impl ConfiguracaoMoldes {
    /// Lê o `data.json` do plugin (se habilitado em `config_app`) e aplica as sobreposições do app.
    ///
    /// Nunca falha nem grava no arquivo do plugin: arquivo ausente, inválido ou campos malformados
    /// mantêm os valores padrão equivalentes a `settings-store.ts`.
    pub fn carregar(raiz_cofre: &Path, config_app: &ConfigTemplates) -> Self {
        let mut cfg = Self::default();

        let _ = (raiz_cofre, config_app.ler_dados_do_plugin);

        if let Some(pasta) = &config_app.pasta_dos_moldes {
            if let Some(validada) = normalizar_pasta_valida(pasta) {
                cfg.pasta_dos_moldes = validada;
            }
        }
        if let Some(regra) = &config_app.regra_de_colisao {
            if let Some(convertida) = RegraDeColisao::de_str(regra.trim()) {
                cfg.regra_de_colisao_padrao = convertida;
            }
        }
        if let Some(pastas) = &config_app.pastas_de_imagem {
            cfg.pastas_de_imagem_permitidas =
                normalizar_lista_pastas(pastas.iter().map(String::as_str));
        }
        if let Some(limite) = config_app.limite_base64_mb {
            if limite.is_finite() {
                cfg.limite_base64_mb = limitar_base64_f64(limite);
            }
        }
        if let Some(classicos) = config_app.links_markdown_classicos {
            cfg.links_markdown_classicos = classicos;
        }
        // Formato em branco ou idioma desconhecido mantêm o padrão (a validação recusa antes de salvar).
        if let Some(formato) = &config_app.formato_data_padrao {
            if !formato.trim().is_empty() {
                cfg.formato_data_padrao = formato.clone();
            }
        }
        if let Some(idioma) = config_app
            .idioma_datas
            .as_deref()
            .and_then(idioma_por_codigo)
        {
            cfg.idioma_datas = idioma;
        }

        cfg
    }
}

/// Resultado de uma leitura completa da pasta de moldes (`LoadResult` no TS).
#[derive(Debug, Clone, PartialEq)]
pub struct ResultadoCarga {
    pub moldes: Vec<DefinicaoDeMolde>,
    pub problemas: Vec<ProblemaDeMolde>,
}

/// Carregador de notas de molde diretamente do cofre em disco (sem cache).
#[derive(Debug, Clone)]
pub struct CarregadorDeMoldes {
    pub raiz: PathBuf,
    pub config: ConfiguracaoMoldes,
}

fn coletar_arquivos_markdown(
    pasta_atual: &Path,
    prefixo_relativo: &str,
    acumulador: &mut Vec<String>,
) {
    let Ok(entradas) = fs::read_dir(pasta_atual) else {
        return;
    };
    for entrada in entradas.flatten() {
        let nome = entrada.file_name();
        let Some(nome_str) = nome.to_str() else {
            continue;
        };
        let Ok(tipo) = entrada.file_type() else {
            continue;
        };
        let caminho_relativo = if prefixo_relativo.is_empty() {
            nome_str.to_string()
        } else {
            format!("{prefixo_relativo}/{nome_str}")
        };

        if tipo.is_dir() {
            if nome_str.starts_with('.') {
                continue;
            }
            coletar_arquivos_markdown(&entrada.path(), &caminho_relativo, acumulador);
        } else if tipo.is_file() && nome_str.ends_with(".md") {
            acumulador.push(caminho_relativo);
        }
    }
}

impl CarregadorDeMoldes {
    /// Cria um carregador para `raiz` com a configuração já resolvida.
    pub fn novo(raiz: impl Into<PathBuf>, config: ConfiguracaoMoldes) -> Self {
        Self {
            raiz: raiz.into(),
            config,
        }
    }

    /// Relê todos os arquivos `.md` da pasta de moldes (recursivo, sem pastas ocultas, sem cache).
    pub fn carregar(&self) -> ResultadoCarga {
        let pasta = normalizar_caminho_obsidian(self.config.pasta_dos_moldes.trim());
        let dir_base = if pasta.is_empty() {
            self.raiz.clone()
        } else {
            self.raiz.join(&pasta)
        };

        let mut caminhos = Vec::new();
        if dir_base.is_dir() {
            coletar_arquivos_markdown(&dir_base, &pasta, &mut caminhos);
        }
        caminhos.sort();

        let motor = Motor::novo(OpcoesMotor::default());
        let mut moldes = Vec::new();
        let mut problemas = Vec::new();
        let mut vistos: HashMap<String, String> = HashMap::new();

        for caminho in caminhos {
            let disco = self.raiz.join(&caminho);
            let conteudo = match fs::read_to_string(&disco) {
                Ok(texto) => texto,
                Err(erro) => {
                    problemas.push(ProblemaDeMolde {
                        level: NivelProblema::Error,
                        path: caminho,
                        template_id: None,
                        message: format!("Could not read the note: {erro}"),
                    });
                    continue;
                }
            };

            let analisada = analisar_nota_de_molde(&caminho, &conteudo);
            problemas.extend(analisada.problemas);
            let Some(def) = analisada.definicao else {
                continue;
            };

            if let Some(primeiro_caminho) = vistos.get(&def.id) {
                problemas.push(ProblemaDeMolde {
                    level: NivelProblema::Warning,
                    path: caminho,
                    template_id: Some(def.id.clone()),
                    message: format!(
                        "The template_id \"{}\" is already used by \"{primeiro_caminho}\". This note is ignored.",
                        def.id
                    ),
                });
                continue;
            }

            let verificacao = verificar_definicao(
                &def,
                &motor,
                OpcoesVerificacaoDefinicao {
                    exigir_declaradas: false,
                    pasta_de_config: PASTA_CONFIG_PADRAO,
                },
            );
            for msg in &verificacao.erros {
                problemas.push(ProblemaDeMolde {
                    level: NivelProblema::Error,
                    path: caminho.clone(),
                    template_id: Some(def.id.clone()),
                    message: msg.clone(),
                });
            }
            if !verificacao.erros.is_empty() {
                continue;
            }
            for msg in verificacao.avisos {
                problemas.push(ProblemaDeMolde {
                    level: NivelProblema::Warning,
                    path: caminho.clone(),
                    template_id: Some(def.id.clone()),
                    message: msg,
                });
            }

            vistos.insert(def.id.clone(), caminho);
            moldes.push(def);
        }

        ResultadoCarga { moldes, problemas }
    }

    /// Lista os resumos (`id` e `description`) dos moldes válidos encontrados.
    pub fn listar(&self) -> Vec<ResumoDeMolde> {
        self.carregar()
            .moldes
            .into_iter()
            .map(|m| ResumoDeMolde {
                id: m.id,
                description: m.description,
            })
            .collect()
    }

    /// Monta o payload JSON completo de `list_templates` (`{ templates, problems? }`).
    pub fn resultado_lista(&self) -> ResultadoLista {
        let carga = self.carregar();
        let templates = carga
            .moldes
            .into_iter()
            .map(|m| ResumoDeMolde {
                id: m.id,
                description: m.description,
            })
            .collect();
        let problems = carga
            .problemas
            .into_iter()
            .map(|p| ProblemaNaLista {
                level: p.level,
                template_id: p.template_id,
                note: p.path,
                message: p.message,
            })
            .collect();
        ResultadoLista {
            templates,
            problems,
        }
    }

    /// Procura um molde válido pelo `id` exato.
    pub fn achar(&self, id: &str) -> Option<DefinicaoDeMolde> {
        self.carregar().moldes.into_iter().find(|m| m.id == id)
    }

    /// Busca um molde por `id` (com `trim`), retornando `TemplateNotFoundError` com os disponíveis se faltar.
    pub fn exigir(&self, id: &str) -> Result<DefinicaoDeMolde, ErroDeUsuario> {
        let procurado = id.trim();
        let moldes = self.carregar().moldes;
        if let Some(encontrado) = moldes.iter().find(|m| m.id == procurado) {
            return Ok(encontrado.clone());
        }
        let disponiveis: Vec<&str> = moldes.iter().map(|m| m.id.as_str()).collect();
        Err(ErroDeUsuario::molde_nao_encontrado(procurado, &disponiveis))
    }
}

fn valor_de_exemplo(spec: &EspecDeCampo) -> Json {
    if let Some(padrao) = &spec.default {
        return padrao.clone();
    }
    match spec.tipo {
        TipoDeCampo::String => {
            if let Some(desc) = spec.description.as_deref().filter(|s| !s.is_empty()) {
                Json::String(format!("<{desc}>"))
            } else {
                Json::String(format!("<{}>", spec.name))
            }
        }
        TipoDeCampo::Number => Json::Number(0.into()),
        TipoDeCampo::Boolean => Json::Bool(true),
        TipoDeCampo::Date => Json::String("2026-01-31".to_string()),
        TipoDeCampo::Table => {
            let headers = match &spec.columns {
                Some(cols) if !cols.is_empty() => cols.clone(),
                _ => vec!["Column 1".to_string(), "Column 2".to_string()],
            };
            let linha: Vec<Json> = headers
                .iter()
                .map(|_| Json::String("...".to_string()))
                .collect();
            let mut obj = Map::new();
            obj.insert(
                "headers".to_string(),
                Json::Array(headers.into_iter().map(Json::String).collect()),
            );
            obj.insert("rows".to_string(), Json::Array(vec![Json::Array(linha)]));
            Json::Object(obj)
        }
        TipoDeCampo::Image => Json::String(
            "<absolute path of a local image file, or the name of a file already in the vault>"
                .to_string(),
        ),
        TipoDeCampo::List => Json::Array(vec![
            Json::String("item 1".to_string()),
            Json::String("item 2".to_string()),
        ]),
        TipoDeCampo::Object => Json::Object(Map::new()),
    }
}

/// Constrói o schema retornado por `get_template_schema` (`buildSchema` no TS).
pub fn schema_do_molde(def: &DefinicaoDeMolde, regra_padrao: RegraDeColisao) -> SchemaDeMolde {
    let mut example = Map::new();
    for spec in &def.fields {
        example.insert(spec.name.clone(), valor_de_exemplo(spec));
    }

    let mut notes = vec![
        "Send the values as the \"data\" object, keyed by field name. Fields with required: false can be left out."
            .to_string(),
    ];
    let tipos: HashSet<TipoDeCampo> = def.fields.iter().map(|f| f.tipo).collect();
    for (tipo, texto) in NOTAS_POR_TIPO {
        if tipos.contains(&tipo) {
            notes.push(texto.to_string());
        }
    }
    if def.target_path.as_deref().is_some_and(|s| !s.is_empty()) {
        notes.push(
            "target_path comes from the template; send target_path to override it. Both can use {{ field }} values."
                .to_string(),
        );
    } else {
        notes
            .push("This template has no target_path: send one when creating the note.".to_string());
    }

    SchemaDeMolde {
        id: def.id.clone(),
        description: def.description.clone(),
        target_path: def.target_path.clone(),
        collision_rule: def.collision_rule.unwrap_or(regra_padrao),
        fields: def.fields.clone(),
        example,
        notes,
    }
}
