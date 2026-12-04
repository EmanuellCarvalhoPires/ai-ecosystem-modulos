//! Índice de texto do repositório (AIE-217): o motor do grupo "editar" da `code_search`.
//!
//! Indexa as palavras dos arquivos de código (identificadores divididos em camelCase, snake_case
//! e kebab-case, sem acentos), com peso IDF, e ranqueia arquivos para uma lista de termos; o
//! caminho do arquivo também conta. Lê a árvore de trabalho (o código atual), então não depende de
//! o grafo estar em dia. Decisão e números: `docs/adr/0027-code-search-texto-como-motor-e-porta-unica-do-grafo.md`.
//!
//! O índice é montado em memória (cerca de 1 s no repositório do app, em paralelo) e guardado em
//! cache por repositório (`CacheTexto`): a cada consulta o cache varre a árvore (só metadados),
//! compara tamanho e data de cada arquivo e reaproveita o que não mudou.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// Extensões indexadas (sem o ponto, em minúsculas).
pub const EXTENSOES_TEXTO: &[&str] = &["rs", "ts", "tsx", "js", "jsx", "css", "py", "html"];

/// Pastas nunca indexadas, em qualquer profundidade.
pub const PASTAS_IGNORADAS_TEXTO: &[&str] = &[
    "node_modules",
    "target",
    "graphify-out",
    ".git",
    "dist",
    "build",
    ".specify",
    ".claude",
    "coverage",
    "gen",
];

/// Arquivos maiores que isso (em bytes) não entram no índice.
pub const TAMANHO_MAXIMO: u64 = 400_000;

/// Palavras sem valor de busca (português e inglês).
const PALAVRAS_VAZIAS: &[&str] = &[
    "a", "o", "as", "os", "um", "uma", "uns", "umas", "de", "do", "da", "dos", "das", "em", "no",
    "na", "nos", "nas", "por", "para", "com", "sem", "sobre", "entre", "e", "ou", "que", "se",
    "ao", "aos", "quando", "como", "mais", "menos", "muito", "muita", "tudo", "todo", "toda",
    "todos", "todas", "isso", "isto", "esse", "essa", "este", "esta", "ser", "ter", "foi", "era",
    "fica", "ficar", "quero", "deve", "deveria", "pode", "possivel", "so", "ja", "la", "ali",
    "aqui", "the", "of", "to", "in", "on", "for", "and", "is", "are", "be", "with", "from", "by",
    "at", "an", "it", "this", "that", "nao", "sim", "vai", "vez", "algo", "qualquer", "cada",
    "outra", "outro", "outros", "outras", "mesmo", "mesma", "ainda", "apenas",
];

/// Tamanho mínimo de um termo de consulta.
const TAMANHO_MINIMO_TERMO: usize = 3;
/// Peso do termo que aparece no nome do arquivo (multiplica o IDF).
const PESO_CAMINHO: f64 = 3.0;
/// Quanto o tamanho do arquivo diminui a pontuação por ocorrência.
const FATOR_TAMANHO: f64 = 0.15;

// ------------------------------------------------------------------ tokenização

/// Tira o acento de uma letra latina; qualquer outro caractere passa como está.
pub(crate) fn dobrar(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'Á' | 'À' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'A',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'É' | 'È' | 'Ê' | 'Ë' => 'E',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'Í' | 'Ì' | 'Î' | 'Ï' => 'I',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
        'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' => 'O',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'Ú' | 'Ù' | 'Û' | 'Ü' => 'U',
        'ç' => 'c',
        'Ç' => 'C',
        'ñ' => 'n',
        'Ñ' => 'N',
        'ý' | 'ÿ' => 'y',
        'Ý' => 'Y',
        outro => outro,
    }
}

/// Chama `f` para cada palavra do texto: sem acentos, em minúsculas, dividida em camelCase
/// (`groupBy` vira `group`, `by`; `HTMLParser` vira `html`, `parser`), snake_case, kebab-case,
/// pontos e barras. Palavras com menos de 2 caracteres são descartadas.
pub fn para_cada_token(texto: &str, mut f: impl FnMut(&str)) {
    let mut palavra = String::new();
    let mut anterior: Option<char> = None;
    let mut letras = texto.chars().map(dobrar).peekable();
    let fechar = |palavra: &mut String, f: &mut dyn FnMut(&str)| {
        if palavra.len() >= 2 {
            f(palavra);
        }
        palavra.clear();
    };
    while let Some(c) = letras.next() {
        if !c.is_ascii_alphanumeric() {
            fechar(&mut palavra, &mut f);
            anterior = None;
            continue;
        }
        if c.is_ascii_uppercase() {
            if let Some(p) = anterior {
                let proxima_minuscula = letras.peek().is_some_and(|n| n.is_ascii_lowercase());
                let quebra = p.is_ascii_lowercase()
                    || p.is_ascii_digit()
                    || (p.is_ascii_uppercase() && proxima_minuscula);
                if quebra {
                    fechar(&mut palavra, &mut f);
                }
            }
        }
        palavra.push(c.to_ascii_lowercase());
        anterior = Some(c);
    }
    fechar(&mut palavra, &mut f);
}

/// As palavras do texto (ver `para_cada_token`).
pub fn tokens(texto: &str) -> Vec<String> {
    let mut saida = Vec::new();
    para_cada_token(texto, |t| saida.push(t.to_string()));
    saida
}

/// Termos de busca de um pedido: as palavras do pedido e as dos termos que a IA enviou, sem
/// palavras vazias, sem repetição e na ordem em que aparecem (pedido primeiro).
pub fn termos_da_consulta(pedido: &str, termos: &[String]) -> Vec<String> {
    let mut vistos = HashSet::new();
    let mut saida = Vec::new();
    let mut juntar = |texto: &str| {
        para_cada_token(texto, |t| {
            if t.len() >= TAMANHO_MINIMO_TERMO
                && !PALAVRAS_VAZIAS.contains(&t)
                && vistos.insert(t.to_string())
            {
                saida.push(t.to_string());
            }
        });
    };
    juntar(pedido);
    for termo in termos {
        juntar(termo);
    }
    saida
}

/// Diz se o caminho é de um arquivo de teste (pasta `tests`, `test`, `__tests__` ou `e2e`, ou
/// nome com `.test.`, `.spec.` ou `_test.`).
pub fn eh_teste(caminho: &str) -> bool {
    let c = caminho.replace('\\', "/").to_lowercase();
    let mut partes: Vec<&str> = c.split('/').collect();
    let nome = partes.pop().unwrap_or("");
    partes
        .iter()
        .any(|p| matches!(*p, "tests" | "test" | "__tests__" | "e2e"))
        || nome.contains(".test.")
        || nome.contains(".spec.")
        || nome.contains("_test.")
}

// ------------------------------------------------------------------ índice

/// Tamanho e data de modificação de um arquivo, para saber se mudou.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Assinatura {
    tamanho: u64,
    modificado_ns: u128,
}

/// Um arquivo na varredura da árvore.
struct Entrada {
    absoluto: PathBuf,
    relativo: String,
    assinatura: Assinatura,
}

struct ArquivoIndexado {
    caminho: String,
    assinatura: Option<Assinatura>,
    palavras_do_caminho: HashSet<String>,
    contagem: HashMap<String, u32>,
    total: u32,
}

impl ArquivoIndexado {
    fn novo(caminho: &str, conteudo: &str, assinatura: Option<Assinatura>) -> Self {
        let mut contagem: HashMap<String, u32> = HashMap::new();
        let mut total = 0u32;
        para_cada_token(conteudo, |t| {
            total += 1;
            match contagem.get_mut(t) {
                Some(n) => *n += 1,
                None => {
                    contagem.insert(t.to_string(), 1);
                }
            }
        });
        let mut palavras_do_caminho = HashSet::new();
        para_cada_token(caminho, |t| {
            palavras_do_caminho.insert(t.to_string());
        });
        ArquivoIndexado {
            caminho: caminho.to_string(),
            assinatura,
            palavras_do_caminho,
            contagem,
            total,
        }
    }
}

/// O que a montagem fez (para medir e para os avisos da tool).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Montagem {
    /// Arquivos no índice depois da montagem.
    pub arquivos: usize,
    /// Arquivos lidos e tokenizados agora.
    pub lidos: usize,
    /// Arquivos aproveitados do índice anterior (mesmo tamanho e data).
    pub reaproveitados: usize,
    /// Arquivos do índice anterior que não existem mais.
    pub removidos: usize,
    /// Tempo da varredura da árvore, em milissegundos.
    pub varredura_ms: u128,
    /// Tempo total, em milissegundos.
    pub total_ms: u128,
}

/// Índice de texto de um repositório.
pub struct IndiceTexto {
    raiz: PathBuf,
    arquivos: Vec<Arc<ArquivoIndexado>>,
    /// Em quantos arquivos cada palavra aparece no conteúdo.
    frequencia: HashMap<String, u32>,
}

/// Quais arquivos entram no ranking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Grupo {
    #[default]
    Todos,
    /// Só código de produção (sem testes).
    Codigo,
    /// Só testes.
    Testes,
}

/// Filtros do ranking. Valem para todos os arquivos.
#[derive(Debug, Clone, Default)]
pub struct Filtro {
    /// Subpasta do repositório (ex.: `ui/src/telas`).
    pub pasta: Option<String>,
    /// Extensões aceitas (ex.: `.tsx`, `rs`); vazio aceita todas as indexadas.
    pub extensoes: Vec<String>,
    pub grupo: Grupo,
}

/// Um arquivo do ranking.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidato {
    /// Caminho relativo à raiz, com `/`.
    pub caminho: String,
    pub pontuacao: f64,
    /// Termos da consulta que aparecem no conteúdo, na ordem da consulta.
    pub termos_no_conteudo: Vec<String>,
    /// Termos da consulta que aparecem no caminho.
    pub termos_no_caminho: Vec<String>,
    pub teste: bool,
}

fn extensao_do(caminho: &str) -> Option<String> {
    let nome = caminho.rsplit('/').next()?;
    let (_, ext) = nome.rsplit_once('.')?;
    Some(ext.to_ascii_lowercase())
}

fn normalizar_pasta(pasta: &str) -> String {
    pasta
        .replace('\\', "/")
        .trim_start_matches("./")
        .trim_matches('/')
        .to_string()
}

fn normalizar_extensoes(extensoes: &[String]) -> Vec<String> {
    extensoes
        .iter()
        .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|e| !e.is_empty())
        .collect()
}

impl Filtro {
    /// Diz se um caminho (relativo, com `/`) passa nos filtros de pasta e de extensão, qualquer
    /// que seja o grupo (código ou teste). Serve aos grupos que vêm do grafo (AIE-219), para que
    /// os filtros valham para todos os grupos da resposta.
    pub fn aceita_caminho(&self, caminho: &str) -> bool {
        let pasta = self
            .pasta
            .as_deref()
            .map(normalizar_pasta)
            .unwrap_or_default();
        let extensoes = normalizar_extensoes(&self.extensoes);
        let sem_grupo = Filtro {
            grupo: Grupo::Todos,
            ..self.clone()
        };
        sem_grupo.aceita(caminho, eh_teste(caminho), &pasta, &extensoes)
    }

    fn aceita(&self, caminho: &str, teste: bool, pasta: &str, extensoes: &[String]) -> bool {
        match self.grupo {
            Grupo::Codigo if teste => return false,
            Grupo::Testes if !teste => return false,
            _ => {}
        }
        if !pasta.is_empty() && caminho != pasta && !caminho.starts_with(&format!("{pasta}/")) {
            return false;
        }
        if !extensoes.is_empty() {
            match extensao_do(caminho) {
                Some(e) if extensoes.contains(&e) => {}
                _ => return false,
            }
        }
        true
    }
}

/// Varre a árvore de trabalho (respeita o `.gitignore`) e devolve os arquivos indexáveis, em
/// ordem de caminho.
fn varrer(raiz: &Path) -> Vec<Entrada> {
    let mut saida = Vec::new();
    let caminhada = ignore::WalkBuilder::new(raiz)
        .hidden(false)
        .git_ignore(true)
        .git_exclude(true)
        .require_git(false)
        .filter_entry(|e| {
            e.file_name()
                .to_str()
                .is_none_or(|nome| !PASTAS_IGNORADAS_TEXTO.contains(&nome))
        })
        .build();
    for item in caminhada.flatten() {
        if !item.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let caminho = item.path();
        let indexavel = caminho
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| EXTENSOES_TEXTO.contains(&e.to_ascii_lowercase().as_str()));
        if !indexavel {
            continue;
        }
        let Ok(meta) = item.metadata() else { continue };
        if meta.len() > TAMANHO_MAXIMO {
            continue;
        }
        let modificado_ns = meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        saida.push(Entrada {
            absoluto: caminho.to_path_buf(),
            relativo: crate::arquivos::relativo(raiz, caminho),
            assinatura: Assinatura {
                tamanho: meta.len(),
                modificado_ns,
            },
        });
    }
    saida.sort_by(|a, b| a.relativo.cmp(&b.relativo));
    saida
}

impl IndiceTexto {
    fn com_arquivos(raiz: &Path, mut arquivos: Vec<Arc<ArquivoIndexado>>) -> Self {
        arquivos.sort_by(|a, b| a.caminho.cmp(&b.caminho));
        let mut frequencia: HashMap<String, u32> = HashMap::new();
        for a in &arquivos {
            for palavra in a.contagem.keys() {
                match frequencia.get_mut(palavra.as_str()) {
                    Some(n) => *n += 1,
                    None => {
                        frequencia.insert(palavra.clone(), 1);
                    }
                }
            }
        }
        IndiceTexto {
            raiz: raiz.to_path_buf(),
            arquivos,
            frequencia,
        }
    }

    /// Monta o índice com arquivos que já estão na mão (texto de um commit, por exemplo).
    /// Os caminhos são relativos, com `/`.
    pub fn de_arquivos<'a>(
        raiz: &Path,
        arquivos: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Self {
        let lista = arquivos
            .into_iter()
            .map(|(caminho, conteudo)| Arc::new(ArquivoIndexado::novo(caminho, conteudo, None)))
            .collect();
        Self::com_arquivos(raiz, lista)
    }

    /// Monta o índice lendo a árvore de trabalho de `raiz`.
    pub fn construir(raiz: &Path) -> (Self, Montagem) {
        let inicio = Instant::now();
        let entradas = varrer(raiz);
        let varredura = inicio.elapsed();
        Self::montar(raiz, entradas, None, inicio, varredura)
    }

    /// Monta de novo reaproveitando o que não mudou em `anterior`.
    fn montar(
        raiz: &Path,
        entradas: Vec<Entrada>,
        anterior: Option<&IndiceTexto>,
        inicio: Instant,
        varredura: Duration,
    ) -> (Self, Montagem) {
        let mut antigos: HashMap<&str, &Arc<ArquivoIndexado>> = anterior
            .map(|a| a.arquivos.iter().map(|f| (f.caminho.as_str(), f)).collect())
            .unwrap_or_default();
        let mut aproveitados: Vec<Arc<ArquivoIndexado>> = Vec::new();
        let mut a_ler: Vec<&Entrada> = Vec::new();
        for e in &entradas {
            match antigos.remove(e.relativo.as_str()) {
                Some(velho) if velho.assinatura == Some(e.assinatura) => {
                    aproveitados.push(Arc::clone(velho));
                }
                _ => a_ler.push(e),
            }
        }
        let removidos = antigos.len();
        let reaproveitados = aproveitados.len();
        let lidos = a_ler.len();
        let novos = ler_em_paralelo(&a_ler);
        aproveitados.extend(novos.into_iter().map(Arc::new));
        let indice = Self::com_arquivos(raiz, aproveitados);
        let montagem = Montagem {
            arquivos: indice.arquivos.len(),
            lidos,
            reaproveitados,
            removidos,
            varredura_ms: varredura.as_millis(),
            total_ms: inicio.elapsed().as_millis(),
        };
        (indice, montagem)
    }

    /// True quando a varredura tem exatamente os mesmos arquivos, com as mesmas assinaturas.
    fn confere(&self, entradas: &[Entrada]) -> bool {
        self.arquivos.len() == entradas.len()
            && self
                .arquivos
                .iter()
                .zip(entradas)
                .all(|(a, e)| a.caminho == e.relativo && a.assinatura == Some(e.assinatura))
    }

    pub fn raiz(&self) -> &Path {
        &self.raiz
    }

    /// Quantos arquivos o índice tem.
    pub fn total_arquivos(&self) -> usize {
        self.arquivos.len()
    }

    /// Diz se o caminho (relativo, com `/`) está no índice.
    pub fn contem(&self, caminho: &str) -> bool {
        self.arquivos
            .binary_search_by(|a| a.caminho.as_str().cmp(caminho))
            .is_ok()
    }

    /// Caminhos (relativos, com `/`) de todos os arquivos do índice, em ordem de caminho
    /// (AIE-220: o Speckit cita arquivos que precisam existir no repositório).
    pub fn caminhos(&self) -> impl Iterator<Item = &str> {
        self.arquivos.iter().map(|a| a.caminho.as_str())
    }

    /// Peso IDF de um termo (0 quando ele não aparece em nenhum arquivo).
    pub fn idf(&self, termo: &str) -> f64 {
        match self.frequencia.get(termo) {
            Some(&df) if !self.arquivos.is_empty() => {
                (1.0 + self.arquivos.len() as f64 / f64::from(df)).ln()
            }
            _ => 0.0,
        }
    }

    /// Ranqueia os arquivos para os termos (já normalizados por `termos_da_consulta`) e devolve
    /// os `limite` primeiros. Pontuação por termo: IDF x (1 + ln das ocorrências), suavizada pelo
    /// tamanho do arquivo; o termo que aparece no caminho soma `3 x IDF`. Empates saem em ordem
    /// de caminho.
    pub fn ranquear(&self, termos: &[String], filtro: &Filtro, limite: usize) -> Vec<Candidato> {
        let pasta = filtro
            .pasta
            .as_deref()
            .map(normalizar_pasta)
            .unwrap_or_default();
        let extensoes = normalizar_extensoes(&filtro.extensoes);
        let pesos: Vec<f64> = termos.iter().map(|t| self.idf(t)).collect();
        let mut achados: Vec<Candidato> = Vec::new();
        for arquivo in &self.arquivos {
            let teste = eh_teste(&arquivo.caminho);
            if !filtro.aceita(&arquivo.caminho, teste, &pasta, &extensoes) {
                continue;
            }
            let divisor = 1.0 + FATOR_TAMANHO * f64::from(arquivo.total.max(1)).ln();
            let mut pontuacao = 0.0;
            let mut no_conteudo = Vec::new();
            let mut no_caminho = Vec::new();
            for (termo, idf) in termos.iter().zip(&pesos) {
                if let Some(&n) = arquivo.contagem.get(termo.as_str()) {
                    pontuacao += idf * (1.0 + f64::from(n).ln()) / divisor;
                    no_conteudo.push(termo.clone());
                }
                if arquivo.palavras_do_caminho.contains(termo.as_str()) {
                    pontuacao += PESO_CAMINHO * idf;
                    no_caminho.push(termo.clone());
                }
            }
            if pontuacao > 0.0 {
                achados.push(Candidato {
                    caminho: arquivo.caminho.clone(),
                    pontuacao,
                    termos_no_conteudo: no_conteudo,
                    termos_no_caminho: no_caminho,
                    teste,
                });
            }
        }
        achados.sort_by(|a, b| {
            b.pontuacao
                .total_cmp(&a.pontuacao)
                .then_with(|| a.caminho.cmp(&b.caminho))
        });
        achados.truncate(limite);
        achados
    }
}

/// Lê e tokeniza os arquivos em várias threads.
fn ler_em_paralelo(entradas: &[&Entrada]) -> Vec<ArquivoIndexado> {
    if entradas.is_empty() {
        return Vec::new();
    }
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 8)
        .min(entradas.len());
    let tamanho = entradas.len().div_ceil(threads);
    let mut saida = Vec::with_capacity(entradas.len());
    std::thread::scope(|escopo| {
        let tarefas: Vec<_> = entradas
            .chunks(tamanho)
            .map(|lote| {
                escopo.spawn(move || {
                    lote.iter()
                        .filter_map(|e| {
                            let bytes = fs::read(&e.absoluto).ok()?;
                            let texto = String::from_utf8_lossy(&bytes);
                            Some(ArquivoIndexado::novo(
                                &e.relativo,
                                &texto,
                                Some(e.assinatura),
                            ))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for t in tarefas {
            if let Ok(parte) = t.join() {
                saida.extend(parte);
            }
        }
    });
    saida
}

// ------------------------------------------------------------------ cache

/// Como o cache respondeu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SituacaoCache {
    /// Primeira montagem deste repositório.
    Montado,
    /// Nada mudou: o índice guardado foi devolvido.
    Reaproveitado,
    /// Arquivos mudaram: só eles foram lidos de novo.
    Atualizado,
}

/// Índices de texto guardados por repositório. A cada `obter` a árvore é varrida (só metadados)
/// e comparada com o índice guardado: arquivo novo, apagado, de outro tamanho ou de outra data
/// invalida só aquele arquivo.
#[derive(Default)]
pub struct CacheTexto {
    indices: Mutex<HashMap<PathBuf, Arc<IndiceTexto>>>,
}

impl CacheTexto {
    pub fn novo() -> Self {
        Self::default()
    }

    /// Devolve o índice em dia do repositório e o que foi feito para isso.
    pub fn obter(&self, raiz: &Path) -> (Arc<IndiceTexto>, SituacaoCache, Montagem) {
        let chave = fs::canonicalize(raiz).unwrap_or_else(|_| raiz.to_path_buf());
        // O bloqueio fica durante a montagem: duas consultas ao mesmo tempo não montam duas vezes.
        let mut guardados = self.indices.lock().unwrap_or_else(PoisonError::into_inner);
        let inicio = Instant::now();
        let entradas = varrer(raiz);
        let varredura = inicio.elapsed();
        let anterior = guardados.get(&chave).cloned();
        if let Some(a) = &anterior {
            if a.confere(&entradas) {
                let montagem = Montagem {
                    arquivos: a.arquivos.len(),
                    reaproveitados: a.arquivos.len(),
                    varredura_ms: varredura.as_millis(),
                    total_ms: inicio.elapsed().as_millis(),
                    ..Montagem::default()
                };
                return (a.clone(), SituacaoCache::Reaproveitado, montagem);
            }
        }
        let (indice, montagem) =
            IndiceTexto::montar(raiz, entradas, anterior.as_deref(), inicio, varredura);
        let indice = Arc::new(indice);
        guardados.insert(chave, indice.clone());
        let situacao = if anterior.is_some() {
            SituacaoCache::Atualizado
        } else {
            SituacaoCache::Montado
        };
        (indice, situacao, montagem)
    }

    /// Esquece o índice de um repositório.
    pub fn esquecer(&self, raiz: &Path) {
        let chave = fs::canonicalize(raiz).unwrap_or_else(|_| raiz.to_path_buf());
        self.indices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&chave);
    }
}

/// Cache único do processo (o da `code_search`).
pub fn cache_global() -> &'static CacheTexto {
    static CACHE: OnceLock<CacheTexto> = OnceLock::new();
    CACHE.get_or_init(CacheTexto::novo)
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::fs;

    fn escrever(raiz: &Path, rel: &str, texto: &str) {
        let caminho = raiz.join(rel);
        fs::create_dir_all(caminho.parent().unwrap()).unwrap();
        fs::write(caminho, texto).unwrap();
    }

    fn termos(texto: &str) -> Vec<String> {
        termos_da_consulta(texto, &[])
    }

    // ---- tokenização

    #[test]
    fn divide_camel_case_snake_case_e_kebab_case() {
        assert_eq!(tokens("groupByTime"), ["group", "by", "time"]);
        assert_eq!(tokens("ordem_modulos"), ["ordem", "modulos"]);
        assert_eq!(tokens("barra-rolagem"), ["barra", "rolagem"]);
        assert_eq!(tokens("PascalCase"), ["pascal", "case"]);
        assert_eq!(tokens("HTMLParser"), ["html", "parser"]);
        assert_eq!(tokens("SCREAMING_SNAKE"), ["screaming", "snake"]);
        assert_eq!(
            tokens("ui/src/telas/Kanban.tsx"),
            ["ui", "src", "telas", "kanban", "tsx"]
        );
        assert_eq!(tokens("v2Api"), ["v2", "api"]);
    }

    #[test]
    fn tira_acentos_e_descarta_palavras_de_uma_letra() {
        assert_eq!(
            tokens("Reordenação dos ícones"),
            ["reordenacao", "dos", "icones"]
        );
        assert_eq!(tokens("AÇÃO e a"), ["acao"]);
        assert_eq!(tokens("coração_São"), ["coracao", "sao"]);
    }

    #[test]
    fn termos_da_consulta_juntam_pedido_e_termos_sem_vazias_nem_repeticao() {
        let ia = vec![
            "groupBy".to_string(),
            "ordem".to_string(),
            "Capacity".to_string(),
        ];
        let t = termos_da_consulta("Reordenar a ordem dos ícones da barra", &ia);
        assert_eq!(
            t,
            ["reordenar", "ordem", "icones", "barra", "group", "capacity"]
        );
    }

    #[test]
    fn reconhece_arquivos_de_teste() {
        assert!(eh_teste("crates/logs/tests/modulo.rs"));
        assert!(eh_teste("ui/src/casca/ordemModulos.test.ts"));
        assert!(eh_teste("src/frontend/__tests__/a.tsx"));
        assert!(eh_teste("src\\x\\y.spec.ts"));
        assert!(eh_teste("src/foo_test.py"));
        assert!(!eh_teste("src/testador.rs"));
        assert!(!eh_teste("ui/src/contest/a.ts"));
    }

    // ---- ranking

    fn exemplo() -> IndiceTexto {
        IndiceTexto::de_arquivos(
            Path::new("."),
            [
                (
                    "ui/src/casca/BarraModulos.tsx",
                    "export function BarraModulos() { const ordem = ordemModulos(); icones }",
                ),
                (
                    "ui/src/casca/ordemModulos.ts",
                    "export function ordemModulos(lista) { return ordenar(lista) }",
                ),
                (
                    "ui/src/casca/ordemModulos.test.ts",
                    "test('ordemModulos', () => ordemModulos([]))",
                ),
                (
                    "crates/core/src/config.rs",
                    "pub struct Config { pub ordem_modulos: Vec<String>, porta: u16 }",
                ),
                (
                    "ui/src/telas/Kanban.tsx",
                    "function Kanban() { return coluna }",
                ),
                ("ui/src/estilos/casca.css", ".barra { color: red }"),
            ],
        )
    }

    #[test]
    fn o_arquivo_com_mais_termos_vem_primeiro_e_o_nome_do_arquivo_conta() {
        let i = exemplo();
        let so_codigo = Filtro {
            grupo: Grupo::Codigo,
            ..Filtro::default()
        };
        let r = i.ranquear(&termos("ordem modulos"), &so_codigo, 10);
        assert_eq!(r[0].caminho, "ui/src/casca/ordemModulos.ts");
        assert!(r.iter().all(|c| c.caminho != "ui/src/telas/Kanban.tsx"));
        let barra = i.ranquear(&termos("barra"), &Filtro::default(), 10);
        assert_eq!(barra[0].caminho, "ui/src/casca/BarraModulos.tsx");
        assert_eq!(barra[0].termos_no_caminho, ["barra"]);
        assert!(barra
            .iter()
            .any(|c| c.caminho == "ui/src/estilos/casca.css"));
    }

    #[test]
    fn palavra_rara_pesa_mais_que_palavra_comum() {
        let i = IndiceTexto::de_arquivos(
            Path::new("."),
            [
                ("b1.ts", "comum comum"),
                ("b2.ts", "comum comum"),
                ("b3.ts", "comum comum"),
                ("c.ts", "raro"),
            ],
        );
        let r = i.ranquear(&termos("comum raro"), &Filtro::default(), 10);
        assert_eq!(r[0].caminho, "c.ts");
    }

    #[test]
    fn identificador_dividido_e_achado_por_qualquer_pedaco() {
        let i = exemplo();
        let r = i.ranquear(&termos("modulos"), &Filtro::default(), 10);
        assert!(r.iter().any(|c| c.caminho == "crates/core/src/config.rs"));
        assert_eq!(r[0].termos_no_conteudo, ["modulos"]);
    }

    #[test]
    fn filtros_de_grupo_pasta_e_extensao() {
        let i = exemplo();
        let t = termos("ordem modulos");
        let codigo = i.ranquear(
            &t,
            &Filtro {
                grupo: Grupo::Codigo,
                ..Filtro::default()
            },
            10,
        );
        assert!(codigo.iter().all(|c| !c.teste));
        let testes = i.ranquear(
            &t,
            &Filtro {
                grupo: Grupo::Testes,
                ..Filtro::default()
            },
            10,
        );
        assert_eq!(testes.len(), 1);
        assert_eq!(testes[0].caminho, "ui/src/casca/ordemModulos.test.ts");
        let pasta = i.ranquear(
            &t,
            &Filtro {
                pasta: Some("crates\\core/".into()),
                ..Filtro::default()
            },
            10,
        );
        assert_eq!(pasta.len(), 1);
        let ext = i.ranquear(
            &t,
            &Filtro {
                extensoes: vec![".RS".into()],
                ..Filtro::default()
            },
            10,
        );
        assert_eq!(ext.len(), 1);
        assert_eq!(ext[0].caminho, "crates/core/src/config.rs");
        // A pasta casa por segmento: `ui/src/cas` não é `ui/src/casca`.
        let parcial = i.ranquear(
            &t,
            &Filtro {
                pasta: Some("ui/src/cas".into()),
                ..Filtro::default()
            },
            10,
        );
        assert!(parcial.is_empty());
    }

    #[test]
    fn limite_corta_a_lista_e_consulta_sem_acerto_volta_vazia() {
        let i = exemplo();
        assert_eq!(
            i.ranquear(&termos("ordem modulos"), &Filtro::default(), 2)
                .len(),
            2
        );
        assert!(i
            .ranquear(&termos("inexistente"), &Filtro::default(), 5)
            .is_empty());
        assert!(i.ranquear(&[], &Filtro::default(), 5).is_empty());
    }

    #[test]
    fn empate_sai_em_ordem_de_caminho() {
        let i = IndiceTexto::de_arquivos(
            Path::new("."),
            [("b.ts", "alfa"), ("a.ts", "alfa"), ("c.ts", "beta")],
        );
        let r = i.ranquear(&termos("alfa"), &Filtro::default(), 5);
        let nomes: Vec<&str> = r.iter().map(|c| c.caminho.as_str()).collect();
        assert_eq!(nomes, ["a.ts", "b.ts"]);
    }

    // ---- varredura e cache

    #[test]
    fn a_varredura_respeita_extensoes_pastas_ignoradas_tamanho_e_gitignore() {
        let dir = tempfile::TempDir::new().unwrap();
        let raiz = dir.path();
        escrever(raiz, "src/a.ts", "alfa");
        escrever(raiz, "src/b.css", ".alfa {}");
        escrever(raiz, "src/c.html", "<p>alfa</p>");
        escrever(raiz, "src/d.md", "alfa");
        escrever(raiz, "node_modules/x/e.ts", "alfa");
        escrever(raiz, "target/debug/f.rs", "alfa");
        escrever(raiz, ".claude/g.py", "alfa");
        escrever(raiz, "src-tauri/gen/h.rs", "alfa");
        escrever(raiz, "coverage/i.js", "alfa");
        escrever(raiz, "grande.ts", &"alfa ".repeat(90_000));
        escrever(raiz, "ignorado/j.ts", "alfa");
        escrever(raiz, ".gitignore", "ignorado/\n");
        let (indice, montagem) = IndiceTexto::construir(raiz);
        let r = indice.ranquear(&termos("alfa"), &Filtro::default(), 20);
        let mut nomes: Vec<&str> = r.iter().map(|c| c.caminho.as_str()).collect();
        nomes.sort_unstable();
        assert_eq!(nomes, ["src/a.ts", "src/b.css", "src/c.html"]);
        assert_eq!(montagem.arquivos, 3);
        assert_eq!(montagem.lidos, 3);
        assert!(indice.contem("src/a.ts"));
        assert!(!indice.contem("grande.ts"));
    }

    #[test]
    fn o_cache_reaproveita_e_invalida_so_o_que_mudou() {
        let dir = tempfile::TempDir::new().unwrap();
        let raiz = dir.path();
        escrever(raiz, "src/a.ts", "function alfa() {}");
        escrever(raiz, "src/b.rs", "fn beta() {}");
        let cache = CacheTexto::novo();

        let (i1, s1, m1) = cache.obter(raiz);
        assert_eq!(s1, SituacaoCache::Montado);
        assert_eq!((m1.arquivos, m1.lidos), (2, 2));

        let (i2, s2, m2) = cache.obter(raiz);
        assert_eq!(s2, SituacaoCache::Reaproveitado);
        assert!(Arc::ptr_eq(&i1, &i2));
        assert_eq!((m2.lidos, m2.reaproveitados), (0, 2));

        // Arquivo editado (outro tamanho): só ele é lido de novo e a consulta vê o texto novo.
        escrever(raiz, "src/a.ts", "function gama() { return 1 }");
        let (i3, s3, m3) = cache.obter(raiz);
        assert_eq!(s3, SituacaoCache::Atualizado);
        assert_eq!((m3.lidos, m3.reaproveitados, m3.removidos), (1, 1, 0));
        assert!(i3
            .ranquear(&termos("alfa"), &Filtro::default(), 5)
            .is_empty());
        assert_eq!(
            i3.ranquear(&termos("gama"), &Filtro::default(), 5)[0].caminho,
            "src/a.ts"
        );

        // Arquivo novo e arquivo apagado.
        escrever(raiz, "src/c.tsx", "const delta = 1");
        fs::remove_file(raiz.join("src/b.rs")).unwrap();
        let (i4, s4, m4) = cache.obter(raiz);
        assert_eq!(s4, SituacaoCache::Atualizado);
        assert_eq!((m4.lidos, m4.reaproveitados, m4.removidos), (1, 1, 1));
        assert!(i4.contem("src/c.tsx") && !i4.contem("src/b.rs"));
        assert!(i4
            .ranquear(&termos("beta"), &Filtro::default(), 5)
            .is_empty());

        // Mudança em pasta ignorada ou em arquivo que não é código não invalida nada.
        escrever(raiz, "node_modules/x/z.ts", "alfa");
        escrever(raiz, "LEIA-ME.md", "alfa");
        let (i5, s5, _) = cache.obter(raiz);
        assert_eq!(s5, SituacaoCache::Reaproveitado);
        assert!(Arc::ptr_eq(&i4, &i5));

        // Esquecer força uma montagem nova.
        cache.esquecer(raiz);
        let (_, s6, m6) = cache.obter(raiz);
        assert_eq!(s6, SituacaoCache::Montado);
        assert_eq!(m6.lidos, 2);
    }

    #[test]
    fn repositorio_sem_arquivos_indexaveis_responde_vazio() {
        let dir = tempfile::TempDir::new().unwrap();
        let (indice, montagem) = IndiceTexto::construir(dir.path());
        assert_eq!(montagem.arquivos, 0);
        assert!(indice
            .ranquear(&termos("alfa"), &Filtro::default(), 5)
            .is_empty());
    }
}
