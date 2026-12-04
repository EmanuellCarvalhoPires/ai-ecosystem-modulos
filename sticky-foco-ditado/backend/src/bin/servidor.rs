//! Processo do módulo Sticky Notes e Foco.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_ecosystem_core::compartilhado::ServicosCompartilhados;
use ai_ecosystem_core::config::{Config, ConfigSticky};
use ai_ecosystem_core::nativos::{ContextoModulo, FabricaModulo, ModuloNativo};
use ai_ecosystem_sticky::alca::AlcaSticky;
use ai_ecosystem_sticky::fabrica::FabricaSticky;
use ai_ecosystem_sticky::tempo::agora_local;
use ai_ecosystem_sticky::{AcaoTimer, Foco, Notas};
use modulo_stdio::servir;
use serde_json::{json, Value};

struct Estado {
    modulo: Option<Arc<dyn ModuloNativo>>,
    cofre: Option<PathBuf>,
    pasta_dados: Option<PathBuf>,
    alca: Arc<AlcaSticky>,
}

fn main() {
    let estado = Mutex::new(Estado {
        modulo: None,
        cofre: None,
        pasta_dados: None,
        alca: AlcaSticky::nova(),
    });
    servir(&mut |metodo, params| atender(&estado, metodo, params));
}

fn atender(estado: &Mutex<Estado>, metodo: &str, params: Value) -> Result<Value, String> {
    match metodo {
        "modulo/inicializar" => {
            let ctx = contexto(&params)?;
            let mut guard = estado.lock().map_err(|e| e.to_string())?;
            let aberto = FabricaSticky {
                alca: Arc::clone(&guard.alca),
            }
            .abrir(&ctx)
            .map_err(|e| e.to_string())?;
            guard.cofre = Some(ctx.pasta_cofre);
            guard.pasta_dados = Some(ctx.pasta_dados);
            guard.modulo = Some(aberto);
            Ok(json!({ "protocolo": 1 }))
        }
        "tool/executar" => {
            let atual = estado
                .lock()
                .map_err(|e| e.to_string())?
                .modulo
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
        "ui/comando" => {
            let (cofre, pasta_dados) = {
                let guard = estado.lock().map_err(|e| e.to_string())?;
                (
                    guard
                        .cofre
                        .clone()
                        .ok_or("Módulo ainda não inicializado.")?,
                    guard
                        .pasta_dados
                        .clone()
                        .ok_or("Módulo ainda não inicializado.")?,
                )
            };
            comando_ui(&cofre, &pasta_dados, &params)
        }
        _ => Err(format!("Método desconhecido: {metodo}")),
    }
}

fn carregar_config_sticky(pasta_dados: &Path) -> ConfigSticky {
    Config::carregar(pasta_dados)
        .ok()
        .flatten()
        .map(|c| c.sticky)
        .unwrap_or_default()
}

fn comando_ui(cofre: &Path, pasta_dados: &Path, params: &Value) -> Result<Value, String> {
    let comando = params.get("comando").and_then(Value::as_str).unwrap_or("");
    let args = params
        .get("argumentos")
        .or_else(|| params.get("args"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let cfg = carregar_config_sticky(pasta_dados);
    let agora = agora_local();

    match comando {
        "sticky_listar" => {
            let notas = Notas::novo(cofre, &cfg.pasta).map_err(|e| e.to_string())?;
            let lista = notas.listar().map_err(|e| e.to_string())?;
            serde_json::to_value(lista).map_err(|e| e.to_string())
        }
        "sticky_criar" => {
            let cor = args.get("cor").and_then(Value::as_u64).map(|v| v as u8);
            let notas = Notas::novo(cofre, &cfg.pasta).map_err(|e| e.to_string())?;
            let nota = notas.criar(cor, agora).map_err(|e| e.to_string())?;
            serde_json::to_value(nota).map_err(|e| e.to_string())
        }
        "sticky_salvar" => {
            let id = args.get("id").and_then(Value::as_str).unwrap_or("");
            let corpo = args.get("corpo").and_then(Value::as_str).unwrap_or("");
            let versao = args.get("versao_esperada").and_then(Value::as_str);
            let notas = Notas::novo(cofre, &cfg.pasta).map_err(|e| e.to_string())?;
            let nota = notas
                .salvar(id, corpo, versao, agora)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(nota).map_err(|e| e.to_string())
        }
        "sticky_definir_cor" => {
            let id = args.get("id").and_then(Value::as_str).unwrap_or("");
            let cor = args.get("cor").and_then(Value::as_u64).unwrap_or(0) as u8;
            let notas = Notas::novo(cofre, &cfg.pasta).map_err(|e| e.to_string())?;
            let nota = notas
                .definir_cor(id, cor, agora)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(nota).map_err(|e| e.to_string())
        }
        "sticky_arquivar" => {
            let id = args.get("id").and_then(Value::as_str).unwrap_or("");
            let arquivada = args
                .get("arquivada")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let notas = Notas::novo(cofre, &cfg.pasta).map_err(|e| e.to_string())?;
            let nota = notas
                .arquivar(id, arquivada, agora)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(nota).map_err(|e| e.to_string())
        }
        "sticky_excluir" => {
            let id = args.get("id").and_then(Value::as_str).unwrap_or("");
            let notas = Notas::novo(cofre, &cfg.pasta).map_err(|e| e.to_string())?;
            notas.excluir(id).map_err(|e| e.to_string())?;
            Ok(json!(null))
        }
        "foco_ler" => {
            let foco = Foco::novo(cofre, &cfg.pasta, pasta_dados, cfg.duracao_padrao_min)
                .map_err(|e| e.to_string())?;
            let estado = foco.estado(agora).map_err(|e| e.to_string())?;
            serde_json::to_value(estado).map_err(|e| e.to_string())
        }
        "foco_adicionar" => {
            let titulo = args.get("titulo").and_then(Value::as_str).unwrap_or("");
            let duracao = args
                .get("duracao_min")
                .and_then(Value::as_u64)
                .map(|v| v as u32);
            let horario = args.get("horario").and_then(Value::as_str);
            let foco = Foco::novo(cofre, &cfg.pasta, pasta_dados, cfg.duracao_padrao_min)
                .map_err(|e| e.to_string())?;
            let estado = foco
                .adicionar(titulo, duracao, horario, agora)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(estado).map_err(|e| e.to_string())
        }
        "foco_editar" => {
            let indice = args.get("indice").and_then(Value::as_u64).unwrap_or(0) as usize;
            let titulo_esperado = args
                .get("titulo_esperado")
                .and_then(Value::as_str)
                .unwrap_or("");
            let titulo = args.get("titulo").and_then(Value::as_str).unwrap_or("");
            let duracao = args
                .get("duracao_min")
                .and_then(Value::as_u64)
                .map(|v| v as u32);
            let horario = args.get("horario").and_then(Value::as_str);
            let foco = Foco::novo(cofre, &cfg.pasta, pasta_dados, cfg.duracao_padrao_min)
                .map_err(|e| e.to_string())?;
            let estado = foco
                .editar(indice, titulo_esperado, titulo, duracao, horario, agora)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(estado).map_err(|e| e.to_string())
        }
        "foco_remover" => {
            let indice = args.get("indice").and_then(Value::as_u64).unwrap_or(0) as usize;
            let titulo_esperado = args
                .get("titulo_esperado")
                .and_then(Value::as_str)
                .unwrap_or("");
            let foco = Foco::novo(cofre, &cfg.pasta, pasta_dados, cfg.duracao_padrao_min)
                .map_err(|e| e.to_string())?;
            let estado = foco
                .remover(indice, titulo_esperado, agora)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(estado).map_err(|e| e.to_string())
        }
        "foco_mover" => {
            let de = args.get("de").and_then(Value::as_u64).unwrap_or(0) as usize;
            let para = args.get("para").and_then(Value::as_u64).unwrap_or(0) as usize;
            let titulo_esperado = args
                .get("titulo_esperado")
                .and_then(Value::as_str)
                .unwrap_or("");
            let foco = Foco::novo(cofre, &cfg.pasta, pasta_dados, cfg.duracao_padrao_min)
                .map_err(|e| e.to_string())?;
            let estado = foco
                .mover(de, para, titulo_esperado, agora)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(estado).map_err(|e| e.to_string())
        }
        "foco_pular" => {
            let titulo_esperado = args
                .get("titulo_esperado")
                .and_then(Value::as_str)
                .unwrap_or("");
            let foco = Foco::novo(cofre, &cfg.pasta, pasta_dados, cfg.duracao_padrao_min)
                .map_err(|e| e.to_string())?;
            let estado = foco
                .pular(titulo_esperado, agora)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(estado).map_err(|e| e.to_string())
        }
        "foco_concluir" => {
            let titulo_esperado = args
                .get("titulo_esperado")
                .and_then(Value::as_str)
                .unwrap_or("");
            let foco = Foco::novo(cofre, &cfg.pasta, pasta_dados, cfg.duracao_padrao_min)
                .map_err(|e| e.to_string())?;
            let estado = foco
                .concluir(titulo_esperado, agora)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(estado).map_err(|e| e.to_string())
        }
        "foco_timer" => {
            let acao_str = args.get("acao").and_then(Value::as_str).unwrap_or("");
            let acao: AcaoTimer = serde_json::from_value(json!(acao_str))
                .map_err(|_| format!("Ação de timer inválida: {acao_str}"))?;
            let minutos = args
                .get("minutos")
                .and_then(Value::as_u64)
                .map(|v| v as u32);
            let foco = Foco::novo(cofre, &cfg.pasta, pasta_dados, cfg.duracao_padrao_min)
                .map_err(|e| e.to_string())?;
            let estado = foco
                .timer(acao, minutos, agora)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(estado).map_err(|e| e.to_string())
        }
        outro => Err(format!(
            "Comando de UI desconhecido em sticky-foco-ditado: {outro}"
        )),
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
