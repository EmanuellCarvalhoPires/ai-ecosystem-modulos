//! Módulo nativo `ai-templates`: catálogo fixo (`tools.json`), entradas dinâmicas `template:<id>`, fábrica e alça.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use ai_ecosystem_core::catalogo::ToolCatalogo;
use ai_ecosystem_core::config::{Config, ConfigTemplates};
use ai_ecosystem_core::contrato::resultado_texto;
use ai_ecosystem_core::erros::Resultado;
use ai_ecosystem_core::mcp::Futuro;
use ai_ecosystem_core::nativos::{
    ContextoChamadaNativa, ContextoModulo, FabricaModulo, ModuloNativo,
};
use ai_ecosystem_core::rotas::Destino;
use ai_ecosystem_core::segredos::CofreSegredos;
use chrono::{DateTime, Local};
use serde::Deserialize;
use serde_json::{json, Map, Value as Json};

use crate::carregador::{CarregadorDeMoldes, ConfiguracaoMoldes};
use crate::servico::{ArgsCriarMolde, ArgsNota, ErroServico, ServicoMoldes};
use crate::tipos::{DefinicaoDeMolde, ErroDeUsuario, EspecDeCampo, RegraDeColisao, TipoDeCampo};
use crate::MODULO;

const TOOLS_FIXAS_JSON: &str = include_str!("tools.json");
const PREFIXO_TOOL_MOLDE: &str = "template:";
const MAX_COMPRIMENTO_RESUMO: usize = 100;
const CHAVES_CONTROLE_MOLDE: [&str; 3] = ["target_path", "data_file", "preview"];

#[derive(Debug, Deserialize)]
struct EntradaToolJson {
    id: String,
    modulo: String,
    titulo: Option<String>,
    resumo: String,
    descricao: String,
    categoria: String,
    efeito: String,
    exposicao: String,
    kind: String,
    schema: Option<Json>,
}

/// Carrega as 5 definições fixas de tools exportadas de `templates-module.ts` (`tools.json`).
pub fn catalogo_fixo() -> Vec<ToolCatalogo> {
    let entradas: Vec<EntradaToolJson> =
        serde_json::from_str(TOOLS_FIXAS_JSON).expect("tools.json embutido deve ser válido");
    entradas
        .into_iter()
        .map(|item| ToolCatalogo {
            id: item.id,
            modulo: item.modulo,
            titulo: item.titulo,
            resumo: item.resumo,
            descricao: item.descricao,
            categoria: item.categoria,
            efeito: item.efeito,
            exposicao: item.exposicao,
            kind: item.kind,
            schema: item.schema,
            substituta: None,
        })
        .collect()
}

/// Extrai o `template_id` de um nome `template:<id>` (`templateIdFromToolName` no TS).
pub fn id_molde_de_nome_tool(nome_tool: &str) -> Option<&str> {
    let resto = nome_tool.strip_prefix(PREFIXO_TOOL_MOLDE)?.trim();
    if resto.is_empty() {
        None
    } else {
        Some(resto)
    }
}

/// Extrai a pasta fixa inicial de `target_path` (`targetFolderOf` no TS).
pub fn pasta_alvo_de(target_path: Option<&str>) -> Option<String> {
    let bruto = target_path?.trim().replace('\\', "/");
    let antes_expressao = bruto
        .split("{{")
        .next()
        .unwrap_or("")
        .split("{%")
        .next()
        .unwrap_or("");
    let barra = antes_expressao.rfind('/')?;
    if barra > 0 {
        Some(antes_expressao[..barra].to_string())
    } else {
        None
    }
}

fn resumir(texto: &str) -> String {
    let primeira_linha = texto.lines().next().unwrap_or("").trim();
    if primeira_linha.chars().count() <= MAX_COMPRIMENTO_RESUMO {
        return primeira_linha.to_string();
    }
    let prefixo: String = primeira_linha
        .chars()
        .take(MAX_COMPRIMENTO_RESUMO - 3)
        .collect();
    format!("{}...", prefixo.trim_end())
}

fn tipo_json_campo(tipo: TipoDeCampo) -> &'static str {
    match tipo {
        TipoDeCampo::Number => "number",
        TipoDeCampo::Boolean => "boolean",
        TipoDeCampo::Table | TipoDeCampo::Object => "object",
        TipoDeCampo::List => "array",
        TipoDeCampo::String | TipoDeCampo::Date | TipoDeCampo::Image => "string",
    }
}

fn schema_campo_indice(spec: &EspecDeCampo) -> Json {
    let mut partes: Vec<String> = Vec::new();
    if let Some(desc) = spec.description.as_deref().filter(|s| !s.is_empty()) {
        partes.push(desc.to_string());
    }
    if let Some(cols) = &spec.columns {
        if !cols.is_empty() {
            partes.push(format!("Colunas: {}.", cols.join(", ")));
        }
    }
    let descricao = if partes.is_empty() {
        format!("Campo do tipo {}.", spec.tipo)
    } else {
        partes.join(" ")
    };
    json!({
        "type": tipo_json_campo(spec.tipo),
        "description": descricao,
    })
}

/// Constrói uma entrada `template:<id>` no catálogo por molde (`buildTemplateIndexEntries` no TS).
///
/// Observação: [`ToolCatalogo`] não possui campo `aprovacao`; portanto moldes de regra `overwrite`
/// mantêm `efeito: "cofre"` e a exigência de aprovação depende das políticas do usuário (`politicas.json`).
pub fn entradas_de_molde(
    moldes: &[DefinicaoDeMolde],
    _regra_padrao: RegraDeColisao,
) -> Vec<ToolCatalogo> {
    moldes
        .iter()
        .map(|def| {
            let obrigatorias: Vec<String> = def
                .fields
                .iter()
                .filter(|f| f.required)
                .map(|f| f.name.clone())
                .collect();
            let base = if def.description.is_empty() {
                format!("Molde de nota \"{}\".", def.id)
            } else {
                def.description.clone()
            };
            let lista_variaveis = if obrigatorias.is_empty() {
                "nenhuma".to_string()
            } else {
                obrigatorias.join(", ")
            };
            let descricao = format!("{base} Variáveis obrigatórias: {lista_variaveis}.");

            let mut props_campos = Map::new();
            for campo in &def.fields {
                props_campos.insert(campo.name.clone(), schema_campo_indice(campo));
            }
            let mut schema_data = Map::new();
            schema_data.insert("type".to_string(), Json::String("object".to_string()));
            schema_data.insert(
                "description".to_string(),
                Json::String("Valores dos campos do molde, pelo nome do campo.".to_string()),
            );
            schema_data.insert("properties".to_string(), Json::Object(props_campos));
            schema_data.insert("additionalProperties".to_string(), Json::Bool(true));
            if !obrigatorias.is_empty() {
                schema_data.insert(
                    "required".to_string(),
                    Json::Array(obrigatorias.iter().cloned().map(Json::String).collect()),
                );
            }

            let mut props_topo = Map::new();
            props_topo.insert("data".to_string(), Json::Object(schema_data));
            props_topo.insert(
                "target_path".to_string(),
                json!({
                    "type": "string",
                    "description": "Caminho da nota no cofre. Substitui o target_path do molde."
                }),
            );
            props_topo.insert(
                "preview".to_string(),
                json!({
                    "type": "boolean",
                    "description": "true renders the note without saving it."
                }),
            );

            let mut input_schema = Map::new();
            input_schema.insert("type".to_string(), Json::String("object".to_string()));
            input_schema.insert("properties".to_string(), Json::Object(props_topo));
            if !obrigatorias.is_empty() {
                input_schema.insert(
                    "required".to_string(),
                    Json::Array(vec![Json::String("data".to_string())]),
                );
            }

            ToolCatalogo {
                id: format!("{PREFIXO_TOOL_MOLDE}{}", def.id),
                modulo: MODULO.to_string(),
                titulo: Some(def.id.clone()),
                resumo: resumir(&base),
                descricao,
                categoria: pasta_alvo_de(def.target_path.as_deref())
                    .unwrap_or_else(|| "Moldes".to_string()),
                efeito: "cofre".to_string(),
                exposicao: "indice".to_string(),
                kind: "template".to_string(),
                schema: Some(Json::Object(input_schema)),
                substituta: None,
            }
        })
        .collect()
}

/// Referência compartilhada ao [`ModuloTemplates`] atualmente aberto pelo serviço do app.
#[derive(Default)]
pub struct AlcaTemplates {
    atual: RwLock<Option<Arc<ModuloTemplates>>>,
}

impl AlcaTemplates {
    /// Cria uma alça vazia.
    pub fn nova() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub(crate) fn guardar(&self, modulo: Arc<ModuloTemplates>) {
        let mut guarda = self
            .atual
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guarda = Some(modulo);
    }

    /// Limpa a referência ao travar/fechar o app.
    pub fn limpar(&self) {
        let mut guarda = self
            .atual
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guarda = None;
    }

    /// Obtém o módulo aberto no momento, se houver.
    pub fn obter(&self) -> Option<Arc<ModuloTemplates>> {
        self.atual
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Estado JSON atual do módulo, se estiver aberto.
    pub fn estado(&self) -> Option<Json> {
        self.obter().map(|m| m.estado())
    }
}

/// Fábrica que instancia [`ModuloTemplates`] ao destravar e atualiza [`AlcaTemplates`].
pub struct FabricaTemplates {
    pub alca: Arc<AlcaTemplates>,
}

impl FabricaModulo for FabricaTemplates {
    fn modulo(&self) -> &str {
        MODULO
    }

    fn abrir(&self, ctx: &ContextoModulo) -> Resultado<Arc<dyn ModuloNativo>> {
        let modulo = ModuloTemplates::abrir(ctx)?;
        self.alca.guardar(Arc::clone(&modulo));
        Ok(modulo)
    }

    fn fechar(&self) {
        self.alca.limpar();
    }
}

/// Módulo nativo de moldes de notas (`ai-templates`).
pub struct ModuloTemplates {
    ctx: ContextoModulo,
    agora: Arc<dyn Fn() -> DateTime<Local> + Send + Sync>,
    pasta_de_config: String,
    tmpdir: Option<std::path::PathBuf>,
    rota: Mutex<Destino>,
    ultimo_erro: Mutex<Option<String>>,
}

impl ModuloTemplates {
    /// Abre o módulo para `ctx` usando o relógio real (`Local::now`).
    pub fn abrir(ctx: &ContextoModulo) -> Resultado<Arc<Self>> {
        Ok(Self::com_relogio(ctx, Arc::new(Local::now)))
    }

    /// Cria o módulo injetando relógio determinístico (útil para testes isolados).
    pub fn com_relogio(
        ctx: &ContextoModulo,
        agora: Arc<dyn Fn() -> DateTime<Local> + Send + Sync>,
    ) -> Arc<Self> {
        let (_, erro_cfg) = carregar_config_app(&ctx.pasta_dados);
        Arc::new(Self {
            ctx: ctx.clone(),
            agora,
            pasta_de_config: ".obsidian".to_string(),
            tmpdir: None,
            rota: Mutex::new(Destino::Servico),
            ultimo_erro: Mutex::new(erro_cfg),
        })
    }

    /// Configura diretório temporário customizado (útil em testes).
    pub fn com_tmpdir(mut self, tmpdir: std::path::PathBuf) -> Self {
        self.tmpdir = Some(tmpdir);
        self
    }

    fn configuracao_atual(&self) -> (ConfiguracaoMoldes, Option<String>) {
        let (cfg_app, erro_cfg) = carregar_config_app(&self.ctx.pasta_dados);
        self.registrar_erro(erro_cfg.clone());
        let cfg = ConfiguracaoMoldes::carregar(&self.ctx.pasta_cofre, &cfg_app);
        (cfg, erro_cfg)
    }

    /// Serviço de moldes para telas e comandos do app (nota diária, tela de moldes).
    pub fn servico_para_interface(&self) -> ServicoMoldes {
        let (config, _) = self.configuracao_atual();
        let mut servico = ServicoMoldes::com_relogio(
            &self.ctx.pasta_cofre,
            config,
            self.ctx.servicos.cofre(),
            Arc::clone(&self.agora),
        )
        .com_pasta_de_config(self.pasta_de_config.clone());
        if let Some(dir) = &self.tmpdir {
            servico = servico.com_tmpdir(dir.clone());
        }
        servico
    }

    fn registrar_erro(&self, erro: Option<String>) {
        let mut guarda = self
            .ultimo_erro
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *guarda = erro;
    }

    fn executar_sincrono(
        ctx: &ContextoModulo,
        agora: Arc<dyn Fn() -> DateTime<Local> + Send + Sync>,
        pasta_de_config: &str,
        tmpdir: Option<std::path::PathBuf>,
        cofre_segredos: Option<Arc<dyn CofreSegredos>>,
        tool: &str,
        args: Json,
    ) -> (Result<String, ErroServico>, Option<String>) {
        let (cfg_app, erro_cfg) = carregar_config_app(&ctx.pasta_dados);
        let config = ConfiguracaoMoldes::carregar(&ctx.pasta_cofre, &cfg_app);
        let mut servico =
            ServicoMoldes::com_relogio(&ctx.pasta_cofre, config, cofre_segredos, agora)
                .com_pasta_de_config(pasta_de_config);
        if let Some(dir) = tmpdir {
            servico = servico.com_tmpdir(dir);
        }

        let mapa_args = args.as_object().cloned().unwrap_or_default();

        let res = match tool {
            "list_templates" => serializar_json(&servico.listar()),
            "get_template_schema" => {
                let id = mapa_args
                    .get("template_id")
                    .and_then(Json::as_str)
                    .unwrap_or("");
                servico.schema(id).and_then(|s| serializar_json(&s))
            }
            "create_note_from_template" => {
                let pedido = ArgsNota {
                    template_id: mapa_args
                        .get("template_id")
                        .and_then(Json::as_str)
                        .unwrap_or("")
                        .to_string(),
                    data: mapa_args.get("data").cloned(),
                    data_file: mapa_args.get("data_file").cloned(),
                    target_path: mapa_args.get("target_path").cloned(),
                };
                servico.criar_nota(pedido).and_then(|n| serializar_json(&n))
            }
            "preview_template" => {
                let pedido = ArgsNota {
                    template_id: mapa_args
                        .get("template_id")
                        .and_then(Json::as_str)
                        .unwrap_or("")
                        .to_string(),
                    data: mapa_args.get("data").cloned(),
                    data_file: mapa_args.get("data_file").cloned(),
                    target_path: mapa_args.get("target_path").cloned(),
                };
                servico
                    .preview(pedido, mapa_args.get("channel"))
                    .and_then(|p| serializar_json(&p))
            }
            "create_template" => {
                let pedido = ArgsCriarMolde {
                    template_id: mapa_args.get("template_id").cloned(),
                    description: mapa_args.get("description").cloned(),
                    target_path: mapa_args.get("target_path").cloned(),
                    fields: mapa_args.get("fields").cloned(),
                    markdown_body: mapa_args.get("markdown_body").cloned(),
                    collision_rule: mapa_args.get("collision_rule").cloned(),
                    append_block: mapa_args.get("append_block").cloned(),
                    index_block: mapa_args.get("index_block").cloned(),
                    index_heading: mapa_args.get("index_heading").cloned(),
                };
                servico
                    .criar_molde(pedido)
                    .and_then(|c| serializar_json(&c))
            }
            outro => {
                if let Some(template_id) = id_molde_de_nome_tool(outro) {
                    let data = match mapa_args.get("data") {
                        Some(d) => Some(d.clone()),
                        None => {
                            let mut soltos = Map::new();
                            for (k, v) in &mapa_args {
                                if !CHAVES_CONTROLE_MOLDE.contains(&k.as_str()) {
                                    soltos.insert(k.clone(), v.clone());
                                }
                            }
                            Some(Json::Object(soltos))
                        }
                    };
                    let pedido = ArgsNota {
                        template_id: template_id.to_string(),
                        data,
                        data_file: mapa_args.get("data_file").cloned(),
                        target_path: mapa_args.get("target_path").cloned(),
                    };
                    if mapa_args.get("preview") == Some(&Json::Bool(true)) {
                        servico
                            .preview(pedido, Some(&Json::String("obsidian".to_string())))
                            .and_then(|p| {
                                let mut obj = Map::new();
                                obj.insert("preview".to_string(), Json::Bool(true));
                                obj.insert("markdown".to_string(), Json::String(p.markdown));
                                if let Some(tp) = p.target_path {
                                    obj.insert("target_path".to_string(), Json::String(tp));
                                }
                                obj.insert(
                                    "warnings".to_string(),
                                    Json::Array(p.warnings.into_iter().map(Json::String).collect()),
                                );
                                serializar_json(&Json::Object(obj))
                            })
                    } else {
                        servico.criar_nota(pedido).and_then(|n| serializar_json(&n))
                    }
                } else {
                    Err(ErroServico::Usuario(ErroDeUsuario::entrada_invalida(
                        format!("\"{outro}\" is not a template of AI Templates."),
                    )))
                }
            }
        };

        (res, erro_cfg)
    }
}

impl ModuloNativo for ModuloTemplates {
    fn modulo(&self) -> &str {
        MODULO
    }

    fn tools(&self) -> Vec<ToolCatalogo> {
        let (config, _) = self.configuracao_atual();
        let carga = CarregadorDeMoldes::novo(&self.ctx.pasta_cofre, config.clone()).carregar();
        let mut todas = catalogo_fixo();
        todas.extend(entradas_de_molde(
            &carga.moldes,
            config.regra_de_colisao_padrao,
        ));
        todas
    }

    fn tools_assumidas(&self) -> bool {
        true
    }

    fn oculta_tools_do_plugin(&self) -> bool {
        false
    }

    fn comparar_na_sombra(&self, tool: &str) -> bool {
        matches!(tool, "list_templates" | "get_template_schema")
    }

    fn rota_mudou(&self, destino: Destino) {
        let mut guarda = self.rota.lock().unwrap_or_else(PoisonError::into_inner);
        *guarda = destino;
    }

    fn estado(&self) -> Json {
        let (config, _) = self.configuracao_atual();
        let carga = CarregadorDeMoldes::novo(&self.ctx.pasta_cofre, config).carregar();
        let rota = *self.rota.lock().unwrap_or_else(PoisonError::into_inner);
        let ultimo_erro = self
            .ultimo_erro
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        json!({
            "rota": nome_rota(rota),
            "moldes": carga.moldes.len(),
            "problemas": carga.problemas.len(),
            "ultimo_erro": ultimo_erro,
        })
    }

    fn chamar<'a>(&'a self, tool: &'a str, args: Json) -> Futuro<'a, Json> {
        self.executar_chamada(tool, args)
    }

    fn chamar_com_contexto<'a>(
        &'a self,
        _ctx: &'a ContextoChamadaNativa,
        tool: &'a str,
        args: Json,
    ) -> Futuro<'a, Json> {
        self.executar_chamada(tool, args)
    }
}

impl ModuloTemplates {
    fn executar_chamada<'a>(&'a self, tool: &'a str, args: Json) -> Futuro<'a, Json> {
        let ctx_modulo = self.ctx.clone();
        let agora = Arc::clone(&self.agora);
        let pasta_de_config = self.pasta_de_config.clone();
        let tmpdir = self.tmpdir.clone();
        let tool_nome = tool.to_string();
        let cofre_segredos = self.ctx.servicos.cofre();
        let cofre_redator = cofre_segredos.clone();

        Box::pin(async move {
            let (resultado, erro_cfg) = tokio::task::spawn_blocking(move || {
                Self::executar_sincrono(
                    &ctx_modulo,
                    agora,
                    &pasta_de_config,
                    tmpdir,
                    cofre_segredos,
                    &tool_nome,
                    args,
                )
            })
            .await
            .unwrap_or_else(|e| (Err(ErroServico::Inesperado(e.to_string())), None));

            self.registrar_erro(erro_cfg);

            let (texto, eh_erro) = match resultado {
                Ok(json_str) => (json_str, false),
                Err(ErroServico::Usuario(u)) => (u.mensagem, true),
                Err(ErroServico::Inesperado(msg)) => (format!("Unexpected error: {msg}"), true),
            };
            let limpo = redigir_texto(&texto, cofre_redator.as_deref());
            resultado_texto(limpo, eh_erro)
        })
    }
}

fn serializar_json<T: serde::Serialize>(valor: &T) -> Result<String, ErroServico> {
    serde_json::to_string_pretty(valor).map_err(|e| ErroServico::Inesperado(e.to_string()))
}

fn redigir_texto(texto: &str, cofre: Option<&dyn CofreSegredos>) -> String {
    match cofre {
        Some(c) => c.redigir(texto),
        None => texto.to_string(),
    }
}

fn carregar_config_app(pasta_dados: &Path) -> (ConfigTemplates, Option<String>) {
    match Config::carregar(pasta_dados) {
        Ok(Some(cfg)) => (cfg.templates, None),
        Ok(None) => (ConfigTemplates::default(), None),
        Err(err) => (ConfigTemplates::default(), Some(err.to_string())),
    }
}

fn nome_rota(destino: Destino) -> &'static str {
    match destino {
        Destino::Plugin => "plugin",
        Destino::Sombra => "sombra",
        Destino::Servico => "servico",
    }
}
