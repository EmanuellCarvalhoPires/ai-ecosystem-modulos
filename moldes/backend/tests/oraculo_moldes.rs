use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use ai_ecosystem_core::config::ConfigTemplates;
use ai_ecosystem_templates::carregador::{schema_do_molde, CarregadorDeMoldes, ConfiguracaoMoldes};
use ai_ecosystem_templates::dados::{validar_dados, OpcoesDeDados};
use ai_ecosystem_templates::tipos::TipoDeCampo;
use chrono::{DateTime, Local};
use serde::Deserialize;
use serde_json::{Map, Value as Json};
use tempfile::tempdir;

#[derive(Deserialize)]
struct SaidaOraculo {
    list_result: Json,
    casos: Vec<CasoMolde>,
}

#[derive(Deserialize)]
struct CasoMolde {
    id: String,
    schema: Json,
    validacao: SaidaValidacao,
}

#[derive(Debug, PartialEq, Deserialize)]
struct SaidaValidacao {
    dados: Json,
    avisos: Vec<String>,
    erros: Vec<String>,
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
        .join("moldes-leitura.mjs");
    assert!(script.exists(), "script {} deve existir", script.display());
    script
}

#[test]
#[ignore = "precisa do Node e dos plugins TypeScript"]
fn oraculo_moldes_reais() {
    let tmp = tempdir().expect("diretório temporário");
    let caminho_saida = tmp.path().join("saida-moldes-leitura.json");
    let script = caminho_script_oraculo();

    let plugin_dir = std::env::var("AIE_PLUGIN_TEMPLATES")
        .expect("defina a variável de ambiente AIE_PLUGIN_TEMPLATES");
    let cofre_dir =
        std::env::var("AIE_COFRE_REAL").expect("defina a variável de ambiente AIE_COFRE_REAL");
    let agora_iso =
        std::env::var("AIE_AGORA_ISO").unwrap_or_else(|_| "2026-11-15T12:00:00.000Z".to_string());
    let agora_fixo = DateTime::parse_from_rfc3339(&agora_iso)
        .expect("AIE_AGORA_ISO RFC3339 válido")
        .with_timezone(&Local);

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

    let bruto = std::fs::read_to_string(&caminho_saida).expect("ler saída JSON do oráculo");
    let ts: SaidaOraculo = serde_json::from_str(&bruto).expect("parsear saída JSON do oráculo");

    let carregador = CarregadorDeMoldes::novo(&cofre_dir, config_rs.clone());
    let carga_rs = carregador.carregar();
    let lista_rs_json =
        serde_json::to_value(carregador.resultado_lista()).expect("serializar lista Rust");

    let mut comparacoes = 0usize;
    let mut ids_diferentes = Vec::new();

    comparacoes += 1;
    if lista_rs_json != ts.list_result {
        eprintln!(
            "DIFF list_result:\nRS={}\nTS={}",
            serde_json::to_string_pretty(&lista_rs_json).unwrap_or_default(),
            serde_json::to_string_pretty(&ts.list_result).unwrap_or_default()
        );
        ids_diferentes.push("list_result".to_string());
    }

    for caso_ts in &ts.casos {
        let Some(def) = carga_rs.moldes.iter().find(|m| m.id == caso_ts.id) else {
            comparacoes += 1;
            eprintln!("DIFF {}: molde ausente no Rust", caso_ts.id);
            ids_diferentes.push(format!("{}:ausente", caso_ts.id));
            continue;
        };

        comparacoes += 1;
        let schema_rs = schema_do_molde(def, config_rs.regra_de_colisao_padrao);
        let schema_rs_json = serde_json::to_value(&schema_rs).expect("serializar schema Rust");
        if schema_rs_json != caso_ts.schema {
            eprintln!(
                "DIFF {}:schema:\nRS={}\nTS={}",
                caso_ts.id,
                serde_json::to_string_pretty(&schema_rs_json).unwrap_or_default(),
                serde_json::to_string_pretty(&caso_ts.schema).unwrap_or_default()
            );
            ids_diferentes.push(format!("{}:schema", caso_ts.id));
        }

        comparacoes += 1;
        let mut exemplo_sem_imagens = Map::new();
        for (chave, valor) in &schema_rs.example {
            let eh_imagem = def
                .fields
                .iter()
                .any(|f| f.name == *chave && f.tipo == TipoDeCampo::Image);
            if eh_imagem {
                continue;
            }
            exemplo_sem_imagens.insert(chave.clone(), valor.clone());
        }
        let val_rs = validar_dados(
            &def.fields,
            &Json::Object(exemplo_sem_imagens),
            OpcoesDeDados {
                agora: Arc::new(move || agora_fixo),
                verificar_imagem: None,
            },
        );
        let saida_val_rs = SaidaValidacao {
            dados: Json::Object(val_rs.dados),
            avisos: val_rs.avisos,
            erros: val_rs.erros,
        };
        if saida_val_rs != caso_ts.validacao {
            eprintln!(
                "DIFF {}:validacao:\nRS={:?}\nTS={:?}",
                caso_ts.id, saida_val_rs, caso_ts.validacao
            );
            ids_diferentes.push(format!("{}:validacao", caso_ts.id));
        }
    }

    let diferentes = ids_diferentes.len();
    println!(
        "moldes={} comparacoes={} diferentes={}",
        ts.casos.len(),
        comparacoes,
        diferentes
    );
    if !ids_diferentes.is_empty() {
        println!("diferem={}", ids_diferentes.join(", "));
    }

    assert_eq!(
        diferentes,
        0,
        "oráculo moldes encontrou {diferentes} diferença(s): {}",
        ids_diferentes.join(", ")
    );
}
