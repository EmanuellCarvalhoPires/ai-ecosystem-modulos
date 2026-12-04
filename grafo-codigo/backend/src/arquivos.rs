//! Varredura dos arquivos de código do repositório (respeita o `.gitignore`) e execução de
//! processos sem janela de console no Windows.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Extensões tratadas como código-fonte.
pub const EXTENSOES_CODIGO: &[&str] = &["rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py"];

/// Pastas nunca varridas, mesmo fora do `.gitignore`.
const PASTAS_IGNORADAS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    ".git",
    "graphify-out",
    ".specify",
];

/// Diz se o caminho tem extensão de código.
pub fn eh_codigo(caminho: &str) -> bool {
    caminho
        .rsplit('.')
        .next()
        .is_some_and(|ext| EXTENSOES_CODIGO.contains(&ext.to_ascii_lowercase().as_str()))
}

/// Caminho relativo à raiz, com `/`.
pub fn relativo(raiz: &Path, caminho: &Path) -> String {
    caminho
        .strip_prefix(raiz)
        .unwrap_or(caminho)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Arquivos de código do repositório (caminhos absolutos), sem dependências nem build.
pub fn arquivos_de_codigo(raiz: &Path) -> Vec<PathBuf> {
    let mut saida = Vec::new();
    let caminhada = ignore::WalkBuilder::new(raiz)
        .hidden(false)
        .git_ignore(true)
        .git_exclude(true)
        .require_git(false)
        .filter_entry(|e| {
            e.file_name()
                .to_str()
                .is_none_or(|nome| !PASTAS_IGNORADAS.contains(&nome))
        })
        .build();
    for item in caminhada.flatten() {
        if item.file_type().is_some_and(|t| t.is_file())
            && eh_codigo(&item.path().to_string_lossy())
        {
            saida.push(item.into_path());
        }
    }
    saida.sort();
    saida
}

/// Comando sem janela de console (no Windows, `CREATE_NO_WINDOW`).
pub fn comando_oculto(programa: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut comando = Command::new(programa);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        comando.creation_flags(CREATE_NO_WINDOW);
    }
    comando
}

/// Roda `git` na raiz e devolve a saída padrão, ou `None` se falhar.
pub fn git(raiz: &Path, args: &[&str]) -> Option<String> {
    let saida = comando_oculto("git")
        .args(args)
        .current_dir(raiz)
        .output()
        .ok()?;
    saida
        .status
        .success()
        .then(|| String::from_utf8_lossy(&saida.stdout).to_string())
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn reconhece_codigo_pela_extensao() {
        assert!(eh_codigo("src/lib.rs"));
        assert!(eh_codigo("ui/src/App.TSX"));
        assert!(!eh_codigo("docs/README.md"));
    }

    #[test]
    fn varredura_ignora_dependencias_e_saida_do_graphify() {
        let dir = tempfile::TempDir::new().unwrap();
        let raiz = dir.path();
        for pasta in ["src", "node_modules/x", "graphify-out", "target/debug"] {
            std::fs::create_dir_all(raiz.join(pasta)).unwrap();
        }
        std::fs::write(raiz.join("src/a.ts"), "").unwrap();
        std::fs::write(raiz.join("node_modules/x/b.ts"), "").unwrap();
        std::fs::write(raiz.join("graphify-out/c.js"), "").unwrap();
        std::fs::write(raiz.join("target/debug/d.rs"), "").unwrap();
        let achados: Vec<String> = arquivos_de_codigo(raiz)
            .iter()
            .map(|p| relativo(raiz, p))
            .collect();
        assert_eq!(achados, vec!["src/a.ts".to_string()]);
    }
}
