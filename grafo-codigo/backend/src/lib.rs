//! Grafo de código (AIE-211): camada fina sobre o Graphify. Lê o `graphify-out/graph.json` que a
//! CLI do Graphify gera (nunca reimplementa extração, clusterização nem o `graph.html`) e oferece
//! aos agentes, pelo catálogo do app, as tools `code_graph_status`, `code_impact`,
//! `code_tauri_links` e `code_graph_update`. Contrato: `docs/adr/0026-grafo-de-codigo.md`.
//! AIE-218: a `code_search` (`busca`, sobre o índice de texto de `texto`), contrato em
//! `docs/adr/0027-code-search-texto-como-motor-e-porta-unica-do-grafo.md`. AIE-220: o vínculo do
//! repositório com o Projeto do cofre e os ponteiros do Speckit (`speckit`). AIE-221: `code_node` e
//! `code_path` (`consulta`), as consultas `get_node`/`get_neighbors`/`shortest_path` do MCP
//! `graphify` sobre o mesmo grafo e o mesmo filtro de ruído do `code_impact`.

pub mod acerto;
pub mod arquivos;
pub mod atualizacao;
pub mod busca;
pub mod consulta;
pub mod fabrica;
pub mod ferramentas;
pub mod frescor;
pub mod grafo;
pub mod impacto;
pub mod localizar;
pub mod modulo;
pub mod pontes;
pub mod referencia;
pub mod speckit;
pub mod texto;

pub use fabrica::FabricaCodigo;
pub use modulo::ModuloCodigo;

/// Nome do módulo nativo nos registros, no catálogo e nas rotas.
pub const MODULO: &str = "ai-ecosystem-codigo";
