//! Processo do módulo Moldes. O Core fala JSON-RPC por stdin/stdout.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_ecosystem_core::compartilhado::ServicosCompartilhados;
use ai_ecosystem_core::nativos::{ContextoModulo, FabricaModulo, ModuloNativo};
use ai_ecosystem_templates::modulo::{AlcaTemplates, FabricaTemplates};
use modulo_stdio::servir;
use serde_json::{json, Value};

struct Estado {
    modulo: Option<Arc<dyn ModuloNativo>>,
    alca: Arc<AlcaTemplates>,
}

fn main() {
    let estado = Mutex::new(Estado {
        modulo: None,
        alca: AlcaTemplates::nova(),
    });
    servir(&mut |metodo, params| atender(&estado, metodo, params));
}

fn atender(estado: &Mutex<Estado>, metodo: &str, params: Value) -> Result<Value, String> {
    match metodo {
        "modulo/inicializar" => {
            let mut guard = estado.lock().map_err(|e| e.to_string())?;
            let ctx = contexto(&params)?;
            let fabrica = FabricaTemplates {
                alca: Arc::clone(&guard.alca),
            };
            guard.modulo = Some(fabrica.abrir(&ctx).map_err(|e| e.to_string())?);
            Ok(json!({ "protocolo": 1 }))
        }
        "tool/executar" => {
            let guard = estado.lock().map_err(|e| e.to_string())?;
            let modulo = guard
                .modulo
                .clone()
                .ok_or("Módulo ainda não inicializado.")?;
            drop(guard);
            let nome = params.get("nome").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("argumentos")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            Ok(runtime.block_on(modulo.chamar(nome, args)))
        }
        "ui/comando" => comando_ui(estado, &params),
        _ => Err(format!("Método desconhecido: {metodo}")),
    }
}

fn comando_ui(estado: &Mutex<Estado>, params: &Value) -> Result<Value, String> {
    let guard = estado.lock().map_err(|e| e.to_string())?;
    let servico = guard
        .alca
        .obter()
        .ok_or("O módulo Moldes ainda não abriu.")?
        .servico_para_interface();
    drop(guard);
    let comando = params.get("comando").and_then(Value::as_str).unwrap_or("");
    let args = params.get("args").cloned().unwrap_or_else(|| json!({}));
    match comando {
        "moldes_listar" => Ok(serde_json::to_value(servico.listar()).map_err(|e| e.to_string())?),
        "molde_schema" => {
            let id = args.get("id").and_then(Value::as_str).unwrap_or("");
            let schema = servico.schema(id).map_err(|e| e.to_string())?;
            Ok(serde_json::to_value(schema).map_err(|e| e.to_string())?)
        }
        "molde_previa" | "molde_criar_nota" => {
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let dados = args.get("dados").cloned().unwrap_or_else(|| json!({}));
            let pedido = ai_ecosystem_templates::servico::ArgsNota {
                template_id: id,
                data: Some(dados),
                data_file: None,
                target_path: None,
            };
            if comando == "molde_previa" {
                let previa = servico.preview(pedido, None).map_err(|e| e.to_string())?;
                Ok(serde_json::to_value(previa).map_err(|e| e.to_string())?)
            } else {
                let nota = servico.criar_nota(pedido).map_err(|e| e.to_string())?;
                Ok(serde_json::to_value(nota).map_err(|e| e.to_string())?)
            }
        }
        _ => Err(format!("Comando desconhecido: {comando}")),
    }
}

fn contexto(params: &Value) -> Result<ContextoModulo, String> {
    let cofre = params
        .get("pasta_cofre")
        .and_then(Value::as_str)
        .unwrap_or("");
    let dados = params
        .get("pasta_dados")
        .and_then(Value::as_str)
        .unwrap_or("");
    if cofre.is_empty() || dados.is_empty() {
        return Err("O Core não informou a pasta do cofre.".into());
    }
    Ok(ContextoModulo {
        pasta_cofre: PathBuf::from(cofre),
        pasta_dados: PathBuf::from(dados),
        pastas_projeto: Vec::new(),
        limite_resposta: 40_000,
        chave: None,
        aprovacoes: None,
        espera_aprovacao: Duration::from_secs(120),
        servicos: Arc::new(ServicosCompartilhados::default()),
    })
}
