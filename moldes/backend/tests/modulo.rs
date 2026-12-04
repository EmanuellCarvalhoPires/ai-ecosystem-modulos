use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use ai_ecosystem_core::compartilhado::ServicosCompartilhados;
use ai_ecosystem_core::config::{Config, ConfigKanban, ConfigLogs, ConfigScripts, ConfigTemplates};
use ai_ecosystem_core::mcp::Futuro;
use ai_ecosystem_core::nativos::{ContextoModulo, FabricaModulo, ModuloNativo};
use ai_ecosystem_core::pastas::ARQUIVO_CONFIG;
use ai_ecosystem_core::rotas::Destino;
use ai_ecosystem_core::segredos::{
    CofreSegredos, MetadadosSegredo, PedidoHttpInterno, RespostaHttpInterna,
};
use ai_ecosystem_templates::carregador::ConfiguracaoMoldes;
use ai_ecosystem_templates::modulo::{
    catalogo_fixo, id_molde_de_nome_tool, pasta_alvo_de, AlcaTemplates, FabricaTemplates,
    ModuloTemplates,
};
use chrono::{Local, TimeZone};
use serde_json::{json, Value as Json};
use std::collections::BTreeMap;
use tempfile::tempdir;
use zeroize::Zeroizing;

fn escrever_arquivo(raiz: &Path, relativo: &str, conteudo: &[u8]) {
    let destino = raiz.join(relativo);
    if let Some(pai) = destino.parent() {
        fs::create_dir_all(pai).expect("criar pasta pai");
    }
    fs::write(destino, conteudo).expect("gravar arquivo");
}

fn data_fixa() -> chrono::DateTime<Local> {
    Local
        .with_ymd_and_hms(2026, 10, 23, 9, 0, 0)
        .single()
        .expect("data válida")
}

fn contexto_teste(cofre: &Path, dados: &Path, templates: ConfigTemplates) -> ContextoModulo {
    let cfg = Config {
        versao: 1,
        pasta_cofre: cofre.to_path_buf(),
        porta: 28457,
        senha_hash: String::new(),
        retencao_dias: 30,
        limite_resposta: 40_000,
        porta_plugin: None,
        pastas_projeto: Some(Vec::new()),
        pastas_indexadas: Vec::new(),
        logs: ConfigLogs::default(),
        scripts: ConfigScripts::default(),
        kanban: ConfigKanban::default(),
        templates,
        animacoes: Default::default(),
        sticky: Default::default(),
        ordem_modulos: Vec::new(),
        caminhos: Default::default(),
        verificar_atualizacoes_ao_abrir: true,
        modo_desenvolvedor: false,
    };
    let json_cfg = serde_json::to_string_pretty(&cfg).expect("serializar config");
    fs::write(dados.join(ARQUIVO_CONFIG), json_cfg).expect("gravar config.json");

    ContextoModulo {
        pasta_cofre: cofre.to_path_buf(),
        pasta_dados: dados.to_path_buf(),
        pastas_projeto: Vec::new(),
        limite_resposta: 40_000,
        chave: None,
        aprovacoes: None,
        espera_aprovacao: Duration::from_secs(120),
        servicos: ServicosCompartilhados::novo(),
    }
}

const SPRINT_NOTE: &str = "\
---
template_id: sprint_report
description: Relatório semanal da sprint
target_path: Reports/Sprint-{{ sprint }} - {{ title | slug }}.md
fields:
  title:
    type: string
    required: true
  sprint:
    type: number
    required: true
  notes:
    type: string
    required: false
---
# Sprint {{ sprint }} - {{ title }}
{{ notes }}";

const OVERWRITE_NOTE: &str = "\
---
template_id: resumo_diario
description: Resumo do dia
target_path: Diario/Hoje.md
collision_rule: overwrite
fields:
  texto:
    type: string
    required: true
---
{{ texto }}";

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime")
}

fn texto_mcp(res: &Json) -> &str {
    res.get("content")
        .and_then(Json::as_array)
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("text"))
        .and_then(Json::as_str)
        .expect("texto MCP")
}

#[test]
fn modulo_expoe_5_tools_e_entradas_de_molde() {
    let tmp = tempdir().expect("tempdir");
    let cofre = tmp.path().join("cofre");
    let dados = tmp.path().join("dados");
    fs::create_dir_all(&cofre).expect("cofre");
    fs::create_dir_all(&dados).expect("dados");

    escrever_arquivo(
        &cofre,
        "Templates/AI/sprint_report.md",
        SPRINT_NOTE.as_bytes(),
    );
    escrever_arquivo(
        &cofre,
        "Templates/AI/resumo_diario.md",
        OVERWRITE_NOTE.as_bytes(),
    );

    let ctx = contexto_teste(&cofre, &dados, ConfigTemplates::default());
    let modulo = ModuloTemplates::com_relogio(&ctx, Arc::new(data_fixa));

    let tools = modulo.tools();
    assert_eq!(tools.len(), 7);
    let ids: BTreeSet<&str> = tools.iter().map(|t| t.id.as_str()).collect();
    for fixa in [
        "list_templates",
        "get_template_schema",
        "create_note_from_template",
        "preview_template",
        "create_template",
    ] {
        assert!(ids.contains(fixa), "faltou tool fixa {fixa}");
    }
    assert!(ids.contains("template:sprint_report"));
    assert!(ids.contains("template:resumo_diario"));

    let sprint = tools
        .iter()
        .find(|t| t.id == "template:sprint_report")
        .expect("sprint_report");
    assert_eq!(sprint.kind, "template");
    assert_eq!(sprint.efeito, "cofre");
    assert_eq!(sprint.exposicao, "indice");
    assert_eq!(sprint.categoria, "Reports");
    assert_eq!(sprint.titulo.as_deref(), Some("sprint_report"));
    assert!(sprint
        .descricao
        .contains("Variáveis obrigatórias: title, sprint."));
    let schema = sprint.schema.as_ref().expect("schema template");
    assert_eq!(schema["required"], json!(["data"]));
    assert_eq!(
        schema["properties"]["data"]["required"],
        json!(["title", "sprint"])
    );
    assert_eq!(
        schema["properties"]["data"]["properties"]["sprint"]["type"],
        json!("number")
    );
}

#[test]
fn modulo_template_id_preview() {
    let tmp = tempdir().expect("tempdir");
    let cofre = tmp.path().join("cofre");
    let dados = tmp.path().join("dados");
    fs::create_dir_all(&cofre).expect("cofre");
    fs::create_dir_all(&dados).expect("dados");
    escrever_arquivo(
        &cofre,
        "Templates/AI/sprint_report.md",
        SPRINT_NOTE.as_bytes(),
    );

    let ctx = contexto_teste(&cofre, &dados, ConfigTemplates::default());
    let modulo = ModuloTemplates::com_relogio(&ctx, Arc::new(data_fixa));
    let rt = runtime();

    // Preview via template:<id> com preview: true não cria arquivo
    let res_prev = rt.block_on(modulo.chamar(
        "template:sprint_report",
        json!({ "data": { "title": "Oi", "sprint": 4 }, "preview": true }),
    ));
    assert_eq!(res_prev["isError"], json!(false));
    let body_prev: Json = serde_json::from_str(texto_mcp(&res_prev)).expect("json preview");
    assert_eq!(body_prev["preview"], json!(true));
    assert_eq!(body_prev["target_path"], json!("Reports/Sprint-4 - oi.md"));
    assert!(!cofre.join("Reports/Sprint-4 - oi.md").exists());

    // Execução sem preview cria a nota; argumentos planos sem "data" também funcionam
    let res_flat = rt.block_on(modulo.chamar(
        "template:sprint_report",
        json!({ "title": "Plano", "sprint": 5, "target_path": "Reports/x.md" }),
    ));
    assert_eq!(res_flat["isError"], json!(false));
    let body_flat: Json = serde_json::from_str(texto_mcp(&res_flat)).expect("json note");
    assert_eq!(body_flat["success"], json!(true));
    assert_eq!(body_flat["file_path"], json!("Reports/x.md"));
    let conteudo = fs::read_to_string(cofre.join("Reports/x.md")).expect("nota gravada");
    assert!(conteudo.contains("# Sprint 5 - Plano"));
}

#[test]
fn modulo_assume_tools() {
    let tmp = tempdir().expect("tempdir");
    let cofre = tmp.path().join("cofre");
    let dados = tmp.path().join("dados");
    fs::create_dir_all(&cofre).expect("cofre");
    fs::create_dir_all(&dados).expect("dados");
    escrever_arquivo(
        &cofre,
        "Templates/AI/sprint_report.md",
        SPRINT_NOTE.as_bytes(),
    );

    let alca = AlcaTemplates::nova();
    assert!(alca.obter().is_none());
    let fabrica = FabricaTemplates {
        alca: Arc::clone(&alca),
    };
    assert_eq!(fabrica.modulo(), "ai-templates");

    let ctx = contexto_teste(&cofre, &dados, ConfigTemplates::default());
    let modulo = fabrica.abrir(&ctx).expect("abrir fábrica");
    assert!(alca.obter().is_some());

    assert_eq!(modulo.modulo(), "ai-templates");
    assert!(modulo.tools_assumidas());
    assert!(!modulo.oculta_tools_do_plugin());
    assert!(modulo.comparar_na_sombra("list_templates"));
    assert!(modulo.comparar_na_sombra("get_template_schema"));
    assert!(!modulo.comparar_na_sombra("create_note_from_template"));
    assert!(!modulo.comparar_na_sombra("preview_template"));
    assert!(!modulo.comparar_na_sombra("create_template"));
    assert!(!modulo.comparar_na_sombra("template:sprint_report"));

    modulo.rota_mudou(Destino::Servico);
    let estado = alca.estado().expect("estado da alça");
    assert_eq!(estado["rota"], json!("servico"));
    assert_eq!(estado["moldes"], json!(1));
    assert_eq!(estado["problemas"], json!(0));
    assert!(estado["ultimo_erro"].is_null());

    fabrica.fechar();
    assert!(alca.obter().is_none());
}

#[test]
fn tool_list_templates_e_schema() {
    let tmp = tempdir().expect("tempdir");
    let cofre = tmp.path().join("cofre");
    let dados = tmp.path().join("dados");
    fs::create_dir_all(&cofre).expect("cofre");
    fs::create_dir_all(&dados).expect("dados");
    escrever_arquivo(
        &cofre,
        "Templates/AI/sprint_report.md",
        SPRINT_NOTE.as_bytes(),
    );

    let ctx = contexto_teste(&cofre, &dados, ConfigTemplates::default());
    let modulo = ModuloTemplates::com_relogio(&ctx, Arc::new(data_fixa));
    let rt = runtime();

    let res_list = rt.block_on(modulo.chamar("list_templates", json!({})));
    assert_eq!(res_list["isError"], json!(false));
    let texto_list = texto_mcp(&res_list);
    // Verifica formatação pretty em 2 espaços
    assert!(texto_list.contains("\n  \"templates\": ["));
    let json_list: Json = serde_json::from_str(texto_list).expect("json list");
    assert_eq!(
        json_list,
        json!({
            "templates": [
                { "id": "sprint_report", "description": "Relatório semanal da sprint" }
            ]
        })
    );

    let res_schema = rt.block_on(modulo.chamar(
        "get_template_schema",
        json!({ "template_id": "sprint_report" }),
    ));
    assert_eq!(res_schema["isError"], json!(false));
    let json_schema: Json = serde_json::from_str(texto_mcp(&res_schema)).expect("json schema");
    assert_eq!(json_schema["id"], json!("sprint_report"));
    assert_eq!(json_schema["collisionRule"], json!("incremental"));
    assert_eq!(json_schema["example"]["title"], json!("<title>"));
}

#[test]
fn tool_create_note_e_create_template() {
    let tmp = tempdir().expect("tempdir");
    let cofre = tmp.path().join("cofre");
    let dados = tmp.path().join("dados");
    fs::create_dir_all(&cofre).expect("cofre");
    fs::create_dir_all(&dados).expect("dados");

    let ctx = contexto_teste(&cofre, &dados, ConfigTemplates::default());
    let modulo = ModuloTemplates::com_relogio(&ctx, Arc::new(data_fixa));
    let rt = runtime();

    let res_tpl = rt.block_on(modulo.chamar(
        "create_template",
        json!({
            "template_id": "ata_rapida",
            "description": "Ata rápida",
            "target_path": "Atas/{{ today }}-{{ tema | slug }}.md",
            "fields": {
                "tema": { "type": "string", "required": true }
            },
            "markdown_body": "# {{ tema }}\nData: {{ today }}\n"
        }),
    ));
    assert_eq!(res_tpl["isError"], json!(false));
    let body_tpl: Json = serde_json::from_str(texto_mcp(&res_tpl)).expect("json tpl");
    assert_eq!(body_tpl["success"], json!(true));
    assert_eq!(body_tpl["template_id"], json!("ata_rapida"));
    assert_eq!(body_tpl["created"], json!(true));

    // O molde novo aparece imediatamente em tools() sem cache
    assert!(modulo.tools().iter().any(|t| t.id == "template:ata_rapida"));

    let res_note = rt.block_on(modulo.chamar(
        "create_note_from_template",
        json!({
            "template_id": "ata_rapida",
            "data": { "tema": "Alinhamento M7" }
        }),
    ));
    assert_eq!(res_note["isError"], json!(false));
    let body_note: Json = serde_json::from_str(texto_mcp(&res_note)).expect("json note");
    assert_eq!(
        body_note["file_path"],
        json!("Atas/2026-10-23-alinhamento-m7.md")
    );
    let salvo = fs::read_to_string(cofre.join("Atas/2026-10-23-alinhamento-m7.md")).expect("nota");
    assert!(salvo.contains("# Alinhamento M7\nData: 2026-10-23"));
}

#[test]
fn tool_erro_de_usuario_sem_prefixo() {
    let tmp = tempdir().expect("tempdir");
    let cofre = tmp.path().join("cofre");
    let dados = tmp.path().join("dados");
    fs::create_dir_all(&cofre).expect("cofre");
    fs::create_dir_all(&dados).expect("dados");

    let ctx = contexto_teste(&cofre, &dados, ConfigTemplates::default());
    let modulo = ModuloTemplates::com_relogio(&ctx, Arc::new(data_fixa));
    let rt = runtime();

    let res = rt.block_on(modulo.chamar(
        "get_template_schema",
        json!({ "template_id": "inexistente" }),
    ));
    assert_eq!(res["isError"], json!(true));
    let msg = texto_mcp(&res);
    assert!(!msg.starts_with("Unexpected error:"));
    assert_eq!(
        msg,
        "Template \"inexistente\" was not found. There are no templates yet."
    );
}

#[test]
fn tool_erro_inesperado_com_prefixo() {
    let tmp = tempdir().expect("tempdir");
    let cofre = tmp.path().join("cofre");
    let dados = tmp.path().join("dados");
    fs::create_dir_all(&cofre).expect("cofre");
    fs::create_dir_all(&dados).expect("dados");
    escrever_arquivo(
        &cofre,
        "Templates/AI/sprint_report.md",
        SPRINT_NOTE.as_bytes(),
    );
    // Arquivo com bytes não-UTF8 provoca falha de I/O inesperada (não é ErroDeUsuario)
    escrever_arquivo(&cofre, "Temp/invalido.bin", &[0xff, 0xfe, 0x00, 0x80]);

    let ctx = contexto_teste(&cofre, &dados, ConfigTemplates::default());
    let modulo = ModuloTemplates::com_relogio(&ctx, Arc::new(data_fixa));
    let rt = runtime();

    let res = rt.block_on(modulo.chamar(
        "preview_template",
        json!({ "template_id": "sprint_report", "data_file": "Temp/invalido.bin" }),
    ));
    assert_eq!(res["isError"], json!(true));
    let msg = texto_mcp(&res);
    assert!(msg.starts_with("Unexpected error: "), "recebido: {msg}");
}

#[test]
fn espelho_template_index_helpers() {
    assert_eq!(
        pasta_alvo_de(Some("Reports/Sprint-{{ sprint }}.md")).as_deref(),
        Some("Reports")
    );
    assert_eq!(
        pasta_alvo_de(Some("Logs/{% now 'YYYY-MM-DD' %}-{{ titulo | slug }}.md")).as_deref(),
        Some("Logs")
    );
    assert_eq!(pasta_alvo_de(Some("{{ titulo }}.md")), None);
    assert_eq!(pasta_alvo_de(None), None);

    assert_eq!(
        id_molde_de_nome_tool("template:sprint_report"),
        Some("sprint_report")
    );
    assert_eq!(id_molde_de_nome_tool("script_buscar_notas"), None);

    let fixas = catalogo_fixo();
    assert_eq!(fixas.len(), 5);
    for t in &fixas {
        assert_eq!(t.exposicao, "indice");
        assert_eq!(t.modulo, "ai-templates");
    }
    let _ = ConfiguracaoMoldes::default();
}

#[test]
#[ignore = "precisa do Node e dos plugins TypeScript"]
fn ids_batem_com_tools_db_real() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let raiz_app = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("raiz workspace");
    let script_exportar = raiz_app
        .join("tests")
        .join("oraculo-m7")
        .join("exportar-tools-templates.mjs");
    assert!(script_exportar.exists(), "script exportar deve existir");

    let plugin_dir = std::env::var("AIE_PLUGIN_TEMPLATES")
        .expect("defina a variável de ambiente AIE_PLUGIN_TEMPLATES");
    let cofre_dir =
        std::env::var("AIE_COFRE_REAL").expect("defina a variável de ambiente AIE_COFRE_REAL");

    let tmp = tempdir().expect("tempdir");
    let saida_ts_json = tmp.path().join("tools-ts.json");
    let out_node = Command::new("node")
        .arg(&script_exportar)
        .arg(&saida_ts_json)
        .env("AIE_PLUGIN_TEMPLATES", &plugin_dir)
        .output()
        .expect("rodar exportar-tools-templates.mjs");
    assert!(
        out_node.status.success(),
        "exportar falhou: {}",
        String::from_utf8_lossy(&out_node.stderr)
    );

    let bruto_ts = fs::read_to_string(&saida_ts_json).expect("ler tools-ts.json");
    let itens_ts: Vec<Json> = serde_json::from_str(&bruto_ts).expect("json válido");
    let ids_ts: BTreeSet<String> = itens_ts
        .iter()
        .filter_map(|v| v.get("id").and_then(Json::as_str).map(str::to_string))
        .collect();

    let fixas = catalogo_fixo();
    let ids_rs: BTreeSet<String> = fixas.iter().map(|t| t.id.clone()).collect();
    assert_eq!(ids_rs, ids_ts, "ids das 5 tools fixas devem bater com TS");
    assert_eq!(ids_rs.len(), 5);

    // Verifica também as entradas template:* no tools.db real do cofre (somente leitura)
    let db_real = PathBuf::from(&cofre_dir).join(".obsidian/plugins/ai-templates/tools.db");
    assert!(
        db_real.is_file(),
        "tools.db real deve existir em {}",
        db_real.display()
    );
    let py_code = r#"
import json, sqlite3, sys
from pathlib import Path
uri = f"{Path(sys.argv[1]).resolve().as_uri()}?mode=ro"
con = sqlite3.connect(uri, uri=True)
try:
    rows = con.execute("SELECT name, kind FROM tools ORDER BY name").fetchall()
finally:
    con.close()
print(json.dumps({"tools": [r[0] for r in rows if r[1] == "tool"], "templates": [r[0] for r in rows if r[1] == "template"]}))
"#;
    let out_py = Command::new("python")
        .args(["-c", py_code])
        .arg(&db_real)
        .output()
        .expect("rodar python sqlite3");
    assert!(
        out_py.status.success(),
        "python sqlite3 falhou: {}",
        String::from_utf8_lossy(&out_py.stderr)
    );
    let db_json: Json = serde_json::from_slice(&out_py.stdout).expect("json python");
    let ids_templates_db: BTreeSet<String> = db_json["templates"]
        .as_array()
        .expect("array templates")
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();

    let dados_tmp = tmp.path().join("dados");
    fs::create_dir_all(&dados_tmp).expect("mkdir dados");
    let ctx = contexto_teste(
        Path::new(&cofre_dir),
        &dados_tmp,
        ConfigTemplates::default(),
    );
    let modulo = ModuloTemplates::abrir(&ctx).expect("abrir módulo no cofre real");
    let ids_templates_rs: BTreeSet<String> = modulo
        .tools()
        .into_iter()
        .filter(|t| t.kind == "template")
        .map(|t| t.id)
        .collect();

    assert_eq!(
        ids_templates_rs, ids_templates_db,
        "entradas template:* do módulo devem bater com o tools.db real"
    );
    println!(
        "tools_fixas={} templates_db={} templates_modulo={}",
        ids_rs.len(),
        ids_templates_db.len(),
        ids_templates_rs.len()
    );
}

struct CofreRedatorTeste {
    valor: String,
}

impl CofreSegredos for CofreRedatorTeste {
    fn esta_travado(&self) -> bool {
        false
    }

    fn requisicao<'a>(
        &'a self,
        _pedido: PedidoHttpInterno,
        _modulo_chamador: &'a str,
    ) -> Futuro<'a, Result<RespostaHttpInterna, String>> {
        Box::pin(async { Err("não usado".to_string()) })
    }

    fn redigir(&self, texto: &str) -> String {
        texto.replace(&self.valor, "[REDACTED]")
    }

    fn listar_metadados(&self) -> Vec<MetadadosSegredo> {
        Vec::new()
    }

    fn resolver_valores(
        &self,
        nomes: &[String],
    ) -> Result<BTreeMap<String, Zeroizing<String>>, String> {
        let mut out = BTreeMap::new();
        for nome in nomes {
            if nome == "SEGREDO_VAL" {
                out.insert(nome.clone(), Zeroizing::new(self.valor.clone()));
            }
        }
        Ok(out)
    }

    fn ambiente_com_segredos(
        &self,
        _mapa: &BTreeMap<String, String>,
        _modulo_chamador: &str,
    ) -> Result<BTreeMap<String, Zeroizing<String>>, String> {
        Ok(BTreeMap::new())
    }

    fn adotar_segredo(
        &self,
        _dono: &str,
        _campo: &str,
        _nome_sugerido: &str,
        _hosts: Vec<String>,
        _valor: Zeroizing<String>,
    ) -> Result<String, String> {
        Err("não usado".to_string())
    }
}

#[test]
fn espelho_secret_values_redacao_e_preview_na_tool() {
    let tmp = tempdir().expect("tempdir");
    let cofre = tmp.path().join("cofre");
    let dados = tmp.path().join("dados");
    fs::create_dir_all(&cofre).expect("cofre");
    fs::create_dir_all(&dados).expect("dados");
    escrever_arquivo(
        &cofre,
        "Templates/AI/conn.md",
        b"---\ntemplate_id: conn\ndescription: Conexao\ntarget_path: Out/{{ nome | slug }}.md\nfields:\n  nome: string\n  token: string\n---\nToken: {{ token }}\n",
    );

    let ctx = contexto_teste(&cofre, &dados, ConfigTemplates::default());
    let segredo = "valor-super-secreto-123".to_string();
    ctx.servicos.definir_cofre(Some(Arc::new(CofreRedatorTeste {
        valor: segredo.clone(),
    })));
    let modulo = ModuloTemplates::com_relogio(&ctx, Arc::new(data_fixa));
    let rt = runtime();

    // Preview não resolve placeholder e redige texto claro eventual
    let prev = rt.block_on(modulo.chamar(
        "preview_template",
        json!({ "template_id": "conn", "data": { "nome": "Jira", "token": segredo.clone() } }),
    ));
    let prev_txt = texto_mcp(&prev);
    assert!(!prev_txt.contains(&segredo));
    assert!(prev_txt.contains("[REDACTED]"));

    // Preview com placeholder mantém {{secret:SEGREDO_VAL}}
    let prev_ph = rt.block_on(modulo.chamar(
        "preview_template",
        json!({ "template_id": "conn", "data": { "nome": "Jira", "token": "{{secret:SEGREDO_VAL}}" } }),
    ));
    assert!(texto_mcp(&prev_ph).contains("{{secret:SEGREDO_VAL}}"));

    // Create resolve para a nota, e erro com texto claro é redigido na resposta da tool
    let criada = rt.block_on(modulo.chamar(
        "create_note_from_template",
        json!({ "template_id": "conn", "data": { "nome": "Jira", "token": "{{secret:SEGREDO_VAL}}" } }),
    ));
    assert_eq!(criada["isError"], json!(false));
    assert!(!texto_mcp(&criada).contains(&segredo));
    let arquivo_nota = fs::read_to_string(cofre.join("Out/jira.md")).expect("nota gravada");
    assert!(arquivo_nota.contains(&format!("Token: {segredo}")));
}
