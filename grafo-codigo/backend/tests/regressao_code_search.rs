//! Teste de regressão da `code_search` (AIE-223, ampliado no AIE-224): os casos do conjunto de teste
//! do cofre (`Planos/casos-de-teste-code-search.md`, gravados em
//! `tests/fixtures/casos-code-search.json` com os termos que uma IA enviaria) rodam a tool de ponta
//! a ponta pelo módulo nativo, sobre o código atual de cada repositório, e medem o recall do grupo
//! editar com `limit` 12.
//!
//! O conjunto tem 32 casos: os 20 originais (CS-01 a CS-20, o CS-01 refeito no AIE-224) e 12 novos
//! (CS-21 a CS-32), todos com pedido em inglês, três do AI Ecosystem e nove do Timesheet em áreas
//! que o original não cobria (Capacity, aprovação, relatórios e contratos).
//!
//! Meta (decisão do WFAE-6/ADR 0027): recall do editar >= 0,75 com 12 arquivos. A verdade de cada
//! caso é a lista "editar" que ainda existe no repositório; testes e arquivos novos ficam de fora.
//! A meta vale para os 20 casos originais (como validada no AIE-223). Com o conjunto ampliado a meta
//! **não é atingida** (0,691 em 01/12/2026, ver ADR 0027): o teste imprime a diferença e só exige
//! um piso de regressão (0,65) para o conjunto inteiro, sem esconder que a meta não foi alcançada.
//!
//! Repositórios: o AI Ecosystem é este (a raiz do workspace). O Timesheet Reports App fica fora
//! deste repositório: o caminho vem de `AI_ECOSYSTEM_REPO_TIMESHEET` (raiz do clone do app) ou do
//! lugar de costume do computador de desenvolvimento; sem ele, os 19 casos do Timesheet são
//! pulados (e o teste avisa). Como o código do AI Ecosystem muda a cada ticket, a meta é medida
//! sobre o conjunto que rodou e o piso por repositório é mais folgado (0,70, nos originais).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ai_ecosystem_codigo::busca::MAXIMO_CARACTERES;
use ai_ecosystem_codigo::FabricaCodigo;
use ai_ecosystem_core::compartilhado::ServicosCompartilhados;
use ai_ecosystem_core::contrato::texto_do_resultado;
use ai_ecosystem_core::nativos::{ContextoModulo, FabricaModulo};
use serde_json::{json, Value};
use tempfile::TempDir;

const CASOS: &str = include_str!("fixtures/casos-code-search.json");
/// Meta do ADR 0027, vale para os casos originais.
const META_RECALL: f64 = 0.75;
/// Piso por repositório nos casos originais.
const PISO_POR_REPOSITORIO: f64 = 0.70;
/// Piso de regressão do conjunto ampliado (medido: 0,691; a meta de 0,75 não é atingida).
const PISO_AMPLIADO: f64 = 0.65;
const LIMITE: usize = 12;
/// Casos do fixture: 20 do conjunto original (AIE-223) e 12 acrescentados no AIE-224.
const TOTAL_DE_CASOS: usize = 32;
/// Último número de caso do conjunto original.
const ULTIMO_ORIGINAL: u32 = 20;
const TIMESHEET_PADRAO: &str =
    "C:/Users/Pessoa/Documents/Timesheet Reports App/Timesheet Reports App";

fn raiz_do_app() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../ai-ecosystem-app")
        .canonicalize()
        .unwrap()
}

fn raiz_do_timesheet() -> Option<PathBuf> {
    let candidata = std::env::var("AI_ECOSYSTEM_REPO_TIMESHEET").unwrap_or(TIMESHEET_PADRAO.into());
    let caminho = PathBuf::from(candidata);
    caminho.join(".git").exists().then_some(caminho)
}

fn lista(caso: &Value, chave: &str) -> Vec<String> {
    caso[chave]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn contexto(cofre: &Path, repo: &Path) -> ContextoModulo {
    ContextoModulo {
        pasta_cofre: cofre.to_path_buf(),
        pasta_dados: cofre.to_path_buf(),
        pastas_projeto: vec![repo.to_path_buf()],
        limite_resposta: 50_000,
        chave: None,
        aprovacoes: None,
        espera_aprovacao: Duration::from_secs(1),
        servicos: ServicosCompartilhados::novo(),
    }
}

/// Resultado de um caso medido.
struct Resultado {
    /// Número do caso (CS-07 vale 7).
    numero: u32,
    acertos: usize,
    recall: f64,
    tamanho: usize,
    truncada: bool,
}

/// Soma de um grupo de casos.
#[derive(Default)]
struct Medida {
    casos: usize,
    com_acerto: usize,
    soma_recall: f64,
    maior_resposta: usize,
    truncadas: usize,
}

impl Medida {
    fn de<'a>(resultados: impl IntoIterator<Item = &'a Resultado>) -> Medida {
        let mut medida = Medida::default();
        for r in resultados {
            medida.casos += 1;
            medida.com_acerto += usize::from(r.acertos > 0);
            medida.soma_recall += r.recall;
            medida.maior_resposta = medida.maior_resposta.max(r.tamanho);
            medida.truncadas += usize::from(r.truncada);
        }
        medida
    }

    fn recall(&self) -> f64 {
        self.soma_recall / self.casos.max(1) as f64
    }
}

async fn medir(repo: &Path, casos: &[&Value], cofre: &Path) -> Vec<Resultado> {
    let mut resultados = Vec::new();
    for caso in casos {
        let verdade: Vec<String> = lista(caso, "editar")
            .into_iter()
            .filter(|f| repo.join(f).is_file() && !lista(caso, "nao_existe_no_head").contains(f))
            .collect();
        if verdade.is_empty() {
            continue;
        }
        let modulo = FabricaCodigo::default()
            .abrir(&contexto(cofre, repo))
            .unwrap();
        let resposta = modulo
            .chamar(
                "code_search",
                json!({
                    "request": caso["pedido"],
                    "terms": caso["termos"],
                    "path": repo.display().to_string(),
                    "limit": LIMITE,
                }),
            )
            .await;
        let id = caso["id"].as_str().unwrap();
        assert_eq!(resposta["isError"], json!(false), "{id}: {resposta}");
        let editar: Vec<&str> = resposta["structuredContent"]["edit"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["path"].as_str())
            .collect();
        assert!(editar.len() <= LIMITE, "{id}: {} no editar", editar.len());
        let acertos = verdade
            .iter()
            .filter(|v| editar.contains(&v.as_str()))
            .count();
        let tamanho = texto_do_resultado(&resposta).chars().count();
        println!(
            "{id} verdade {:>2} | acertos no editar {acertos} | {tamanho} caracteres",
            verdade.len()
        );
        resultados.push(Resultado {
            numero: id.trim_start_matches("CS-").parse().unwrap(),
            acertos,
            recall: acertos as f64 / verdade.len() as f64,
            tamanho,
            truncada: resposta["structuredContent"]["truncated"] == json!(true),
        });
    }
    resultados
}

#[tokio::test]
async fn os_casos_da_code_search_batem_a_meta_de_recall_do_editar() {
    let casos: Vec<Value> = serde_json::from_str(CASOS).unwrap();
    assert_eq!(casos.len(), TOTAL_DE_CASOS, "o conjunto mudou de tamanho");
    let cofre = TempDir::new().unwrap();
    fs::create_dir_all(cofre.path()).unwrap();

    let mut repositorios: Vec<(&str, PathBuf)> = vec![("AI Ecosystem", raiz_do_app())];
    match raiz_do_timesheet() {
        Some(raiz) => repositorios.push(("Timesheet Reports", raiz)),
        None => eprintln!(
            "AVISO: clone do Timesheet Reports App não achado (AI_ECOSYSTEM_REPO_TIMESHEET); os casos do Timesheet (CS-11 a CS-20 e CS-24 a CS-32) foram pulados"
        ),
    }

    let mut todos: Vec<Resultado> = Vec::new();
    for (nome, raiz) in &repositorios {
        let do_repo: Vec<&Value> = casos.iter().filter(|c| c["repo"] == *nome).collect();
        let resultados = medir(raiz, &do_repo, cofre.path()).await;
        let originais = Medida::de(resultados.iter().filter(|r| r.numero <= ULTIMO_ORIGINAL));
        let novos = Medida::de(resultados.iter().filter(|r| r.numero > ULTIMO_ORIGINAL));
        let juntos = Medida::de(&resultados);
        println!(
            "[{nome}] originais {} casos: recall@{LIMITE} {:.3}; novos {} casos: {:.3}; juntos {} casos: {:.3}; maior resposta {} caracteres",
            originais.casos,
            originais.recall(),
            novos.casos,
            novos.recall(),
            juntos.casos,
            juntos.recall(),
            juntos.maior_resposta
        );
        assert!(
            originais.recall() >= PISO_POR_REPOSITORIO,
            "[{nome}] recall dos casos originais {:.3} abaixo do piso {PISO_POR_REPOSITORIO}",
            originais.recall()
        );
        assert!(
            juntos.maior_resposta <= MAXIMO_CARACTERES,
            "[{nome}] resposta passou do máximo"
        );
        assert_eq!(juntos.truncadas, 0, "[{nome}] resposta truncada");
        todos.extend(resultados);
    }

    let originais = Medida::de(todos.iter().filter(|r| r.numero <= ULTIMO_ORIGINAL));
    let novos = Medida::de(todos.iter().filter(|r| r.numero > ULTIMO_ORIGINAL));
    let juntos = Medida::de(&todos);
    println!(
        "Originais: {} casos, recall@{LIMITE} do editar {:.3} (meta {META_RECALL})",
        originais.casos,
        originais.recall()
    );
    println!(
        "Novos: {} casos, recall@{LIMITE} do editar {:.3}; casos com acerto {}/{}",
        novos.casos,
        novos.recall(),
        novos.com_acerto,
        novos.casos
    );
    println!(
        "Total: {} casos, recall@{LIMITE} do editar {:.3} (meta {META_RECALL}: {}); casos com acerto {}/{}",
        juntos.casos,
        juntos.recall(),
        if juntos.recall() >= META_RECALL {
            "atingida"
        } else {
            "NÃO atingida no conjunto ampliado"
        },
        juntos.com_acerto,
        juntos.casos
    );
    assert!(
        originais.recall() >= META_RECALL,
        "recall do editar dos casos originais {:.3} abaixo da meta {META_RECALL} ({} casos)",
        originais.recall(),
        originais.casos
    );
    assert!(
        juntos.recall() >= PISO_AMPLIADO,
        "recall do editar do conjunto ampliado {:.3} abaixo do piso de regressão {PISO_AMPLIADO} ({} casos)",
        juntos.recall(),
        juntos.casos
    );
    // Quase todo caso acha ao menos um arquivo certo (31 de 32 na medição de 01/12/2026; o CS-15,
    // renomear um rótulo, fica em 0).
    assert!(
        juntos.com_acerto + 1 >= juntos.casos,
        "só {} de {} casos acharam algum arquivo certo",
        juntos.com_acerto,
        juntos.casos
    );
}
