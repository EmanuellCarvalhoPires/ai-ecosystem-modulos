//! Processo do módulo Sticky Notes e Foco.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_ecosystem_core::compartilhado::ServicosCompartilhados;
use ai_ecosystem_core::nativos::{ContextoModulo, FabricaModulo, ModuloNativo};
use ai_ecosystem_sticky::alca::AlcaSticky;
use ai_ecosystem_sticky::fabrica::FabricaSticky;
use modulo_stdio::servir;
use serde_json::{json, Value};

fn main() {
    let modulo: Mutex<Option<Arc<dyn ModuloNativo>>> = Mutex::new(None);
    let alca = AlcaSticky::nova();
    servir(&mut |metodo, params| atender(&modulo, &alca, metodo, params));
}

fn atender(
    modulo: &Mutex<Option<Arc<dyn ModuloNativo>>>,
    alca: &Arc<AlcaSticky>,
    metodo: &str,
    params: Value,
) -> Result<Value, String> {
    match metodo {
        "modulo/inicializar" => {
            let ctx = contexto(&params)?;
            let aberto = FabricaSticky {
                alca: Arc::clone(alca),
            }
            .abrir(&ctx)
            .map_err(|e| e.to_string())?;
            *modulo.lock().map_err(|e| e.to_string())? = Some(aberto);
            Ok(json!({ "protocolo": 1 }))
        }
        "tool/executar" => {
            let atual = modulo
                .lock()
                .map_err(|e| e.to_string())?
                .clone()
                .ok_or("Módulo ainda não inicializado.")?;
            let nome = params.get("nome").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("argumentos")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            Ok(runtime.block_on(atual.chamar(nome, args)))
        }
        _ => Err(format!("Método desconhecido: {metodo}")),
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
