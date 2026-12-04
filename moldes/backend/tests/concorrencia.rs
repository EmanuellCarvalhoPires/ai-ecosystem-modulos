use std::fs;
use std::sync::{Arc, Barrier};
use std::thread;

use ai_ecosystem_templates::carregador::ConfiguracaoMoldes;
use ai_ecosystem_templates::servico::{ArgsNota, ServicoMoldes};
use serde_json::json;
use tempfile::tempdir;

const MOLDE_CONCORRENTE: &str = "\
---
template_id: nota_fixa
description: Molde para colisão incremental concorrente
target_path: Saida/nota.md
collision_rule: incremental
fields:
  corpo:
    type: string
    required: true
---
{{ corpo }}";

#[test]
fn concorrencia_colisao_incremental_nao_perde_nota() {
    for rodada in 0..20 {
        let tmp = tempdir().expect("tempdir da rodada");
        let pasta_moldes = tmp.path().join("Templates/AI");
        fs::create_dir_all(&pasta_moldes).expect("criar pasta de moldes");
        fs::write(pasta_moldes.join("nota_fixa.md"), MOLDE_CONCORRENTE).expect("gravar molde");

        let barreira = Arc::new(Barrier::new(2));
        let texto_a = format!("conteudo-A-rodada-{rodada}");
        let texto_b = format!("conteudo-B-rodada-{rodada}");
        let raiz_a = tmp.path().to_path_buf();
        let raiz_b = tmp.path().to_path_buf();
        let corpo_a = texto_a.clone();
        let corpo_b = texto_b.clone();

        let (res_a, res_b) = thread::scope(|s| {
            let b_a = Arc::clone(&barreira);
            let t_a = s.spawn(move || {
                let svc = ServicoMoldes::novo(&raiz_a, ConfiguracaoMoldes::default(), None);
                b_a.wait();
                svc.criar_nota(ArgsNota {
                    template_id: "nota_fixa".to_string(),
                    data: Some(json!({ "corpo": corpo_a })),
                    ..Default::default()
                })
            });

            let b_b = Arc::clone(&barreira);
            let t_b = s.spawn(move || {
                let svc = ServicoMoldes::novo(&raiz_b, ConfiguracaoMoldes::default(), None);
                b_b.wait();
                svc.criar_nota(ArgsNota {
                    template_id: "nota_fixa".to_string(),
                    data: Some(json!({ "corpo": corpo_b })),
                    ..Default::default()
                })
            });

            (
                t_a.join().expect("thread A sem panic"),
                t_b.join().expect("thread B sem panic"),
            )
        });

        let criada_a = res_a.unwrap_or_else(|e| panic!("rodada {rodada} A falhou: {e}"));
        let criada_b = res_b.unwrap_or_else(|e| panic!("rodada {rodada} B falhou: {e}"));

        assert_ne!(
            criada_a.file_path, criada_b.file_path,
            "rodada {rodada}: caminhos colidiram em {}",
            criada_a.file_path
        );

        let dir_saida = tmp.path().join("Saida");
        let arquivos: Vec<_> = fs::read_dir(&dir_saida)
            .expect("ler pasta Saida")
            .flatten()
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("md"))
            .collect();
        assert_eq!(
            arquivos.len(),
            2,
            "rodada {rodada}: esperava 2 notas em Saida, encontrou {}",
            arquivos.len()
        );

        let lido_a = fs::read_to_string(tmp.path().join(&criada_a.file_path)).expect("ler nota A");
        let lido_b = fs::read_to_string(tmp.path().join(&criada_b.file_path)).expect("ler nota B");
        assert_eq!(lido_a, format!("{texto_a}\n"), "rodada {rodada} A");
        assert_eq!(lido_b, format!("{texto_b}\n"), "rodada {rodada} B");
    }
}
