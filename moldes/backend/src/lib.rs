//! Módulo nativo ai-templates: moldes de notas (Liquid) do cofre, no formato do plugin AI Templates.

pub mod analise;
pub mod carregador;
pub mod dados;
pub mod filtros;
pub mod imagens;
pub mod modulo;
pub mod motor;
pub mod notas;
pub mod servico;
pub mod tabela;
pub mod tipos;

/// Identificador do módulo no catálogo e nas rotas do app.
pub const MODULO: &str = "ai-templates";
/// Caminho relativo ao cofre onde o plugin AI Templates salva sua configuração.
pub const CAMINHO_DADOS_PLUGIN: &str = ".obsidian/plugins/ai-templates/data.json";
/// Marcador substituído pela pasta temporária nos caminhos de destino dos moldes.
pub const TOKEN_TMPDIR: &str = "{tmpdir}";
