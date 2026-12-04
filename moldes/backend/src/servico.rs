//! Serviço principal do AI Templates: listagem, schema, preview, criação de notas/moldes e segredos.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use ai_ecosystem_core::segredos::CofreSegredos;
use ai_ecosystem_core::yaml::{de_json, emitir};
use chrono::{DateTime, Local};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};
use thiserror::Error;

use crate::analise::{
    analisar_campos, analisar_nota_de_molde, limpar_corpo, verificar_definicao,
    OpcoesVerificacaoDefinicao,
};
use crate::carregador::{schema_do_molde, CarregadorDeMoldes, ConfiguracaoMoldes};
use crate::dados::{
    montar_mensagem_de_dados_invalidos, normalizar_caminho_obsidian, para_caminho_markdown,
    validar_dados, verificar_caminho_do_cofre, OpcoesDeDados,
};
use crate::imagens::ServicoImagens;
use crate::motor::{Canal, Motor, OpcoesMotor};
use crate::notas::CriadorDeNotas;
use crate::tabela::ler_imagem_json;
use crate::tipos::{
    DefinicaoDeMolde, ErroDeUsuario, EspecDeCampo, RegraDeColisao, ResultadoLista, SchemaDeMolde,
    COLLISION_RULES,
};

/// Maior `data_file` lido do cofre pelo serviço (`MAX_DATA_FILE_BYTES` no TS).
pub const MAX_DATA_FILE_BYTES: usize = 5 * 1024 * 1024;

fn regex_template_id_criacao() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$").expect("regex template_id"))
}

fn regex_placeholder_valor() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\{\{\s*secret\s*:\s*([A-Za-z_][A-Za-z0-9_]*)(?:\.value)?\s*\}\}")
            .expect("regex placeholder valor")
    })
}

/// Erro devolvido pelas operações de [`ServicoMoldes`].
#[derive(Debug, Error)]
pub enum ErroServico {
    #[error("{0}")]
    Usuario(#[from] ErroDeUsuario),
    #[error("{0}")]
    Inesperado(String),
}

/// Argumentos comuns para `preview_template` e `create_note_from_template` (`NoteArgs` no TS).
#[derive(Debug, Clone, Default)]
pub struct ArgsNota {
    pub template_id: String,
    pub data: Option<Json>,
    pub data_file: Option<Json>,
    pub target_path: Option<Json>,
}

/// Resultado de `preview_template` (`PreviewResult` no TS).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultadoPreview {
    pub markdown: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_path: Option<String>,
    pub warnings: Vec<String>,
}

/// Metadados de anexo na resposta de `create_note_from_template` (`templates-module.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnexoNaResposta {
    pub field: String,
    pub path: String,
    pub source: String,
    pub bytes: usize,
}

/// Resultado de `create_note_from_template` (`noteResult` no TS).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotaCriada {
    pub success: bool,
    pub file_path: String,
    pub requested_path: String,
    pub renamed: bool,
    pub overwritten: bool,
    pub attachments: Vec<AnexoNaResposta>,
    pub warnings: Vec<String>,
}

/// Argumentos para `create_template` (`CreateTemplateArgs` no TS).
#[derive(Debug, Clone, Default)]
pub struct ArgsCriarMolde {
    pub template_id: Option<Json>,
    pub description: Option<Json>,
    pub target_path: Option<Json>,
    pub fields: Option<Json>,
    pub markdown_body: Option<Json>,
    pub collision_rule: Option<Json>,
    pub append_block: Option<Json>,
    pub index_block: Option<Json>,
    pub index_heading: Option<Json>,
}

/// Resultado de `create_template` (`templates-module.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoldeCriado {
    pub success: bool,
    pub template_id: String,
    pub note: String,
    pub created: bool,
    pub variables: Vec<String>,
    pub warnings: Vec<String>,
}

/// Serviço principal do módulo AI Templates (`TemplateService` + `TemplateCreator` no TS).
pub struct ServicoMoldes {
    pub raiz: PathBuf,
    pub config: ConfiguracaoMoldes,
    pub motor: Motor,
    pub cofre_segredos: Option<Arc<dyn CofreSegredos>>,
    pub agora: Arc<dyn Fn() -> DateTime<Local> + Send + Sync>,
    pub pasta_de_config: String,
    pub tmpdir: PathBuf,
}

impl ServicoMoldes {
    /// Cria o serviço com o relógio real (`Local::now`) e diretório temporário do SO.
    pub fn novo(
        raiz: impl Into<PathBuf>,
        config: ConfiguracaoMoldes,
        cofre_segredos: Option<Arc<dyn CofreSegredos>>,
    ) -> Self {
        Self::com_relogio(raiz, config, cofre_segredos, Arc::new(Local::now))
    }

    /// Cria o serviço injetando um relógio determinístico (usado nos testes e oráculos).
    pub fn com_relogio(
        raiz: impl Into<PathBuf>,
        config: ConfiguracaoMoldes,
        cofre_segredos: Option<Arc<dyn CofreSegredos>>,
        agora: Arc<dyn Fn() -> DateTime<Local> + Send + Sync>,
    ) -> Self {
        let links_classicos = config.links_markdown_classicos;
        let motor = Motor::novo(OpcoesMotor {
            agora: Arc::clone(&agora),
            links_markdown_classicos: Arc::new(move || links_classicos),
            formato_data_padrao: config.formato_data_padrao.clone(),
            idioma_datas: config.idioma_datas,
            ..Default::default()
        });
        Self {
            raiz: raiz.into(),
            config,
            motor,
            cofre_segredos,
            agora,
            pasta_de_config: ".obsidian".to_string(),
            tmpdir: std::env::temp_dir(),
        }
    }

    /// Define um diretório temporário customizado para `{tmpdir}` (útil em testes).
    pub fn com_tmpdir(mut self, tmpdir: impl Into<PathBuf>) -> Self {
        self.tmpdir = tmpdir.into();
        self
    }

    /// Define a pasta de configuração do Obsidian (padrão `.obsidian`).
    pub fn com_pasta_de_config(mut self, pasta: impl Into<String>) -> Self {
        self.pasta_de_config = pasta.into();
        self
    }

    fn carregador(&self) -> CarregadorDeMoldes {
        CarregadorDeMoldes::novo(&self.raiz, self.config.clone())
    }

    fn imagens(&self) -> ServicoImagens {
        ServicoImagens::novo(&self.raiz, &self.config)
            .com_pasta_de_config(&self.pasta_de_config)
            .com_tmpdir(&self.tmpdir)
    }

    fn criador_notas(&self) -> CriadorDeNotas {
        CriadorDeNotas::novo(&self.raiz).com_pasta_de_config(&self.pasta_de_config)
    }

    /// Lista moldes e problemas (`list_templates` no TS).
    pub fn listar(&self) -> ResultadoLista {
        self.carregador().resultado_lista()
    }

    /// Retorna o schema e o exemplo JSON de um molde (`get_template_schema` no TS).
    pub fn schema(&self, template_id: &str) -> Result<SchemaDeMolde, ErroServico> {
        let def = self.carregador().exigir(template_id)?;
        Ok(schema_do_molde(&def, self.config.regra_de_colisao_padrao))
    }

    /// Lê e mescla `data` e `data_file` (chaves de `data` vencem as do arquivo).
    pub fn ler_entrada(
        &self,
        data: Option<&Json>,
        data_file: Option<&Json>,
    ) -> Result<Json, ErroServico> {
        let direto = como_objeto_dados(data, "data")?;
        let mut do_arquivo: Option<Map<String, Json>> = None;

        if let Some(df_val) = data_file.filter(|v| !v.is_null() && v.as_str() != Some("")) {
            let df_str = match df_val.as_str() {
                Some(s) => s,
                None => {
                    return Err(ErroDeUsuario::proibido(
                        "data_file must be a non-empty path relative to the vault.",
                    )
                    .into());
                }
            };
            let caminho = verificar_caminho_do_cofre(df_str, &self.pasta_de_config, "data_file")?;
            let disco = self.raiz.join(&caminho);
            if !disco.is_file() {
                return Err(ErroDeUsuario::nao_encontrado(format!(
                    "data_file \"{caminho}\" was not found in the vault."
                ))
                .into());
            }
            let texto = fs::read_to_string(&disco)
                .map_err(|erro| ErroServico::Inesperado(erro.to_string()))?;
            if texto.chars().count() > MAX_DATA_FILE_BYTES {
                return Err(ErroDeUsuario::grande_demais(format!(
                    "data_file \"{caminho}\" is larger than {MAX_DATA_FILE_BYTES} bytes."
                ))
                .into());
            }
            let rotulo = format!("data_file \"{caminho}\"");
            do_arquivo = como_objeto_dados(Some(&Json::String(texto)), &rotulo)?;
        }

        let mut combinado = do_arquivo.unwrap_or_default();
        if let Some(mapa_direto) = direto {
            for (k, v) in mapa_direto {
                combinado.insert(k, v);
            }
        }
        Ok(Json::Object(combinado))
    }

    /// Resolve placeholders `{{secret:NOME}}` de Values do cofre em memória, deixando segredos e desconhecidos intactos.
    pub fn resolver_valores_segredos(&self, entrada: Json) -> Json {
        let Some(cofre) = &self.cofre_segredos else {
            return entrada;
        };
        if cofre.esta_travado() {
            return entrada;
        }

        let mut candidatos: Vec<String> = Vec::new();
        let mut vistos: HashSet<String> = HashSet::new();
        coletar_nomes_valores(&entrada, &mut candidatos, &mut vistos);
        if candidatos.is_empty() {
            return entrada;
        }

        let mut resolvidos: HashMap<String, String> = HashMap::new();
        for nome in candidatos {
            if let Ok(mut mapa) = cofre.resolver_valores(std::slice::from_ref(&nome)) {
                if let Some(val) = mapa.remove(&nome) {
                    resolvidos.insert(nome, val.to_string());
                }
            }
        }
        if resolvidos.is_empty() {
            return entrada;
        }

        substituir_valores_no_json(entrada, &resolvidos)
    }

    fn verificar_dados(
        &self,
        def: &DefinicaoDeMolde,
        entrada: &Json,
    ) -> Result<(Map<String, Json>, Vec<String>), ErroDeUsuario> {
        let servico_img = self.imagens();
        let resultado = validar_dados(
            &def.fields,
            entrada,
            OpcoesDeDados {
                agora: Arc::clone(&self.agora),
                verificar_imagem: Some(Arc::new(move |v| {
                    servico_img.descrever_problema_de_entrada(v)
                })),
            },
        );
        if !resultado.erros.is_empty() {
            return Err(ErroDeUsuario::entrada_invalida(
                montar_mensagem_de_dados_invalidos(&def.id, &resultado.erros),
            ));
        }
        Ok((resultado.dados, resultado.avisos))
    }

    fn resolver_imagens(
        &self,
        def: &DefinicaoDeMolde,
        dados: &Map<String, Json>,
        salvar: bool,
        caminho_origem: &str,
    ) -> Result<(Map<String, Json>, Vec<AnexoNaResposta>), ErroDeUsuario> {
        let mut out = dados.clone();
        let mut salvos = Vec::new();
        let imagens = self.imagens();

        for spec in &def.fields {
            if spec.tipo != crate::tipos::TipoDeCampo::Image {
                continue;
            }
            let Some(valor) = out.get(&spec.name).cloned() else {
                continue;
            };
            let resolvido = imagens
                .resolver(&valor, &spec.name, caminho_origem, salvar)
                .map_err(|err| {
                    ErroDeUsuario::novo(
                        format!("Field \"{}\" (image): {}", spec.name, err.mensagem),
                        err.codigo,
                    )
                })?;
            out.insert(spec.name.clone(), resolvido.valor);
            if let Some(anexo) = resolvido.salvo {
                salvos.push(AnexoNaResposta {
                    field: anexo.field,
                    path: anexo.vault_path,
                    source: anexo.source,
                    bytes: anexo.bytes,
                });
            }
        }

        Ok((out, salvos))
    }

    fn destino_de(
        def: &DefinicaoDeMolde,
        sobrescrita: Option<&Json>,
    ) -> Result<Option<String>, ErroDeUsuario> {
        match sobrescrita {
            None | Some(Json::Null) => Ok(def.target_path.clone()),
            Some(Json::String(s)) if s.is_empty() => Ok(def.target_path.clone()),
            Some(Json::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(ErroDeUsuario::entrada_invalida(
                "\"target_path\" must be a text.",
            )),
        }
    }

    fn resolver_target_path(
        &self,
        bruto: &str,
        dados: &Map<String, Json>,
    ) -> Result<String, ErroDeUsuario> {
        let mut escopo = Map::new();
        for (k, v) in dados {
            if ler_imagem_json(v).is_none() {
                escopo.insert(k.clone(), v.clone());
            }
        }
        let renderizado = self
            .motor
            .renderizar(bruto, &escopo, Canal::Obsidian)
            .map_err(|e| {
                ErroDeUsuario::entrada_invalida(format!(
                    "target_path could not be rendered: {}",
                    e.mensagem
                ))
            })?;
        let verificado =
            verificar_caminho_do_cofre(renderizado.trim(), &self.pasta_de_config, "target_path")?;
        Ok(para_caminho_markdown(&verificado))
    }

    fn renderizar_corpo(
        &self,
        def: &DefinicaoDeMolde,
        dados: &Map<String, Json>,
        canal: Canal,
    ) -> Result<String, ErroDeUsuario> {
        self.motor.renderizar(&def.body, dados, canal).map_err(|e| {
            ErroDeUsuario::entrada_invalida(format!(
                "The template \"{}\" could not be rendered: {}",
                def.id, e.mensagem
            ))
        })
    }

    /// Renderiza o molde sem gravar nota nem anexos (`preview` no TS).
    pub fn preview(
        &self,
        args: ArgsNota,
        canal_bruto: Option<&Json>,
    ) -> Result<ResultadoPreview, ErroServico> {
        let canal = ler_canal(canal_bruto)?;
        let def = self.carregador().exigir(&args.template_id)?;
        let entrada = self.ler_entrada(args.data.as_ref(), args.data_file.as_ref())?;
        let (dados, mut avisos) = self.verificar_dados(&def, &entrada)?;
        let (escopo, _) = self.resolver_imagens(&def, &dados, false, "")?;
        let markdown = self.renderizar_corpo(&def, &escopo, canal)?;

        let mut target_path = None;
        if let Some(bruto) = Self::destino_de(&def, args.target_path.as_ref())? {
            match self.resolver_target_path(&bruto, &dados) {
                Ok(tp) => target_path = Some(tp),
                Err(erro) => avisos.push(format!("target_path: {}", erro.mensagem)),
            }
        }

        Ok(ResultadoPreview {
            markdown,
            target_path,
            warnings: avisos,
        })
    }

    /// Preenche, resolve valores do cofre de segredos, salva anexos e cria a nota (`createNote` no TS).
    pub fn criar_nota(&self, args: ArgsNota) -> Result<NotaCriada, ErroServico> {
        let def = self.carregador().exigir(&args.template_id)?;
        let entrada = self.ler_entrada(args.data.as_ref(), args.data_file.as_ref())?;
        let resolvido = self.resolver_valores_segredos(entrada);
        let (dados, avisos) = self.verificar_dados(&def, &resolvido)?;

        let bruto = Self::destino_de(&def, args.target_path.as_ref())?.ok_or_else(|| {
            ErroDeUsuario::entrada_invalida(format!(
                "The template \"{}\" has no target_path. Send \"target_path\" (a path relative to the vault, for example \"Notes/My note.md\").",
                def.id
            ))
        })?;
        let pedido = self.resolver_target_path(&bruto, &dados)?;
        let regra = def
            .collision_rule
            .unwrap_or(self.config.regra_de_colisao_padrao);
        let criador = self.criador_notas();
        let plano = criador.planejar(&pedido, regra)?;

        // Ensaio prévio: falha em molde ou imagem aborta antes de qualquer gravação em disco.
        let (escopo_ensaio, _) = self.resolver_imagens(&def, &dados, false, &plano.caminho)?;
        let _ = self.renderizar_corpo(&def, &escopo_ensaio, Canal::Obsidian)?;

        let (escopo_real, anexos) = self.resolver_imagens(&def, &dados, true, &plano.caminho)?;
        let mut markdown = self.renderizar_corpo(&def, &escopo_real, Canal::Obsidian)?;
        if !markdown.ends_with('\n') {
            markdown.push('\n');
        }
        let escrita = criador.escrever(&plano, &markdown, regra)?;

        Ok(NotaCriada {
            success: true,
            file_path: escrita.caminho,
            requested_path: pedido,
            renamed: escrita.renomeado,
            overwritten: escrita.sobrescreveu,
            attachments: anexos,
            warnings: avisos,
        })
    }

    /// Valida e grava uma nota de molde na pasta configurada (`TemplateCreator.create` no TS).
    pub fn criar_molde(&self, args: ArgsCriarMolde) -> Result<MoldeCriado, ErroServico> {
        let id = exigir_texto(args.template_id.as_ref(), "template_id")?
            .trim()
            .to_string();
        if !regex_template_id_criacao().is_match(&id) {
            return Err(ErroDeUsuario::entrada_invalida(format!(
                "template_id \"{id}\" is not valid: use letters, digits, \"_\" and \"-\" (up to 64 characters)."
            ))
            .into());
        }
        let description = exigir_texto(args.description.as_ref(), "description")?
            .trim()
            .to_string();
        let target_path = exigir_texto(args.target_path.as_ref(), "target_path")?
            .trim()
            .to_string();
        let corpo_bruto = exigir_texto(args.markdown_body.as_ref(), "markdown_body")?;
        let body = limpar_corpo(corpo_bruto);

        let collision_rule = match args.collision_rule.as_ref() {
            None | Some(Json::Null) => None,
            Some(Json::String(s)) => match RegraDeColisao::de_str(s) {
                Some(r) => Some(r),
                None => {
                    return Err(ErroDeUsuario::entrada_invalida(format!(
                        "collision_rule must be one of: {}.",
                        COLLISION_RULES.join(", ")
                    ))
                    .into());
                }
            },
            Some(_) => {
                return Err(ErroDeUsuario::entrada_invalida(format!(
                    "collision_rule must be one of: {}.",
                    COLLISION_RULES.join(", ")
                ))
                .into());
            }
        };

        let append_block = texto_opcional(args.append_block.as_ref(), "append_block")?;
        let index_block = texto_opcional(args.index_block.as_ref(), "index_block")?;
        let index_heading = texto_opcional(args.index_heading.as_ref(), "index_heading")?
            .map(|s| s.trim().to_string());
        if index_block.is_some() != index_heading.is_some() {
            return Err(ErroDeUsuario::entrada_invalida(
                "index_block and index_heading go together: send both or neither.",
            )
            .into());
        }

        let campos_json_val: Option<Json> = match args.fields {
            None => None,
            Some(Json::String(s)) => Some(serde_json::from_str(&s).map_err(|_| {
                ErroDeUsuario::entrada_invalida(
                    "\"fields\" must be a JSON object, but the text is not valid JSON.",
                )
            })?),
            Some(outro) => Some(outro),
        };
        if let Some(ref f) = campos_json_val {
            if !f.is_object() {
                return Err(ErroDeUsuario::entrada_invalida(
                    "\"fields\" must be an object that maps each field name to { type, required, description, columns, default }.",
                )
                .into());
            }
        }
        let campos_analisados = analisar_campos(campos_json_val.as_ref());

        let def = DefinicaoDeMolde {
            id: id.clone(),
            description,
            target_path: Some(target_path),
            collision_rule,
            fields: campos_analisados.campos,
            append_block,
            index_block,
            index_heading,
            body,
            source_path: String::new(),
        };
        let check = verificar_definicao(
            &def,
            &self.motor,
            OpcoesVerificacaoDefinicao {
                exigir_declaradas: true,
                pasta_de_config: &self.pasta_de_config,
            },
        );
        let mut erros = campos_analisados.erros;
        erros.extend(check.erros);
        if !erros.is_empty() {
            return Err(ErroDeUsuario::entrada_invalida(format!(
                "The template was not saved. Fix and try again:\n- {}",
                erros.join("\n- ")
            ))
            .into());
        }

        let carregador = self.carregador();
        let existente = carregador.achar(&id);
        let pasta = normalizar_caminho_obsidian(self.config.pasta_dos_moldes.trim());
        let caminho = match &existente {
            Some(antigo) => antigo.source_path.clone(),
            None => {
                let bruto = if pasta.is_empty() || pasta == "/" {
                    format!("{id}.md")
                } else {
                    format!("{pasta}/{id}.md")
                };
                verificar_caminho_do_cofre(&bruto, &self.pasta_de_config, "The templates folder")?
            }
        };

        let conteudo = serializar_molde(&def).map_err(ErroServico::Inesperado)?;
        let relido = analisar_nota_de_molde(&caminho, &conteudo);
        let relido_ok = relido
            .definicao
            .as_ref()
            .is_some_and(|d| d.id == id && d.fields.len() == def.fields.len());
        if !relido_ok {
            let motivos: Vec<&str> = relido
                .problemas
                .iter()
                .map(|p| p.message.as_str())
                .collect();
            let sufixo = if motivos.is_empty() {
                ".".to_string()
            } else {
                format!(": {}", motivos.join("; "))
            };
            return Err(ErroDeUsuario::entrada_invalida(format!(
                "The template could not be written as a valid note{sufixo}"
            ))
            .into());
        }

        let criador = self.criador_notas();
        let plano = criador.planejar(&caminho, RegraDeColisao::Overwrite)?;
        let _ = criador.escrever(&plano, &conteudo, RegraDeColisao::Overwrite)?;

        Ok(MoldeCriado {
            success: true,
            template_id: id,
            note: caminho,
            created: existente.is_none(),
            variables: check.variaveis,
            warnings: check.avisos,
        })
    }
}

fn ler_canal(valor: Option<&Json>) -> Result<Canal, ErroDeUsuario> {
    match valor {
        None | Some(Json::Null) => Ok(Canal::Obsidian),
        Some(Json::String(s)) if s == "obsidian" => Ok(Canal::Obsidian),
        Some(Json::String(s)) if s == "telegram" => Ok(Canal::Telegram),
        Some(_) => Err(ErroDeUsuario::entrada_invalida(
            "\"channel\" must be \"obsidian\" or \"telegram\".",
        )),
    }
}

fn como_objeto_dados(
    valor: Option<&Json>,
    rotulo: &str,
) -> Result<Option<Map<String, Json>>, ErroDeUsuario> {
    let Some(v) = valor else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    let analisado = match v.as_str() {
        Some(s) => serde_json::from_str::<Json>(s).map_err(|_| {
            ErroDeUsuario::entrada_invalida(format!(
                "\"{rotulo}\" must be a JSON object, but the text is not valid JSON."
            ))
        })?,
        None => v.clone(),
    };
    match analisado {
        Json::Object(mapa) => Ok(Some(mapa)),
        _ => Err(ErroDeUsuario::entrada_invalida(format!(
            "\"{rotulo}\" must be a JSON object."
        ))),
    }
}

fn exigir_texto<'a>(valor: Option<&'a Json>, rotulo: &str) -> Result<&'a str, ErroDeUsuario> {
    match valor.and_then(Json::as_str) {
        Some(s) if !s.trim().is_empty() => Ok(s),
        _ => Err(ErroDeUsuario::entrada_invalida(format!(
            "\"{rotulo}\" must be a non-empty text."
        ))),
    }
}

fn texto_opcional(valor: Option<&Json>, rotulo: &str) -> Result<Option<String>, ErroDeUsuario> {
    match valor {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(s)) if s.is_empty() => Ok(None),
        outro => exigir_texto(outro, rotulo).map(|s| Some(s.to_string())),
    }
}

fn campo_para_yaml(spec: &EspecDeCampo) -> Json {
    let mut obj = Map::new();
    obj.insert(
        "type".to_string(),
        Json::String(spec.tipo.as_str().to_string()),
    );
    obj.insert("required".to_string(), Json::Bool(spec.required));
    if let Some(desc) = spec.description.as_deref().filter(|s| !s.is_empty()) {
        obj.insert("description".to_string(), Json::String(desc.to_string()));
    }
    if let Some(cols) = &spec.columns {
        if !cols.is_empty() {
            obj.insert(
                "columns".to_string(),
                Json::Array(cols.iter().cloned().map(Json::String).collect()),
            );
        }
    }
    if let Some(padrao) = &spec.default {
        obj.insert("default".to_string(), padrao.clone());
    }
    Json::Object(obj)
}

/// Serializa uma [`DefinicaoDeMolde`] para nota Markdown com frontmatter YAML e corpo (`serializeTemplate` no TS).
pub fn serializar_molde(def: &DefinicaoDeMolde) -> Result<String, String> {
    let mut front = Map::new();
    front.insert("template_id".to_string(), Json::String(def.id.clone()));
    front.insert(
        "description".to_string(),
        Json::String(def.description.clone()),
    );
    if let Some(tp) = def.target_path.as_deref().filter(|s| !s.is_empty()) {
        front.insert("target_path".to_string(), Json::String(tp.to_string()));
    }
    if let Some(cr) = def.collision_rule {
        front.insert(
            "collision_rule".to_string(),
            Json::String(cr.as_str().to_string()),
        );
    }
    if let Some(ab) = def.append_block.as_deref().filter(|s| !s.is_empty()) {
        front.insert("append_block".to_string(), Json::String(ab.to_string()));
    }
    if let Some(ib) = def.index_block.as_deref().filter(|s| !s.is_empty()) {
        front.insert("index_block".to_string(), Json::String(ib.to_string()));
    }
    if let Some(ih) = def.index_heading.as_deref().filter(|s| !s.is_empty()) {
        front.insert("index_heading".to_string(), Json::String(ih.to_string()));
    }
    let mut mapa_campos = Map::new();
    for spec in &def.fields {
        mapa_campos.insert(spec.name.clone(), campo_para_yaml(spec));
    }
    front.insert("fields".to_string(), Json::Object(mapa_campos));

    let yaml_valor = de_json(&Json::Object(front));
    let yaml_texto = emitir(&yaml_valor);
    let corpo = if def.body.ends_with('\n') {
        def.body.clone()
    } else {
        format!("{}\n", def.body)
    };
    Ok(format!("---\n{}\n---\n\n{corpo}", yaml_texto.trim_end()))
}

fn coletar_nomes_valores(no: &Json, lista: &mut Vec<String>, vistos: &mut HashSet<String>) {
    match no {
        Json::String(s) => {
            for cap in regex_placeholder_valor().captures_iter(s) {
                if let Some(nome) = cap.get(1).map(|m| m.as_str()) {
                    if vistos.insert(nome.to_string()) {
                        lista.push(nome.to_string());
                    }
                }
            }
        }
        Json::Array(arr) => {
            for item in arr {
                coletar_nomes_valores(item, lista, vistos);
            }
        }
        Json::Object(mapa) => {
            for v in mapa.values() {
                coletar_nomes_valores(v, lista, vistos);
            }
        }
        Json::Null | Json::Bool(_) | Json::Number(_) => {}
    }
}

fn substituir_valores_no_json(no: Json, resolvidos: &HashMap<String, String>) -> Json {
    match no {
        Json::String(s) => {
            if !s.contains("{{") {
                return Json::String(s);
            }
            let re = regex_placeholder_valor();
            let mut saida = String::with_capacity(s.len());
            let mut cursor = 0usize;
            for cap in re.captures_iter(&s) {
                let mat = cap.get(0).expect("match completo");
                saida.push_str(&s[cursor..mat.start()]);
                let nome = cap.get(1).map(|m| m.as_str()).unwrap_or("");
                if let Some(val) = resolvidos.get(nome) {
                    saida.push_str(val.as_str());
                } else {
                    saida.push_str(mat.as_str());
                }
                cursor = mat.end();
            }
            saida.push_str(&s[cursor..]);
            Json::String(saida)
        }
        Json::Array(arr) => Json::Array(
            arr.into_iter()
                .map(|item| substituir_valores_no_json(item, resolvidos))
                .collect(),
        ),
        Json::Object(mapa) => {
            let mut novo = Map::new();
            for (k, v) in mapa {
                novo.insert(k, substituir_valores_no_json(v, resolvidos));
            }
            Json::Object(novo)
        }
        outro => outro,
    }
}
