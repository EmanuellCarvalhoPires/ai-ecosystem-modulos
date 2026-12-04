//! Sticky Notes e Foco (AIE-14): domínio sem Tauri. Notas adesivas em Markdown no cofre, Fila de
//! Foco com timer e estado local das janelas flutuantes. Contrato: `docs/adr/0016-sticky-notes-e-foco.md`.
//! AIE-47: módulo nativo `ai-ecosystem-sticky` com as tools MCP de notas e Foco
//! (`docs/adr/0017-tools-mcp-sticky-e-foco.md`).

pub mod alca;
pub mod erro;
pub mod estado_local;
pub mod fabrica;
pub mod ferramentas;
pub mod fila;
pub mod foco;
pub mod frontmatter;
pub mod horario;
pub mod janelas;
pub mod modulo;
pub mod nomes;
pub mod notas;
pub mod tempo;
pub mod timer;
pub mod tipos;

pub use alca::{AlcaSticky, AvisoSticky};
pub use erro::{ErroSticky, ResultadoSticky, PREFIXO_CONFLITO};
pub use estado_local::{EstadoLocal, ARQUIVO_ESTADO};
pub use fabrica::FabricaSticky;
pub use fila::{Fila, ARQUIVO_FILA};
pub use foco::{Esgotado, Foco};
pub use modulo::ModuloSticky;
pub use notas::Notas;
pub use tipos::*;

/// Nome do módulo nativo nos registros, no catálogo e nas rotas.
pub const MODULO: &str = "ai-ecosystem-sticky";
