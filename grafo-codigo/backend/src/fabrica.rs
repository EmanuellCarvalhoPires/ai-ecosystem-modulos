//! Fábrica do módulo `ai-ecosystem-codigo`: abre um [`ModuloCodigo`] a cada destravar, mantendo
//! o cache de grafos e as atualizações em andamento.

use std::sync::Arc;

use ai_ecosystem_core::erros::Resultado;
use ai_ecosystem_core::nativos::{ContextoModulo, FabricaModulo, ModuloNativo};

use crate::atualizacao::Atualizacoes;
use crate::grafo::CacheGrafos;
use crate::modulo::ModuloCodigo;
use crate::MODULO;

/// Fábrica que instancia [`ModuloCodigo`].
#[derive(Default)]
pub struct FabricaCodigo {
    cache: Arc<CacheGrafos>,
    atualizacoes: Arc<Atualizacoes>,
}

impl FabricaModulo for FabricaCodigo {
    fn modulo(&self) -> &str {
        MODULO
    }

    fn abrir(&self, ctx: &ContextoModulo) -> Resultado<Arc<dyn ModuloNativo>> {
        Ok(ModuloCodigo::abrir(
            ctx,
            Arc::clone(&self.cache),
            Arc::clone(&self.atualizacoes),
        ))
    }
}
