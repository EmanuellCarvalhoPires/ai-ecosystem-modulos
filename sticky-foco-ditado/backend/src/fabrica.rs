//! Fábrica do módulo `ai-ecosystem-sticky`: abre um [`ModuloSticky`] a cada destravar, sempre com
//! a mesma [`AlcaSticky`] compartilhada com o app.

use std::sync::Arc;

use ai_ecosystem_core::erros::Resultado;
use ai_ecosystem_core::nativos::{ContextoModulo, FabricaModulo, ModuloNativo};

use crate::alca::AlcaSticky;
use crate::modulo::ModuloSticky;
use crate::MODULO;

/// Fábrica que instancia [`ModuloSticky`] com a alça compartilhada.
pub struct FabricaSticky {
    pub alca: Arc<AlcaSticky>,
}

impl FabricaModulo for FabricaSticky {
    fn modulo(&self) -> &str {
        MODULO
    }

    fn abrir(&self, ctx: &ContextoModulo) -> Resultado<Arc<dyn ModuloNativo>> {
        Ok(ModuloSticky::abrir(ctx, Arc::clone(&self.alca)))
    }
}
