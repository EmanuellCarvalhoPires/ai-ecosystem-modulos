//! Módulo nativo `ai-ecosystem-codigo` (`ModuloNativo`, AIE-211): as tools de grafo de código
//! no catálogo indexado (exposição `indice`, chamadas por `tools_run` e registradas no
//! Inspector). Só existe no app; as regras ficam em [`crate::ferramentas`].

use std::path::PathBuf;
use std::sync::Arc;

use ai_ecosystem_core::catalogo::ToolCatalogo;
use ai_ecosystem_core::config::Config;
use ai_ecosystem_core::contrato::resultado_texto;
use ai_ecosystem_core::integracao::pasta_pessoal;
use ai_ecosystem_core::mcp::Futuro;
use ai_ecosystem_core::nativos::{ContextoChamadaNativa, ContextoModulo, ModuloNativo};
use ai_ecosystem_core::pastas::ARQUIVO_USO;
use ai_ecosystem_logs::ferramentas_sessao::pastas_padrao;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::acerto::FontesSessoes;
use crate::atualizacao::Atualizacoes;
use crate::ferramentas::{self, ContextoCodigo};
use crate::grafo::CacheGrafos;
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

/// Módulo nativo de grafo de código.
pub struct ModuloCodigo {
    cofre: PathBuf,
    pastas_projeto: Vec<PathBuf>,
    limite_resposta: usize,
    cache: Arc<CacheGrafos>,
    atualizacoes: Arc<Atualizacoes>,
    sessoes: FontesSessoes,
}

impl ModuloCodigo {
    /// Abre o módulo. O cache de grafos e as atualizações em andamento sobrevivem a um novo
    /// destravar porque vêm da fábrica.
    pub fn abrir(
        ctx: &ContextoModulo,
        cache: Arc<CacheGrafos>,
        atualizacoes: Arc<Atualizacoes>,
    ) -> Arc<ModuloCodigo> {
        Self::abrir_com_pessoal(ctx, cache, atualizacoes, pasta_pessoal())
    }

    /// Abre o módulo informando a pasta pessoal (onde ficam `.claude` e `.gemini`): útil para
    /// testes isolados. Dela saem as sessões que o relatório de acerto lê (AIE-225).
    pub fn abrir_com_pessoal(
        ctx: &ContextoModulo,
        cache: Arc<CacheGrafos>,
        atualizacoes: Arc<Atualizacoes>,
        pasta_pessoal: PathBuf,
    ) -> Arc<ModuloCodigo> {
        let pasta_claude = Config::carregar(&ctx.pasta_dados)
            .ok()
            .flatten()
            .and_then(|config| config.logs.pasta_claude);
        let (pasta_claude, homes_antigravity) = pastas_padrao(&pasta_pessoal, pasta_claude);
        Arc::new(ModuloCodigo {
            cofre: ctx.pasta_cofre.clone(),
            pastas_projeto: ctx.pastas_projeto.clone(),
            limite_resposta: ctx.limite_resposta,
            cache,
            atualizacoes,
            sessoes: FontesSessoes {
                pasta_claude: Some(pasta_claude),
                homes_antigravity,
                banco_uso: Some(ctx.pasta_dados.join(ARQUIVO_USO)),
            },
        })
    }

    fn contexto(&self) -> ContextoCodigo {
        ContextoCodigo {
            cofre: self.cofre.clone(),
            pastas_projeto: self.pastas_projeto.clone(),
            limite_resposta: self.limite_resposta,
            cache: Arc::clone(&self.cache),
            atualizacoes: Arc::clone(&self.atualizacoes),
            sessoes: self.sessoes.clone(),
        }
    }

    async fn executar(&self, tool: &str, args: Value) -> Value {
        let ctx = self.contexto();
        let nome = tool.to_string();
        let feito = tokio::task::spawn_blocking(move || {
            ferramentas::executar_estruturado(&ctx, &nome, &args)
        })
        .await;
        match feito {
            Ok(Ok(saida)) => {
                let mut resultado = resultado_texto(saida.texto, false);
                if let Some(estruturado) = saida.estruturado {
                    resultado["structuredContent"] = estruturado;
                }
                resultado
            }
            Ok(Err(mensagem)) => resultado_texto(format!("Error: {mensagem}"), true),
            Err(falha) => resultado_texto(
                format!("Error: falha interna na tool {tool}: {falha}"),
                true,
            ),
        }
    }
}

impl ModuloNativo for ModuloCodigo {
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

    fn comparar_na_sombra(&self, _tool: &str) -> bool {
        false
    }
}
