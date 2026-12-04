//! Módulo nativo `ai-ecosystem-sticky` (`ModuloNativo`, AIE-47): as tools de Sticky Notes e da
//! Fila de Foco no catálogo indexado (exposição `indice`, chamadas por `tools_run`). Só existe no
//! app; as regras ficam em [`crate::ferramentas`].

use std::path::PathBuf;
use std::sync::Arc;

use ai_ecosystem_core::catalogo::ToolCatalogo;
use ai_ecosystem_core::config::Config;
use ai_ecosystem_core::contrato::resultado_texto;
use ai_ecosystem_core::mcp::Futuro;
use ai_ecosystem_core::nativos::{ContextoChamadaNativa, ContextoModulo, ModuloNativo};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::alca::AlcaSticky;
use crate::ferramentas::{self, ContextoSticky};
use crate::tempo::agora_local;
use crate::MODULO;

const TOOLS_JSON: &str = include_str!("tools.json");

#[derive(Deserialize)]
struct ToolExportada {
    id: String,
    modulo: String,
    titulo: Option<String>,
    resumo: String,
    descricao: String,
    categoria: String,
    efeito: String,
    exposicao: String,
    kind: String,
    schema: Option<Value>,
}

/// Catálogo das tools do módulo, lido do `tools.json` embutido.
pub fn catalogo() -> Vec<ToolCatalogo> {
    let exportadas: Vec<ToolExportada> =
        serde_json::from_str(TOOLS_JSON).expect("tools.json embutido deve ser um JSON válido");
    exportadas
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

/// Módulo nativo de Sticky Notes e Foco.
pub struct ModuloSticky {
    cofre: PathBuf,
    pasta_dados: PathBuf,
    alca: Arc<AlcaSticky>,
}

impl ModuloSticky {
    /// Abre o módulo com o contexto do núcleo e a alça compartilhada com o app.
    pub fn abrir(ctx: &ContextoModulo, alca: Arc<AlcaSticky>) -> Arc<ModuloSticky> {
        Arc::new(ModuloSticky {
            cofre: ctx.pasta_cofre.clone(),
            pasta_dados: ctx.pasta_dados.clone(),
            alca,
        })
    }

    /// Contexto de cada chamada: a configuração é relida do `config.json` para valer a pasta e
    /// a duração padrão atuais (o usuário pode trocá-las nas Configurações com o app aberto).
    fn contexto(&self) -> ContextoSticky {
        let config = Config::carregar(&self.pasta_dados)
            .ok()
            .flatten()
            .map(|c| c.sticky)
            .unwrap_or_default();
        ContextoSticky {
            cofre: self.cofre.clone(),
            pasta_dados: self.pasta_dados.clone(),
            config,
        }
    }

    async fn executar(&self, tool: &str, args: Value) -> Value {
        let ctx = self.contexto();
        let nome = tool.to_string();
        let feito = tokio::task::spawn_blocking(move || {
            ferramentas::executar(&ctx, &nome, &args, agora_local())
        })
        .await;
        match feito {
            Ok(Ok(resposta)) => {
                if let Some(aviso) = resposta.aviso {
                    self.alca.avisar(aviso);
                }
                resultado_texto(resposta.json.to_string(), false)
            }
            Ok(Err(mensagem)) => resultado_texto(format!("Error: {mensagem}"), true),
            Err(falha) => resultado_texto(
                format!("Error: falha interna na tool {tool}: {falha}"),
                true,
            ),
        }
    }
}

impl ModuloNativo for ModuloSticky {
    fn modulo(&self) -> &str {
        MODULO
    }

    fn tools(&self) -> Vec<ToolCatalogo> {
        catalogo()
    }

    fn chamar<'a>(&'a self, tool: &'a str, args: Value) -> Futuro<'a, Value> {
        Box::pin(async move { self.executar(tool, args).await })
    }

    fn chamar_com_contexto<'a>(
        &'a self,
        _ctx: &'a ContextoChamadaNativa,
        tool: &'a str,
        args: Value,
    ) -> Futuro<'a, Value> {
        Box::pin(async move { self.executar(tool, args).await })
    }

    fn estado(&self) -> Value {
        json!({ "tools": ferramentas::TOOLS.len() })
    }

    fn tools_assumidas(&self) -> bool {
        false
    }

    fn oculta_tools_do_plugin(&self) -> bool {
        false
    }

    fn comparar_na_sombra(&self, _tool: &str) -> bool {
        false
    }
}
