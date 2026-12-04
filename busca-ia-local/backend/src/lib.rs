//! Busca com IA local do AI Ecosystem 2.0 (AIE-61).
//!
//! Tudo aqui é testável sem o Tauri: catálogo de modelos GGUF e sugestão pelo hardware, download
//! com retomada e verificação de hash, gerenciamento do `llama-server` (llama.cpp) em 127.0.0.1,
//! fontes de busca (cofre, pastas indexadas, índice próprio do computador, Atlassian pela CLI
//! `twg` e internet), orquestração (o modelo reescreve a busca, pede aprofundamento e resume
//! citando as fontes), motores pelas CLIs do Claude Code e do Antigravity e as ações de escrita,
//! que só rodam depois do sim explícito na interface, uma por vez.
//!
//! Conteúdo lido de arquivos e da internet é dado, nunca instrução: o texto lido entra no prompt
//! entre marcadores e nunca aprova nem dispara ação. Arquivos de credenciais ficam fora de toda
//! busca e de todo índice ([`credenciais`]). Veja `docs/adr/0020-busca-com-ia-local.md`.

pub mod acoes;
pub mod agente;
pub mod api_atlassian;
pub mod busca_codigo;
pub mod catalogo;
pub mod clis;
pub mod config;
pub mod credenciais;
pub mod download;
pub mod ecossistema;
pub mod fontes;
pub mod hardware;
pub mod indice_pc;
pub mod interface;
pub mod lixeira;
pub mod llm;
pub mod log_ia;
pub mod motor_local;
pub mod orquestracao;
pub mod passos;
pub mod processo;
pub mod raciocinio;

use std::path::{Path, PathBuf};

/// Subpasta da busca dentro da pasta de dados do app.
pub const PASTA_BUSCA: &str = "busca";
/// Arquivo de configuração da busca.
pub const ARQUIVO_CONFIG: &str = "config.json";
/// Subpasta dos modelos GGUF baixados.
pub const PASTA_MODELOS: &str = "modelos";
/// Subpasta dos binários do llama.cpp.
pub const PASTA_MOTOR: &str = "motor";
/// Banco do índice próprio do computador.
pub const ARQUIVO_INDICE_PC: &str = "indice-computador.sqlite";
/// Pasta de trabalho vazia usada pelas CLIs (para não herdar o CLAUDE.md de um projeto).
pub const PASTA_CLI: &str = "cli";

/// `<dados>/busca`.
pub fn pasta_busca(dados: &Path) -> PathBuf {
    dados.join(PASTA_BUSCA)
}

/// `<dados>/busca/modelos`.
pub fn pasta_modelos(dados: &Path) -> PathBuf {
    pasta_busca(dados).join(PASTA_MODELOS)
}

/// `<dados>/busca/motor`.
pub fn pasta_motor(dados: &Path) -> PathBuf {
    pasta_busca(dados).join(PASTA_MOTOR)
}

/// Corta `texto` em até `max` caracteres (sem partir um caractere), com reticências.
pub fn cortar(texto: &str, max: usize) -> String {
    if texto.chars().count() <= max {
        return texto.to_string();
    }
    let mut saida: String = texto.chars().take(max.saturating_sub(1)).collect();
    saida.push('…');
    saida
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn cortar_respeita_caracteres() {
        assert_eq!(cortar("ação", 10), "ação");
        assert_eq!(cortar("ação longa", 4), "açã…");
    }
}
