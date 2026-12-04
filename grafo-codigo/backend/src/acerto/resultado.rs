//! Reconhece uma chamada da `code_search` num transcript e lê o que ela devolveu (o texto
//! compacto da resposta ou, se o agente guardou, o conteúdo estruturado).

use std::sync::LazyLock;

use ai_ecosystem_logs::ferramentas_sessao::ChamadaFerramenta;
use regex::Regex;
use serde_json::Value;

static RE_REPOSITORIO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^Repositório:\s*(.+?)(?:\s+\(achado por .*\))?\s*$").expect("regex valida")
});
static RE_ITEM_EDITAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\s*\d+\.\s+(?:\[[^\]]+\]\s+)?(.+?)(?:\s+L\d+(?:-\d+)?(?:,\s*L\d+(?:-\d+)?)*)?(?:\s+—\s+.*)?\s*$",
    )
    .expect("regex valida")
});
static RE_ITEM_LISTA: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*-\s+(?:\[[^\]]+\]\s+)?(.+?)(?:\s+—\s+.*)?\s*$").expect("regex valida")
});
static RE_DUVIDOSOS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Duvidosos \(\d+\):\s*(.*)$").expect("regex valida"));
static RE_AVISO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*-\s+([a-z_]+):").expect("regex valida"));

/// O que uma chamada da `code_search` devolveu, por grupo, com os caminhos como a tool os deu
/// (relativos à raiz do repositório).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResultadoBusca {
    /// Raiz do repositório, como a primeira linha da resposta a escreveu.
    pub repositorio: Option<String>,
    pub editar: Vec<String>,
    pub duvidosos: Vec<String>,
    pub testes: Vec<String>,
    pub referencia: Vec<String>,
    /// Códigos dos avisos (`no_terms`, `stale_graph`...).
    pub avisos: Vec<String>,
}

impl ResultadoBusca {
    /// A resposta tinha algo de uma resposta da `code_search`.
    fn reconhecida(&self) -> bool {
        self.repositorio.is_some()
            || !self.editar.is_empty()
            || !self.duvidosos.is_empty()
            || !self.testes.is_empty()
            || !self.referencia.is_empty()
    }
}

fn termina_com(nome: &str, fim: &str) -> bool {
    nome.to_lowercase().ends_with(fim)
}

/// Argumentos da `code_search` se a chamada é dela (direta, por `tools_run` ou pelo
/// `call_mcp_tool` do Antigravity); `None` nas outras ferramentas e nos lotes de `tools_run`.
pub fn argumentos_da_busca(chamada: &ChamadaFerramenta) -> Option<Value> {
    let entrada = &chamada.entrada;
    let texto = |v: &Value, chave: &str| -> Option<String> {
        v.get(chave).and_then(Value::as_str).map(str::to_string)
    };
    if termina_com(&chamada.nome, "code_search") {
        return Some(entrada.clone());
    }
    if termina_com(&chamada.nome, "tools_run") {
        return (texto(entrada, "id").as_deref() == Some("code_search"))
            .then(|| entrada.get("args").cloned().unwrap_or(Value::Null));
    }
    if chamada.nome == "call_mcp_tool" {
        let ferramenta = texto(entrada, "ToolName")?;
        let argumentos = entrada.get("Arguments").cloned().unwrap_or(Value::Null);
        if termina_com(&ferramenta, "code_search") {
            return Some(argumentos);
        }
        if termina_com(&ferramenta, "tools_run")
            && texto(&argumentos, "id").as_deref() == Some("code_search")
        {
            return Some(argumentos.get("args").cloned().unwrap_or(Value::Null));
        }
    }
    None
}

fn lista_de_caminhos(valor: Option<&Value>, chave: Option<&str>) -> Vec<String> {
    valor
        .and_then(Value::as_array)
        .map(|itens| {
            itens
                .iter()
                .filter_map(|item| match chave {
                    Some(chave) => item.get(chave).and_then(Value::as_str),
                    None => item.as_str(),
                })
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn repositorio_da_linha(texto: &str) -> Option<String> {
    RE_REPOSITORIO
        .captures(texto)
        .map(|c| c[1].trim().to_string())
        .filter(|r| !r.is_empty())
}

/// Lê o `structuredContent` (`edit`, `doubtful`, `tests`, `reference`, `warnings`) quando o
/// resultado guardado é esse JSON.
fn ler_estruturado(texto: &str) -> Option<ResultadoBusca> {
    let valor: Value = serde_json::from_str(texto.trim()).ok()?;
    let editar = valor.get("edit")?;
    let repositorio = valor
        .get("repository")
        .and_then(Value::as_str)
        .and_then(|r| repositorio_da_linha(r).or_else(|| Some(r.trim().to_string())))
        .filter(|r| !r.is_empty());
    Some(ResultadoBusca {
        repositorio,
        editar: lista_de_caminhos(Some(editar), Some("path")),
        duvidosos: lista_de_caminhos(valor.get("doubtful"), None),
        testes: lista_de_caminhos(valor.get("tests"), Some("path")),
        referencia: lista_de_caminhos(valor.get("reference"), Some("path")),
        avisos: lista_de_caminhos(valor.get("warnings"), Some("code")),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Grupo {
    Nenhum,
    Editar,
    Teste,
    Referencia,
    Avisos,
    /// Speckit, Projeto e o que mais a resposta trouxer: não tem arquivos de código.
    Outro,
}

/// Lê a resposta da `code_search`. `None` quando o texto não é uma resposta dela (erro da tool,
/// texto de outra ferramenta, resultado cortado pelo agente).
pub fn ler_resultado(texto: &str) -> Option<ResultadoBusca> {
    if let Some(estruturado) = ler_estruturado(texto) {
        return Some(estruturado);
    }
    let mut resultado = ResultadoBusca {
        repositorio: repositorio_da_linha(texto),
        ..ResultadoBusca::default()
    };
    let mut grupo = Grupo::Nenhum;
    for linha in texto.lines() {
        let linha = linha.trim_end_matches('\r');
        if linha.starts_with("Editar (") {
            grupo = Grupo::Editar;
        } else if let Some(captura) = RE_DUVIDOSOS.captures(linha) {
            grupo = Grupo::Outro;
            resultado.duvidosos.extend(
                captura[1]
                    .split(", ")
                    .map(str::trim)
                    .filter(|c| !c.is_empty())
                    .map(str::to_string),
            );
        } else if linha.starts_with("Teste (") {
            grupo = Grupo::Teste;
        } else if linha.starts_with("Ler como referência (") {
            grupo = Grupo::Referencia;
        } else if linha.starts_with("Avisos:") {
            grupo = Grupo::Avisos;
        } else if linha.starts_with("Speckit (") || linha.starts_with("Projeto:") {
            grupo = Grupo::Outro;
        } else {
            match grupo {
                Grupo::Editar => match RE_ITEM_EDITAR.captures(linha) {
                    Some(c) => resultado.editar.push(c[1].trim().to_string()),
                    None => grupo = Grupo::Nenhum,
                },
                Grupo::Teste | Grupo::Referencia => match RE_ITEM_LISTA.captures(linha) {
                    Some(c) => {
                        let caminho = c[1].trim().to_string();
                        if grupo == Grupo::Teste {
                            resultado.testes.push(caminho);
                        } else {
                            resultado.referencia.push(caminho);
                        }
                    }
                    None => grupo = Grupo::Nenhum,
                },
                Grupo::Avisos => match RE_AVISO.captures(linha) {
                    Some(c) => resultado.avisos.push(c[1].to_string()),
                    None => grupo = Grupo::Nenhum,
                },
                Grupo::Nenhum | Grupo::Outro => {}
            }
        }
    }
    resultado.reconhecida().then_some(resultado)
}

#[cfg(test)]
mod testes {
    use super::*;
    use serde_json::json;

    fn chamada(nome: &str, entrada: Value) -> ChamadaFerramenta {
        ChamadaFerramenta {
            ordem: 0,
            momento: None,
            nome: nome.to_string(),
            entrada,
            resultado: None,
            erro: false,
            subagente: None,
        }
    }

    const RESPOSTA: &str = "Repositório: C:\\Users\\T\\app (achado por .graphify)\nProjeto: App (vínculo .graphify)\nAvisos:\n- no_terms: envie termos\n- stale_graph: grafo velho\nEditar (3; os 8 primeiros são os mais prováveis):\n1. [alta] ui/src/casca/Barra Modulos.tsx L12-48, L70 — termos: barra (no nome), ordem\n2. [média] crates/core/src/config.rs L210 — termos: ordem\n3. [baixa] src/solto.ts\nDuvidosos (2): a/b.ts, c/d.ts\nTeste (1):\n- [média] ui/src/casca/ordemModulos.test.ts — termos: ordem\nLer como referência (2):\n- crates/core/src/servico.rs — liga ao 2º do editar (calls 3)\n- ui/src/App.tsx — liga ao 1º do editar\nSpeckit (1; contexto, não é lista de arquivos):\n- 002 Casca · Plano · Estrutura — resumo\n  citado no Speckit: crates/x/src/lib.rs\n";

    #[test]
    fn le_todos_os_grupos_do_texto_compacto() {
        let r = ler_resultado(RESPOSTA).unwrap();
        assert_eq!(r.repositorio.as_deref(), Some("C:\\Users\\T\\app"));
        assert_eq!(
            r.editar,
            [
                "ui/src/casca/Barra Modulos.tsx",
                "crates/core/src/config.rs",
                "src/solto.ts"
            ]
        );
        assert_eq!(r.duvidosos, ["a/b.ts", "c/d.ts"]);
        assert_eq!(r.testes, ["ui/src/casca/ordemModulos.test.ts"]);
        assert_eq!(
            r.referencia,
            ["crates/core/src/servico.rs", "ui/src/App.tsx"]
        );
        assert_eq!(r.avisos, ["no_terms", "stale_graph"]);
    }

    #[test]
    fn le_o_detalhe_minimo_e_o_cabecalho_sem_achado_por() {
        let texto = "Repositório: C:\\r\nEditar (2):\n1. a/b.rs\n2. c.rs\n";
        let r = ler_resultado(texto).unwrap();
        assert_eq!(r.repositorio.as_deref(), Some("C:\\r"));
        assert_eq!(r.editar, ["a/b.rs", "c.rs"]);
    }

    #[test]
    fn antigravity_trazia_o_texto_depois_de_linhas_de_tempo_ja_removidas_e_erro_nao_e_resposta() {
        assert!(ler_resultado("Error: informe `request`").is_none());
        assert!(ler_resultado("").is_none());
        // Só o cabeçalho (nada casou) ainda é uma resposta.
        let r = ler_resultado("Repositório: C:\\r\nAvisos:\n- no_match: nada casou\n").unwrap();
        assert!(r.editar.is_empty());
        assert_eq!(r.avisos, ["no_match"]);
    }

    #[test]
    fn le_o_conteudo_estruturado_quando_e_o_que_o_agente_guardou() {
        let json = json!({
            "repository": "Repositório: C:\\r (achado por x)",
            "warnings": [{"code": "no_terms", "message": "m"}],
            "edit": [{"path": "a.rs", "most_probable": true}, {"path": "b.rs"}],
            "doubtful": ["c.rs"],
            "tests": [{"path": "t.rs", "confidence": "alta", "terms": []}],
            "reference": [{"path": "r.rs", "reason": "x"}],
        })
        .to_string();
        let r = ler_resultado(&json).unwrap();
        assert_eq!(r.repositorio.as_deref(), Some("C:\\r"));
        assert_eq!(r.editar, ["a.rs", "b.rs"]);
        assert_eq!(r.duvidosos, ["c.rs"]);
        assert_eq!(r.testes, ["t.rs"]);
        assert_eq!(r.referencia, ["r.rs"]);
        assert_eq!(r.avisos, ["no_terms"]);
    }

    #[test]
    fn reconhece_a_chamada_direta_por_tools_run_e_pelo_antigravity() {
        let args = json!({"request": "x", "terms": ["a"]});
        let direta = chamada("mcp__AI-Ecosystem__code_search", args.clone());
        assert_eq!(argumentos_da_busca(&direta), Some(args.clone()));
        let por_tools_run = chamada(
            "mcp__AI-Ecosystem__tools_run",
            json!({"id": "code_search", "args": args}),
        );
        assert_eq!(argumentos_da_busca(&por_tools_run), Some(args.clone()));
        let antigravity = chamada(
            "call_mcp_tool",
            json!({"ServerName": "s", "ToolName": "code_search", "Arguments": args}),
        );
        assert_eq!(argumentos_da_busca(&antigravity), Some(args.clone()));
        let antigravity_run = chamada(
            "call_mcp_tool",
            json!({"ToolName": "tools_run", "Arguments": {"id": "code_search", "args": args}}),
        );
        assert_eq!(argumentos_da_busca(&antigravity_run), Some(args.clone()));
        let nome_do_antigravity = chamada("mcp_env_code_search", args.clone());
        assert!(argumentos_da_busca(&nome_do_antigravity).is_some());
        // Outras ferramentas e lotes não valem.
        assert!(argumentos_da_busca(&chamada("Edit", json!({"file_path": "a"}))).is_none());
        assert!(argumentos_da_busca(&chamada(
            "mcp__AI-Ecosystem__tools_run",
            json!({"id": "code_impact", "args": {}})
        ))
        .is_none());
        assert!(argumentos_da_busca(&chamada(
            "mcp__AI-Ecosystem__tools_run",
            json!({"calls": [{"id": "code_search"}]})
        ))
        .is_none());
    }
}
