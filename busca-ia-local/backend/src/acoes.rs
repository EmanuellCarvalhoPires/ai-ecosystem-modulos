//! Ações de escrita propostas pela IA: criar ou editar arquivo, apagar (sempre para a lixeira) e
//! executar comando. Salvaguardas:
//!
//! - A IA só **propõe**: a proposta fica guardada no app com um id e só roda pelo
//!   [`RegistroAcoes::tirar`] chamado pelo botão "Aprovar e executar" da interface, uma por vez.
//!   Não existe "aprovar tudo" e nada do texto lido (arquivo, página, ticket) aprova coisa alguma.
//! - O que roda é exatamente o que foi mostrado: a interface só manda o id; caminho, conteúdo e
//!   comando ficam guardados aqui desde a proposta.
//! - Arquivos de credenciais são recusados; caminhos com `..` também.
//! - Exclusão nunca é definitiva: dentro do cofre vai para `.trash` (como o Obsidian); fora dele,
//!   para a Lixeira do Windows.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ai_ecosystem_core::pastas;
use serde::Serialize;
use serde_json::Value;

use crate::credenciais::eh_sensivel;
use crate::processo::rodar;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TipoAcao {
    CriarArquivo,
    EditarArquivo,
    Apagar,
    ExecutarComando,
    /// AIE-72: abrir no programa padrão do Windows um executável, script ou documento com macros.
    AbrirPrograma,
}

/// Ação proposta, como a interface mostra.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AcaoProposta {
    pub id: String,
    pub tipo: TipoAcao,
    pub titulo: String,
    pub caminho: Option<String>,
    pub conteudo: Option<String>,
    pub conteudo_atual: Option<String>,
    pub comando: Option<String>,
    pub pasta: Option<String>,
    pub alerta: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResultadoAcao {
    pub ok: bool,
    pub mensagem: String,
    pub saida: Option<String>,
}

/// Tamanho máximo do conteúdo que uma ação grava.
const MAX_CONTEUDO: usize = 1_000_000;
/// Tempo limite de um comando aprovado.
const LIMITE_COMANDO: Duration = Duration::from_secs(120);

fn texto(valor: &Value, campo: &str) -> Option<String> {
    valor.get(campo).and_then(Value::as_str).map(str::to_string)
}

/// Resolve o caminho da ação: relativo vale dentro do cofre; absoluto vale como está.
pub fn resolver_caminho(caminho: &str, cofre: Option<&Path>) -> Result<PathBuf, String> {
    let limpo = caminho.trim().replace('/', "\\");
    if limpo.is_empty() {
        return Err("A ação não diz qual arquivo.".to_string());
    }
    let p = PathBuf::from(&limpo);
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("Caminhos com \"..\" não são aceitos.".to_string());
    }
    let absoluto = if p.is_absolute() {
        p
    } else {
        cofre
            .ok_or("Caminho relativo sem cofre aberto. Use um caminho completo.")?
            .join(p)
    };
    if eh_sensivel(&absoluto) {
        return Err("Arquivos de credenciais (.env, chaves, .ssh, cofre de segredos) ficam fora do alcance da IA.".to_string());
    }
    Ok(absoluto)
}

fn ler_atual(caminho: &Path) -> Option<String> {
    let meta = std::fs::metadata(caminho).ok()?;
    if !meta.is_file() || meta.len() > MAX_CONTEUDO as u64 {
        return None;
    }
    let bytes = std::fs::read(caminho).ok()?;
    String::from_utf8(bytes).ok()
}

/// Valida a ação vinda do modelo (JSON) e monta a proposta com o conteúdo exato.
pub fn de_json(
    valor: &Value,
    cofre: Option<&Path>,
    alerta: Option<String>,
) -> Result<AcaoProposta, String> {
    let tipo = texto(valor, "tipo").unwrap_or_default();
    let id = uuid::Uuid::new_v4().to_string();
    let base = AcaoProposta {
        id,
        tipo: TipoAcao::CriarArquivo,
        titulo: String::new(),
        caminho: None,
        conteudo: None,
        conteudo_atual: None,
        comando: None,
        pasta: None,
        alerta,
    };
    match tipo.as_str() {
        "criar_arquivo" | "editar_arquivo" => {
            let caminho = resolver_caminho(&texto(valor, "caminho").unwrap_or_default(), cofre)?;
            let conteudo = texto(valor, "conteudo").ok_or("A ação não traz o conteúdo.")?;
            if conteudo.len() > MAX_CONTEUDO {
                return Err("O conteúdo proposto passa de 1 MB.".to_string());
            }
            let existe = caminho.exists();
            let editar = tipo == "editar_arquivo";
            if editar && !existe {
                return Err(format!(
                    "{} não existe para ser editado.",
                    caminho.display()
                ));
            }
            if !editar && existe {
                return Err(format!(
                    "{} já existe; a IA precisa propor uma edição.",
                    caminho.display()
                ));
            }
            let conteudo_atual = if editar {
                Some(ler_atual(&caminho).ok_or("O arquivo atual não é texto ou passa de 1 MB.")?)
            } else {
                None
            };
            Ok(AcaoProposta {
                tipo: if editar {
                    TipoAcao::EditarArquivo
                } else {
                    TipoAcao::CriarArquivo
                },
                titulo: if editar {
                    "Editar arquivo".to_string()
                } else {
                    "Criar arquivo".to_string()
                },
                caminho: Some(caminho.display().to_string()),
                conteudo: Some(conteudo),
                conteudo_atual,
                ..base
            })
        }
        "apagar" => {
            let caminho = resolver_caminho(&texto(valor, "caminho").unwrap_or_default(), cofre)?;
            if !caminho.exists() {
                return Err(format!("{} não existe.", caminho.display()));
            }
            Ok(AcaoProposta {
                tipo: TipoAcao::Apagar,
                titulo: "Mandar para a lixeira".to_string(),
                caminho: Some(caminho.display().to_string()),
                ..base
            })
        }
        "executar_comando" => {
            let comando = texto(valor, "comando")
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty())
                .ok_or("A ação não traz o comando.")?;
            if comando.len() > 4000 {
                return Err("O comando passa de 4.000 caracteres.".to_string());
            }
            let pasta = texto(valor, "pasta")
                .filter(|p| !p.trim().is_empty())
                .map(|p| resolver_caminho(&p, cofre))
                .transpose()?
                .or_else(|| cofre.map(Path::to_path_buf));
            let aviso_comando = "O comando roda no Windows com as suas permissões.".to_string();
            Ok(AcaoProposta {
                tipo: TipoAcao::ExecutarComando,
                titulo: "Executar comando".to_string(),
                comando: Some(comando),
                pasta: pasta.map(|p| p.display().to_string()),
                alerta: Some(match base.alerta.clone() {
                    Some(a) => format!("{a} {aviso_comando}"),
                    None => aviso_comando,
                }),
                ..base
            })
        }
        outro => Err(format!("Tipo de ação desconhecido: {outro:?}.")),
    }
}

/// Proposta de abrir no programa padrão do Windows um arquivo que executa código (AIE-72). O
/// caminho é o exato que a pessoa aprova; nada abre antes disso.
pub fn abrir_programa(caminho: &Path, motivo: &str, alerta: Option<String>) -> AcaoProposta {
    AcaoProposta {
        id: uuid::Uuid::new_v4().to_string(),
        tipo: TipoAcao::AbrirPrograma,
        titulo: "Abrir no Windows".to_string(),
        caminho: Some(caminho.display().to_string()),
        conteudo: None,
        conteudo_atual: None,
        comando: None,
        pasta: None,
        alerta: Some(match alerta {
            Some(a) => format!("{motivo} {a}"),
            None => motivo.to_string(),
        }),
    }
}

/// Executa a ação aprovada.
pub fn executar(acao: &AcaoProposta, cofre: Option<&Path>) -> ResultadoAcao {
    match executar_interno(acao, cofre) {
        Ok((mensagem, saida)) => ResultadoAcao {
            ok: true,
            mensagem,
            saida,
        },
        Err(mensagem) => ResultadoAcao {
            ok: false,
            mensagem,
            saida: None,
        },
    }
}

fn executar_interno(
    acao: &AcaoProposta,
    cofre: Option<&Path>,
) -> Result<(String, Option<String>), String> {
    match acao.tipo {
        TipoAcao::CriarArquivo | TipoAcao::EditarArquivo => {
            let caminho = PathBuf::from(acao.caminho.as_deref().ok_or("Sem caminho.")?);
            if eh_sensivel(&caminho) {
                return Err("Arquivo de credenciais: recusado.".to_string());
            }
            let conteudo = acao.conteudo.as_deref().unwrap_or_default();
            if acao.tipo == TipoAcao::CriarArquivo && caminho.exists() {
                return Err(format!(
                    "{} passou a existir; nada foi gravado.",
                    caminho.display()
                ));
            }
            if acao.tipo == TipoAcao::EditarArquivo
                && ler_atual(&caminho).as_deref() != acao.conteudo_atual.as_deref()
            {
                return Err(
                    "O arquivo mudou depois da proposta; nada foi gravado. Peça de novo."
                        .to_string(),
                );
            }
            if let Some(pai) = caminho.parent() {
                std::fs::create_dir_all(pai).map_err(|e| e.to_string())?;
            }
            pastas::gravar_atomico(&caminho, conteudo.as_bytes()).map_err(|e| e.to_string())?;
            let verbo = if acao.tipo == TipoAcao::CriarArquivo {
                "criado"
            } else {
                "salvo"
            };
            Ok((format!("Arquivo {verbo}: {}", caminho.display()), None))
        }
        TipoAcao::Apagar => {
            let caminho = PathBuf::from(acao.caminho.as_deref().ok_or("Sem caminho.")?);
            if let Some(c) = cofre {
                if let Ok(relativo) = caminho.strip_prefix(c) {
                    let rel = relativo.to_string_lossy().replace('\\', "/");
                    let destino = ai_ecosystem_notas::arquivos::excluir_para_lixeira(c, &rel)
                        .map_err(|e| e.to_string())?;
                    return Ok((format!("Movido para a lixeira do cofre: {destino}"), None));
                }
            }
            crate::lixeira::mandar_para_lixeira(&caminho)?;
            Ok((
                format!("Movido para a Lixeira do Windows: {}", caminho.display()),
                None,
            ))
        }
        TipoAcao::AbrirPrograma => {
            let caminho = PathBuf::from(acao.caminho.as_deref().ok_or("Sem caminho.")?);
            if eh_sensivel(&caminho) {
                return Err("Arquivo de credenciais: recusado.".to_string());
            }
            if !caminho.exists() {
                return Err(format!(
                    "{} não existe mais; nada foi aberto.",
                    caminho.display()
                ));
            }
            crate::interface::abrir_no_programa_padrao(&caminho)?;
            Ok((format!("Aberto no Windows: {}", caminho.display()), None))
        }
        TipoAcao::ExecutarComando => {
            let comando = acao.comando.as_deref().ok_or("Sem comando.")?;
            let mut c = if cfg!(windows) {
                let mut c = Command::new("cmd");
                c.args(["/D", "/S", "/C", comando]);
                c
            } else {
                let mut c = Command::new("sh");
                c.args(["-c", comando]);
                c
            };
            if let Some(p) = &acao.pasta {
                c.current_dir(p);
            }
            let saida = rodar(&mut c, None, LIMITE_COMANDO, None)?;
            let mut texto = saida.stdout.clone();
            if !saida.stderr.trim().is_empty() {
                texto.push_str("\n[erros]\n");
                texto.push_str(&saida.stderr);
            }
            let texto = crate::cortar(texto.trim(), 8000);
            if saida.estourou_tempo {
                return Err(format!(
                    "O comando passou de {} s e foi encerrado.",
                    LIMITE_COMANDO.as_secs()
                ));
            }
            let codigo = saida.codigo.map(|c| c.to_string()).unwrap_or("?".into());
            if saida.sucesso() {
                Ok(("Comando executado.".to_string(), Some(texto)))
            } else {
                Ok((
                    format!("O comando terminou com o código {codigo}."),
                    Some(texto),
                ))
            }
        }
    }
}

/// Propostas esperando a decisão da pessoa (só em memória; somem em 1 hora).
#[derive(Default)]
pub struct RegistroAcoes {
    pendentes: Mutex<HashMap<String, (AcaoProposta, Instant)>>,
}

const VALIDADE: Duration = Duration::from_secs(60 * 60);

impl RegistroAcoes {
    pub fn registrar(&self, acao: AcaoProposta) {
        let mut g = self
            .pendentes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        g.retain(|_, (_, quando)| quando.elapsed() < VALIDADE);
        g.insert(acao.id.clone(), (acao, Instant::now()));
    }

    /// Tira a proposta do registro (aprovar ou recusar); cada uma só pode ser usada uma vez.
    pub fn tirar(&self, id: &str) -> Option<AcaoProposta> {
        let mut g = self
            .pendentes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (acao, quando) = g.remove(id)?;
        (quando.elapsed() < VALIDADE).then_some(acao)
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use serde_json::json;

    #[test]
    fn criar_e_editar_no_cofre() {
        let dir = tempfile::tempdir().unwrap();
        let cofre = dir.path();
        let a = de_json(
            &json!({"tipo": "criar_arquivo", "caminho": "Notas/nova.md", "conteudo": "# Oi"}),
            Some(cofre),
            None,
        )
        .unwrap();
        assert_eq!(a.tipo, TipoAcao::CriarArquivo);
        assert!(executar(&a, Some(cofre)).ok);
        assert_eq!(
            std::fs::read_to_string(cofre.join("Notas/nova.md")).unwrap(),
            "# Oi"
        );

        // Criar por cima de arquivo existente é recusado.
        assert!(de_json(
            &json!({"tipo": "criar_arquivo", "caminho": "Notas/nova.md", "conteudo": "x"}),
            Some(cofre),
            None
        )
        .is_err());

        let e = de_json(
            &json!({"tipo": "editar_arquivo", "caminho": "Notas/nova.md", "conteudo": "# Tchau"}),
            Some(cofre),
            None,
        )
        .unwrap();
        assert_eq!(e.conteudo_atual.as_deref(), Some("# Oi"));
        // Se o arquivo mudar depois da proposta, a edição não grava.
        std::fs::write(cofre.join("Notas/nova.md"), "mudou").unwrap();
        assert!(!executar(&e, Some(cofre)).ok);
        assert_eq!(
            std::fs::read_to_string(cofre.join("Notas/nova.md")).unwrap(),
            "mudou"
        );
    }

    #[test]
    fn recusa_credenciais_e_pai() {
        let dir = tempfile::tempdir().unwrap();
        for c in [".env", "../fora.md", "C:/Users/x/.ssh/config", "chave.pem"] {
            assert!(
                de_json(
                    &json!({"tipo": "criar_arquivo", "caminho": c, "conteudo": "x"}),
                    Some(dir.path()),
                    None
                )
                .is_err(),
                "{c}"
            );
        }
        assert!(de_json(&json!({"tipo": "formatar_disco"}), Some(dir.path()), None).is_err());
    }

    #[test]
    fn apagar_no_cofre_vai_para_trash() {
        let dir = tempfile::tempdir().unwrap();
        let cofre = dir.path();
        std::fs::write(cofre.join("velha.md"), "x").unwrap();
        let a = de_json(
            &json!({"tipo": "apagar", "caminho": "velha.md"}),
            Some(cofre),
            None,
        )
        .unwrap();
        let r = executar(&a, Some(cofre));
        assert!(r.ok, "{}", r.mensagem);
        assert!(!cofre.join("velha.md").exists());
        assert!(cofre.join(".trash").join("velha.md").exists());
    }

    #[test]
    fn abrir_programa_mostra_o_caminho_exato_e_recusa_credencial_ou_sumido() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("instalar.exe");
        let a = abrir_programa(&exe, "Executa um programa.", None);
        assert_eq!(a.tipo, TipoAcao::AbrirPrograma);
        assert_eq!(
            a.caminho.as_deref(),
            Some(exe.display().to_string().as_str())
        );
        assert_eq!(a.alerta.as_deref(), Some("Executa um programa."));
        // O arquivo sumiu depois da proposta: nada é aberto.
        let r = executar(&a, None);
        assert!(
            !r.ok && r.mensagem.contains("não existe mais"),
            "{}",
            r.mensagem
        );
        // Credencial nunca abre, mesmo que a proposta venha pronta.
        let env = dir.path().join(".env");
        std::fs::write(&env, "A=1").unwrap();
        let r = executar(
            &abrir_programa(&env, "x", Some("Leu a internet.".into())),
            None,
        );
        assert!(
            !r.ok && r.mensagem.contains("credenciais"),
            "{}",
            r.mensagem
        );
        let alerta = abrir_programa(&exe, "Executa.", Some("Leu a internet.".into()));
        assert_eq!(alerta.alerta.as_deref(), Some("Executa. Leu a internet."));
    }

    #[test]
    fn comando_tem_alerta_e_roda() {
        let dir = tempfile::tempdir().unwrap();
        let a = de_json(
            &json!({"tipo": "executar_comando", "comando": "echo pronto"}),
            Some(dir.path()),
            Some("Leu a internet.".into()),
        )
        .unwrap();
        assert!(a.alerta.as_deref().unwrap().contains("Leu a internet."));
        assert!(a.alerta.as_deref().unwrap().contains("permissões"));
        let r = executar(&a, Some(dir.path()));
        assert!(r.ok);
        assert!(r.saida.unwrap().contains("pronto"));
    }

    #[test]
    fn registro_usa_uma_vez() {
        let reg = RegistroAcoes::default();
        let dir = tempfile::tempdir().unwrap();
        let a = de_json(
            &json!({"tipo": "executar_comando", "comando": "echo 1"}),
            Some(dir.path()),
            None,
        )
        .unwrap();
        let id = a.id.clone();
        reg.registrar(a);
        assert!(reg.tirar(&id).is_some());
        assert!(reg.tirar(&id).is_none());
    }
}
