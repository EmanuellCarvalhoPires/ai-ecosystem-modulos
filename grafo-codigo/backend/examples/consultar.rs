//! Conferência à mão das tools de grafo de código num repositório real, sem o app:
//! `cargo run -p ai-ecosystem-codigo --example consultar -- <repositório> <tool> '<args JSON>'`
//! (ex.: `... -- C:\repo code_impact '{"target":"em_segundo_plano"}'`).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use ai_ecosystem_codigo::acerto::FontesSessoes;
use ai_ecosystem_codigo::ferramentas::{executar, ContextoCodigo};
use serde_json::Value;

fn main() {
    let mut args = std::env::args().skip(1);
    let repo = PathBuf::from(args.next().expect("informe a pasta do repositório"));
    let tool = args.next().unwrap_or_else(|| "code_graph_status".into());
    let json: Value = args
        .next()
        .map(|t| serde_json::from_str(&t).expect("args em JSON"))
        .unwrap_or_else(|| serde_json::json!({}));
    // `AIE_COFRE` aponta para o cofre de notas (a `code_search` liga o repositório ao Projeto de
    // `Projetos/` e lê o Speckit dele); sem ela, o próprio repositório faz as vezes de cofre.
    let cofre = std::env::var_os("AIE_COFRE")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo.clone());
    let ctx = ContextoCodigo {
        cofre,
        pastas_projeto: vec![repo],
        limite_resposta: 0,
        cache: Arc::default(),
        atualizacoes: Arc::default(),
        // `AIE_SESSOES` troca a pasta pessoal (com `.claude` e `.gemini`) que o relatório de acerto
        // da `code_search` lê; sem ela vale a do usuário.
        sessoes: {
            let pessoal = std::env::var_os("AIE_SESSOES")
                .map(PathBuf::from)
                .unwrap_or_else(ai_ecosystem_core::integracao::pasta_pessoal);
            let (pasta_claude, homes_antigravity) =
                ai_ecosystem_logs::ferramentas_sessao::pastas_padrao(&pessoal, None);
            FontesSessoes {
                pasta_claude: Some(pasta_claude),
                homes_antigravity,
                banco_uso: std::env::var_os("AIE_USO").map(PathBuf::from),
            }
        },
    };
    let inicio = Instant::now();
    match executar(&ctx, &tool, &json) {
        Ok(texto) => println!("{texto}"),
        Err(erro) => println!("ERRO: {erro}"),
    }
    // A atualização roda em segundo plano: acompanha pelo status até terminar.
    if tool == "code_graph_update" {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(15));
            let status = executar(&ctx, "code_graph_status", &json).unwrap_or_default();
            let ultima = status
                .lines()
                .skip_while(|l| !l.starts_with("Última atualização"))
                .collect::<Vec<_>>()
                .join(" | ");
            println!("{ultima}");
            if !ultima.contains("rodando") {
                println!("{status}");
                break;
            }
        }
    }
    eprintln!("({} ms)", inicio.elapsed().as_millis());
}
