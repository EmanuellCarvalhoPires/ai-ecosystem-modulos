//! As tools do AI Ecosystem dentro da busca com IA: `search`, `find`, `get_section` e
//! `tools_run`, executadas pelo mesmo porteiro do servidor MCP do app.
//!
//! Regra de aprovação do `tools_run`: só roda sozinho o que é comprovadamente leitura (API com
//! método GET, ou tool sem método HTTP classificada como `leitura`). POST, PUT, PATCH, DELETE,
//! scripts, escritas e tudo o que não der para classificar pausam a busca até a pessoa aprovar
//! aquela chamada, com os argumentos exatos na tela.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::credenciais::eh_sensivel;

/// O que o app sabe sobre uma tool do catálogo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoTool {
    /// `tool`, `api`, `script` ou `template`.
    pub kind: String,
    /// `leitura`, `cofre` ou `externo`.
    pub efeito: String,
    /// Método HTTP, nas tools de API.
    pub metodo: Option<String>,
}

/// Uma chamada que espera a decisão da pessoa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PedidoTool {
    pub tool: String,
    /// Método HTTP ou, sem ele, o efeito (`POST`, `escrita no cofre`...).
    pub operacao: String,
    /// Argumentos exatos que serão enviados, em JSON legível.
    pub argumentos: String,
    pub alerta: Option<String>,
}

/// O app por trás das tools.
pub trait Ecossistema: Send + Sync {
    /// Dados da tool no catálogo; `None` quando ela não existe.
    fn info(&self, id: &str) -> Option<InfoTool>;
    /// Executa `search`, `find`, `get_section` ou `tools_run` e devolve o texto do resultado.
    fn chamar(&self, nome: &str, args: &Value) -> Result<String, String>;
    /// Mostra o pedido à pessoa e espera a decisão (parar a busca vale como recusa).
    fn aprovar(&self, pedido: &PedidoTool) -> bool;
    /// AIE-81: a tool pediu o cofre de segredos e ele está travado. Mostra à pessoa o campo da
    /// senha e espera: `true` quando o cofre foi liberado (a tool pausada é refeita); `false`
    /// quando ela cancelou ou parou a busca. A senha nunca passa por aqui: quem libera é o app.
    fn pedir_desbloqueio(&self, _tool: &str) -> bool {
        false
    }
}

/// O erro de uma tool diz que o cofre de segredos está travado? (código `vault_locked` das tools
/// do módulo e a mensagem do porteiro quando o módulo nem abriu.)
pub fn erro_de_cofre_travado(erro: &str) -> bool {
    let minusculo = erro.to_lowercase();
    minusculo.contains("vault_locked")
        || minusculo.contains("segredos do environment keys estão travados")
        || minusculo.contains("cofre de segredos está travado")
}

/// Método HTTP efetivo de uma chamada (o `http_request` leva o método nos argumentos).
fn metodo_de(id: &str, info: &InfoTool, args: &Value) -> Option<String> {
    if id == "http_request" {
        let metodo = args.get("method").and_then(Value::as_str).unwrap_or("GET");
        return Some(metodo.trim().to_uppercase());
    }
    info.metodo.as_deref().map(|m| m.trim().to_uppercase())
}

/// A chamada só lê? Na dúvida, não.
pub fn somente_leitura(id: &str, info: &InfoTool, args: &Value) -> bool {
    if let Some(metodo) = metodo_de(id, info, args) {
        return metodo == "GET";
    }
    // API sem método conhecido e script (executa código) sempre pedem aprovação.
    info.kind != "api" && info.kind != "script" && info.efeito == "leitura"
}

/// A chamada leva dados para fora do computador?
pub fn eh_externa(id: &str, info: &InfoTool) -> bool {
    id == "http_request" || info.kind == "api" || info.efeito == "externo"
}

/// Rótulo da operação mostrado no pedido de aprovação.
pub fn operacao(id: &str, info: &InfoTool, args: &Value) -> String {
    metodo_de(id, info, args).unwrap_or_else(|| match info.efeito.as_str() {
        "cofre" => "Escrita no cofre".to_string(),
        "externo" => "Ação externa".to_string(),
        "leitura" if info.kind == "script" => "Executar script".to_string(),
        _ => "Ação sem classificação".to_string(),
    })
}

/// Chaves cujo texto é sempre tratado como caminho.
const CHAVES_DE_CAMINHO: &[&str] = &[
    "file",
    "folder",
    "path",
    "arquivo",
    "pasta",
    "caminho",
    "note",
    "nota",
    "repo",
    "cwd",
    "root",
    "source",
    "destination",
    // AIE-92: anexos do rascunho de e-mail (create_email_draft).
    "anexos",
];

fn parece_absoluto(texto: &str) -> bool {
    let mut letras = texto.chars();
    let unidade = matches!(
        (letras.next(), letras.next(), letras.next()),
        (Some(a), Some(':'), Some('\\' | '/')) if a.is_ascii_alphabetic()
    );
    unidade || texto.starts_with("\\\\")
}

/// Onde a busca pode ler no escopo marcado no chat.
pub struct Alcance<'a> {
    pub cofre: Option<&'a Path>,
    pub raizes: &'a [PathBuf],
    /// Escopos "computador": qualquer caminho local.
    pub livre: bool,
}

impl Alcance<'_> {
    fn dentro(&self, caminho: &Path) -> bool {
        let normal = |p: &Path| p.display().to_string().replace('/', "\\").to_lowercase();
        let alvo = normal(caminho);
        self.cofre
            .into_iter()
            .chain(self.raizes.iter().map(PathBuf::as_path))
            .any(|raiz| {
                let raiz = normal(raiz);
                let raiz = raiz.trim_end_matches('\\');
                alvo == raiz || alvo.starts_with(&format!("{raiz}\\"))
            })
    }

    /// Confere todo texto dos argumentos que seja caminho: credenciais nunca; fora do escopo,
    /// só nos escopos do computador.
    pub fn conferir(&self, args: &Value) -> Result<(), String> {
        self.conferir_valor(None, args)
    }

    fn conferir_valor(&self, chave: Option<&str>, valor: &Value) -> Result<(), String> {
        match valor {
            Value::Object(mapa) => mapa
                .iter()
                .try_for_each(|(k, v)| self.conferir_valor(Some(k), v)),
            Value::Array(itens) => itens.iter().try_for_each(|v| self.conferir_valor(chave, v)),
            Value::String(texto) => {
                let texto = texto.trim();
                let absoluto = parece_absoluto(texto);
                let de_caminho = chave.is_some_and(|c| CHAVES_DE_CAMINHO.contains(&c));
                if !absoluto && !de_caminho {
                    return Ok(());
                }
                let caminho = PathBuf::from(texto.replace('/', "\\"));
                if eh_sensivel(&caminho) {
                    return Err("arquivos de credenciais (.env, chaves, .ssh, cofre de segredos) ficam fora da busca.".to_string());
                }
                if !self.livre {
                    let sobe = caminho
                        .components()
                        .any(|c| matches!(c, Component::ParentDir));
                    if sobe || (absoluto && !self.dentro(&caminho)) {
                        return Err("esse caminho está fora do escopo marcado no chat.".to_string());
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use serde_json::json;

    fn info(kind: &str, efeito: &str, metodo: Option<&str>) -> InfoTool {
        InfoTool {
            kind: kind.to_string(),
            efeito: efeito.to_string(),
            metodo: metodo.map(str::to_string),
        }
    }

    #[test]
    fn so_get_e_leitura_rodam_sem_aprovacao() {
        let nada = json!({});
        assert!(somente_leitura(
            "jira_get",
            &info("api", "externo", Some("get")),
            &nada
        ));
        for metodo in ["POST", "PUT", "PATCH", "DELETE", "HEAD"] {
            // Mesmo que o catálogo diga que só lê: o método manda.
            assert!(
                !somente_leitura("x", &info("api", "leitura", Some(metodo)), &nada),
                "{metodo}"
            );
        }
        assert!(!somente_leitura("x", &info("api", "leitura", None), &nada));
        assert!(somente_leitura(
            "git_log",
            &info("tool", "leitura", None),
            &nada
        ));
        for (kind, efeito) in [
            ("tool", "cofre"),
            ("tool", "externo"),
            ("tool", ""),
            ("script", "leitura"),
        ] {
            assert!(
                !somente_leitura("x", &info(kind, efeito, None), &nada),
                "{kind} {efeito}"
            );
        }
        let http = info("tool", "externo", None);
        assert!(somente_leitura("http_request", &http, &nada));
        assert!(!somente_leitura(
            "http_request",
            &http,
            &json!({"method": "delete"})
        ));
        assert_eq!(
            operacao("http_request", &http, &json!({"method": "delete"})),
            "DELETE"
        );
    }

    #[test]
    fn reconhece_o_erro_de_cofre_travado() {
        for travado in [
            r#"{"ok":false,"error":{"code":"vault_locked","message":"x"}}"#,
            "O cofre de segredos está travado. Destrave o app para executar tools de API.",
            "Os segredos do Environment Keys estão travados. Libere os segredos no app para usar credenciais do plugin.",
        ] {
            assert!(erro_de_cofre_travado(travado), "{travado}");
        }
        for outro in [
            "HTTP 401: token inválido",
            "Erro: a tool não existe.",
            "O Obsidian está fechado.",
        ] {
            assert!(!erro_de_cofre_travado(outro), "{outro}");
        }
    }

    #[test]
    fn caminhos_respeitam_credenciais_e_escopo() {
        let raizes = [PathBuf::from("C:\\proj")];
        let fechado = Alcance {
            cofre: Some(Path::new("C:\\cofre")),
            raizes: &raizes,
            livre: false,
        };
        assert!(fechado
            .conferir(&json!({"file": "Notas/a.md", "terms": "x"}))
            .is_ok());
        assert!(fechado.conferir(&json!({"folder": "C:/proj/src"})).is_ok());
        for ruim in [
            json!({"folder": "C:\\Windows"}),
            json!({"file": "..\\fora.txt"}),
            json!({"file": ".env"}),
            json!({"id": "git_log", "args": {"repo": "D:\\outro"}}),
            json!({"calls": [{"args": {"qualquer": "C:\\cofreX\\a.md"}}]}),
        ] {
            assert!(fechado.conferir(&ruim).is_err(), "{ruim}");
        }
        let livre = Alcance {
            cofre: None,
            raizes: &[],
            livre: true,
        };
        assert!(livre.conferir(&json!({"folder": "D:\\x"})).is_ok());
        assert!(livre
            .conferir(&json!({"file": "C:\\u\\.ssh\\id_rsa"}))
            .is_err());
    }

    #[test]
    fn create_email_draft_confere_anexos_credenciais_e_escopo() {
        let raizes = [PathBuf::from("C:\\proj")];
        let fechado = Alcance {
            cofre: Some(Path::new("C:\\cofre")),
            raizes: &raizes,
            livre: false,
        };
        let chamada = |anexos: Value| json!({"id": "create_email_draft", "args": {"assunto": "x", "corpo": "y", "anexos": anexos}});
        assert!(fechado
            .conferir(&chamada(json!(["C:\\cofre\\ficha.7z", "C:\\proj\\a.pdf"])))
            .is_ok());
        for ruim in [
            json!(["C:\\cofre\\.env"]),
            json!("C:\\proj\\chave.pem"),
            json!(["D:\\fora\\a.pdf"]),
            json!(["..\\fora.7z"]),
            json!(["relativo\\.ssh\\id_rsa"]),
        ] {
            assert!(fechado.conferir(&chamada(ruim.clone())).is_err(), "{ruim}");
        }
    }

    #[test]
    fn fill_document_respeita_credenciais_e_escopo_em_source_e_destination() {
        let raizes = [PathBuf::from("C:\\proj")];
        let fechado = Alcance {
            cofre: Some(Path::new("C:\\cofre")),
            raizes: &raizes,
            livre: false,
        };

        assert!(fechado
            .conferir(&json!({
                "id": "fill_document",
                "args": {
                    "source": "C:\\proj\\modelo.html",
                    "destination": "C:\\cofre\\saida.7z"
                }
            }))
            .is_ok());

        for bloqueado in [
            json!({
                "id": "fill_document",
                "args": { "source": ".env", "destination": "C:\\cofre\\saida.7z" }
            }),
            json!({
                "id": "fill_document",
                "args": { "source": "C:\\proj\\.env", "destination": "C:\\cofre" }
            }),
            json!({
                "id": "fill_document",
                "args": { "source": "D:\\fora\\modelo.md", "destination": "C:\\cofre\\saida.7z" }
            }),
            json!({
                "id": "fill_document",
                "args": { "source": "..\\fora.md", "destination": "C:\\cofre" }
            }),
            json!({
                "id": "fill_document",
                "args": { "source": "C:\\proj\\modelo.md", "destination": "C:\\Windows\\saida.7z" }
            }),
            json!({
                "id": "fill_document",
                "args": { "content": "<p>ok</p>", "source_format": "html", "destination": "..\\fora.7z" }
            }),
        ] {
            assert!(fechado.conferir(&bloqueado).is_err(), "{bloqueado}");
        }

        let livre = Alcance {
            cofre: None,
            raizes: &[],
            livre: true,
        };
        assert!(livre
            .conferir(&json!({
                "id": "fill_document",
                "args": { "source": "C:\\proj\\.env", "destination": "D:\\saida.7z" }
            }))
            .is_err());
    }
}
