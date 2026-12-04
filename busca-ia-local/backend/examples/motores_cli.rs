//! Teste manual dos motores pelas CLIs (AIE-61): usa o índice de `<pasta>/indice.sqlite` criado
//! pelo exemplo `ponta_a_ponta` e pergunta pelo Claude Code ou pelo Antigravity (login da CLI).
//!
//! `cargo run -p ai-ecosystem-busca --example motores_cli -- <pasta> claude|antigravity [pergunta]`

use std::path::PathBuf;
use std::sync::Arc;

use ai_ecosystem_busca::clis::{self, AntigravityCli, ClaudeCli};
use ai_ecosystem_busca::config::Motor;
use ai_ecosystem_busca::fontes::Fonte;
use ai_ecosystem_busca::indice_pc::{FonteComputador, IndicePc};
use ai_ecosystem_busca::llm::Gerador;
use ai_ecosystem_busca::orquestracao::{responder, Contexto};

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let pasta = PathBuf::from(args.first().ok_or("informe a pasta")?);
    let qual = args.get(1).map(String::as_str).unwrap_or("claude");
    let pergunta = args
        .get(2)
        .map(String::as_str)
        .unwrap_or("Qual é o prazo do projeto Aurora?");
    let trabalho = pasta.join("cli");
    let (gerador, motor): (Box<dyn Gerador>, Motor) = match qual {
        "antigravity" => (
            Box::new(AntigravityCli {
                caminho: clis::caminho_agy().ok_or("agy não encontrado")?,
                pasta_trabalho: trabalho,
                cancelar: None,
            }),
            Motor::Antigravity,
        ),
        _ => (
            Box::new(ClaudeCli {
                caminho: clis::caminho_claude().ok_or("claude não encontrado")?,
                pasta_trabalho: trabalho,
                token: None,
                cancelar: None,
            }),
            Motor::Claude,
        ),
    };
    println!("CLI: {:?}", clis::detectar(clis::caminho_claude()));
    println!("CLI: {:?}", clis::detectar(clis::caminho_agy()));
    let fontes: Vec<Arc<dyn Fonte>> = vec![Arc::new(FonteComputador {
        indice: IndicePc::novo(pasta.join("indice.sqlite")),
    })];
    let etapa = |t: &str| println!("  etapa: {t}");
    let ctx = Contexto {
        gerador: gerador.as_ref(),
        fontes,
        cofre: None,
        motor,
        etapa: &etapa,
        usar_modelo_para_planejar: false,
    };
    let inicio = std::time::Instant::now();
    let r = responder(&ctx, pergunta, &[])?;
    println!("\nResposta ({:?}):\n{}\n", inicio.elapsed(), r.texto);
    for f in &r.fontes {
        println!("[{}] {}", f.n, f.titulo);
    }
    println!("Avisos: {:?}", r.avisos);
    Ok(())
}
