//! Arquivos de credenciais: ficam fora de toda busca, de todo índice e de toda ação da IA.
//!
//! AIE-92: a lógica mudou para `ai_ecosystem_core::credenciais`, porque o rascunho de e-mail
//! (módulo de segredos) usa o mesmo filtro para recusar anexos de credenciais.

pub use ai_ecosystem_core::credenciais::{eh_sensivel, eh_sensivel_texto};
