//! Casos de comparação de `code_node` e `code_path` com o MCP `graphify` (`get_node`,
//! `get_neighbors` e `shortest_path`) nos grafos reais do AI Ecosystem e do Timesheet (AIE-221).
//!
//! As respostas esperadas foram copiadas do MCP `graphify` em 01/12/2026, sobre os grafos daquele
//! dia (app: commit b39062a; Timesheet: commit 4c28a81). Os testes precisam desses grafos e do
//! código-fonte da época, então ficam `#[ignore]`; rode com
//! `cargo test -p ai-ecosystem-codigo --test comparacao_graphify -- --ignored`.
//! Variáveis opcionais: `AIE_GRAFO_APP` e `AIE_GRAFO_TIMESHEET` (pasta do repositório). Depois de
//! um `code_graph_update` do app, os casos do app mudam de verdade (o grafo ganha nós novos): troque
//! as respostas esperadas pelas do MCP, não o código. Sem o grafo no disco, o caso é pulado.
//!
//! Diferenças que valem por decisão (não são falhas), todas checadas abaixo:
//! - nós de ruído (`Value`, `grafo` sem arquivo...) ficam fora, como no `code_impact`;
//! - o id exato de um nó de ruído não resolve sozinho (`executar`);
//! - o texto é em português e traz o arquivo e a linha do vizinho;
//! - entre caminhos de mesmo tamanho a ordem de busca é a do Graphify, mas o desempate por
//!   confiança escolhe o de MAIOR confiança (o Graphify escolhe o mais fraco).

use std::path::PathBuf;

use ai_ecosystem_codigo::consulta::{
    consultar_caminho, consultar_no, resolver_no, OpcoesCaminho, OpcoesNo,
};
use ai_ecosystem_codigo::grafo::Grafo;

fn carregar(variavel: &str, padrao: &str) -> Option<Grafo> {
    let raiz = std::env::var_os(variavel)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(padrao));
    let arquivo = raiz.join("graphify-out/graph.json");
    if !arquivo.exists() {
        eprintln!("(pulado: {} não existe)", arquivo.display());
        return None;
    }
    Some(Grafo::ler(&arquivo).expect("graph.json legível"))
}

fn app() -> Option<Grafo> {
    carregar(
        "AIE_GRAFO_APP",
        "C:/Users/Pessoa/Documents/ai-ecosystem-app",
    )
}

fn timesheet() -> Option<Grafo> {
    carregar(
        "AIE_GRAFO_TIMESHEET",
        "C:/Users/Pessoa/Documents/Timesheet Reports App/Timesheet Reports App",
    )
}

/// As arestas de um `code_node` na forma do `get_neighbors` do Graphify
/// (`--> rótulo [relação] [confiança] at=arquivo:Lnn`).
fn vizinhos_na_forma_do_graphify(texto: &str) -> Vec<String> {
    texto
        .lines()
        .filter(|l| l.starts_with("  --> ") || l.starts_with("  <-- "))
        .map(|linha| {
            let linha = linha.trim_start();
            let (seta, resto) = linha.split_at(3);
            let corte = resto.find(") [").expect("lugar entre parênteses");
            let (nome, _) = resto[..corte].rsplit_once(" (").expect("nome e lugar");
            let sobra = resto[corte + 2..].replacen(" em ", " at=", 1);
            format!("{seta} {} {}", nome.trim(), sobra.trim())
        })
        .collect()
}

fn caminho_texto(grafo: &Grafo, de: &str, para: &str, sem_direcao: bool) -> String {
    let opcoes = OpcoesCaminho {
        sem_direcao,
        incluir_ruido: false,
    };
    consultar_caminho(grafo, de, para, &opcoes).unwrap().1
}

fn primeira_linha_do_caminho(texto: &str) -> String {
    texto
        .lines()
        .skip_while(|l| !l.starts_with("Caminho mais curto"))
        .nth(1)
        .unwrap()
        .trim()
        .to_string()
}

#[test]
#[ignore = "precisa do graph.json do AI Ecosystem de 01/12/2026"]
fn get_node_e_get_neighbors_do_app() {
    let Some(g) = app() else { return };
    let (_, texto) = consultar_no(
        &g,
        "crates/codigo/src/ferramentas.rs::ContextoCodigo",
        &OpcoesNo::default(),
    )
    .unwrap();
    // get_node
    assert!(
        texto.contains("ID: crates_codigo_src_ferramentas_contextocodigo"),
        "{texto}"
    );
    assert!(
        texto.contains("Arquivo: crates/codigo/src/ferramentas.rs:31"),
        "{texto}"
    );
    assert!(texto.contains("Tipo: code"), "{texto}");
    assert!(
        texto.contains("Comunidade: codigo/src/atualizacao.rs"),
        "{texto}"
    );
    assert!(texto.contains("Grau: 12 "), "{texto}");
    // get_neighbors: as 12 arestas, na mesma ordem
    let esperado = [
        "--> CacheGrafos [references] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L35",
        "--> Atualizacoes [references] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L36",
        "<-- consultar.rs [imports_from] [EXTRACTED] at=crates/codigo/examples/consultar.rs:L9",
        "<-- codigo/src/modulo.rs [imports_from] [EXTRACTED] at=crates/codigo/src/modulo.rs:L16",
        "<-- atualizar() [references] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L172",
        "<-- executar() [references] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L220",
        "<-- impacto() [references] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L121",
        "<-- pontes_tauri() [references] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L157",
        "<-- repositorio() [references] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L64",
        "<-- status() [references] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L81",
        "<-- .contexto() [references] [EXTRACTED] at=crates/codigo/src/modulo.rs:L84",
        "<-- codigo/src/ferramentas.rs [contains] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L31",
    ];
    assert_eq!(vizinhos_na_forma_do_graphify(&texto), esperado, "{texto}");
}

#[test]
#[ignore = "precisa do graph.json do AI Ecosystem de 01/12/2026"]
fn get_neighbors_sem_o_ruido_e_com_ele() {
    let Some(g) = app() else { return };
    let alvo = "crates/codigo/src/ferramentas.rs::impacto";
    // O Graphify lista 10 arestas; a décima (`--> Value`) é referência sem arquivo (ruído).
    let esperado = [
        "--> texto() [calls] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L122",
        "--> repositorio() [calls] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L125",
        "--> avaliar() [calls] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L127",
        "--> numero() [calls] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L129",
        "--> booleano() [calls] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L130",
        "--> cabecalho() [calls] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L140",
        "--> ContextoCodigo [references] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L121",
        "<-- executar() [calls] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L223",
        "<-- codigo/src/ferramentas.rs [imports_from] [EXTRACTED] at=crates/codigo/src/ferramentas.rs:L17",
    ];
    let (_, sem) = consultar_no(&g, alvo, &OpcoesNo::default()).unwrap();
    assert_eq!(vizinhos_na_forma_do_graphify(&sem), esperado, "{sem}");
    assert!(sem.contains("1 aresta(s) para ruído"), "{sem}");
    let com = OpcoesNo {
        incluir_ruido: true,
        ..OpcoesNo::default()
    };
    let (_, com) = consultar_no(&g, alvo, &com).unwrap();
    let linhas = vizinhos_na_forma_do_graphify(&com);
    assert_eq!(linhas.len(), 10, "{com}");
    assert!(
        linhas
            .iter()
            .any(|l| l.starts_with("--> Value [references]")),
        "{com}"
    );
}

#[test]
#[ignore = "precisa do graph.json do AI Ecosystem de 01/12/2026"]
fn nome_ambiguo_e_id_de_ruido_no_app() {
    let Some(g) = app() else { return };
    // Graphify: "Ambiguous: 'Grafo' matches 7 nodes in different files" (6 com arquivo mais o
    // conceito `grafo`, sem arquivo). Aqui o conceito é ruído e fica de fora: 6.
    let erro = resolver_no(&g, "Grafo", false).unwrap_err();
    assert!(
        erro.contains("corresponde a 6 nós em arquivos diferentes"),
        "{erro}"
    );
    for rival in [
        "ui/src/navegacao/apiNavegacao.ts",
        "crates/codigo/src/grafo.rs",
        "crates/index/src/navegacao.rs",
        "crates/codigo/src/impacto.rs",
        "crates/codigo/tests/tools.rs",
        "crates/busca/src/interface.rs",
    ] {
        assert!(erro.contains(rival), "{rival} faltou: {erro}");
    }
    let erro = resolver_no(&g, "Grafo", true).unwrap_err();
    assert!(
        erro.contains("corresponde a 7 nós em arquivos diferentes"),
        "{erro}"
    );
    // Graphify: `get_node executar` devolve o conceito de id `executar` (referência sem arquivo,
    // comunidade `pathbuf`). Aqui o id de ruído não vale sozinho: o nome cai nos símbolos reais.
    assert!(resolver_no(&g, "executar", true).is_ok());
    let erro = resolver_no(&g, "executar", false).unwrap_err();
    assert!(erro.contains("ambíguo"), "{erro}");
}

#[test]
#[ignore = "precisa do graph.json do AI Ecosystem de 01/12/2026"]
fn shortest_path_do_app() {
    let Some(g) = app() else { return };
    let casos = [
        (
            "crates/codigo/src/ferramentas.rs::impacto",
            "crates/codigo/src/grafo.rs::eh_ruido",
            false,
            "impacto() --references [EXTRACTED]--> ContextoCodigo --references [EXTRACTED]--> CacheGrafos --method [EXTRACTED]--> .obter() --references [EXTRACTED]--> Grafo --method [EXTRACTED]--> .eh_ruido()",
        ),
        (
            "crates/codigo/src/modulo.rs::ModuloCodigo",
            "crates/codigo/src/impacto.rs::analisar",
            false,
            "ModuloCodigo <--contains [EXTRACTED]-- codigo/src/modulo.rs --imports_from [EXTRACTED]--> codigo/src/ferramentas.rs --imports_from [EXTRACTED]--> Opcoes <--contains [EXTRACTED]-- impacto.rs --contains [EXTRACTED]--> analisar()",
        ),
        (
            "crates/codigo/src/ferramentas.rs",
            "crates/codigo/src/grafo.rs",
            false,
            "codigo/src/ferramentas.rs --imports_from [EXTRACTED]--> CacheGrafos <--contains [EXTRACTED]-- grafo.rs",
        ),
        (
            "crates/codigo/src/grafo.rs::Grafo",
            "crates/codigo/src/ferramentas.rs::status",
            true,
            "Grafo <--contains [EXTRACTED]-- grafo.rs --contains [EXTRACTED]--> CacheGrafos <--imports_from [EXTRACTED]-- codigo/src/ferramentas.rs --contains [EXTRACTED]--> status()",
        ),
    ];
    for (de, para, sem_direcao, esperado) in casos {
        let texto = caminho_texto(&g, de, para, sem_direcao);
        assert_eq!(primeira_linha_do_caminho(&texto), esperado, "{texto}");
        assert!(texto.contains("Confiança do caminho: EXTRACTED"), "{texto}");
    }
}

#[test]
#[ignore = "precisa do graph.json do Timesheet (commit 4c28a81)"]
fn get_node_get_neighbors_e_shortest_path_do_timesheet() {
    let Some(g) = timesheet() else { return };
    let (_, texto) = consultar_no(
        &g,
        "src/resolvers/capacityRepository.ts::CapacityRepository",
        &OpcoesNo {
            limite: 100,
            ..OpcoesNo::default()
        },
    )
    .unwrap();
    assert!(
        texto.contains("ID: src_resolvers_capacityrepository_capacityrepository"),
        "{texto}"
    );
    assert!(
        texto.contains("Arquivo: src/resolvers/capacityRepository.ts:44"),
        "{texto}"
    );
    assert!(
        texto.contains("Comunidade: Interface do repositório de capacidade"),
        "{texto}"
    );
    // Graphify: Degree 62 (uma linha por vizinho: 56 `method` de saída e 6 de entrada).
    assert!(texto.contains("Grau: 62 "), "{texto}");
    let linhas = vizinhos_na_forma_do_graphify(&texto);
    assert_eq!(linhas.len(), 62, "{texto}");
    assert_eq!(
        linhas[0],
        "--> .listManagedClients() [method] [EXTRACTED] at=src/resolvers/capacityRepository.ts:L101"
    );
    // Filtro de relação: só `method`, mesma primeira linha do Graphify.
    let so_method = OpcoesNo {
        relacao: Some("method".into()),
        limite: 100,
        ..OpcoesNo::default()
    };
    let (_, filtrado) = consultar_no(
        &g,
        "src/resolvers/capacityRepository.ts::CapacityRepository",
        &so_method,
    )
    .unwrap();
    let linhas = vizinhos_na_forma_do_graphify(&filtrado);
    // Graphify: com `relation_filter: method` o aviso conta "57 lines" (o cabeçalho e 56 arestas).
    assert_eq!(linhas.len(), 56, "{filtrado}");
    assert!(linhas.iter().all(|l| l.contains("[method]")), "{filtrado}");
    assert_eq!(linhas[0], "--> .listManagedClients() [method] [EXTRACTED] at=src/resolvers/capacityRepository.ts:L101");
    // Graphify: `get_node Failure` resolve (Failure, src/resolvers/capacity.ts L150, grau 2).
    let (_, falha) = consultar_no(&g, "Failure", &OpcoesNo::default()).unwrap();
    assert!(
        falha.contains("Arquivo: src/resolvers/capacity.ts:150"),
        "{falha}"
    );
    assert!(falha.contains("Grau: 2 "), "{falha}");
    // shortest_path: tipo -> tipo pelo arquivo; arquivo -> arquivo sem direção.
    let texto = caminho_texto(
        &g,
        "src/resolvers/capacity.ts::CapacityContext",
        "src/shared/capacityCalc.ts::CapacityInputs",
        false,
    );
    assert_eq!(
        primeira_linha_do_caminho(&texto),
        "CapacityContext <--contains [EXTRACTED]-- resolvers/capacity.ts --imports [EXTRACTED]--> CapacityInputs"
    );
    let texto = caminho_texto(
        &g,
        "src/resolvers/capacityValidation.ts",
        "src/shared/capacityCalc.ts",
        true,
    );
    assert_eq!(
        primeira_linha_do_caminho(&texto),
        "capacityValidation.ts --imports_from [EXTRACTED]--> capacityCalc.ts"
    );
    // Dois símbolos de mesmo nome no mesmo arquivo (`DayCapacity` e `dayCapacity()`): recusa
    // com os dois ids, como o Graphify.
    let erro = consultar_caminho(
        &g,
        "src/resolvers/capacityRepository.ts::MemoryCapacityRepository",
        "src/shared/capacityCalc.ts::DayCapacity",
        &OpcoesCaminho::default(),
    )
    .unwrap_err();
    assert!(
        erro.contains("2 nós em src/shared/capacityCalc.ts"),
        "{erro}"
    );
    assert!(
        erro.contains("id: src_shared_capacitycalc_daycapacity_13a8ffc3ae74"),
        "{erro}"
    );
}
