//! Processo filho do módulo opcional Busca com IA local (ADR 0028 / LANC-7).
//!
//! Fala JSON-RPC 2.0 via stdin/stdout com o Core (`modulo/inicializar`, `ui/comando`,
//! `tool/executar` e `modulo/encerrar`).

use std::path::PathBuf;

use ai_ecosystem_busca::catalogo;
use ai_ecosystem_busca::config::{AlteracaoConfig, ConfigBusca};
use ai_ecosystem_busca::hardware;
use ai_ecosystem_busca::log_ia;
use modulo_stdio::servir;
use serde_json::{json, Value};

fn pasta_dados_do_contexto(params: &Value) -> PathBuf {
    params
        .get("pasta_dados")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_else(ai_ecosystem_core::pastas::pasta_dados)
}

fn montar_estado_resumido(pasta_dados: &std::path::Path) -> Value {
    let config = ConfigBusca::carregar(pasta_dados);
    let hw = hardware::detectar();
    let modelos: Vec<Value> = catalogo::MODELOS
        .iter()
        .map(|m| {
            let instalado = ai_ecosystem_busca::pasta_modelos(pasta_dados)
                .join(m.arquivo)
                .is_file();
            json!({
                "id": m.id,
                "nome": m.nome,
                "tamanho_bytes": m.tamanho_bytes,
                "instalado": instalado,
                "ativo": config.modelo_ativo.as_deref() == Some(m.id),
            })
        })
        .collect();
    json!({
        "config": config,
        "hardware": hw,
        "modelos": modelos,
        "motor_rodando": false,
    })
}

fn tratar_ui_comando(pasta_dados: &std::path::Path, params: &Value) -> Result<Value, String> {
    let comando = params
        .get("comando")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let args = params
        .get("argumentos")
        .cloned()
        .unwrap_or_else(|| json!({}));

    match comando {
        "busca_estado"
        | "busca_motor_parar"
        | "busca_indice_pc_pausar"
        | "busca_indice_pc_retomar" => Ok(montar_estado_resumido(pasta_dados)),
        "busca_config_definir" => {
            let alteracao: AlteracaoConfig =
                serde_json::from_value(args.get("alteracao").cloned().unwrap_or_else(|| json!({})))
                    .map_err(|e| format!("Alteração inválida: {e}"))?;
            let mut config = ConfigBusca::carregar(pasta_dados);
            config.aplicar(alteracao)?;
            config.salvar(pasta_dados)?;
            Ok(montar_estado_resumido(pasta_dados))
        }
        "busca_chave_claude_ativar" => {
            let mut config = ConfigBusca::carregar(pasta_dados);
            config.chave_claude_ativa =
                args.get("nome").and_then(Value::as_str).map(str::to_string);
            config.salvar(pasta_dados)?;
            Ok(montar_estado_resumido(pasta_dados))
        }
        "busca_ativar_modelo" => {
            let modelo_id = args
                .get("modelo_id")
                .and_then(Value::as_str)
                .ok_or("modelo_id ausente")?;
            let modelo = catalogo::modelo(modelo_id).ok_or("Modelo desconhecido.")?;
            let arquivo = ai_ecosystem_busca::pasta_modelos(pasta_dados).join(modelo.arquivo);
            if !arquivo.is_file() {
                return Err(format!("{} ainda não foi baixado.", modelo.nome));
            }
            let mut config = ConfigBusca::carregar(pasta_dados);
            config.modelo_ativo = Some(modelo_id.to_string());
            config.salvar(pasta_dados)?;
            Ok(montar_estado_resumido(pasta_dados))
        }
        "ia_local_logs_listar" => {
            let metas = log_ia::listar(pasta_dados);
            serde_json::to_value(metas).map_err(|e| e.to_string())
        }
        "ia_local_log_ler" => {
            let id = args.get("id").and_then(Value::as_str).ok_or("id ausente")?;
            let detalhe = log_ia::ler(pasta_dados, id)?;
            serde_json::to_value(detalhe).map_err(|e| e.to_string())
        }
        "ia_local_log_bruto" => {
            let id = args.get("id").and_then(Value::as_str).ok_or("id ausente")?;
            let bruto = log_ia::bruto(pasta_dados, id)?;
            serde_json::to_value(bruto).map_err(|e| e.to_string())
        }
        "ia_local_log_apagar" => {
            let id = args.get("id").and_then(Value::as_str).ok_or("id ausente")?;
            log_ia::apagar(pasta_dados, None, id)?;
            Ok(json!({ "ok": true }))
        }
        "busca_cancelar_instalacao" | "busca_cancelar_pergunta" | "busca_acao_recusar" => {
            Ok(json!({ "ok": true }))
        }
        outro => Err(format!(
            "Comando de UI não suportado em busca-ia-local: {outro}"
        )),
    }
}

fn main() {
    let mut pasta_dados = ai_ecosystem_core::pastas::pasta_dados();
    servir(&mut |metodo, params| match metodo {
        "modulo/inicializar" => {
            pasta_dados = pasta_dados_do_contexto(&params);
            Ok(json!({ "protocolo": 1 }))
        }
        "ui/comando" => tratar_ui_comando(&pasta_dados, &params),
        "tool/executar" => Err("A Busca com IA não expõe tool MCP por este processo.".into()),
        _ => Err(format!("Método desconhecido: {metodo}")),
    });
}
