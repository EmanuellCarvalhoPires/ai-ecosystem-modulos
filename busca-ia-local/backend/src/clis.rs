//! Motores pelas CLIs: Claude Code (`claude -p`) e Antigravity (`agy -p`).
//!
//! As duas rodam sem tools (Claude: `--tools ""`; Antigravity: `--mode plan`) numa pasta vazia do
//! app: elas só recebem o que a busca juntou e escrevem a resposta. Ações continuam passando pelos
//! cartões de aprovação do app. A chave do Claude Code (token do `claude setup-token`) vem do cofre
//! de segredos e entra só na variável de ambiente `CLAUDE_CODE_OAUTH_TOKEN` do processo filho;
//! nunca vai para argumento, arquivo ou log. O Antigravity usa o login já feito no `agy`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::llm::{como_texto, Gerador, Mensagem};
use crate::processo::rodar;

/// Situação de uma CLI na máquina.
#[derive(Debug, Clone, Serialize, Default, PartialEq, Eq)]
pub struct Cli {
    pub instalado: bool,
    pub caminho: Option<String>,
    pub versao: Option<String>,
}

/// Variável de ambiente lida pelo Claude Code para o token do `claude setup-token`.
pub const VARIAVEL_TOKEN_CLAUDE: &str = "CLAUDE_CODE_OAUTH_TOKEN";

fn candidatos_no_path(nomes: &[&str]) -> Vec<PathBuf> {
    let mut lista = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        for pasta in std::env::split_paths(&path) {
            for nome in nomes {
                lista.push(pasta.join(nome));
            }
        }
    }
    lista
}

/// Procura o executável no PATH e em locais conhecidos do instalador oficial.
pub fn localizar(nomes: &[&str], extras: &[PathBuf]) -> Option<PathBuf> {
    extras
        .iter()
        .cloned()
        .chain(candidatos_no_path(nomes))
        .find(|c| c.is_file())
}

fn pessoal() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// Caminho do `claude`.
pub fn caminho_claude() -> Option<PathBuf> {
    let extras = vec![
        pessoal().join(".local").join("bin").join("claude.exe"),
        pessoal().join(".claude").join("local").join("claude.exe"),
    ];
    localizar(&["claude.exe", "claude.cmd", "claude"], &extras)
}

/// Caminho do `agy`.
pub fn caminho_agy() -> Option<PathBuf> {
    let mut extras = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        extras.push(PathBuf::from(local).join("agy").join("bin").join("agy.exe"));
    }
    localizar(&["agy.exe", "agy.cmd", "agy"], &extras)
}

/// Caminho da `twg` (CLI do Atlassian Teamwork Graph).
pub fn caminho_twg() -> Option<PathBuf> {
    let mut extras = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        extras.push(
            PathBuf::from(local)
                .join("Programs")
                .join("twg")
                .join("bin")
                .join("twg.exe"),
        );
    }
    localizar(&["twg.exe", "twg.cmd", "twg"], &extras)
}

/// Detecta a CLI e lê a versão (`--version`).
pub fn detectar(caminho: Option<PathBuf>) -> Cli {
    let Some(caminho) = caminho else {
        return Cli::default();
    };
    let versao = rodar(
        Command::new(&caminho).arg("--version"),
        None,
        Duration::from_secs(20),
        None,
    )
    .ok()
    .filter(|s| s.sucesso())
    .map(|s| {
        s.stdout
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_string()
    })
    .filter(|v| !v.is_empty());
    Cli {
        instalado: true,
        caminho: Some(caminho.display().to_string()),
        versao,
    }
}

/// Claude Code em modo não interativo.
pub struct ClaudeCli {
    pub caminho: PathBuf,
    pub pasta_trabalho: PathBuf,
    /// Token do `claude setup-token` escolhido (nulo: o login da própria CLI).
    pub token: Option<String>,
    /// Botão de parar do chat: encerra o processo da CLI.
    pub cancelar: Option<Arc<AtomicBool>>,
}

impl Drop for ClaudeCli {
    fn drop(&mut self) {
        if let Some(t) = self.token.as_mut() {
            // Apaga a cópia do token da memória antes de soltar.
            let tamanho = t.len();
            t.clear();
            t.extend(std::iter::repeat_n('\0', tamanho));
        }
    }
}

/// Monta os argumentos do `claude -p` (sem tools e sem gravar sessão).
pub fn argumentos_claude() -> Vec<&'static str> {
    vec![
        "-p",
        "--output-format",
        "json",
        "--tools",
        "",
        "--no-session-persistence",
        "--permission-mode",
        "dontAsk",
    ]
}

/// Lê o texto da resposta JSON do `claude -p --output-format json`.
pub fn ler_resposta_claude(stdout: &str) -> Result<String, String> {
    let valor: Value = serde_json::from_str(stdout.trim()).map_err(|_| {
        format!(
            "O Claude Code respondeu fora do formato esperado: {}",
            crate::cortar(stdout.trim(), 300)
        )
    })?;
    let texto = valor
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if valor.get("is_error").and_then(Value::as_bool) == Some(true) {
        return Err(format!(
            "O Claude Code devolveu um erro: {}",
            crate::cortar(&texto, 400)
        ));
    }
    Ok(texto)
}

impl Gerador for ClaudeCli {
    fn nome(&self) -> &str {
        "Claude Code"
    }

    fn limite_contexto(&self) -> usize {
        120_000
    }

    fn gerar(
        &self,
        mensagens: &[Mensagem],
        _max_tokens: u32,
        _json: bool,
    ) -> Result<String, String> {
        std::fs::create_dir_all(&self.pasta_trabalho).map_err(|e| e.to_string())?;
        let mut comando = Command::new(&self.caminho);
        comando
            .args(argumentos_claude())
            .current_dir(&self.pasta_trabalho);
        if let Some(token) = &self.token {
            comando
                .env(VARIAVEL_TOKEN_CLAUDE, token)
                .env_remove("ANTHROPIC_API_KEY");
        }
        let saida = rodar(
            &mut comando,
            Some(&como_texto(mensagens)),
            Duration::from_secs(300),
            self.cancelar.clone(),
        )?;
        if foi_cancelado(&self.cancelar) {
            return Err(CANCELADA.to_string());
        }
        if saida.estourou_tempo {
            return Err("O Claude Code demorou mais de 5 minutos e foi encerrado.".to_string());
        }
        if !saida.sucesso() && saida.stdout.trim().is_empty() {
            return Err(format!(
                "O Claude Code falhou: {}",
                crate::cortar(saida.stderr.trim(), 400)
            ));
        }
        ler_resposta_claude(&saida.stdout)
    }
}

/// Antigravity em modo não interativo (`--mode plan`: só planeja, não edita nada).
pub struct AntigravityCli {
    pub caminho: PathBuf,
    pub pasta_trabalho: PathBuf,
    /// Botão de parar do chat: encerra o processo da CLI.
    pub cancelar: Option<Arc<AtomicBool>>,
}

/// Erro devolvido quando a pessoa para a busca.
pub const CANCELADA: &str = "Busca cancelada.";

fn foi_cancelado(c: &Option<Arc<AtomicBool>>) -> bool {
    c.as_ref().is_some_and(|c| c.load(Ordering::Relaxed))
}

/// Argumentos do `agy -p` com o prompt.
pub fn argumentos_agy(prompt: &str) -> Vec<String> {
    vec![
        "-p".to_string(),
        prompt.to_string(),
        "--output-format".to_string(),
        "json".to_string(),
        "--mode".to_string(),
        "plan".to_string(),
        "--disable-slash-commands".to_string(),
        "--print-timeout".to_string(),
        "280s".to_string(),
    ]
}

/// Lê o texto da resposta JSON do `agy -p --output-format json`.
pub fn ler_resposta_agy(stdout: &str) -> Result<String, String> {
    let valor: Value = serde_json::from_str(stdout.trim()).map_err(|_| {
        format!(
            "O Antigravity respondeu fora do formato esperado: {}",
            crate::cortar(stdout.trim(), 300)
        )
    })?;
    let status = valor.get("status").and_then(Value::as_str).unwrap_or("");
    let texto = valor
        .get("response")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if !status.eq_ignore_ascii_case("success") {
        return Err(format!(
            "O Antigravity não concluiu ({status}): {}",
            crate::cortar(&texto, 400)
        ));
    }
    Ok(texto)
}

impl Gerador for AntigravityCli {
    fn nome(&self) -> &str {
        "Antigravity"
    }

    /// O prompt vai como argumento: a linha de comando do Windows aceita 32.767 caracteres.
    fn limite_contexto(&self) -> usize {
        20_000
    }

    fn gerar(
        &self,
        mensagens: &[Mensagem],
        _max_tokens: u32,
        _json: bool,
    ) -> Result<String, String> {
        std::fs::create_dir_all(&self.pasta_trabalho).map_err(|e| e.to_string())?;
        let prompt = crate::cortar(&como_texto(mensagens), 24_000);
        let mut comando = Command::new(&self.caminho);
        comando
            .args(argumentos_agy(&prompt))
            .current_dir(&self.pasta_trabalho);
        let saida = rodar(
            &mut comando,
            None,
            Duration::from_secs(300),
            self.cancelar.clone(),
        )?;
        if foi_cancelado(&self.cancelar) {
            return Err(CANCELADA.to_string());
        }
        if saida.estourou_tempo {
            return Err("O Antigravity demorou mais de 5 minutos e foi encerrado.".to_string());
        }
        if saida.stdout.trim().is_empty() {
            return Err(format!(
                "O Antigravity falhou: {}",
                crate::cortar(saida.stderr.trim(), 400)
            ));
        }
        ler_resposta_agy(&saida.stdout)
    }
}

/// Pasta de trabalho vazia das CLIs.
pub fn pasta_trabalho(dados: &Path) -> PathBuf {
    crate::pasta_busca(dados).join(crate::PASTA_CLI)
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn le_respostas() {
        assert_eq!(
            ler_resposta_claude(r#"{"type":"result","is_error":false,"result":"oi"}"#).unwrap(),
            "oi"
        );
        assert!(
            ler_resposta_claude(r#"{"is_error":true,"result":"sem crédito"}"#)
                .unwrap_err()
                .contains("sem crédito")
        );
        assert!(ler_resposta_claude("Not logged in").is_err());
        assert_eq!(
            ler_resposta_agy(r#"{"status":"SUCCESS","response":"ok\n"}"#).unwrap(),
            "ok\n"
        );
        assert!(ler_resposta_agy(r#"{"status":"ERROR","response":"x"}"#).is_err());
    }

    #[test]
    fn argumentos_sem_tools() {
        let a = argumentos_claude();
        let i = a.iter().position(|x| *x == "--tools").unwrap();
        assert_eq!(a[i + 1], "");
        assert!(argumentos_agy("p").contains(&"plan".to_string()));
    }

    #[test]
    fn localizar_ausente() {
        assert!(localizar(&["nao-existe-ai-eco.exe"], &[]).is_none());
        assert!(!detectar(None).instalado);
    }
}
