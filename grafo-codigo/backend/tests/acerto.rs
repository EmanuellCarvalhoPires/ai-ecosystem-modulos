//! Relatório de acerto da `code_search` (AIE-225), de ponta a ponta: sessões de exemplo do Claude
//! Code (com subagente) e do Antigravity numa pasta pessoal de teste, o banco do Inspector com o
//! tempo das chamadas e a tool `code_search_report` pelo módulo nativo. Só leitura: nenhuma
//! sessão muda.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ai_ecosystem_codigo::acerto::{gerar, Agrupamento, Desfecho, FontesSessoes, OpcoesRelatorio};
use ai_ecosystem_codigo::modulo::ModuloCodigo;
use ai_ecosystem_core::compartilhado::ServicosCompartilhados;
use ai_ecosystem_core::contrato::texto_do_resultado;
use ai_ecosystem_core::nativos::{ContextoModulo, ModuloNativo};
use ai_ecosystem_core::uso::{BancoUso, Chamada};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use tempfile::TempDir;

const ID_ANTIGRAVITY: &str = "11111111-2222-3333-4444-555555555555";

fn linha(v: Value) -> String {
    format!("{v}\n")
}

fn resposta(repo: &str, editar: &[&str]) -> String {
    let itens: String = editar
        .iter()
        .enumerate()
        .map(|(i, c)| format!("{}. [alta] {c} L1-9 — termos: ordem\n", i + 1))
        .collect();
    format!(
        "Repositório: {repo} (achado por Pastas de Projeto)\nEditar ({}):\n{itens}Duvidosos (1): x/y.ts\n",
        editar.len()
    )
}

fn busca(id: &str, hora: &str, pedido: &str) -> String {
    linha(
        json!({"type":"assistant","timestamp":hora,"message":{"content":[
        {"type":"tool_use","id":id,"name":"mcp__AI-Ecosystem__code_search",
         "input":{"request":pedido,"terms":["ordem","modulos"]}}]}}),
    )
}

fn resultado(id: &str, hora: &str, texto: &str) -> String {
    linha(json!({"type":"user","timestamp":hora,"message":{"content":[
        {"type":"tool_result","tool_use_id":id,"content":[{"type":"text","text":texto}]}]}}))
}

fn acao(id: &str, hora: &str, nome: &str, caminho: &str) -> String {
    linha(
        json!({"type":"assistant","timestamp":hora,"message":{"content":[
        {"type":"tool_use","id":id,"name":nome,"input":{"file_path":caminho}}]}}),
    )
}

struct Ambiente {
    _dir: TempDir,
    pessoal: PathBuf,
    dados: PathBuf,
    transcripts: Vec<PathBuf>,
}

fn ambiente() -> Ambiente {
    let dir = TempDir::new().unwrap();
    let pessoal = dir.path().join("pessoal");
    let dados = dir.path().join("dados");
    fs::create_dir_all(&dados).unwrap();

    // Claude Code: sessão `s1` com uma busca que acertou e um subagente cuja busca errou.
    let projeto = pessoal.join(".claude").join("projects").join("p");
    let subagentes = projeto.join("s1").join("subagents");
    fs::create_dir_all(&subagentes).unwrap();
    let principal = projeto.join("s1.jsonl");
    fs::write(
        &principal,
        [
            linha(
                json!({"type":"user","cwd":"C:\\app","timestamp":"2026-12-01T09:59:00Z",
                "message":{"role":"user","content":"ajusta a ordem dos módulos"}}),
            ),
            busca("b1", "2026-12-01T10:00:00Z", "ordem dos módulos da barra"),
            resultado(
                "b1",
                "2026-12-01T10:00:01Z",
                &resposta("C:\\app", &["ui/src/a.tsx", "crates/x/src/b.rs"]),
            ),
            acao(
                "r1",
                "2026-12-01T10:01:00Z",
                "Read",
                "C:\\app\\crates\\x\\src\\b.rs",
            ),
            acao("e1", "2026-12-01T10:02:00Z", "Edit", "c:/APP/ui/src/a.tsx"),
            acao(
                "e2",
                "2026-12-01T10:03:00Z",
                "Write",
                "C:\\app\\ui\\src\\z.tsx",
            ),
            // fora do repositório e fora do código: não entram
            acao("e3", "2026-12-01T10:04:00Z", "Edit", "C:\\Cofre\\nota.md"),
        ]
        .concat(),
    )
    .unwrap();
    let subagente = subagentes.join("agent-x1.jsonl");
    fs::write(
        &subagente,
        [
            busca("b2", "2026-12-01T11:00:00Z", "outra coisa"),
            resultado(
                "b2",
                "2026-12-01T11:00:01Z",
                &resposta("C:\\app", &["ui/src/w.tsx"]),
            ),
            acao(
                "e4",
                "2026-12-01T11:05:00Z",
                "Edit",
                "C:\\app\\ui\\src\\outro.tsx",
            ),
        ]
        .concat(),
    )
    .unwrap();

    // Antigravity: uma busca seguida só da leitura do candidato, noutro repositório.
    let brain = pessoal
        .join(".gemini")
        .join("antigravity")
        .join("brain")
        .join(ID_ANTIGRAVITY)
        .join(".system_generated")
        .join("logs");
    fs::create_dir_all(&brain).unwrap();
    let antigravity = brain.join("transcript_full.jsonl");
    fs::write(
        &antigravity,
        [
            linha(json!({"type":"USER_INPUT","created_at":"2026-12-01T12:00:00Z","content":"faz"})),
            linha(json!({"type":"PLANNER_RESPONSE","created_at":"2026-12-01T12:00:01Z","tool_calls":[
                {"name":"call_mcp_tool","args":{"ServerName":"AI-Ecosystem","ToolName":"code_search",
                    "Arguments":{"request":"fila de foco","terms":["foco"]}}}]})),
            linha(json!({"type":"GENERIC","source":"MODEL","status":"DONE",
                "content":format!("Created At: 1\nCompleted At: 2\n{}", resposta("C:\\other", &["src/q.rs"]))})),
            linha(json!({"type":"PLANNER_RESPONSE","created_at":"2026-12-01T12:00:10Z","tool_calls":[
                {"name":"view_file","args":{"AbsolutePath":"C:\\other\\src\\q.rs"}}]})),
            linha(json!({"type":"GENERIC","source":"MODEL","status":"DONE",
                "content":"Created At: 1\nCompleted At: 2\nfn q() {}"})),
        ]
        .concat(),
    )
    .unwrap();

    // Inspector: tempo das duas buscas do Claude, e uma de outra sessão sem transcript.
    {
        let banco = BancoUso::abrir(&dados.join("uso.sqlite")).unwrap();
        let registrar = |sessao: &str, momento: &str, ms: u64| {
            banco
                .registrar(&Chamada {
                    momento: DateTime::parse_from_rfc3339(momento)
                        .unwrap()
                        .with_timezone(&Utc),
                    agente: Some("claude".into()),
                    sessao: Some(sessao.into()),
                    tool: "code_search".into(),
                    destino: "servico".into(),
                    duracao_ms: ms,
                    erro: None,
                    bytes_resposta: 100,
                })
                .unwrap();
        };
        registrar("s1", "2026-12-01T10:00:02Z", 10);
        registrar("s1", "2026-12-01T11:00:01Z", 30);
        registrar("zz", "2026-12-01T13:00:00Z", 5);
    }
    Ambiente {
        _dir: dir,
        pessoal,
        dados,
        transcripts: vec![principal, subagente, antigravity],
    }
}

fn fontes(amb: &Ambiente) -> FontesSessoes {
    FontesSessoes {
        pasta_claude: Some(amb.pessoal.join(".claude")),
        homes_antigravity: vec![amb.pessoal.join(".gemini").join("antigravity")],
        banco_uso: Some(amb.dados.join("uso.sqlite")),
    }
}

fn desde_2020() -> OpcoesRelatorio {
    OpcoesRelatorio {
        desde: Some("2020-01-01T00:00:00Z".parse().unwrap()),
        agrupar: Agrupamento::Dia,
        ..OpcoesRelatorio::default()
    }
}

fn conteudo(pastas: &[&Path]) -> Vec<Vec<u8>> {
    pastas.iter().map(|p| fs::read(p).unwrap()).collect()
}

#[test]
fn cruza_o_que_a_busca_sugeriu_com_o_que_o_agente_leu_e_editou() {
    let amb = ambiente();
    let antes = conteudo(
        &amb.transcripts
            .iter()
            .map(PathBuf::as_path)
            .collect::<Vec<_>>(),
    );

    let relatorio = gerar(&fontes(&amb), &desde_2020());

    let t = &relatorio.total;
    assert_eq!((t.chamadas, t.validas, t.avaliaveis), (3, 3, 2));
    assert_eq!((t.acertos, t.so_leitura, t.sem_acerto), (1, 1, 1));
    assert_eq!(t.taxa_de_acerto(), Some(0.5));
    // editados de código: a.tsx e z.tsx (principal) e outro.tsx (subagente); só a.tsx estava no editar
    assert_eq!((t.editados, t.candidatos_editados, t.candidatos), (3, 1, 3));
    assert_eq!(t.recall(), Some(1.0 / 3.0));
    assert_eq!(t.precisao(), Some(1.0 / 3.0));
    assert_eq!(t.taxa_de_seguimento(), Some(2.0 / 3.0));

    // por repositório (maiúsculas e barras do caminho valem igual) e por agente
    let repos: Vec<&str> = relatorio
        .por_repositorio
        .iter()
        .map(|(r, _)| r.as_str())
        .collect();
    assert_eq!(repos, ["C:\\app", "C:\\other"]);
    assert_eq!(relatorio.por_repositorio[0].1.chamadas, 2);
    assert_eq!(relatorio.por_agente.len(), 2);
    assert_eq!(relatorio.por_periodo.len(), 1);
    assert_eq!(relatorio.por_periodo[0].0, "2026-12-01");

    // a chamada do subagente é a única sem acerto, e o relatório diz o que o agente editou
    assert_eq!(relatorio.sem_acerto.len(), 1);
    let perdida = &relatorio.sem_acerto[0];
    assert_eq!(perdida.desfecho, Desfecho::SemAcerto);
    assert_eq!(perdida.subagente.as_deref(), Some("x1"));
    assert_eq!(perdida.editados_codigo, ["ui/src/outro.tsx"]);
    assert_eq!(perdida.faltaram, ["ui/src/outro.tsx"]);

    // tempo do Inspector: duas chamadas ligadas, a de outra sessão sobra
    assert!(relatorio.inspector.lido);
    assert_eq!(
        (
            relatorio.inspector.registradas,
            relatorio.inspector.casadas,
            relatorio.inspector.sem_sessao
        ),
        (3, 2, 1)
    );
    assert_eq!(perdida.duracao_ms, Some(30));

    let texto = relatorio.texto();
    assert!(texto.contains("Acerto do editar: 1 das 2"), "{texto}");
    assert!(texto.contains("Chamadas sem acerto (1;"), "{texto}");
    assert!(texto.contains("subagente x1"), "{texto}");

    // só leitura: os transcripts continuam como estavam
    let depois = conteudo(
        &amb.transcripts
            .iter()
            .map(PathBuf::as_path)
            .collect::<Vec<_>>(),
    );
    assert_eq!(antes, depois);
}

#[test]
fn filtros_de_agente_repositorio_e_periodo() {
    let amb = ambiente();
    let so_antigravity = gerar(
        &fontes(&amb),
        &OpcoesRelatorio {
            agente: Some("antigravity".into()),
            ..desde_2020()
        },
    );
    assert_eq!(so_antigravity.total.chamadas, 1);
    assert_eq!(so_antigravity.total.so_leitura, 1);
    assert_eq!(so_antigravity.total.avaliaveis, 0);
    assert_eq!(so_antigravity.total.taxa_de_acerto(), None);

    let so_app = gerar(
        &fontes(&amb),
        &OpcoesRelatorio {
            repositorio: Some("C:/APP".into()),
            ..desde_2020()
        },
    );
    assert_eq!(so_app.total.chamadas, 2);

    let depois = gerar(
        &fontes(&amb),
        &OpcoesRelatorio {
            desde: Some("2026-12-01T11:30:00Z".parse().unwrap()),
            ..desde_2020()
        },
    );
    assert_eq!(depois.total.chamadas, 1);
    assert_eq!(depois.por_agente[0].0, "antigravity");

    let antes_de_tudo = gerar(
        &fontes(&amb),
        &OpcoesRelatorio {
            ate: Some("2026-11-30T00:00:00Z".parse().unwrap()),
            ..desde_2020()
        },
    );
    assert_eq!(antes_de_tudo.total.chamadas, 0);
    assert!(antes_de_tudo
        .texto()
        .contains("Nenhuma chamada da code_search"));
}

#[test]
fn sem_sessoes_nem_banco_o_relatorio_sai_vazio_sem_erro() {
    let dir = TempDir::new().unwrap();
    let relatorio = gerar(
        &FontesSessoes {
            pasta_claude: Some(dir.path().join(".claude")),
            homes_antigravity: Vec::new(),
            banco_uso: Some(dir.path().join("uso.sqlite")),
        },
        &OpcoesRelatorio::default(),
    );
    assert_eq!(relatorio.total.chamadas, 0);
    assert!(!relatorio.inspector.lido);
    assert!(relatorio.texto().contains("Nenhuma chamada"));
    assert_eq!(
        gerar(&FontesSessoes::default(), &OpcoesRelatorio::default())
            .total
            .chamadas,
        0
    );
}

fn modulo(amb: &Ambiente) -> Arc<ModuloCodigo> {
    let ctx = ContextoModulo {
        pasta_cofre: amb.dados.clone(),
        pasta_dados: amb.dados.clone(),
        pastas_projeto: Vec::new(),
        limite_resposta: 50_000,
        chave: None,
        aprovacoes: None,
        espera_aprovacao: Duration::from_secs(1),
        servicos: ServicosCompartilhados::novo(),
    };
    ModuloCodigo::abrir_com_pessoal(&ctx, Arc::default(), Arc::default(), amb.pessoal.clone())
}

#[tokio::test]
async fn a_tool_code_search_report_devolve_texto_e_conteudo_estruturado() {
    let amb = ambiente();
    let modulo = modulo(&amb);
    let resposta = modulo
        .chamar(
            "code_search_report",
            json!({"since": "2020-01-01", "group_by": "day", "limit": 5}),
        )
        .await;
    assert!(
        !resposta["isError"].as_bool().unwrap_or(false),
        "{resposta}"
    );
    let texto = texto_do_resultado(&resposta);
    assert!(
        texto.contains("Relatório de acerto da code_search"),
        "{texto}"
    );
    let e = &resposta["structuredContent"];
    assert_eq!(e["total"]["calls"], 3);
    assert_eq!(e["total"]["hits"], 1);
    assert_eq!(e["total"]["hit_rate"], 0.5);
    assert_eq!(e["by_repository"].as_array().unwrap().len(), 2);
    assert_eq!(e["by_period"][0]["period"], "2026-12-01");
    assert_eq!(e["misses_total"], 1);
    assert_eq!(e["misses"][0]["edited"][0], "ui/src/outro.tsx");
    assert_eq!(e["inspector"]["matched"], 2);
    assert_eq!(e["period"]["group_by"], "day");

    let filtrado = modulo
        .chamar(
            "code_search_report",
            json!({"since": "2020-01-01", "agent": "antigravity", "repository": "other"}),
        )
        .await;
    assert_eq!(filtrado["structuredContent"]["total"]["calls"], 1);
}

#[tokio::test]
async fn a_tool_recusa_argumentos_invalidos_com_erro_claro() {
    let amb = ambiente();
    let modulo = modulo(&amb);
    for (args, trecho) in [
        (json!({"since": "ontem"}), "data inválida"),
        (json!({"group_by": "ano"}), "group_by"),
        (json!({"agent": "gemini"}), "agent"),
        (
            json!({"since": "2026-12-02", "until": "2026-12-01"}),
            "since",
        ),
    ] {
        let resposta = modulo.chamar("code_search_report", args).await;
        assert!(resposta["isError"].as_bool().unwrap_or(false), "{resposta}");
        assert!(texto_do_resultado(&resposta).contains(trecho));
    }
}
