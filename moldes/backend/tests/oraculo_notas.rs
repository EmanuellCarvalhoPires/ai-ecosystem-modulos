use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use ai_ecosystem_core::config::ConfigTemplates;
use ai_ecosystem_templates::carregador::{schema_do_molde, CarregadorDeMoldes, ConfiguracaoMoldes};
use ai_ecosystem_templates::servico::{ArgsNota, ServicoMoldes};
use ai_ecosystem_templates::tipos::TipoDeCampo;
use chrono::{DateTime, Local};
use serde::Deserialize;
use serde_json::{Map, Value as Json};
use tempfile::tempdir;

#[derive(Deserialize)]
struct SaidaOraculo {
    agora_iso: String,
    #[serde(default)]
    ts_now_bug_contornado: usize,
    notas: Vec<CasoNota>,
}

#[derive(Deserialize)]
struct CasoNota {
    id: String,
    caminho: Option<String>,
    conteudo: Option<String>,
    erro: Option<String>,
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
        .join("moldes-notas.mjs");
    assert!(script.exists(), "script {} deve existir", script.display());
    script
}

fn copiar_pasta_recursiva(origem: &Path, destino: &Path) {
    fs::create_dir_all(destino).expect("criar pasta destino");
    for entrada in fs::read_dir(origem).expect("ler pasta origem").flatten() {
        let nome = entrada.file_name();
        if nome.to_string_lossy().starts_with('.') {
            continue;
        }
        let cam_orig = entrada.path();
        let cam_dest = destino.join(&nome);
        if cam_orig.is_dir() {
            copiar_pasta_recursiva(&cam_orig, &cam_dest);
        } else if cam_orig.is_file() {
            fs::copy(&cam_orig, &cam_dest).expect("copiar arquivo");
        }
    }
}

fn resumir_desvio(ts: &str, rs: &str) -> String {
    for (idx, (a, b)) in ts.chars().zip(rs.chars()).enumerate() {
        if a != b {
            let trecho_ts: String = ts.chars().skip(idx.saturating_sub(15)).take(60).collect();
            let trecho_rs: String = rs.chars().skip(idx.saturating_sub(15)).take(60).collect();
            return format!("char #{idx}: TS={trecho_ts:?} vs RS={trecho_rs:?}");
        }
    }
    format!("tamanho diferente (ts={} rs={})", ts.len(), rs.len())
}

#[test]
#[ignore = "precisa do Node e dos plugins TypeScript"]
fn oraculo_notas_moldes_reais() {
    let tmp = tempdir().expect("diretório temporário");
    let caminho_saida = tmp.path().join("saida-moldes-notas.json");
    let script = caminho_script_oraculo();

    let plugin_dir = std::env::var("AIE_PLUGIN_TEMPLATES")
        .expect("defina a variável de ambiente AIE_PLUGIN_TEMPLATES");
    let cofre_dir =
        std::env::var("AIE_COFRE_REAL").expect("defina a variável de ambiente AIE_COFRE_REAL");
    let agora_iso =
        std::env::var("AIE_AGORA_ISO").unwrap_or_else(|_| "2026-11-15T12:00:00.000Z".to_string());

    let config_rs =
        ConfiguracaoMoldes::carregar(Path::new(&cofre_dir), &ConfigTemplates::default());
    let pasta_moldes = Path::new(&cofre_dir).join(&config_rs.pasta_dos_moldes);

    let output = Command::new("node")
        .arg(&script)
        .arg(&pasta_moldes)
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

    let bruto = fs::read_to_string(&caminho_saida).expect("ler saída JSON do oráculo");
    let ts: SaidaOraculo = serde_json::from_str(&bruto).expect("parsear saída JSON");
    assert!(!ts.notas.is_empty(), "esperava pelo menos 1 molde");

    let agora_fixo = DateTime::parse_from_rfc3339(&ts.agora_iso)
        .expect("agora_iso válido")
        .with_timezone(&Local);

    let mut ids_diferentes = Vec::new();
    for caso in &ts.notas {
        let vault_tmp = tempdir().expect("cofre temporário");
        copiar_pasta_recursiva(
            &pasta_moldes,
            &vault_tmp.path().join(&config_rs.pasta_dos_moldes),
        );

        let carregador = CarregadorDeMoldes::novo(vault_tmp.path(), config_rs.clone());
        let def = match carregador.exigir(&caso.id) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("DIFF {}: molde ausente no Rust: {}", caso.id, e.mensagem);
                ids_diferentes.push(caso.id.clone());
                continue;
            }
        };
        let schema = schema_do_molde(&def, config_rs.regra_de_colisao_padrao);
        let mut entrada = Map::new();
        for (k, v) in &schema.example {
            if def
                .fields
                .iter()
                .any(|f| f.name == *k && f.tipo == TipoDeCampo::Image)
            {
                continue;
            }
            entrada.insert(k.clone(), v.clone());
        }

        let servico = ServicoMoldes::com_relogio(
            vault_tmp.path(),
            config_rs.clone(),
            None,
            Arc::new(move || agora_fixo),
        );
        let res_rs = servico.criar_nota(ArgsNota {
            template_id: caso.id.clone(),
            data: Some(Json::Object(entrada)),
            ..Default::default()
        });

        match (res_rs, &caso.caminho, &caso.conteudo, &caso.erro) {
            (Ok(criada), Some(ts_cam), Some(ts_cont), None) => {
                if &criada.file_path != ts_cam {
                    eprintln!(
                        "DIFF {} [caminho]: TS={ts_cam:?} vs RS={:?}",
                        caso.id, criada.file_path
                    );
                    ids_diferentes.push(caso.id.clone());
                    continue;
                }
                let bytes_rs =
                    fs::read(vault_tmp.path().join(&criada.file_path)).expect("ler arquivo Rust");
                if bytes_rs != ts_cont.as_bytes() {
                    let texto_rs = String::from_utf8_lossy(&bytes_rs);
                    eprintln!(
                        "DIFF {} [conteudo]: {}",
                        caso.id,
                        resumir_desvio(ts_cont, &texto_rs)
                    );
                    ids_diferentes.push(caso.id.clone());
                }
            }
            (Err(err_rs), None, None, Some(err_ts)) => {
                if &err_rs.to_string() != err_ts {
                    eprintln!(
                        "DIFF {} [erro]: TS={err_ts:?} vs RS={:?}",
                        caso.id,
                        err_rs.to_string()
                    );
                    ids_diferentes.push(caso.id.clone());
                }
            }
            (Ok(criada), _, _, Some(err_ts)) => {
                eprintln!(
                    "DIFF {}: TS falhou ({err_ts}), Rust gravou {:?}",
                    caso.id, criada.file_path
                );
                ids_diferentes.push(caso.id.clone());
            }
            (Err(err_rs), Some(ts_cam), _, None) => {
                eprintln!(
                    "DIFF {}: TS gravou {ts_cam:?}, Rust falhou ({})",
                    caso.id, err_rs
                );
                ids_diferentes.push(caso.id.clone());
            }
            _ => {
                eprintln!("DIFF {}: saída inesperada do oráculo", caso.id);
                ids_diferentes.push(caso.id.clone());
            }
        }
    }

    let diferentes = ids_diferentes.len();
    println!(
        "moldes={} diferentes={} ts_now_bug_contornado={}",
        ts.notas.len(),
        diferentes,
        ts.ts_now_bug_contornado
    );
    if !ids_diferentes.is_empty() {
        println!("diferem={}", ids_diferentes.join(", "));
    }

    assert_eq!(
        diferentes,
        0,
        "oráculo notas encontrou {diferentes} diferença(s): {}",
        ids_diferentes.join(", ")
    );
}
