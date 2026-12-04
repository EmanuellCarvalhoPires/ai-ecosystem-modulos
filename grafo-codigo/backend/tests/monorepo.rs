//! Monorepo e vários repositórios na `code_search` (AIE-224): a regra de escolha do repositório e o
//! tratamento de subprojetos, de ponta a ponta pelo módulo nativo, num monorepo de exemplo criado
//! em diretório temporário (`.git`, dois subprojetos com manifesto e um grafo na raiz).
//!
//! Regra (ADR 0027): o repositório é a pasta com o grafo mais interno, ou com `.git`; um `path`
//! dentro de um subprojeto (pasta com manifesto abaixo da raiz) limita a busca a ele quando não
//! vem `folder`, com o aviso `subproject_scope`; a raiz do repositório em `path` busca tudo.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ai_ecosystem_codigo::FabricaCodigo;
use ai_ecosystem_core::compartilhado::ServicosCompartilhados;
use ai_ecosystem_core::contrato::texto_do_resultado;
use ai_ecosystem_core::nativos::{ContextoModulo, FabricaModulo};
use serde_json::{json, Value};
use tempfile::TempDir;

/// `Tela.tsx` (web) chama `auxiliar.rs` (api): o único vínculo entre os subprojetos.
const GRAFO: &str = r#"{
  "nodes": [
    {"id": "tela", "label": "listarUsuarios()", "source_file": "packages/web/src/Tela.tsx", "source_location": "L1", "file_type": "code"},
    {"id": "aux", "label": "conferir_acesso()", "source_file": "packages/api/src/rotas/auxiliar.rs", "source_location": "L1", "file_type": "code"}
  ],
  "links": [
    {"source": "tela", "target": "aux", "relation": "calls"}
  ],
  "built_at_commit": "0000000000000000000000000000000000000000"
}"#;

struct Mono {
    _dir: TempDir,
    raiz: PathBuf,
    cofre: PathBuf,
}

fn escrever(raiz: &Path, rel: &str, texto: &str) {
    let caminho = raiz.join(rel);
    fs::create_dir_all(caminho.parent().unwrap()).unwrap();
    fs::write(caminho, texto).unwrap();
}

fn monorepo(com_grafo: bool) -> Mono {
    let dir = TempDir::new().unwrap();
    let raiz = dir.path().join("loja");
    let cofre = dir.path().join("cofre");
    fs::create_dir_all(raiz.join(".git")).unwrap();
    fs::create_dir_all(&cofre).unwrap();
    escrever(&raiz, "package.json", "{}");
    escrever(&raiz, "packages/web/package.json", "{}");
    escrever(
        &raiz,
        "packages/web/src/Tela.tsx",
        "export function listarUsuarios() {\n  // tela que mostra a lista de usuarios\n  return conferirAcesso();\n}\n",
    );
    escrever(
        &raiz,
        "packages/api/Cargo.toml",
        "[package]\nname = \"api\"\n",
    );
    escrever(
        &raiz,
        "packages/api/src/rotas/usuarios.rs",
        "// rota que devolve a lista de usuarios para a tela\npub fn listar_usuarios() {}\n",
    );
    escrever(
        &raiz,
        "packages/api/src/rotas/auxiliar.rs",
        "pub fn conferir_acesso() -> bool { true }\n",
    );
    if com_grafo {
        escrever(&raiz, "graphify-out/graph.json", GRAFO);
    }
    Mono {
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

async fn buscar(mono: &Mono, extra: Value) -> Value {
    let modulo = FabricaCodigo::default()
        .abrir(&contexto(&mono.cofre, vec![mono.raiz.clone()]))
        .unwrap();
    let mut args = json!({
        "request": "listar usuarios na tela",
        "terms": ["listar", "usuarios", "tela", "rota"],
    });
    for (chave, valor) in extra.as_object().unwrap() {
        args[chave] = valor.clone();
    }
    let resposta = modulo.chamar("code_search", args).await;
    assert_eq!(resposta["isError"], json!(false), "{resposta}");
    resposta
}

fn caminhos(resposta: &Value, grupo: &str) -> Vec<String> {
    resposta["structuredContent"][grupo]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["path"].as_str().map(String::from))
        .collect()
}

fn avisos(resposta: &Value) -> Vec<String> {
    resposta["structuredContent"]["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["code"].as_str().map(String::from))
        .collect()
}

fn caminho_do(mono: &Mono, rel: &str) -> String {
    mono.raiz.join(rel).display().to_string()
}

#[tokio::test]
async fn path_na_raiz_do_monorepo_busca_todos_os_subprojetos() {
    let mono = monorepo(false);
    let resposta = buscar(&mono, json!({"path": mono.raiz.display().to_string()})).await;
    let editar = caminhos(&resposta, "edit");
    assert!(
        editar.contains(&"packages/web/src/Tela.tsx".to_string()),
        "{editar:?}"
    );
    assert!(
        editar.contains(&"packages/api/src/rotas/usuarios.rs".to_string()),
        "{editar:?}"
    );
    assert!(!avisos(&resposta).contains(&"subproject_scope".to_string()));
}

#[tokio::test]
async fn path_dentro_de_um_subprojeto_limita_a_busca_a_ele_e_avisa() {
    let mono = monorepo(false);
    for entrada in [
        "packages/web",
        "packages/web/src",
        "packages/web/src/Tela.tsx",
    ] {
        let resposta = buscar(&mono, json!({"path": caminho_do(&mono, entrada)})).await;
        let editar = caminhos(&resposta, "edit");
        assert_eq!(
            editar,
            ["packages/web/src/Tela.tsx"],
            "{entrada}: {editar:?}"
        );
        assert!(
            avisos(&resposta).contains(&"subproject_scope".to_string()),
            "{entrada}: {resposta}"
        );
        let texto = texto_do_resultado(&resposta);
        assert!(texto.contains("subproject_scope"), "{texto}");
        assert!(texto.contains("packages/web"), "{texto}");
        // O repositório continua sendo a raiz do monorepo (a pasta com `.git`).
        assert!(texto.contains(&mono.raiz.display().to_string()), "{texto}");
    }
    // O outro subprojeto, igual.
    let resposta = buscar(
        &mono,
        json!({"path": caminho_do(&mono, "packages/api/src/rotas/usuarios.rs")}),
    )
    .await;
    assert!(caminhos(&resposta, "edit")
        .iter()
        .all(|c| c.starts_with("packages/api/")));
}

#[tokio::test]
async fn folder_explicito_vence_o_escopo_do_subprojeto() {
    let mono = monorepo(false);
    let resposta = buscar(
        &mono,
        json!({"path": caminho_do(&mono, "packages/web"), "folder": "packages/api"}),
    )
    .await;
    let editar = caminhos(&resposta, "edit");
    assert!(!editar.is_empty());
    assert!(
        editar.iter().all(|c| c.starts_with("packages/api/")),
        "{editar:?}"
    );
    assert!(!avisos(&resposta).contains(&"subproject_scope".to_string()));
}

#[tokio::test]
async fn escopo_do_subprojeto_vale_para_todos_os_grupos_inclusive_o_grafo() {
    let mono = monorepo(true);
    // Sem escopo, `auxiliar.rs` (sem nenhum termo) entra como referência: ligado ao `Tela.tsx`.
    let tudo = buscar(&mono, json!({"path": mono.raiz.display().to_string()})).await;
    assert!(!avisos(&tudo).contains(&"no_graph".to_string()));
    assert!(
        caminhos(&tudo, "reference").contains(&"packages/api/src/rotas/auxiliar.rs".to_string()),
        "{tudo}"
    );
    // Com o escopo no subprojeto web, a referência de fora dele some, como o editar.
    let web = buscar(
        &mono,
        json!({"path": caminho_do(&mono, "packages/web/src")}),
    )
    .await;
    assert!(caminhos(&web, "reference").is_empty(), "{web}");
    assert!(caminhos(&web, "edit")
        .iter()
        .all(|c| c.starts_with("packages/web/")));
}

#[tokio::test]
async fn subprojeto_com_grafo_proprio_e_um_repositorio_a_parte() {
    let mono = monorepo(true);
    // O subprojeto `api` tem o próprio grafo: dentro dele, o repositório é ele (o grafo mais
    // interno), a busca não sai de lá e não há escopo extra.
    escrever(
        &mono.raiz,
        "packages/api/graphify-out/graph.json",
        r#"{"nodes": [], "links": [], "built_at_commit": "0000000000000000000000000000000000000000"}"#,
    );
    let api = caminho_do(&mono, "packages/api/src/rotas/usuarios.rs");
    let resposta = buscar(&mono, json!({"path": api})).await;
    let texto = texto_do_resultado(&resposta);
    let primeira = texto.lines().next().unwrap();
    assert!(
        primeira.contains("packages") && primeira.contains("api"),
        "{texto}"
    );
    assert!(!avisos(&resposta).contains(&"subproject_scope".to_string()));
    let editar = caminhos(&resposta, "edit");
    assert!(
        editar.contains(&"src/rotas/usuarios.rs".to_string()),
        "{editar:?}"
    );
    assert!(
        editar.iter().all(|c| !c.starts_with("packages/")),
        "{editar:?}"
    );
    // Já o `web`, sem grafo próprio, usa o grafo da raiz com o escopo do subprojeto.
    let resposta = buscar(
        &mono,
        json!({"path": caminho_do(&mono, "packages/web/src")}),
    )
    .await;
    assert!(avisos(&resposta).contains(&"subproject_scope".to_string()));
}

#[tokio::test]
async fn varios_repositorios_do_mesmo_projeto_pedem_o_path_e_o_nome_certo_resolve() {
    let mono = monorepo(true);
    // Um Projeto do cofre com dois repositórios: o monorepo e outro, cada um com seu `.graphify`.
    let outro = mono.raiz.parent().unwrap().join("loja-admin");
    escrever(&outro, "graphify-out/graph.json", GRAFO);
    escrever(&outro, "package.json", "{}");
    escrever(
        &outro,
        "src/Painel.tsx",
        "export function listarUsuarios() { return 1; } // tela de usuarios\n",
    );
    let projeto = mono.cofre.join("Projetos").join("Loja");
    fs::create_dir_all(&projeto).unwrap();
    for (arquivo, repo) in [("Loja.graphify", &mono.raiz), ("Admin.graphify", &outro)] {
        fs::write(
            projeto.join(arquivo),
            json!({"versao": 1, "projeto_caminho": repo.to_string_lossy(), "graphify_out": "graphify-out"})
                .to_string(),
        )
        .unwrap();
    }
    let modulo = FabricaCodigo::default()
        .abrir(&contexto(&mono.cofre, vec![]))
        .unwrap();
    let base =
        json!({"request": "listar usuarios na tela", "terms": ["listar", "usuarios", "tela"]});
    // Sem `path` e com o nome do Projeto (serve aos dois): erro com a lista, nunca adivinha.
    let erro = modulo.chamar("code_search", base.clone()).await;
    assert_eq!(erro["isError"], json!(true));
    let texto = texto_do_resultado(&erro);
    assert!(texto.contains("há 2 repositórios"), "{texto}");
    let mut pelo_projeto = base.clone();
    pelo_projeto["path"] = json!("Loja");
    let erro = modulo.chamar("code_search", pelo_projeto).await;
    assert_eq!(erro["isError"], json!(true));
    let texto = texto_do_resultado(&erro);
    assert!(texto.contains("corresponde a 2 repositórios"), "{texto}");
    assert!(texto.contains("loja-admin"), "{texto}");
    // O nome do repositório (igual vence parecido: "loja" é nome igual da pasta do monorepo, mas
    // também o nome do Projeto dos dois, então o certo é o nome inteiro de um deles).
    let mut pelo_repo = base.clone();
    pelo_repo["path"] = json!("loja-admin");
    let resposta = modulo.chamar("code_search", pelo_repo).await;
    assert_eq!(resposta["isError"], json!(false), "{resposta}");
    assert!(caminhos(&resposta, "edit").contains(&"src/Painel.tsx".to_string()));
    // O caminho de um arquivo no monorepo também escolhe.
    let mut pelo_caminho = base;
    pelo_caminho["path"] = json!(caminho_do(&mono, "packages/web/src/Tela.tsx"));
    let resposta = modulo.chamar("code_search", pelo_caminho).await;
    assert_eq!(resposta["isError"], json!(false), "{resposta}");
    assert!(caminhos(&resposta, "edit")
        .iter()
        .all(|c| c.starts_with("packages/web/")));
}
