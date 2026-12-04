//! Erros do módulo. As mensagens aparecem para o usuário, então ficam em português.

use ai_ecosystem_core::erros::ErroNucleo;
use ai_ecosystem_notas::erros::ErroNota;
use thiserror::Error;

/// Prefixo dos erros de concorrência: a interface reconhece o erro por ele.
pub const PREFIXO_CONFLITO: &str = "conflito:";

/// Erros que o módulo devolve.
#[derive(Debug, Error)]
pub enum ErroSticky {
    /// O arquivo mudou fora de quem está gravando; nada foi gravado.
    #[error("conflito: {0}")]
    Conflito(String),
    #[error("{0}")]
    Invalido(String),
    #[error("{0}")]
    NaoEncontrado(String),
    #[error("Erro de disco: {0}")]
    Disco(String),
}

/// Resultado padrão do módulo.
pub type ResultadoSticky<T> = Result<T, ErroSticky>;

impl From<ErroNucleo> for ErroSticky {
    fn from(erro: ErroNucleo) -> Self {
        ErroSticky::Disco(erro.to_string())
    }
}

impl From<ErroNota> for ErroSticky {
    fn from(erro: ErroNota) -> Self {
        match erro {
            ErroNota::NaoExiste(_) | ErroNota::ArquivoNaoExiste(_) => {
                ErroSticky::NaoEncontrado(erro.to_string())
            }
            ErroNota::CaminhoInvalido(_) | ErroNota::ForaDoCofre => {
                ErroSticky::Invalido(erro.to_string())
            }
            outro => ErroSticky::Disco(outro.to_string()),
        }
    }
}

impl From<std::io::Error> for ErroSticky {
    fn from(erro: std::io::Error) -> Self {
        ErroSticky::Disco(erro.to_string())
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn conflito_comeca_com_o_prefixo_da_interface() {
        let erro = ErroSticky::Conflito("a nota mudou".to_string());
        assert!(erro.to_string().starts_with(PREFIXO_CONFLITO));
    }

    #[test]
    fn erro_de_nota_inexistente_vira_nao_encontrado() {
        let erro: ErroSticky = ErroNota::NaoExiste("x".to_string()).into();
        assert!(matches!(erro, ErroSticky::NaoEncontrado(_)));
    }
}
