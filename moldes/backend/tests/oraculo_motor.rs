use ai_ecosystem_templates::motor::{Canal, Motor, OpcoesMotor, ResultadoValidacao};
use chrono::{DateTime, Local};
use serde::Deserialize;
use serde_json::{Map, Value as Json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use tempfile::tempdir;

#[derive(Deserialize)]
struct SaidaOraculo {
    agora_iso: String,
    links_classicos: bool,
    arquivos_lidos: usize,
    #[serde(default)]
    ts_now_bug_contornado: usize,
    moldes: Vec<CasoMolde>,
}

#[derive(Deserialize)]
struct CasoMolde {
    id: String,
    arquivo: String,
    body: String,
    target_path: Option<String>,
    dados: Map<String, Json>,
    variaveis: Option<Vec<String>>,
    erro_validacao: Option<String>,
    obsidian: Option<String>,
    telegram: Option<String>,
    erro_render_obsidian: Option<String>,
    erro_render_telegram: Option<String>,
    target_obsidian: Option<String>,
    erro_target_obsidian: Option<String>,
}

fn caminho_script_oraculo() -> PathBuf {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let raiz = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("raiz do workspace");
    let script = raiz
        .join("tests")
        .join("oraculo-m7")
        .join("moldes-motor.mjs");
    assert!(script.exists(), "script {} deve existir", script.display());
    script
}

fn resumir_primeiro_desvio(ts: &str, rs: &str) -> String {
    for (idx, (a, b)) in ts.chars().zip(rs.chars()).enumerate() {
        if a != b {
            let trecho_ts: String = ts.chars().skip(idx.saturating_sub(15)).take(60).collect();
            let trecho_rs: String = rs.chars().skip(idx.saturating_sub(15)).take(60).collect();
            return format!(
                "char #{idx} (len ts={} rs={}): TS={trecho_ts:?} vs RS={trecho_rs:?}",
                ts.chars().count(),
                rs.chars().count()
            );
        }
    }
    let min_len = ts.chars().count().min(rs.chars().count());
    let cauda_ts: String = ts.chars().skip(min_len).take(40).collect();
    let cauda_rs: String = rs.chars().skip(min_len).take(40).collect();
    format!(
        "comprimento diferente (ts={} rs={}): cauda_TS={cauda_ts:?} vs cauda_RS={cauda_rs:?}",
        ts.chars().count(),
        rs.chars().count()
    )
}

#[test]
#[ignore = "precisa do Node e dos plugins TypeScript"]
fn oraculo_motor_moldes_reais() {
    let tmp = tempdir().expect("diretório temporário");
    let caminho_saida = tmp.path().join("saida-moldes-motor.json");
    let script = caminho_script_oraculo();

    let plugin_dir = std::env::var("AIE_PLUGIN_TEMPLATES")
        .expect("defina a variável de ambiente AIE_PLUGIN_TEMPLATES");
    let cofre_dir =
        std::env::var("AIE_COFRE_REAL").expect("defina a variável de ambiente AIE_COFRE_REAL");
    let agora_iso =
        std::env::var("AIE_AGORA_ISO").unwrap_or_else(|_| "2026-11-15T12:00:00.000Z".to_string());

    let output = Command::new("node")
        .arg(&script)
        .arg(&caminho_saida)
        .env("AIE_PLUGIN_TEMPLATES", &plugin_dir)
        .env("AIE_COFRE_REAL", &cofre_dir)
        .env("AIE_AGORA_ISO", &agora_iso)
        .output()
        .expect("comando node deve executar com sucesso");

    assert!(
        output.status.success(),
        "node oráculo falhou ({}): stdout={} stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let bruto = std::fs::read_to_string(&caminho_saida).expect("ler JSON do oráculo");
    let saida: SaidaOraculo = serde_json::from_str(&bruto).expect("JSON válido do oráculo");
    assert!(!saida.moldes.is_empty(), "esperava pelo menos 1 molde real");

    let agora_local: DateTime<Local> = DateTime::parse_from_rfc3339(&saida.agora_iso)
        .expect("agora_iso válido")
        .with_timezone(&Local);
    let links_classicos = saida.links_classicos;

    let motor = Motor::novo(OpcoesMotor {
        agora: Arc::new(move || agora_local),
        links_markdown_classicos: Arc::new(move || links_classicos),
        ..Default::default()
    });

    let mut renders_diferentes = 0usize;
    let mut variaveis_diferentes = 0usize;
    let mut detalhes_renders = Vec::new();
    let mut detalhes_variaveis = Vec::new();

    for caso in &saida.moldes {
        match (
            motor.validar(&caso.body),
            &caso.variaveis,
            &caso.erro_validacao,
        ) {
            (ResultadoValidacao::Ok { variaveis }, Some(vars_ts), None) => {
                let set_rs: BTreeSet<&str> = variaveis.iter().map(String::as_str).collect();
                let set_ts: BTreeSet<&str> = vars_ts.iter().map(String::as_str).collect();
                if set_rs != set_ts {
                    variaveis_diferentes += 1;
                    detalhes_variaveis.push(format!(
                        "{} ({}): TS={:?} != Rust={:?}",
                        caso.id, caso.arquivo, set_ts, set_rs
                    ));
                }
            }
            (ResultadoValidacao::Erro(_), None, Some(_)) => {}
            (res_rs, vars_ts, err_ts) => {
                variaveis_diferentes += 1;
                detalhes_variaveis.push(format!(
                    "{} ({}): divergência validação TS(vars={:?}, err={:?}) vs Rust={:?}",
                    caso.id, caso.arquivo, vars_ts, err_ts, res_rs
                ));
            }
        }

        if let Some(ts_obs) = &caso.obsidian {
            match motor.renderizar(&caso.body, &caso.dados, Canal::Obsidian) {
                Ok(rs_obs) if &rs_obs == ts_obs => {}
                Ok(rs_obs) => {
                    renders_diferentes += 1;
                    detalhes_renders.push(format!(
                        "{} ({}) [obsidian]: {}",
                        caso.id,
                        caso.arquivo,
                        resumir_primeiro_desvio(ts_obs, &rs_obs)
                    ));
                }
                Err(err) => {
                    renders_diferentes += 1;
                    detalhes_renders.push(format!(
                        "{} ({}) [obsidian]: erro no Rust={err}",
                        caso.id, caso.arquivo
                    ));
                }
            }
        } else if let Some(err_ts) = &caso.erro_render_obsidian {
            if let Ok(rs_obs) = motor.renderizar(&caso.body, &caso.dados, Canal::Obsidian) {
                renders_diferentes += 1;
                detalhes_renders.push(format!(
                    "{} ({}) [obsidian]: TS falhou ({err_ts}), Rust renderizou ({} chars)",
                    caso.id,
                    caso.arquivo,
                    rs_obs.chars().count()
                ));
            }
        }

        if let Some(ts_tg) = &caso.telegram {
            match motor.renderizar(&caso.body, &caso.dados, Canal::Telegram) {
                Ok(rs_tg) if &rs_tg == ts_tg => {}
                Ok(rs_tg) => {
                    renders_diferentes += 1;
                    detalhes_renders.push(format!(
                        "{} ({}) [telegram]: {}",
                        caso.id,
                        caso.arquivo,
                        resumir_primeiro_desvio(ts_tg, &rs_tg)
                    ));
                }
                Err(err) => {
                    renders_diferentes += 1;
                    detalhes_renders.push(format!(
                        "{} ({}) [telegram]: erro no Rust={err}",
                        caso.id, caso.arquivo
                    ));
                }
            }
        } else if let Some(err_ts) = &caso.erro_render_telegram {
            if let Ok(rs_tg) = motor.renderizar(&caso.body, &caso.dados, Canal::Telegram) {
                renders_diferentes += 1;
                detalhes_renders.push(format!(
                    "{} ({}) [telegram]: TS falhou ({err_ts}), Rust renderizou ({} chars)",
                    caso.id,
                    caso.arquivo,
                    rs_tg.chars().count()
                ));
            }
        }

        if let Some(tp) = &caso.target_path {
            if let Some(ts_tp) = &caso.target_obsidian {
                match motor.renderizar(tp, &caso.dados, Canal::Obsidian) {
                    Ok(rs_tp) if &rs_tp == ts_tp => {}
                    Ok(rs_tp) => {
                        renders_diferentes += 1;
                        detalhes_renders.push(format!(
                            "{} ({}) [target_path]: {}",
                            caso.id,
                            caso.arquivo,
                            resumir_primeiro_desvio(ts_tp, &rs_tp)
                        ));
                    }
                    Err(err) => {
                        renders_diferentes += 1;
                        detalhes_renders.push(format!(
                            "{} ({}) [target_path]: erro no Rust={err}",
                            caso.id, caso.arquivo
                        ));
                    }
                }
            } else if let Some(err_ts) = &caso.erro_target_obsidian {
                if motor.renderizar(tp, &caso.dados, Canal::Obsidian).is_ok() {
                    renders_diferentes += 1;
                    detalhes_renders.push(format!(
                        "{} ({}) [target_path]: TS falhou ({err_ts}), Rust renderizou",
                        caso.id, caso.arquivo
                    ));
                }
            }
        }
    }

    println!(
        "arquivos_lidos={} moldes={} renders_diferentes={} variaveis_diferentes={} ts_now_bug_contornado={}",
        saida.arquivos_lidos,
        saida.moldes.len(),
        renders_diferentes,
        variaveis_diferentes,
        saida.ts_now_bug_contornado
    );
    for d in &detalhes_variaveis {
        println!("VAR_DIFF: {d}");
    }
    for d in &detalhes_renders {
        println!("RENDER_DIFF: {d}");
    }

    assert_eq!(
        renders_diferentes, 0,
        "divergências de renderização encontradas"
    );
    assert_eq!(
        variaveis_diferentes, 0,
        "divergências de extração de variáveis encontradas"
    );
}
