//! Contrato das tools de grafo de código (AIE-211): catálogo, rota só no app, classificação no
//! porteiro e chamadas de ponta a ponta pelo módulo nativo, num repositório de teste com
//! `graphify-out/graph.json` e código TypeScript e Rust.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ai_ecosystem_codigo::ferramentas::TOOLS;
use ai_ecosystem_codigo::modulo::catalogo;
use ai_ecosystem_codigo::{FabricaCodigo, MODULO};
use ai_ecosystem_core::catalogo::{nome_do_modulo, Catalogo, ToolCatalogo};
use ai_ecosystem_core::compartilhado::ServicosCompartilhados;
use ai_ecosystem_core::contrato::texto_do_resultado;
use ai_ecosystem_core::nativos::{ContextoModulo, FabricaModulo};
use ai_ecosystem_core::porteiro::{classificar_tool_mcp, CategoriaToolMcp};
use ai_ecosystem_core::unificacao::{ids_expostos, lista_exposta_com};
use serde_json::{json, Value};
use tempfile::TempDir;

const GRAFO: &str = r#"{
  "nodes": [
    {"id": "cmd", "label": "estado_app()", "source_file": "src-tauri/src/lib.rs", "source_location": "L4", "file_type": "code"},
    {"id": "aux", "label": "montar_estado()", "source_file": "src-tauri/src/lib.rs", "source_location": "L9", "file_type": "code"},
    {"id": "tela", "label": "carregar()", "source_file": "ui/src/App.tsx", "source_location": "L1", "file_type": "code"},
    {"id": "ref_react", "label": "react", "source_file": "package.json", "file_type": "concept"}
  ],
  "links": [
    {"source": "cmd", "target": "aux", "relation": "calls"},
    {"source": "ref_react", "target": "aux", "relation": "imports"}
  ],
  "built_at_commit": "0000000000000000000000000000000000000000"
}"#;

struct Repo {
    _dir: TempDir,
    raiz: PathBuf,
    cofre: PathBuf,
}

fn repo() -> Repo {
    let dir = TempDir::new().unwrap();
    let raiz = dir.path().join("app");
    let cofre = dir.path().join("cofre");
    for pasta in ["graphify-out", "src-tauri/src", "ui/src", "crates/x/src"] {
        fs::create_dir_all(raiz.join(pasta)).unwrap();
    }
    fs::create_dir_all(&cofre).unwrap();
    fs::write(raiz.join("graphify-out/graph.json"), GRAFO).unwrap();
    fs::write(
        raiz.join("src-tauri/src/lib.rs"),
        "use x;\n\n#[tauri::command]\npub fn estado_app() -> u8 {\n    montar_estado()\n}\n\n\nfn montar_estado() -> u8 { 1 }\n\n#[tauri::command]\nfn sem_uso() {}\n",
    )
    .unwrap();
    fs::write(
        raiz.join("ui/src/App.tsx"),
        "export async function carregar() {\n  return invoke<Estado>(\"estado_app\");\n}\ninvoke(\"comando_sumido\");\n",
    )
    .unwrap();
    fs::write(
        raiz.join("crates/x/src/lib.rs"),
        "pub fn usa() { montar_estado(); }\n",
    )
    .unwrap();
    Repo {
        _dir: dir,
        raiz,
        cofre,
    }
}

fn contexto(cofre: &Path, pastas: Vec<PathBuf>) -> ContextoModulo {
    ContextoModulo {
        pasta_cofre: cofre.to_path_buf(),
        pasta_dados: cofre.to_path_buf(),
        pastas_projeto: pastas,
        limite_resposta: 50_000,
        chave: None,
        aprovacoes: None,
        espera_aprovacao: Duration::from_secs(1),
        servicos: ServicosCompartilhados::novo(),
    }
}

async fn chamar_completo(repo: &Repo, tool: &str, args: Value) -> Value {
    let modulo = FabricaCodigo::default()
        .abrir(&contexto(&repo.cofre, vec![repo.raiz.clone()]))
        .unwrap();
    modulo.chamar(tool, args).await
}

async fn chamar(repo: &Repo, tool: &str, args: Value) -> (String, bool) {
    let resposta = chamar_completo(repo, tool, args).await;
    let erro = resposta["isError"].as_bool().unwrap_or(false);
    (texto_do_resultado(&resposta), erro)
}

#[test]
fn catalogo_tem_as_tools_do_modulo_indexadas() {
    let tools = catalogo();
    let ids: Vec<&str> = tools.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids.len(), TOOLS.len());
    for id in TOOLS {
        assert!(ids.contains(id), "{id} fora do tools.json");
    }
    for tool in &tools {
        assert_eq!(tool.modulo, MODULO);
        assert_eq!(tool.exposicao, "indice");
        assert!(tool.schema.is_some());
        let esperado = if tool.id == "code_graph_update" {
            "externo"
        } else {
            "leitura"
        };
        assert_eq!(tool.efeito, esperado, "{}", tool.id);
    }
}

#[test]
fn modulo_tem_nome_e_categoria_de_busca() {
    assert_eq!(nome_do_modulo(MODULO), "Grafo de código");
    assert_eq!(
        classificar_tool_mcp("code_impact", Some(MODULO)),
        CategoriaToolMcp::Busca
    );
}

/// AIE-222 / ADR 0030: módulo opcional publica `code_search`, `code_node` e `code_path` no
/// `tools/list` pelo manifesto `modulo.json` (`expor: true`), fora de `EXPOSTAS_PADRAO` do Core,
/// e as outras tools `code_*` seguem só indexadas. Descrição curta e parâmetros em inglês no
/// `tools/list`; o catálogo continua com a descrição longa em português.
#[test]
fn busca_e_consultas_do_grafo_entram_no_tools_list_e_as_outras_ficam_indexadas() {
    let mut cat = Catalogo::a_partir_de(Vec::new());
    cat.registrar_nativas(catalogo());
    // Módulo opcional: todas ficam como `indice` no catálogo e não entram em EXPOSTAS_PADRAO.
    assert!(cat.fixas().is_empty());
    assert!(cat.padrao().is_empty());

    let manifesto_caminho = Path::new(env!("CARGO_MANIFEST_DIR")).join("../modulo.json");
    let manifesto: Value = serde_json::from_str(
        &fs::read_to_string(&manifesto_caminho).expect("ler modulo.json de grafo-codigo"),
    )
    .expect("modulo.json válido");
    let ids_manifesto: Vec<&str> = manifesto["tools"]
        .as_array()
        .expect("lista de tools no modulo.json")
        .iter()
        .filter(|t| t["expor"].as_bool() == Some(true))
        .filter_map(|t| t["id"].as_str())
        .collect();
    assert_eq!(ids_manifesto, ["code_search", "code_node", "code_path"]);

    let expostas_catalogo: Vec<ToolCatalogo> = ids_manifesto
        .iter()
        .map(|id| cat.obter(id).unwrap().clone())
        .collect();
    let lista = lista_exposta_com(&json!({"tools": []}), &expostas_catalogo);
    let tools = lista["tools"].as_array().unwrap();
    let nomes: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        nomes,
        [
            "search",
            "find",
            "get_section",
            "tools_run",
            "code_search",
            "code_node",
            "code_path"
        ]
    );
    for id in [
        "code_impact",
        "code_graph_status",
        "code_tauri_links",
        "code_graph_update",
    ] {
        assert!(!nomes.contains(&id), "{id} devia seguir indexada");
        assert!(cat.obter(id).is_some(), "{id} some do catálogo");
    }
    let ids = ids_expostos(
        cat.fixas()
            .into_iter()
            .chain(expostas_catalogo.iter())
            .map(|t| t.id.as_str()),
    );
    assert_eq!(ids, nomes);

    for tool in &tools[4..] {
        let nome = tool["name"].as_str().unwrap();
        let no_catalogo = cat.obter(nome).unwrap();
        // Descrição e textos dos parâmetros em inglês e curtos; nomes e obrigatórios iguais aos do catálogo.
        let descricao = tool["description"].as_str().unwrap();
        assert!(descricao.is_ascii(), "{nome}: descrição não está em inglês");
        assert!(
            descricao.len() < 1_600,
            "{nome}: {} caracteres",
            descricao.len()
        );
        assert!(descricao.len() < no_catalogo.descricao.len());
        let schema_lista = &tool["inputSchema"];
        let schema_catalogo = no_catalogo.schema.as_ref().unwrap();
        let chaves = |s: &Value| -> Vec<String> {
            s["properties"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect()
        };
        assert_eq!(chaves(schema_lista), chaves(schema_catalogo), "{nome}");
        assert_eq!(
            schema_lista["required"], schema_catalogo["required"],
            "{nome}"
        );
        for (campo, definicao) in schema_lista["properties"].as_object().unwrap() {
            assert_eq!(
                definicao["type"], schema_catalogo["properties"][campo]["type"],
                "{nome}.{campo}"
            );
            assert!(definicao["description"].as_str().unwrap().is_ascii());
        }
    }
    // Quando usar: a `code_search` vem antes de abrir arquivos e avisa que a lista é de candidatos.
    let descricao = tools[4]["description"].as_str().unwrap();
    assert!(descricao.contains("BEFORE opening any file"), "{descricao}");
    assert!(descricao.contains("CANDIDATES"), "{descricao}");
    assert!(descricao.contains("code_impact"), "{descricao}");
    // O catálogo (Inspector, `search` com tools) segue com a descrição longa em português.
    assert!(cat
        .obter("code_search")
        .unwrap()
        .descricao
        .contains("Use ANTES de abrir arquivos"));
}

#[tokio::test]
async fn impacto_atravessa_a_ponte_tauri_e_acha_uso_fora_do_grafo() {
    let repo = repo();
    let (texto, erro) = chamar(&repo, "code_impact", json!({"target": "montar_estado"})).await;
    assert!(!erro, "{texto}");
    assert!(texto.contains("estado_app() [calls 1]"), "{texto}");
    assert!(
        texto.contains("carregar() [tauri_invoke 2, via estado_app()]"),
        "{texto}"
    );
    assert!(!texto.contains("react"), "ruído externo fora: {texto}");
    assert!(
        texto.contains("crates/x/src/lib.rs:1"),
        "uso fora do grafo: {texto}"
    );
}

#[tokio::test]
async fn status_acha_o_repositorio_sozinho() {
    let repo = repo();
    let (texto, erro) = chamar(&repo, "code_graph_status", json!({})).await;
    assert!(!erro, "{texto}");
    assert!(texto.contains(&repo.raiz.display().to_string()), "{texto}");
    assert!(texto.contains("Nós: 4 (1 de ruído"), "{texto}");
}

#[tokio::test]
async fn pontes_listam_ligados_e_soltos() {
    let repo = repo();
    let (texto, erro) = chamar(&repo, "code_tauri_links", json!({})).await;
    assert!(!erro, "{texto}");
    assert!(
        texto.contains("estado_app (src-tauri/src/lib.rs:4) <- ui/src/App.tsx:2"),
        "{texto}"
    );
    assert!(
        texto.contains("comando_sumido (ui/src/App.tsx:4)"),
        "{texto}"
    );
    assert!(
        texto.contains("sem_uso (src-tauri/src/lib.rs:12)"),
        "{texto}"
    );
}

#[tokio::test]
async fn alvo_inexistente_e_tool_desconhecida_viram_erro() {
    let repo = repo();
    let (texto, erro) = chamar(&repo, "code_impact", json!({"target": "nao_existe"})).await;
    assert!(erro);
    assert!(texto.contains("code_graph_status"), "{texto}");
    let (_, erro) = chamar(&repo, "code_nada", json!({})).await;
    assert!(erro);
}

#[tokio::test]
async fn code_search_devolve_texto_compacto_e_conteudo_estruturado() {
    let repo = repo();
    let resposta = chamar_completo(
        &repo,
        "code_search",
        json!({"request": "mostrar o estado do app", "terms": ["montar_estado", "carregar"]}),
    )
    .await;
    assert_eq!(resposta["isError"], json!(false), "{resposta}");
    let texto = texto_do_resultado(&resposta);
    assert!(texto.contains(&repo.raiz.display().to_string()), "{texto}");
    assert!(texto.contains("Editar ("), "{texto}");
    assert!(texto.contains("src-tauri/src/lib.rs"), "{texto}");
    assert!(texto.contains("ui/src/App.tsx"), "{texto}");
    assert!(!texto.contains("no_terms"), "{texto}");
    // O grafo (`graphify-out`) nunca entra no índice de texto.
    assert!(!texto.contains("graph.json"), "{texto}");
    let estruturado = &resposta["structuredContent"];
    let editar = estruturado["edit"].as_array().unwrap();
    assert!(editar.len() >= 2, "{estruturado}");
    assert!(editar.iter().all(|e| e["path"].is_string()));
    assert_eq!(estruturado["truncated"], json!(false));
}

#[tokio::test]
async fn code_search_sem_terms_avisa_e_nada_casou_nao_e_erro() {
    let repo = repo();
    let resposta = chamar_completo(
        &repo,
        "code_search",
        json!({"request": "estado do app e montar estado"}),
    )
    .await;
    assert_eq!(resposta["isError"], json!(false), "{resposta}");
    let texto = texto_do_resultado(&resposta);
    assert!(texto.contains("no_terms"), "{texto}");
    assert!(texto.contains("src-tauri/src/lib.rs"), "{texto}");
    let (texto, erro) = chamar(
        &repo,
        "code_search",
        json!({"request": "zzzxxxyyy", "terms": ["qqqwwweee"], "limit": 99}),
    )
    .await;
    assert!(!erro, "{texto}");
    assert!(texto.contains("no_match"), "{texto}");
    assert!(texto.contains("limit_capped"), "{texto}");
}

#[tokio::test]
async fn code_search_filtra_por_pasta_e_extensao() {
    let repo = repo();
    let (texto, erro) = chamar(
        &repo,
        "code_search",
        json!({"request": "montar estado", "terms": ["montar_estado"], "extensions": [".rs"], "folder": "crates"}),
    )
    .await;
    assert!(!erro, "{texto}");
    assert!(texto.contains("crates/x/src/lib.rs"), "{texto}");
    assert!(!texto.contains("src-tauri"), "{texto}");
    assert!(!texto.contains("App.tsx"), "{texto}");
}

#[tokio::test]
async fn code_search_pedido_vazio_e_repositorio_ambiguo_ou_nao_achado_sao_erro() {
    let repo = repo();
    let (texto, erro) = chamar(&repo, "code_search", json!({"request": "   "})).await;
    assert!(erro);
    assert!(texto.contains("request"), "{texto}");
    let (texto, erro) = chamar(&repo, "code_search", json!({})).await;
    assert!(erro, "{texto}");
    // Não achado: a mensagem lista o que o app conhece.
    let (texto, erro) = chamar(
        &repo,
        "code_search",
        json!({"request": "estado", "path": "projeto-que-nao-existe"}),
    )
    .await;
    assert!(erro);
    assert!(texto.contains("Conhecidos"), "{texto}");
    // Ambíguo: dois repositórios com grafo e nenhum `path`.
    let outro = repo.raiz.parent().unwrap().join("outro");
    fs::create_dir_all(outro.join("graphify-out")).unwrap();
    fs::write(outro.join("graphify-out/graph.json"), GRAFO).unwrap();
    let modulo = FabricaCodigo::default()
        .abrir(&contexto(&repo.cofre, vec![repo.raiz.clone(), outro]))
        .unwrap();
    let resposta = modulo
        .chamar("code_search", json!({"request": "estado do app"}))
        .await;
    assert_eq!(resposta["isError"], json!(true));
    let texto = texto_do_resultado(&resposta);
    assert!(texto.contains("há 2 repositórios"), "{texto}");
    assert!(texto.contains("app"), "{texto}");
}

// ---------------------------------------------------------------- grafo na code_search (AIE-219)

/// Grafo com uma ligação entre arquivos: `auxiliar()` (crates/x/src/auxiliar.rs) chama
/// `estado_app()` e a tela chama o comando; `auxiliar.rs` não tem nenhum dos termos buscados.
const GRAFO_LIGADO: &str = r#"{
  "nodes": [
    {"id": "cmd", "label": "estado_app()", "source_file": "src-tauri/src/lib.rs", "source_location": "L4", "file_type": "code"},
    {"id": "tela", "label": "carregar()", "source_file": "ui/src/App.tsx", "source_location": "L1", "file_type": "code"},
    {"id": "aux", "label": "auxiliar()", "source_file": "crates/x/src/auxiliar.rs", "source_location": "L1", "file_type": "code"},
    {"id": "teste", "label": "confere()", "source_file": "tests/confere.rs", "source_location": "L1", "file_type": "code"},
    {"id": "ref_react", "label": "react", "source_file": "package.json", "file_type": "concept"}
  ],
  "links": [
    {"source": "aux", "target": "cmd", "relation": "calls"},
    {"source": "tela", "target": "cmd", "relation": "calls"},
    {"source": "teste", "target": "cmd", "relation": "calls"},
    {"source": "aux", "target": "ref_react", "relation": "imports"}
  ],
  "built_at_commit": "0000000000000000000000000000000000000000"
}"#;

fn repo_ligado() -> Repo {
    let repo = repo();
    fs::write(repo.raiz.join("graphify-out/graph.json"), GRAFO_LIGADO).unwrap();
    fs::write(
        repo.raiz.join("crates/x/src/auxiliar.rs"),
        "pub fn auxiliar() -> u8 { 7 }\n",
    )
    .unwrap();
    fs::create_dir_all(repo.raiz.join("tests")).unwrap();
    fs::write(
        repo.raiz.join("tests/confere.rs"),
        "#[test]\nfn confere() { assert_eq!(1, 1); }\n",
    )
    .unwrap();
    repo
}

/// Códigos dos avisos sem o `no_speckit` (os repositórios de teste não têm Projeto no cofre; o
/// aviso tem testes próprios, ver `codigos_de_todos_os_avisos`).
fn codigos_dos_avisos(resposta: &Value) -> Vec<String> {
    codigos_de_todos_os_avisos(resposta)
        .into_iter()
        .filter(|c| c != "no_speckit")
        .collect()
}

fn codigos_de_todos_os_avisos(resposta: &Value) -> Vec<String> {
    resposta["structuredContent"]["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["code"].as_str().unwrap().to_string())
        .collect()
}

fn caminhos_de(resposta: &Value, grupo: &str) -> Vec<String> {
    resposta["structuredContent"][grupo]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["path"].as_str().unwrap().to_string())
        .collect()
}

const PEDIDO_DO_ESTADO: &str =
    r#"{"request": "carregar o estado_app na tela", "terms": ["estado_app", "carregar"]}"#;

#[tokio::test]
async fn code_search_com_grafo_traz_referencia_e_teste_ligados() {
    let repo = repo_ligado();
    let args: Value = serde_json::from_str(PEDIDO_DO_ESTADO).unwrap();
    let resposta = chamar_completo(&repo, "code_search", args).await;
    assert_eq!(resposta["isError"], json!(false), "{resposta}");
    let texto = texto_do_resultado(&resposta);
    // Sem git no repositório de teste não há como saber o que mudou: sem aviso de grafo velho.
    assert!(codigos_dos_avisos(&resposta).is_empty(), "{texto}");
    let editar = caminhos_de(&resposta, "edit");
    assert!(
        editar.contains(&"src-tauri/src/lib.rs".to_string()),
        "{texto}"
    );
    // `auxiliar.rs` não casa nos termos, mas o grafo o liga ao editar: vai para a referência,
    // sem o ruído (`react`) e sem repetir o que já está no editar.
    assert_eq!(
        caminhos_de(&resposta, "reference"),
        ["crates/x/src/auxiliar.rs"],
        "{texto}"
    );
    assert!(texto.contains("Ler como referência (1):"), "{texto}");
    assert!(
        texto.contains("- crates/x/src/auxiliar.rs — liga ao"),
        "{texto}"
    );
    // O teste ligado no grafo ao editar entra no grupo teste, mesmo sem os termos.
    assert_eq!(
        caminhos_de(&resposta, "tests"),
        ["tests/confere.rs"],
        "{texto}"
    );
    assert!(texto.contains("Teste (1):"), "{texto}");
}

#[tokio::test]
async fn code_search_sem_grafo_responde_por_texto_e_avisa() {
    let repo = repo_ligado();
    fs::remove_dir_all(repo.raiz.join("graphify-out")).unwrap();
    for args in [serde_json::from_str::<Value>(PEDIDO_DO_ESTADO).unwrap(), {
        let mut com_path = serde_json::from_str::<Value>(PEDIDO_DO_ESTADO).unwrap();
        com_path["path"] = json!(repo.raiz.join("ui/src/App.tsx").to_string_lossy());
        com_path
    }] {
        let resposta = chamar_completo(&repo, "code_search", args).await;
        assert_eq!(resposta["isError"], json!(false), "{resposta}");
        let texto = texto_do_resultado(&resposta);
        assert_eq!(codigos_dos_avisos(&resposta), ["no_graph"], "{texto}");
        assert!(texto.contains("graphify update ."), "{texto}");
        assert!(!texto.contains("Ler como referência"), "{texto}");
        assert!(caminhos_de(&resposta, "reference").is_empty());
        assert!(
            caminhos_de(&resposta, "edit").contains(&"src-tauri/src/lib.rs".to_string()),
            "{texto}"
        );
    }
    // As outras tools `code_*` continuam exigindo o grafo.
    let (texto, erro) = chamar(&repo, "code_impact", json!({"target": "estado_app"})).await;
    assert!(erro, "{texto}");
}

fn git(raiz: &Path, args: &[&str]) -> bool {
    std::process::Command::new("git")
        .args([
            "-c",
            "user.name=teste",
            "-c",
            "user.email=teste@exemplo.com",
        ])
        .args(args)
        .current_dir(raiz)
        .output()
        .map(|saida| saida.status.success())
        .unwrap_or(false)
}

#[tokio::test]
async fn code_search_com_grafo_velho_lista_os_arquivos_e_o_editar_continua() {
    let repo = repo_ligado();
    // Commit com o código e o grafo do commit atual; depois um arquivo novo e um editado.
    if !git(&repo.raiz, &["init", "-q"]) {
        return; // sem git no PATH não há como medir o frescor
    }
    assert!(git(&repo.raiz, &["add", "."]));
    assert!(git(&repo.raiz, &["commit", "-q", "-m", "base"]));
    let head = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&repo.raiz)
        .output()
        .unwrap();
    let head = String::from_utf8_lossy(&head.stdout).trim().to_string();
    let grafo = GRAFO_LIGADO.replace("0000000000000000000000000000000000000000", &head);
    fs::write(repo.raiz.join("graphify-out/graph.json"), grafo).unwrap();
    let args: Value = serde_json::from_str(PEDIDO_DO_ESTADO).unwrap();
    let em_dia = chamar_completo(&repo, "code_search", args.clone()).await;
    assert!(
        codigos_dos_avisos(&em_dia).is_empty(),
        "{}",
        texto_do_resultado(&em_dia)
    );
    fs::write(
        repo.raiz.join("crates/x/src/novo.rs"),
        "pub fn estado_app_novo() {}\n",
    )
    .unwrap();
    let velho = chamar_completo(&repo, "code_search", args).await;
    let texto = texto_do_resultado(&velho);
    assert_eq!(codigos_dos_avisos(&velho), ["stale_graph"], "{texto}");
    assert!(texto.contains("crates/x/src/novo.rs"), "{texto}");
    assert!(
        texto.contains("vale só para o grupo \"ler como referência\""),
        "{texto}"
    );
    let aviso = &velho["structuredContent"]["warnings"][0];
    assert_eq!(aviso["files"], json!(["crates/x/src/novo.rs"]));
    // O editar lê o código atual: o arquivo novo, que o grafo não conhece, já aparece nele.
    assert!(
        caminhos_de(&velho, "edit").contains(&"crates/x/src/novo.rs".to_string()),
        "{texto}"
    );
}

// ---------------------------------------------------------------- Speckit na code_search (AIE-220)

fn ligar_projeto(pasta: &Path, raiz: &Path) {
    let ponte = json!({
        "versao": 1,
        "projeto_caminho": raiz.to_string_lossy(),
        "graphify_out": "graphify-out",
    });
    fs::write(pasta.join("Meu App.graphify"), ponte.to_string()).unwrap();
}

/// Projeto `Meu App` no cofre com Speckit de um módulo (formato "Código principal" no Mapa).
/// `ligado`: cria o `.graphify` apontando para o repositório de teste.
fn projeto_com_speckit(repo: &Repo, nome_da_pasta: &str, ligado: bool, estado_em: &str) -> PathBuf {
    let projeto = repo.cofre.join("Projetos").join(nome_da_pasta);
    let modulo = projeto.join("Speckit/Módulos/001 Estado do App");
    fs::create_dir_all(&modulo).unwrap();
    if ligado {
        ligar_projeto(&projeto, &repo.raiz);
    }
    fs::write(
        projeto.join("Speckit/09 Mapa de Módulos e Rastreabilidade - Meu App.md"),
        "| Módulo | Requisitos | Código principal |\n|---|---|---|\n| 001 Estado do App | estado | `src-tauri`, `App.tsx` |\n",
    )
    .unwrap();
    fs::write(
        modulo.join("001 Estado do App - Especificação.md"),
        format!(
            "> Estado em {estado_em}.\n\n## 1. Visão do módulo\n\nO módulo mostra o estado do app na tela e monta o estado no servidor Tauri.\n\n## 4. Requisitos funcionais\n- **FR-001-001** Carregar o estado do app na tela e montar o estado.\n"
        ),
    )
    .unwrap();
    fs::write(
        modulo.join("001 Estado do App - Plano.md"),
        "## Estrutura\nComando `src-tauri/src/lib.rs`, tela `ui/src/App.tsx` e o `crates/x/src/lib.rs` que usa o estado.\n",
    )
    .unwrap();
    projeto
}

#[tokio::test]
async fn code_search_sem_projeto_no_cofre_avisa_no_speckit_e_responde_so_o_codigo() {
    let repo = repo_ligado();
    let args: Value = serde_json::from_str(PEDIDO_DO_ESTADO).unwrap();
    let resposta = chamar_completo(&repo, "code_search", args).await;
    assert_eq!(resposta["isError"], json!(false), "{resposta}");
    let texto = texto_do_resultado(&resposta);
    assert_eq!(
        codigos_de_todos_os_avisos(&resposta),
        ["no_speckit"],
        "{texto}"
    );
    assert!(texto.contains("no_speckit"), "{texto}");
    assert!(texto.contains("não tem Projeto no cofre"), "{texto}");
    assert!(!texto.contains("Speckit ("), "{texto}");
    assert_eq!(resposta["structuredContent"]["speckit"], json!([]));
    assert_eq!(resposta["structuredContent"]["project"], Value::Null);
    // O código e o grafo continuam na resposta.
    assert!(texto.contains("Ler como referência (1):"), "{texto}");
    assert!(
        caminhos_de(&resposta, "edit").contains(&"src-tauri/src/lib.rs".to_string()),
        "{texto}"
    );
}

#[tokio::test]
async fn code_search_com_graphify_traz_o_speckit_como_contexto_fora_do_ranking() {
    let repo = repo_ligado();
    projeto_com_speckit(&repo, "Meu App", true, "30/11/2026");
    let args: Value = serde_json::from_str(PEDIDO_DO_ESTADO).unwrap();
    let resposta = chamar_completo(&repo, "code_search", args).await;
    assert_eq!(resposta["isError"], json!(false), "{resposta}");
    let texto = texto_do_resultado(&resposta);
    assert!(
        texto.contains("Projeto: Meu App (vínculo .graphify)"),
        "{texto}"
    );
    assert!(texto.contains("Speckit (1; contexto"), "{texto}");
    assert!(
        texto.contains("- 001 Estado do App · Especificação"),
        "{texto}"
    );
    assert!(texto.contains("achado pela busca e pelo mapa"), "{texto}");
    assert!(texto.contains("Estado em 30/11/2026"), "{texto}");
    assert!(texto.contains("requisitos: FR-001-001"), "{texto}");
    assert!(texto.contains("estrutura: Plano · Estrutura"), "{texto}");
    // O arquivo que o Speckit cita e o grafo não tinha no editar vem como "citado no Speckit".
    assert!(
        texto.contains("citado no Speckit: crates/x/src/lib.rs"),
        "{texto}"
    );
    assert!(!codigos_de_todos_os_avisos(&resposta).contains(&"no_speckit".to_string()));
    let estruturado = &resposta["structuredContent"];
    assert_eq!(
        estruturado["project"],
        json!({"name": "Meu App", "linked_by": "graphify"})
    );
    let modulo = &estruturado["speckit"][0];
    assert_eq!(modulo["module"], json!("001"));
    assert_eq!(modulo["found_by"], json!(["search", "map"]));
    assert_eq!(modulo["state_on"], json!("2026-11-30"));
    assert_eq!(modulo["cited_in_speckit"], json!(["crates/x/src/lib.rs"]));
    // O Speckit não entra no ranking de arquivos: os grupos de código não mudam por causa dele.
    assert!(!caminhos_de(&resposta, "edit").contains(&"crates/x/src/lib.rs".to_string()));
}

#[tokio::test]
async fn code_search_acha_o_projeto_pelo_nome_e_nao_adivinha_quando_ha_mais_de_um() {
    // O repositório de teste se chama `app`: uma pasta `App` em `Projetos/` vale pelo nome.
    let repo = repo_ligado();
    projeto_com_speckit(&repo, "App", false, "30/11/2026");
    let args: Value = serde_json::from_str(PEDIDO_DO_ESTADO).unwrap();
    let resposta = chamar_completo(&repo, "code_search", args.clone()).await;
    let texto = texto_do_resultado(&resposta);
    assert!(texto.contains("Projeto: App (nome da pasta)"), "{texto}");
    assert_eq!(
        resposta["structuredContent"]["project"]["linked_by"],
        json!("name")
    );
    assert_eq!(
        resposta["structuredContent"]["speckit"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // Uma segunda pasta com o mesmo nome normalizado: devolve a lista em vez de adivinhar.
    fs::create_dir_all(repo.cofre.join("Projetos/A-pp")).unwrap();
    let resposta = chamar_completo(&repo, "code_search", args).await;
    let texto = texto_do_resultado(&resposta);
    assert_eq!(
        codigos_de_todos_os_avisos(&resposta),
        ["no_speckit"],
        "{texto}"
    );
    assert!(
        texto.contains("mais de uma pasta de `Projetos/`"),
        "{texto}"
    );
    assert!(
        texto.contains("Projetos/A-pp") && texto.contains("Projetos/App"),
        "{texto}"
    );
    assert_eq!(
        resposta["structuredContent"]["warnings"][0]["files"],
        json!(["Projetos/A-pp", "Projetos/App"])
    );
    assert_eq!(resposta["structuredContent"]["speckit"], json!([]));
}

/// Commit com a data (para o "Estado em" ficar antes ou depois dele).
fn git_na_data(raiz: &Path, data: &str, args: &[&str]) -> bool {
    std::process::Command::new("git")
        .args([
            "-c",
            "user.name=teste",
            "-c",
            "user.email=teste@exemplo.com",
        ])
        .args(args)
        .env("GIT_AUTHOR_DATE", data)
        .env("GIT_COMMITTER_DATE", data)
        .current_dir(raiz)
        .output()
        .map(|saida| saida.status.success())
        .unwrap_or(false)
}

#[tokio::test]
async fn code_search_avisa_stale_speckit_sem_esconder_o_speckit_e_sem_os_segredos() {
    let repo = repo_ligado();
    projeto_com_speckit(&repo, "Meu App", true, "01/02/2026");
    if !git(&repo.raiz, &["init", "-q"]) {
        return; // sem git no PATH não há como medir
    }
    // O contexto do módulo não tem cofre de segredos (nenhum serviço compartilhado): o git de
    // leitura funciona do mesmo jeito.
    assert!(git_na_data(
        &repo.raiz,
        "2026-01-10T12:00:00",
        &["add", "."]
    ));
    assert!(git_na_data(
        &repo.raiz,
        "2026-01-10T12:00:00",
        &["commit", "-q", "-m", "base"]
    ));
    let args: Value = serde_json::from_str(PEDIDO_DO_ESTADO).unwrap();
    let em_dia = chamar_completo(&repo, "code_search", args.clone()).await;
    let texto = texto_do_resultado(&em_dia);
    assert!(!texto.contains("stale_speckit"), "{texto}");
    assert!(texto.contains("Speckit (1;"), "{texto}");
    // Um arquivo do módulo muda em março, depois do "Estado em 01/02/2026".
    fs::write(
        repo.raiz.join("ui/src/App.tsx"),
        "export async function carregar() {\n  return invoke<Estado>(\"estado_app\");\n}\n// março\n",
    )
    .unwrap();
    assert!(git_na_data(
        &repo.raiz,
        "2026-03-05T12:00:00",
        &["add", "."]
    ));
    assert!(git_na_data(
        &repo.raiz,
        "2026-03-05T12:00:00",
        &["commit", "-q", "-m", "muda a tela"]
    ));
    let velho = chamar_completo(&repo, "code_search", args).await;
    let texto = texto_do_resultado(&velho);
    assert!(
        codigos_de_todos_os_avisos(&velho).contains(&"stale_speckit".to_string()),
        "{texto}"
    );
    assert!(texto.contains("stale_speckit"), "{texto}");
    assert!(
        texto.contains("módulo 001 (Estado em 01/02/2026)"),
        "{texto}"
    );
    let aviso = velho["structuredContent"]["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["code"] == json!("stale_speckit"))
        .unwrap();
    assert_eq!(aviso["files"], json!(["ui/src/App.tsx"]));
    // O Speckit nunca é escondido por causa do aviso.
    assert!(texto.contains("Speckit (1;"), "{texto}");
    assert_eq!(
        velho["structuredContent"]["speckit"][0]["changed_after_state"],
        json!(["ui/src/App.tsx"])
    );
}

// ---------------------------------------------------------------- code_node e code_path (AIE-221)

/// Grafo com um nome em dois arquivos, uma cadeia tela -> comando -> auxiliar e uma biblioteca.
const GRAFO_CONSULTAS: &str = r#"{
  "nodes": [
    {"id": "cmd", "label": "estado_app()", "source_file": "src-tauri/src/lib.rs", "source_location": "L4", "file_type": "code", "community": 2, "community_name": "estado"},
    {"id": "aux", "label": "montar_estado()", "source_file": "src-tauri/src/lib.rs", "source_location": "L9", "file_type": "code", "community": 2, "community_name": "estado"},
    {"id": "tela", "label": "carregar()", "source_file": "ui/src/App.tsx", "source_location": "L1", "file_type": "code"},
    {"id": "outro", "label": "estado_app()", "source_file": "crates/x/src/lib.rs", "source_location": "L2", "file_type": "code"},
    {"id": "ref_react", "label": "react", "source_file": "package.json", "file_type": "concept"}
  ],
  "links": [
    {"source": "tela", "target": "cmd", "relation": "calls", "confidence": "INFERRED", "confidence_score": 0.8, "source_file": "ui/src/App.tsx", "source_location": "L2"},
    {"source": "cmd", "target": "aux", "relation": "calls", "confidence": "EXTRACTED", "source_file": "src-tauri/src/lib.rs", "source_location": "L5"},
    {"source": "ref_react", "target": "tela", "relation": "imports", "confidence": "EXTRACTED"}
  ],
  "built_at_commit": "0000000000000000000000000000000000000000"
}"#;

fn repo_consultas() -> Repo {
    let repo = repo();
    fs::write(repo.raiz.join("graphify-out/graph.json"), GRAFO_CONSULTAS).unwrap();
    repo
}

#[tokio::test]
async fn code_node_mostra_detalhes_arestas_e_confianca() {
    let repo = repo_consultas();
    let (texto, erro) = chamar(
        &repo,
        "code_node",
        json!({"target": "src-tauri/src/lib.rs::estado_app"}),
    )
    .await;
    assert!(!erro, "{texto}");
    assert!(texto.contains("Nó: estado_app()"), "{texto}");
    assert!(texto.contains("Arquivo: src-tauri/src/lib.rs:4"), "{texto}");
    assert!(texto.contains("Comunidade: estado (#2)"), "{texto}");
    assert!(
        texto.contains("Grau: 2 (1 de entrada, 1 de saída)"),
        "{texto}"
    );
    assert!(
        texto.contains("--> montar_estado() (src-tauri/src/lib.rs:9) [calls] [EXTRACTED] em src-tauri/src/lib.rs:L5"),
        "{texto}"
    );
    assert!(
        texto.contains("<-- carregar() (ui/src/App.tsx:1) [calls] [INFERRED 0.80]"),
        "{texto}"
    );
}

#[tokio::test]
async fn code_node_nome_ambiguo_recusa_e_relacao_filtra() {
    let repo = repo_consultas();
    let (texto, erro) = chamar(&repo, "code_node", json!({"target": "estado_app"})).await;
    assert!(erro, "{texto}");
    assert!(texto.contains("2 nós em arquivos diferentes"), "{texto}");
    assert!(
        texto.contains("crates/x/src/lib.rs::estado_app()"),
        "{texto}"
    );
    let (texto, erro) = chamar(
        &repo,
        "code_node",
        json!({"target": "cmd", "relation": "IMPORT"}),
    )
    .await;
    assert!(!erro, "{texto}");
    assert!(
        texto.contains("Nenhuma aresta com relação contendo \"import\""),
        "{texto}"
    );
    assert!(texto.contains("calls (2)"), "{texto}");
    let (texto, erro) = chamar(&repo, "code_node", json!({})).await;
    assert!(erro && texto.contains("target"), "{texto}");
}

#[tokio::test]
async fn code_node_deixa_o_ruido_de_fora_ate_pedir() {
    let repo = repo_consultas();
    let (texto, erro) = chamar(&repo, "code_node", json!({"target": "carregar"})).await;
    assert!(!erro, "{texto}");
    assert!(!texto.contains("<-- react"), "{texto}");
    assert!(
        texto.contains("1 aresta(s) para ruído fora da lista"),
        "{texto}"
    );
    let (texto, erro) = chamar(
        &repo,
        "code_node",
        json!({"target": "carregar", "include_noise": true}),
    )
    .await;
    assert!(!erro, "{texto}");
    assert!(texto.contains("<-- react"), "{texto}");
    let (texto, erro) = chamar(&repo, "code_node", json!({"target": "react"})).await;
    assert!(erro && texto.contains("include_noise"), "{texto}");
}

#[tokio::test]
async fn code_path_liga_dois_pontos_e_mostra_a_confianca_do_caminho() {
    let repo = repo_consultas();
    let (texto, erro) = chamar(
        &repo,
        "code_path",
        json!({"from": "carregar", "to": "montar_estado"}),
    )
    .await;
    assert!(!erro, "{texto}");
    assert!(texto.contains("Caminho mais curto (2 saltos"), "{texto}");
    assert!(
        texto.contains("carregar() --calls [INFERRED 0.80]--> estado_app() --calls [EXTRACTED]--> montar_estado()"),
        "{texto}"
    );
    assert!(
        texto.contains("Confiança do caminho: INFERRED (salto mais fraco 1: calls, pontuação 0.8)"),
        "{texto}"
    );
}

#[tokio::test]
async fn code_path_sem_caminho_nao_e_erro_e_ambiguidade_e() {
    let repo = repo_consultas();
    let (texto, erro) = chamar(
        &repo,
        "code_path",
        json!({"from": "montar_estado", "to": "carregar"}),
    )
    .await;
    assert!(!erro, "{texto}");
    assert!(texto.contains("Nenhum caminho direcionado"), "{texto}");
    let (texto, erro) = chamar(
        &repo,
        "code_path",
        json!({"from": "montar_estado", "to": "carregar", "undirected": true}),
    )
    .await;
    assert!(!erro, "{texto}");
    assert!(
        texto.contains("montar_estado() <--calls [EXTRACTED]-- estado_app() <--calls [INFERRED 0.80]-- carregar()"),
        "{texto}"
    );
    let (texto, erro) = chamar(
        &repo,
        "code_path",
        json!({"from": "estado_app", "to": "montar_estado"}),
    )
    .await;
    assert!(
        erro && texto.contains("origem (`from`)") && texto.contains("ambíguo"),
        "{texto}"
    );
    let (texto, erro) = chamar(&repo, "code_path", json!({"from": "carregar"})).await;
    assert!(erro && texto.contains("`to`"), "{texto}");
}

#[tokio::test]
async fn code_path_so_passa_por_ruido_com_include_noise() {
    let repo = repo_consultas();
    // react (ruído) -> carregar: só existe caminho com o ruído como ponta, nunca de passagem.
    let (texto, _) = chamar(
        &repo,
        "code_path",
        json!({"from": "src-tauri/src/lib.rs::estado_app", "to": "ui/src/App.tsx::carregar", "undirected": true}),
    )
    .await;
    assert!(texto.contains("carregar()"), "{texto}");
    let (texto, erro) = chamar(
        &repo,
        "code_path",
        json!({"from": "react", "to": "montar_estado", "include_noise": true}),
    )
    .await;
    assert!(!erro, "{texto}");
    assert!(
        texto.contains("react --imports [EXTRACTED]--> carregar()"),
        "{texto}"
    );
}
