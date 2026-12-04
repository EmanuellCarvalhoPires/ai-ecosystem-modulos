//! Alça compartilhada entre o módulo MCP (`ai-ecosystem-sticky`) e o app (AIE-47): quando uma
//! tool cria ou altera uma nota adesiva ou a Fila de Foco, o app recebe o aviso e emite os mesmos
//! eventos que os comandos da interface (`sticky-mudou` e `foco-mudou`), para as janelas abertas
//! recarregarem mesmo com o app em segundo plano.

use std::sync::{Arc, PoisonError, RwLock};

use crate::tipos::{EstadoFoco, NotaAdesiva};

/// Mudança feita por uma tool do módulo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AvisoSticky {
    /// Nota adesiva criada ou alterada.
    Nota(NotaAdesiva),
    /// Novo estado da Fila de Foco e do timer.
    Foco(EstadoFoco),
}

/// Quem recebe os avisos (no app, a função que emite os eventos do Tauri).
pub type OuvinteSticky = Arc<dyn Fn(AvisoSticky) + Send + Sync>;

/// Estado compartilhado do módulo.
#[derive(Default)]
pub struct AlcaSticky {
    ouvinte: RwLock<Option<OuvinteSticky>>,
}

impl AlcaSticky {
    pub fn nova() -> Arc<AlcaSticky> {
        Arc::new(AlcaSticky::default())
    }

    /// Define quem recebe os avisos (substitui o anterior).
    pub fn definir_ouvinte(&self, ouvinte: OuvinteSticky) {
        *self.ouvinte.write().unwrap_or_else(PoisonError::into_inner) = Some(ouvinte);
    }

    /// Repassa o aviso ao ouvinte, se houver.
    pub fn avisar(&self, aviso: AvisoSticky) {
        let ouvinte = self
            .ouvinte
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(ouvinte) = ouvinte {
            ouvinte(aviso);
        }
    }
}
