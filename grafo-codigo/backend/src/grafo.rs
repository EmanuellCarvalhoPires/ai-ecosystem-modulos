//! Leitura do `graphify-out/graph.json` gerado pelo Graphify, com índice de arestas de entrada e
//! de saída e um cache por arquivo (o grafo do app tem ~20 MB e não deve ser relido a cada chamada).
//! Só lê: quem gera e atualiza o grafo é a CLI do Graphify.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde::Deserialize;

/// Bibliotecas externas que viram nós centrais sem dizer nada do código do projeto.
const BIBLIOTECAS_EXTERNAS: &[&str] = &[
    "react",
    "react-dom",
    "lucide-react",
    "vitest",
    "vite",
    "typescript",
    "serde",
    "serde_json",
    "tokio",
    "tauri",
];

#[derive(Deserialize)]
struct NoBruto {
    id: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    source_file: Option<String>,
    #[serde(default)]
    source_location: Option<String>,
    #[serde(default)]
    file_type: Option<String>,
    #[serde(default)]
    community_name: Option<String>,
    #[serde(default)]
    community: Option<serde_json::Value>,
}

/// Registro de proveniência de uma aresta (a própria ou uma de `also_seen`).
#[derive(Deserialize, Default)]
struct EvidenciaBruta {
    #[serde(default)]
    confidence: Option<String>,
    #[serde(default)]
    confidence_score: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct ArestaBruta {
    source: String,
    target: String,
    #[serde(default)]
    relation: String,
    #[serde(default)]
    confidence: Option<String>,
    #[serde(default)]
    confidence_score: Option<serde_json::Value>,
    #[serde(default)]
    source_file: Option<String>,
    #[serde(default)]
    source_location: Option<String>,
    #[serde(default)]
    also_seen: Option<Vec<EvidenciaBruta>>,
}

fn pontuacao_de(valor: Option<serde_json::Value>) -> Option<f64> {
    valor.and_then(|v| v.as_f64()).filter(|p| p.is_finite())
}

#[derive(Deserialize)]
struct GrafoBruto {
    #[serde(default)]
    nodes: Vec<NoBruto>,
    #[serde(default, alias = "edges")]
    links: Vec<ArestaBruta>,
    #[serde(default)]
    built_at_commit: Option<String>,
}

/// Nó do grafo, com o arquivo já normalizado (relativo ao repositório, com `/`).
#[derive(Debug, Clone)]
pub struct No {
    pub id: String,
    pub rotulo: String,
    pub arquivo: Option<String>,
    pub linha: Option<u32>,
    pub tipo: String,
    pub comunidade: Option<String>,
    /// Número da comunidade (`community`), quando o grafo o traz.
    pub comunidade_id: Option<i64>,
    /// `source_location` como o Graphify gravou (`L12`, `L60-L178`, título de seção...).
    pub local: Option<String>,
}

/// Confiança de uma extração de aresta (a própria ou uma de `also_seen`).
#[derive(Debug, Clone, PartialEq)]
pub struct Evidencia {
    /// `EXTRACTED`, `INFERRED` ou `AMBIGUOUS`; `None` quando a aresta não traz.
    pub confianca: Option<String>,
    pub pontuacao: Option<f64>,
}

/// Aresta orientada como o Graphify extraiu: `origem` chama, importa ou referencia `destino`.
#[derive(Debug, Clone)]
pub struct Aresta {
    pub origem: usize,
    pub destino: usize,
    pub relacao: String,
    /// Onde a relação acontece (arquivo e linha da chamada ou do import), quando o grafo traz.
    pub arquivo: Option<String>,
    pub local: Option<String>,
    pub evidencia: Evidencia,
    /// Outras vezes em que a mesma relação foi vista (`also_seen`).
    pub outras_evidencias: Vec<Evidencia>,
}

impl Aresta {
    /// A própria evidência e as de `also_seen`, nessa ordem.
    pub fn evidencias(&self) -> impl Iterator<Item = &Evidencia> {
        std::iter::once(&self.evidencia).chain(self.outras_evidencias.iter())
    }
}

/// Grafo indexado para travessias.
#[derive(Debug, Default)]
pub struct Grafo {
    pub nos: Vec<No>,
    pub arestas: Vec<Aresta>,
    /// Arestas que chegam em cada nó (índices em `arestas`).
    pub entrada: Vec<Vec<usize>>,
    /// Arestas que saem de cada nó (índices em `arestas`).
    pub saida: Vec<Vec<usize>>,
    /// Commit em que o grafo foi gerado (`built_at_commit`).
    pub commit: Option<String>,
    por_id: HashMap<String, usize>,
    por_arquivo: HashMap<String, Vec<usize>>,
}

/// Normaliza um caminho de arquivo para a forma do grafo: `/` e sem `./` no começo.
pub fn normalizar_arquivo(caminho: &str) -> String {
    let texto = caminho.trim().replace('\\', "/");
    texto.trim_start_matches("./").to_string()
}

fn linha_de(local: Option<&str>) -> Option<u32> {
    let texto = local?.trim();
    let numero = texto.strip_prefix('L').unwrap_or(texto);
    let numero = numero.split(['-', ':']).next()?;
    numero.parse().ok()
}

impl Grafo {
    /// Monta o grafo a partir do texto JSON do `graph.json`.
    pub fn de_json(texto: &str) -> Result<Grafo, String> {
        let bruto: GrafoBruto =
            serde_json::from_str(texto).map_err(|e| format!("graph.json inválido: {e}"))?;
        let mut grafo = Grafo {
            commit: bruto.built_at_commit.filter(|c| !c.trim().is_empty()),
            ..Grafo::default()
        };
        for no in bruto.nodes {
            let indice = grafo.nos.len();
            let arquivo = no
                .source_file
                .map(|a| normalizar_arquivo(&a))
                .filter(|a| !a.is_empty());
            if let Some(a) = &arquivo {
                grafo.por_arquivo.entry(a.clone()).or_default().push(indice);
            }
            grafo.por_id.insert(no.id.clone(), indice);
            grafo.nos.push(No {
                id: no.id,
                rotulo: no.label,
                arquivo,
                linha: linha_de(no.source_location.as_deref()),
                tipo: no.file_type.unwrap_or_default(),
                comunidade: no.community_name,
                comunidade_id: no.community.and_then(|c| c.as_i64()),
                local: no.source_location.filter(|l| !l.trim().is_empty()),
            });
        }
        grafo.entrada = vec![Vec::new(); grafo.nos.len()];
        grafo.saida = vec![Vec::new(); grafo.nos.len()];
        for aresta in bruto.links {
            let (Some(&origem), Some(&destino)) = (
                grafo.por_id.get(&aresta.source),
                grafo.por_id.get(&aresta.target),
            ) else {
                continue;
            };
            let indice = grafo.arestas.len();
            grafo.arestas.push(Aresta {
                origem,
                destino,
                relacao: aresta.relation,
                arquivo: aresta
                    .source_file
                    .map(|a| normalizar_arquivo(&a))
                    .filter(|a| !a.is_empty()),
                local: aresta.source_location.filter(|l| !l.trim().is_empty()),
                evidencia: Evidencia {
                    confianca: aresta.confidence.filter(|c| !c.trim().is_empty()),
                    pontuacao: pontuacao_de(aresta.confidence_score),
                },
                outras_evidencias: aresta
                    .also_seen
                    .unwrap_or_default()
                    .into_iter()
                    .map(|e| Evidencia {
                        confianca: e.confidence.filter(|c| !c.trim().is_empty()),
                        pontuacao: pontuacao_de(e.confidence_score),
                    })
                    .collect(),
            });
            grafo.entrada[destino].push(indice);
            grafo.saida[origem].push(indice);
        }
        Ok(grafo)
    }

    /// Lê e indexa um `graph.json` do disco.
    pub fn ler(caminho: &Path) -> Result<Grafo, String> {
        let texto = fs::read_to_string(caminho)
            .map_err(|e| format!("não consegui ler {}: {e}", caminho.display()))?;
        Grafo::de_json(&texto)
    }

    /// Índice do nó com este id exato.
    pub fn indice(&self, id: &str) -> Option<usize> {
        self.por_id.get(id).copied()
    }

    /// Nós declarados neste arquivo (caminho relativo ao repositório).
    pub fn nos_do_arquivo(&self, arquivo: &str) -> &[usize] {
        self.por_arquivo
            .get(&normalizar_arquivo(arquivo))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Arquivos que o grafo conhece.
    pub fn arquivos(&self) -> impl Iterator<Item = &String> {
        self.por_arquivo.keys()
    }

    /// Ruído para análise de código: referência sem arquivo (tipo usado mas não resolvido),
    /// biblioteca externa (`ref_*`, `package.json`, `Cargo.toml`), caminho fora do repositório e
    /// o andaime do Spec Kit (`.specify/`).
    pub fn eh_ruido(&self, indice: usize) -> bool {
        let no = &self.nos[indice];
        if no.id.starts_with("ref_") || BIBLIOTECAS_EXTERNAS.contains(&no.rotulo.as_str()) {
            return true;
        }
        let Some(arquivo) = &no.arquivo else {
            return true;
        };
        let nome = arquivo.rsplit('/').next().unwrap_or(arquivo);
        arquivo.starts_with(".specify/")
            || arquivo.contains(':')
            || arquivo.starts_with('/')
            || (no.tipo == "concept" && matches!(nome, "package.json" | "Cargo.toml"))
    }

    /// Nome simples de um rótulo: sem `()` no fim e sem o `.` de método no começo.
    pub fn nome_simples(rotulo: &str) -> &str {
        rotulo.trim().trim_end_matches("()").trim_start_matches('.')
    }
}

/// Grafo lido, com a data e o tamanho do arquivo na leitura.
type Lido = (SystemTime, u64, Arc<Grafo>);

/// Cache dos grafos já lidos, por caminho, invalidado quando o arquivo muda (data e tamanho).
#[derive(Default)]
pub struct CacheGrafos {
    mapa: Mutex<HashMap<PathBuf, Lido>>,
}

impl CacheGrafos {
    /// Devolve o grafo do caminho, relendo só se o arquivo mudou desde a última leitura.
    pub fn obter(&self, caminho: &Path) -> Result<Arc<Grafo>, String> {
        let meta = fs::metadata(caminho)
            .map_err(|e| format!("graph.json não encontrado em {}: {e}", caminho.display()))?;
        let data = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let tamanho = meta.len();
        if let Ok(mapa) = self.mapa.lock() {
            if let Some((d, t, grafo)) = mapa.get(caminho) {
                if *d == data && *t == tamanho {
                    return Ok(Arc::clone(grafo));
                }
            }
        }
        let grafo = Arc::new(Grafo::ler(caminho)?);
        if let Ok(mut mapa) = self.mapa.lock() {
            mapa.insert(caminho.to_path_buf(), (data, tamanho, Arc::clone(&grafo)));
        }
        Ok(grafo)
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    const EXEMPLO: &str = r#"{
      "nodes": [
        {"id": "a", "label": "chamador()", "source_file": "src\\a.rs", "source_location": "L10", "file_type": "code"},
        {"id": "b", "label": "alvo()", "source_file": "src/b.rs", "source_location": "L3", "file_type": "code"},
        {"id": "ref_react", "label": "react", "source_file": "package.json", "file_type": "concept"},
        {"id": "T", "label": "T", "file_type": "code"}
      ],
      "links": [
        {"source": "a", "target": "b", "relation": "calls"},
        {"source": "a", "target": "fantasma", "relation": "calls"}
      ],
      "built_at_commit": "abc123"
    }"#;

    #[test]
    fn indexa_nos_arestas_e_commit() {
        let grafo = Grafo::de_json(EXEMPLO).unwrap();
        assert_eq!(grafo.nos.len(), 4);
        assert_eq!(
            grafo.arestas.len(),
            1,
            "aresta para nó inexistente é ignorada"
        );
        let b = grafo.indice("b").unwrap();
        assert_eq!(grafo.entrada[b].len(), 1);
        assert_eq!(grafo.commit.as_deref(), Some("abc123"));
        assert_eq!(grafo.nos[0].arquivo.as_deref(), Some("src/a.rs"));
        assert_eq!(grafo.nos[0].linha, Some(10));
        assert_eq!(grafo.nos_do_arquivo("src/b.rs"), &[b]);
    }

    #[test]
    fn ruido_cobre_externos_e_referencias_sem_arquivo() {
        let grafo = Grafo::de_json(EXEMPLO).unwrap();
        assert!(!grafo.eh_ruido(grafo.indice("a").unwrap()));
        assert!(grafo.eh_ruido(grafo.indice("ref_react").unwrap()));
        assert!(grafo.eh_ruido(grafo.indice("T").unwrap()));
    }

    #[test]
    fn nome_simples_tira_parenteses_e_ponto() {
        assert_eq!(Grafo::nome_simples(".buscar()"), "buscar");
        assert_eq!(Grafo::nome_simples("EstadoApp"), "EstadoApp");
    }
}
