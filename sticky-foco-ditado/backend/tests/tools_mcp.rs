//! Contrato das tools MCP de Sticky Notes e Foco (AIE-47): catálogo, schema, criação, listagem
//! com filtros, atualização, erros de validação, avisos para o app e presença no catálogo
//! indexado e no `tools/list` (AIE-54, pela lista padrão).

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_ecosystem_core::catalogo::Catalogo;
use ai_ecosystem_core::compartilhado::ServicosCompartilhados;
use ai_ecosystem_core::config::ConfigSticky;
use ai_ecosystem_core::contrato::texto_do_resultado;
use ai_ecosystem_core::nativos::{ContextoModulo, FabricaModulo};
use ai_ecosystem_core::porteiro::{classificar_tool_mcp, CategoriaToolMcp};
use ai_ecosystem_core::unificacao::ids_expostos;
use ai_ecosystem_sticky::ferramentas::{self, ContextoSticky, TOOLS};
use ai_ecosystem_sticky::modulo::catalogo;
use ai_ecosystem_sticky::{AlcaSticky, AvisoSticky, FabricaSticky, Notas, MODULO};
use chrono::{DateTime, FixedOffset};
use serde_json::{json, Value};
use tempfile::TempDir;

struct Ambiente {
    _dir: TempDir,
    cofre: PathBuf,
    dados: PathBuf,
}

impl Ambiente {
    fn novo() -> Self {
        let dir = TempDir::new().unwrap();
        let cofre = dir.path().join("cofre");
        let dados = dir.path().join("dados");
        fs::create_dir_all(&cofre).unwrap();
        fs::create_dir_all(&dados).unwrap();
        Self {
            _dir: dir,
            cofre,
            dados,
        }
    }

    fn ctx(&self) -> ContextoSticky {
        ContextoSticky {
            cofre: self.cofre.clone(),
            pasta_dados: self.dados.clone(),
            config: ConfigSticky::default(),
        }
    }

    fn contexto_modulo(&self) -> ContextoModulo {
        ContextoModulo {
            pasta_cofre: self.cofre.clone(),
            pasta_dados: self.dados.clone(),
            pastas_projeto: Vec::new(),
            limite_resposta: 20_000,
            chave: None,
            aprovacoes: None,
            espera_aprovacao: Duration::from_secs(5),
            servicos: ServicosCompartilhados::novo(),
        }
    }

    /// Chama a tool com um "agora" fixo; devolve o JSON ou a mensagem de erro.
    fn chamar(&self, tool: &str, args: Value, agora: &str) -> Result<Value, String> {
        ferramentas::executar(&self.ctx(), tool, &args, em(agora)).map(|r| r.json)
    }

    fn ok(&self, tool: &str, args: Value) -> Value {
        self.chamar(tool, args, AGORA)
            .expect("tool deveria dar certo")
    }

    fn erro(&self, tool: &str, args: Value) -> String {
        self.chamar(tool, args, AGORA)
            .expect_err("tool deveria falhar")
    }
}

const AGORA: &str = "2099-11-26T10:00:00-03:00";

fn em(texto: &str) -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339(texto).unwrap()
}

fn titulos(lista: &Value) -> Vec<String> {
    lista["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["title"].as_str().unwrap().to_string())
        .collect()
}

// ---- Catálogo ----

#[test]
fn catalogo_tem_as_cinco_tools_no_indice_com_efeito_certo() {
    let tools = catalogo();
    let ids: Vec<&str> = tools.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, TOOLS);
    for tool in &tools {
        assert_eq!(tool.modulo, MODULO);
        assert_eq!(
            tool.exposicao, "indice",
            "{} entra no tools/list por EXPOSTAS_PADRAO, não pela coluna exposicao",
            tool.id
        );
        assert_eq!(tool.kind, "tool");
        assert_eq!(tool.categoria, "sticky");
        assert!(tool.titulo.is_some());
        assert!(tool.substituta.is_none());
        let esperado = if tool.id.ends_with("_list") {
            "leitura"
        } else {
            "cofre"
        };
        assert_eq!(tool.efeito, esperado, "efeito de {}", tool.id);
        let schema = tool.schema.as_ref().expect("schema");
        assert_eq!(schema["type"], "object");
        // Parâmetros em inglês, sem acento nem maiúscula.
        for nome in schema["properties"].as_object().unwrap().keys() {
            assert!(
                nome.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "parâmetro {nome} de {}",
                tool.id
            );
        }
    }
    let schema = |id: &str| {
        tools
            .iter()
            .find(|t| t.id == id)
            .unwrap()
            .schema
            .clone()
            .unwrap()
    };
    assert_eq!(schema("sticky_create")["required"], json!(["text"]));
    assert_eq!(schema("focus_task_create")["required"], json!(["title"]));
    assert_eq!(
        schema("focus_task_update")["required"],
        json!(["index", "action"])
    );
    assert_eq!(
        schema("focus_task_update")["properties"]["action"]["enum"],
        json!(["complete", "move", "edit"])
    );
    assert_eq!(
        schema("focus_task_list")["properties"]["status"]["enum"],
        json!(["pending", "done", "all"])
    );
    assert!(schema("sticky_list").get("required").is_none());
}

#[test]
fn tools_ficam_no_catalogo_e_expostas_vem_do_manifesto() {
    let mut cat = Catalogo::a_partir_de(Vec::new());
    cat.registrar_nativas(catalogo());
    for id in TOOLS {
        let tool = cat.obter(id).unwrap_or_else(|| panic!("{id} no catálogo"));
        assert_eq!(tool.modulo, MODULO);
    }
    // ADR 0030: módulo opcional fica fora de EXPOSTAS_PADRAO e declara no modulo.json o que expõe.
    assert!(cat.fixas().is_empty());
    assert!(cat.padrao().is_empty());

    let manifesto_caminho = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../modulo.json");
    let manifesto: Value = serde_json::from_str(
        &fs::read_to_string(&manifesto_caminho).expect("ler modulo.json de sticky-foco-ditado"),
    )
    .expect("modulo.json válido");
    let ids_manifesto: Vec<&str> = manifesto["tools"]
        .as_array()
        .expect("lista de tools no modulo.json")
        .iter()
        .filter(|t| t["expor"].as_bool() == Some(true))
        .filter_map(|t| t["id"].as_str())
        .collect();
    assert_eq!(ids_manifesto, ["sticky_create", "focus_task_create"]);

    let expostas = ids_expostos(ids_manifesto.iter().copied());
    for id in &ids_manifesto {
        assert!(
            expostas.iter().any(|e| e == id),
            "{id} não apareceu no tools/list"
        );
    }
    // Inspector classifica como notas.
    for id in TOOLS {
        assert_eq!(
            classificar_tool_mcp(id, Some(MODULO)),
            CategoriaToolMcp::Notas
        );
    }
}

// ---- Sticky notes ----

#[test]
fn sticky_create_grava_a_nota_e_devolve_json_enxuto() {
    let amb = Ambiente::novo();
    let criada = amb.ok(
        "sticky_create",
        json!({"text": "Ligar para o fornecedor\n\n- [ ] pedir prazo", "color": 3}),
    );
    assert_eq!(
        criada,
        json!({
            "id": "Ligar para o fornecedor",
            "path": "Sticky Notes/Ligar para o fornecedor.md",
            "title": "Ligar para o fornecedor",
            "color": 3
        })
    );
    let texto =
        fs::read_to_string(amb.cofre.join("Sticky Notes/Ligar para o fornecedor.md")).unwrap();
    assert!(texto.starts_with("---\ntipo: sticky-note\ncor: 3\n"));
    assert!(texto.ends_with("---\nLigar para o fornecedor\n\n- [ ] pedir prazo"));
}

#[test]
fn sticky_create_valida_os_argumentos() {
    let amb = Ambiente::novo();
    assert!(amb
        .erro("sticky_create", json!({}))
        .contains("falta o argumento `text`"));
    assert!(amb
        .erro("sticky_create", json!({"text": "   "}))
        .contains("não pode ficar vazio"));
    assert!(amb
        .erro("sticky_create", json!({"text": 5}))
        .contains("precisa ser texto"));
    assert!(amb
        .erro("sticky_create", json!({"text": "A", "color": 7}))
        .contains("entre 0 e 6"));
    assert!(amb
        .erro("sticky_create", json!({"text": "A", "color": -1}))
        .contains("`color`"));
    assert!(amb
        .erro("sticky_create", json!([1]))
        .contains("objeto JSON"));
    assert!(amb
        .erro("sticky_apagar", json!({}))
        .contains("tool desconhecida"));
}

#[test]
fn sticky_list_filtra_pagina_e_corta_o_corpo() {
    let amb = Ambiente::novo();
    let horarios = [
        "2099-11-26T08:00:00-03:00",
        "2099-11-26T08:01:00-03:00",
        "2099-11-26T08:02:00-03:00",
    ];
    amb.chamar(
        "sticky_create",
        json!({"text": "Compras\n\nleite e pão", "color": 1}),
        horarios[0],
    )
    .unwrap();
    amb.chamar(
        "sticky_create",
        json!({"text": "Reunião com o cliente\n\n".to_string() + &"x".repeat(50), "color": 2}),
        horarios[1],
    )
    .unwrap();
    amb.chamar(
        "sticky_create",
        json!({"text": "Ideias antigas", "color": 2}),
        horarios[2],
    )
    .unwrap();
    Notas::novo(&amb.cofre, "Sticky Notes")
        .unwrap()
        .arquivar("Ideias antigas", true, em("2099-11-26T08:03:00-03:00"))
        .unwrap();

    // Padrão: sem arquivadas, mais recente primeiro, sem corpo.
    let padrao = amb.ok("sticky_list", json!({}));
    assert_eq!(padrao["total"], 2);
    assert_eq!(titulos(&padrao), ["Reunião com o cliente", "Compras"]);
    assert!(padrao["items"][0].get("body").is_none());
    assert!(padrao["items"][0].get("archived").is_none());
    assert!(padrao.get("next_offset").is_none());
    assert_eq!(padrao["items"][1]["updated"], "2099-11-26 08:00");

    let arquivadas = amb.ok("sticky_list", json!({"archived": "only"}));
    assert_eq!(titulos(&arquivadas), ["Ideias antigas"]);
    assert_eq!(arquivadas["items"][0]["archived"], true);
    assert_eq!(
        amb.ok("sticky_list", json!({"archived": "include"}))["total"],
        3
    );

    let por_cor = amb.ok("sticky_list", json!({"color": 2, "archived": "include"}));
    assert_eq!(por_cor["total"], 2);
    let por_texto = amb.ok("sticky_list", json!({"query": "PÃO"}));
    assert_eq!(titulos(&por_texto), ["Compras"]);

    let pagina = amb.ok("sticky_list", json!({"limit": 1}));
    assert_eq!(pagina["total"], 2);
    assert_eq!(pagina["items"].as_array().unwrap().len(), 1);
    assert_eq!(pagina["next_offset"], 1);
    let segunda = amb.ok("sticky_list", json!({"limit": 1, "offset": 1}));
    assert_eq!(titulos(&segunda), ["Compras"]);
    assert!(segunda.get("next_offset").is_none());

    let com_corpo = amb.ok(
        "sticky_list",
        json!({"include_body": true, "body_max_chars": 25, "query": "reunião"}),
    );
    let corpo = com_corpo["items"][0]["body"].as_str().unwrap();
    assert_eq!(corpo.chars().count(), 26);
    assert!(corpo.ends_with('…'));

    assert!(amb
        .erro("sticky_list", json!({"archived": "sim"}))
        .contains("`archived`"));
    assert!(amb
        .erro("sticky_list", json!({"limit": 0}))
        .contains("`limit`"));
    assert!(amb
        .erro("sticky_list", json!({"include_body": "sim"}))
        .contains("true ou false"));
}

// ---- Fila de Foco ----

#[test]
fn focus_task_create_acrescenta_no_fim_ou_na_posicao() {
    let amb = Ambiente::novo();
    let a = amb.ok(
        "focus_task_create",
        json!({"title": "Revisar o PR", "duration_min": 30}),
    );
    assert_eq!(
        a,
        json!({"index": 0, "title": "Revisar o PR", "pending": 1})
    );
    let b = amb.ok(
        "focus_task_create",
        json!({"title": "Reunião", "time": "15:30"}),
    );
    assert_eq!(b, json!({"index": 1, "title": "Reunião", "pending": 2}));
    let c = amb.ok(
        "focus_task_create",
        json!({"title": "Urgente", "position": 0}),
    );
    assert_eq!(c, json!({"index": 0, "title": "Urgente", "pending": 3}));
    // Posição além do fim: fica no fim.
    let d = amb.ok(
        "focus_task_create",
        json!({"title": "Depois", "position": 99}),
    );
    assert_eq!(d["index"], 3);

    let texto = fs::read_to_string(amb.cofre.join("Sticky Notes/Fila de Foco.md")).unwrap();
    assert!(texto.contains("- [ ] Urgente\n- [ ] Revisar o PR <!-- timer:30m -->\n- [ ] Reunião <!-- horario:15:30 -->\n- [ ] Depois\n"));
}

#[test]
fn focus_task_create_valida_os_argumentos() {
    let amb = Ambiente::novo();
    assert!(amb
        .erro("focus_task_create", json!({}))
        .contains("falta o argumento `title`"));
    assert!(amb
        .erro("focus_task_create", json!({"title": "A", "time": "25:00"}))
        .contains("HH:MM"));
    assert!(amb
        .erro(
            "focus_task_create",
            json!({"title": "A", "duration_min": 0})
        )
        .contains("entre 1 e 1440"));
    assert!(amb
        .erro(
            "focus_task_create",
            json!({"title": "A", "duration_min": 2000})
        )
        .contains("24"));
    assert!(amb
        .erro(
            "focus_task_create",
            json!({"title": "A", "position": "topo"})
        )
        .contains("`position`"));
    assert!(!amb.cofre.join("Sticky Notes/Fila de Foco.md").exists());
}

#[test]
fn focus_task_list_mostra_pendentes_atrasadas_e_concluidas_por_dia() {
    let amb = Ambiente::novo();
    for (titulo, hora) in [("Café", "09:30"), ("Reunião", "15:30"), ("Ler", "")] {
        amb.ok("focus_task_create", json!({"title": titulo, "time": hora}));
    }
    // Concluídas em dias diferentes.
    amb.chamar(
        "focus_task_update",
        json!({"index": 2, "action": "complete", "expected_title": "Ler"}),
        "2099-11-25T18:00:00-03:00",
    )
    .unwrap();
    amb.ok(
        "focus_task_update",
        json!({"index": 0, "action": "complete", "expected_title": "Café"}),
    );

    let pendentes = amb.ok("focus_task_list", json!({}));
    assert!(pendentes.get("done").is_none());
    assert_eq!(
        pendentes["pending"],
        json!({"total": 1, "items": [{"index": 0, "title": "Reunião", "time": "15:30"}]})
    );
    let tarde = amb
        .chamar("focus_task_list", json!({}), "2099-11-26T16:00:00-03:00")
        .unwrap();
    assert_eq!(tarde["pending"]["items"][0]["late"], true);

    let feitas = amb.ok("focus_task_list", json!({"status": "done"}));
    assert!(feitas.get("pending").is_none());
    assert_eq!(titulos(&feitas["done"]), ["Café", "Ler"]);
    assert_eq!(
        feitas["done"]["items"][0],
        json!({"title": "Café", "done_at": "2099-11-26 10:00", "spent_min": 1})
    );
    let hoje = amb.ok(
        "focus_task_list",
        json!({"status": "done", "date": "today"}),
    );
    assert_eq!(titulos(&hoje["done"]), ["Café"]);
    let ontem = amb.ok(
        "focus_task_list",
        json!({"status": "done", "date": "yesterday"}),
    );
    assert_eq!(titulos(&ontem["done"]), ["Ler"]);
    let dia = amb.ok(
        "focus_task_list",
        json!({"status": "all", "date": "2099-11-24"}),
    );
    assert_eq!(dia["done"]["total"], 0);
    assert_eq!(dia["pending"]["total"], 1);

    let pagina = amb.ok("focus_task_list", json!({"status": "done", "limit": 1}));
    assert_eq!(pagina["done"]["next_offset"], 1);

    assert!(amb
        .erro("focus_task_list", json!({"status": "abertas"}))
        .contains("`status`"));
    assert!(amb
        .erro("focus_task_list", json!({"date": "26/11/2099"}))
        .contains("AAAA-MM-DD"));
}

#[test]
fn focus_task_list_mostra_o_timer_da_atual() {
    let amb = Ambiente::novo();
    amb.ok(
        "focus_task_create",
        json!({"title": "Revisar", "duration_min": 30}),
    );
    ai_ecosystem_sticky::Foco::novo(&amb.cofre, "Sticky Notes", &amb.dados, None)
        .unwrap()
        .timer(
            ai_ecosystem_sticky::AcaoTimer::Iniciar,
            None,
            em("2099-11-26T10:00:00-03:00"),
        )
        .unwrap();
    let lista = amb
        .chamar("focus_task_list", json!({}), "2099-11-26T10:10:30-03:00")
        .unwrap();
    assert_eq!(
        lista["current"],
        json!({"title": "Revisar", "timer": "running", "remaining_min": 20})
    );
}

#[test]
fn focus_task_update_conclui_move_e_edita() {
    let amb = Ambiente::novo();
    for titulo in ["A", "B", "C"] {
        amb.ok("focus_task_create", json!({"title": titulo}));
    }
    let movida = amb.ok(
        "focus_task_update",
        json!({"index": 2, "action": "move", "to": 0, "expected_title": "C"}),
    );
    assert_eq!(
        movida,
        json!({"action": "move", "index": 0, "title": "C", "pending": 3})
    );
    let fim = amb.ok(
        "focus_task_update",
        json!({"index": 0, "action": "move", "to": 50}),
    );
    assert_eq!(fim["index"], 2);

    // Ordem agora: A, B, C. Edita só o horário e o timer de B; título fica.
    let editada = amb.ok(
        "focus_task_update",
        json!({"index": 1, "action": "edit", "expected_title": "B", "time": "17:00", "duration_min": 45}),
    );
    assert_eq!(editada["title"], "B");
    let lista = amb.ok("focus_task_list", json!({}));
    assert_eq!(
        lista["pending"]["items"][1],
        json!({"index": 1, "title": "B", "duration_min": 45, "time": "17:00"})
    );
    // null remove o horário; o timer continua.
    amb.ok(
        "focus_task_update",
        json!({"index": 1, "action": "edit", "time": null, "title": "B2"}),
    );
    let lista = amb.ok("focus_task_list", json!({}));
    assert_eq!(
        lista["pending"]["items"][1],
        json!({"index": 1, "title": "B2", "duration_min": 45})
    );

    // Conclui uma tarefa que não é a atual.
    let concluida = amb.ok(
        "focus_task_update",
        json!({"index": 2, "action": "complete"}),
    );
    assert_eq!(
        concluida,
        json!({"action": "complete", "index": 2, "title": "C", "pending": 2})
    );
    let lista = amb.ok("focus_task_list", json!({"status": "all"}));
    assert_eq!(titulos(&lista["pending"]), ["A", "B2"]);
    assert_eq!(titulos(&lista["done"]), ["C"]);
}

#[test]
fn focus_task_update_valida_e_recusa_conflito() {
    let amb = Ambiente::novo();
    amb.ok("focus_task_create", json!({"title": "A"}));
    let erro = amb.erro(
        "focus_task_update",
        json!({"index": 0, "action": "complete", "expected_title": "Outra"}),
    );
    assert!(erro.starts_with("conflito:"), "{erro}");
    assert!(amb
        .erro("focus_task_update", json!({"action": "complete"}))
        .contains("falta o argumento `index`"));
    assert!(amb
        .erro("focus_task_update", json!({"index": 0}))
        .contains("falta o argumento `action`"));
    assert!(amb
        .erro(
            "focus_task_update",
            json!({"index": 5, "action": "complete"})
        )
        .contains("não há tarefa pendente no índice 5"));
    assert!(amb
        .erro("focus_task_update", json!({"index": 0, "action": "delete"}))
        .contains("ação desconhecida"));
    assert!(amb
        .erro("focus_task_update", json!({"index": 0, "action": "move"}))
        .contains("`to`"));
    assert!(amb
        .erro("focus_task_update", json!({"index": 0, "action": "edit"}))
        .contains("pelo menos um"));
    assert!(amb
        .erro(
            "focus_task_update",
            json!({"index": 0, "action": "edit", "time": "8h"})
        )
        .contains("HH:MM"));
    // Nada mudou com os erros.
    let lista = amb.ok("focus_task_list", json!({"status": "all"}));
    assert_eq!(titulos(&lista["pending"]), ["A"]);
    assert_eq!(lista["done"]["total"], 0);
}

// ---- Módulo nativo ----

#[tokio::test]
async fn modulo_responde_json_minificado_e_avisa_o_app() {
    let amb = Ambiente::novo();
    let alca = AlcaSticky::nova();
    let recebidos: Arc<Mutex<Vec<AvisoSticky>>> = Arc::default();
    let copia = Arc::clone(&recebidos);
    alca.definir_ouvinte(Arc::new(move |aviso| copia.lock().unwrap().push(aviso)));
    let fabrica = FabricaSticky {
        alca: Arc::clone(&alca),
    };
    assert_eq!(fabrica.modulo(), MODULO);
    let modulo = fabrica.abrir(&amb.contexto_modulo()).unwrap();
    assert_eq!(modulo.tools().len(), 5);

    let resultado = modulo
        .chamar("sticky_create", json!({"text": "Lembrete"}))
        .await;
    assert!(!resultado["isError"].as_bool().unwrap_or(false));
    let texto = texto_do_resultado(&resultado);
    assert!(!texto.contains('\n') && !texto.contains(": "), "{texto}");
    assert_eq!(
        serde_json::from_str::<Value>(&texto).unwrap()["id"],
        "Lembrete"
    );

    modulo
        .chamar("focus_task_create", json!({"title": "Tarefa"}))
        .await;
    modulo.chamar("focus_task_list", json!({})).await;
    modulo.chamar("sticky_list", json!({})).await;

    let avisos = recebidos.lock().unwrap().clone();
    assert_eq!(avisos.len(), 2, "só as tools que gravam avisam");
    assert!(matches!(&avisos[0], AvisoSticky::Nota(n) if n.id == "Lembrete"));
    assert!(matches!(&avisos[1], AvisoSticky::Foco(e) if e.fila.pendentes[0].titulo == "Tarefa"));

    let erro = modulo
        .chamar(
            "focus_task_update",
            json!({"index": 3, "action": "complete"}),
        )
        .await;
    assert!(erro["isError"].as_bool().unwrap());
    assert!(texto_do_resultado(&erro).starts_with("Error: "));
    assert_eq!(recebidos.lock().unwrap().len(), 2, "erro não avisa");
}
