//! Índice próprio do computador todo (só depois de a pessoa ativar): nomes de todos os arquivos dos
//! discos locais e o texto de documentos e código até um tamanho máximo, num SQLite com FTS5.
//! Roda em segundo plano, com prioridade baixa, pausa e lista de exclusões editável. Pula pastas
//! de sistema (Windows, Program Files, AppData, node_modules, lixeira...) e, sempre, arquivos de
//! credenciais.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use notify::event::AccessKind;
use notify::{Event, EventKind, RecursiveMode, Watcher};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::config::ConfigIndiceComputador;
use crate::credenciais::eh_sensivel;
use crate::fontes::{Achado, EnvioExterno, Fonte, Link, Origem, TipoLink};

/// Extensões cujo texto entra no índice (além de docx e pdf).
const EXTENSOES_TEXTO: &[&str] = &[
    "txt",
    "md",
    "markdown",
    "csv",
    "tsv",
    "json",
    "jsonc",
    "yaml",
    "yml",
    "toml",
    "ini",
    "cfg",
    "conf",
    "xml",
    "html",
    "htm",
    "css",
    "scss",
    "js",
    "mjs",
    "cjs",
    "ts",
    "tsx",
    "jsx",
    "py",
    "rs",
    "go",
    "java",
    "kt",
    "kts",
    "cs",
    "cpp",
    "cc",
    "c",
    "h",
    "hpp",
    "sql",
    "sh",
    "ps1",
    "psm1",
    "bat",
    "cmd",
    "rb",
    "php",
    "swift",
    "vue",
    "svelte",
    "lua",
    "r",
    "dart",
    "scala",
    "gradle",
    "properties",
    "tex",
    "rst",
    "adoc",
    "log",
];

/// Máximo de caracteres de texto guardados por arquivo.
const MAX_TEXTO: usize = 100_000;
/// Tempo sem eventos novos antes de aplicar o lote do observador.
const ESPERA_QUIETA_WATCHER: Duration = Duration::from_millis(300);
/// Limite entre o primeiro evento de uma rajada e a aplicação do lote.
const ESPERA_MAXIMA_WATCHER: Duration = Duration::from_secs(3);
/// Intervalo da varredura incremental de segurança (10 min).
const REDE_DE_SEGURANCA: Duration = Duration::from_secs(600);

/// Estado do índice para a interface.
#[derive(Debug, Clone, Serialize, Default, PartialEq, Eq)]
pub struct EstadoIndicePc {
    pub ativo: bool,
    pub rodando: bool,
    pub pausado: bool,
    pub arquivos: u64,
    pub com_texto: u64,
    pub pasta_atual: Option<String>,
    pub ultima_conclusao: Option<String>,
    pub erro: Option<String>,
}

type Aviso = Arc<dyn Fn(EstadoIndicePc) + Send + Sync>;

/// O índice do computador (um por app).
pub struct IndicePc {
    banco: PathBuf,
    rodando: AtomicBool,
    pausado: AtomicBool,
    cancelar: AtomicBool,
    monitorando: AtomicBool,
    parar_monitor: AtomicBool,
    arquivos: AtomicU64,
    com_texto: AtomicU64,
    pasta_atual: Mutex<Option<String>>,
    erro: Mutex<Option<String>>,
    aviso: Mutex<Option<Aviso>>,
    /// Pastas que a busca por nome enxerga mesmo dentro de uma exclusão (o motor, em AppData).
    liberadas: Mutex<Vec<PathBuf>>,
}

fn agora_segundos() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Abre o banco e cria as tabelas.
pub fn abrir_banco(caminho: &Path) -> Result<Connection, String> {
    if let Some(pai) = caminho.parent() {
        fs::create_dir_all(pai).map_err(|e| e.to_string())?;
    }
    let banco = Connection::open(caminho).map_err(|e| e.to_string())?;
    banco
        .execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS arquivos(
                id INTEGER PRIMARY KEY,
                caminho TEXT UNIQUE NOT NULL,
                tamanho INTEGER NOT NULL,
                mtime INTEGER NOT NULL,
                com_texto INTEGER NOT NULL,
                visto INTEGER NOT NULL);
             CREATE VIRTUAL TABLE IF NOT EXISTS busca USING fts5(
                nome, caminho, texto, tokenize = 'unicode61 remove_diacritics 2');
             CREATE TABLE IF NOT EXISTS meta(chave TEXT PRIMARY KEY, valor TEXT NOT NULL);",
        )
        .map_err(|e| e.to_string())?;
    Ok(banco)
}

/// O caminho cai numa exclusão: nome de pasta igual a um item, ou dentro de um caminho absoluto.
pub fn excluido(caminho: &Path, exclusoes: &[String]) -> bool {
    let texto = caminho
        .display()
        .to_string()
        .to_lowercase()
        .replace('/', "\\");
    for item in exclusoes {
        let item_l = item.to_lowercase().replace('/', "\\");
        let item_l = item_l.trim_end_matches('\\');
        if item_l.is_empty() {
            continue;
        }
        let absoluto = item_l.len() >= 2 && item_l.as_bytes()[1] == b':';
        if absoluto {
            if texto == item_l || texto.starts_with(&format!("{item_l}\\")) {
                return true;
            }
        } else if caminho
            .components()
            .any(|c| c.as_os_str().to_string_lossy().to_lowercase() == item_l)
        {
            return true;
        }
    }
    false
}

/// Discos locais fixos (C:\, D:\ ...).
pub fn discos_locais() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
        const DRIVE_FIXED: u32 = 3;
        // SAFETY: chamada sem parâmetros.
        let mascara = unsafe { GetLogicalDrives() };
        (0..26u8)
            .filter(|i| mascara & (1 << i) != 0)
            .map(|i| format!("{}:\\", (b'A' + i) as char))
            .filter(|raiz| {
                let largo: Vec<u16> = raiz.encode_utf16().chain(std::iter::once(0)).collect();
                // SAFETY: string terminada em NUL válida durante a chamada.
                unsafe { GetDriveTypeW(PCWSTR(largo.as_ptr())) == DRIVE_FIXED }
            })
            .map(PathBuf::from)
            .collect()
    }
    #[cfg(not(windows))]
    {
        vec![PathBuf::from("/")]
    }
}

/// Extrai o texto de um arquivo (texto puro, docx ou pdf); `None` quando não vale ler.
pub fn extrair_texto(caminho: &Path, tamanho: u64, max_bytes: u64) -> Option<String> {
    if tamanho == 0 || tamanho > max_bytes {
        return None;
    }
    let ext = caminho.extension()?.to_string_lossy().to_lowercase();
    let texto = match ext.as_str() {
        "docx" => {
            let bytes = fs::read(caminho).ok()?;
            ai_ecosystem_index::leitor_docx::analisar_docx(&bytes)
                .ok()?
                .into_iter()
                .map(|p| p.texto)
                .collect::<Vec<_>>()
                .join("\n")
        }
        "pdf" => {
            let bytes = fs::read(caminho).ok()?;
            ai_ecosystem_index::leitor_pdf::extrair_paginas_pdf(&bytes)
                .ok()?
                .join("\n")
        }
        e if EXTENSOES_TEXTO.contains(&e) => {
            let bytes = fs::read(caminho).ok()?;
            if bytes.iter().take(8192).any(|&b| b == 0) {
                return None;
            }
            String::from_utf8_lossy(&bytes).into_owned()
        }
        _ => return None,
    };
    let texto = texto.trim();
    if texto.is_empty() {
        return None;
    }
    Some(crate::cortar(texto, MAX_TEXTO))
}

/// Teto de entradas lidas nas pastas liberadas a cada busca (elas são pequenas).
const MAX_VISTOS_LIBERADAS: usize = 5_000;

/// Nomes de arquivo que a consulta pode estar citando: termos compostos (`llama-server`,
/// `motor_local.rs`) e pares de palavras vizinhas (`llama server`).
pub fn nomes_na_consulta(consulta: &str) -> Vec<String> {
    let termos: Vec<String> = consulta
        .to_lowercase()
        .split_whitespace()
        .map(|t| t.trim_matches(|c: char| !c.is_alphanumeric()).to_string())
        .filter(|t| !t.is_empty())
        .collect();
    let mut nomes: Vec<String> = termos
        .iter()
        .filter(|t| t.chars().count() >= 4 && t.contains(['-', '_', '.']))
        .cloned()
        .collect();
    for par in termos.windows(2) {
        if par.iter().all(|t| t.chars().all(char::is_alphanumeric)) {
            nomes.push(format!("{}-{}", par[0], par[1]));
            nomes.push(format!("{}_{}", par[0], par[1]));
        }
    }
    nomes.truncate(24);
    nomes
}

/// O nome do arquivo, com ou sem a extensão, é um dos citados.
fn nome_citado(nome: &str, citados: &[String]) -> bool {
    let nome = nome.to_lowercase();
    let sem_extensao = nome.rsplit_once('.').map_or(nome.as_str(), |(n, _)| n);
    citados.iter().any(|c| *c == nome || c == sem_extensao)
}

/// Achado de um arquivo localizado só pelo nome: o trecho é o caminho.
fn achado_por_nome(caminho: String, nome: String) -> Achado {
    Achado {
        origem: Origem::Computador,
        titulo: nome,
        trecho: caminho.clone(),
        link: Link {
            tipo: TipoLink::Arquivo,
            alvo: caminho,
        },
        linha: None,
    }
}

/// Monta a expressão FTS5: cada palavra com prefixo, todas obrigatórias (ou qualquer uma).
pub fn expressao_fts(consulta: &str, qualquer: bool) -> Option<String> {
    let palavras: Vec<String> = consulta
        .split(|c: char| !c.is_alphanumeric())
        .filter(|p| p.chars().count() >= 2)
        .take(12)
        .map(|p| format!("\"{}\"*", p.replace('"', "")))
        .collect();
    if palavras.is_empty() {
        return None;
    }
    Some(palavras.join(if qualquer { " OR " } else { " " }))
}

impl IndicePc {
    pub fn novo(banco: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            banco,
            rodando: AtomicBool::new(false),
            pausado: AtomicBool::new(false),
            cancelar: AtomicBool::new(false),
            monitorando: AtomicBool::new(false),
            parar_monitor: AtomicBool::new(false),
            arquivos: AtomicU64::new(0),
            com_texto: AtomicU64::new(0),
            pasta_atual: Mutex::new(None),
            erro: Mutex::new(None),
            aviso: Mutex::new(None),
            liberadas: Mutex::new(Vec::new()),
        })
    }

    /// Pastas pequenas que a busca por nome lê na hora, mesmo dentro de uma exclusão. Servem para
    /// o motor da IA local, instalado em `AppData`.
    pub fn definir_pastas_liberadas(&self, pastas: Vec<PathBuf>) {
        *self
            .liberadas
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = pastas;
    }

    /// Arquivos das pastas liberadas cujo nome foi citado ou cujo caminho tem todas as palavras.
    fn achar_nas_liberadas(&self, consulta: &str, nomes: &[String]) -> Vec<PathBuf> {
        let palavras: Vec<String> = consulta
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|p| p.chars().count() >= 2)
            .map(str::to_string)
            .collect();
        let mut pilha = self
            .liberadas
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut achados = Vec::new();
        let mut vistos = 0usize;
        while let Some(pasta) = pilha.pop() {
            let Ok(entradas) = fs::read_dir(&pasta) else {
                continue;
            };
            for entrada in entradas.flatten() {
                vistos += 1;
                let caminho = entrada.path();
                let Ok(tipo) = entrada.file_type() else {
                    continue;
                };
                if tipo.is_symlink() || eh_sensivel(&caminho) {
                    continue;
                }
                if tipo.is_dir() {
                    pilha.push(caminho);
                    continue;
                }
                let nome = entrada.file_name().to_string_lossy().into_owned();
                let texto = caminho.display().to_string().to_lowercase();
                if nome_citado(&nome, nomes)
                    || (!palavras.is_empty() && palavras.iter().all(|p| texto.contains(p)))
                {
                    achados.push(caminho);
                }
            }
            if vistos > MAX_VISTOS_LIBERADAS {
                break;
            }
        }
        // Quem tem o nome citado vem primeiro.
        achados.sort_by_key(|c| {
            let nome = c.file_name().map(|n| n.to_string_lossy().into_owned());
            (!nome.is_some_and(|n| nome_citado(&n, nomes)), c.clone())
        });
        achados
    }

    /// Arquivos cujo nome a consulta cita, mesmo que as outras palavras não batam. Sem isto, um
    /// executável (sem texto) some quando qualquer documento contém todas as palavras.
    fn buscar_por_nome(
        &self,
        banco: &Connection,
        nomes: &[String],
    ) -> Result<Vec<(String, String)>, String> {
        let mut stmt = banco
            .prepare(
                "SELECT busca.caminho, busca.nome FROM busca
                 JOIN arquivos ON arquivos.id = busca.rowid
                 WHERE busca MATCH ?1 ORDER BY arquivos.mtime DESC LIMIT 200",
            )
            .map_err(|e| e.to_string())?;
        let mut achados: Vec<(String, String)> = Vec::new();
        for citado in nomes {
            let Some(expr) = expressao_fts(citado, false) else {
                continue;
            };
            let linhas = stmt
                .query_map([format!("nome : ({expr})")], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(|e| e.to_string())?;
            for (caminho, nome) in linhas.flatten() {
                if nome_citado(&nome, std::slice::from_ref(citado))
                    && !eh_sensivel(Path::new(&caminho))
                    && !achados.iter().any(|(c, _)| *c == caminho)
                {
                    achados.push((caminho, nome));
                }
            }
        }
        Ok(achados)
    }

    /// Define a função chamada a cada mudança de estado (a interface recebe por evento).
    pub fn definir_aviso(&self, aviso: Aviso) {
        *self.aviso.lock().unwrap_or_else(PoisonError::into_inner) = Some(aviso);
    }

    fn meta(&self, chave: &str) -> Option<String> {
        let banco = Connection::open(&self.banco).ok()?;
        banco
            .query_row("SELECT valor FROM meta WHERE chave = ?1", [chave], |r| {
                r.get(0)
            })
            .optional()
            .ok()
            .flatten()
    }

    /// Estado atual (contagens do banco quando parado).
    pub fn estado(&self, ativo: bool) -> EstadoIndicePc {
        let rodando = self.rodando.load(Ordering::Relaxed);
        let (arquivos, com_texto) = if rodando {
            (
                self.arquivos.load(Ordering::Relaxed),
                self.com_texto.load(Ordering::Relaxed),
            )
        } else if self.banco.exists() {
            Connection::open(&self.banco)
                .ok()
                .and_then(|b| {
                    b.query_row(
                        "SELECT COUNT(*), COALESCE(SUM(com_texto), 0) FROM arquivos",
                        [],
                        |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
                    )
                    .ok()
                })
                .unwrap_or((0, 0))
        } else {
            (0, 0)
        };
        EstadoIndicePc {
            ativo,
            rodando,
            pausado: self.pausado.load(Ordering::Relaxed),
            arquivos,
            com_texto,
            pasta_atual: self
                .pasta_atual
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
            ultima_conclusao: self.meta("ultima_conclusao"),
            erro: self
                .erro
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        }
    }

    fn avisar(&self) {
        let aviso = self
            .aviso
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(aviso) = aviso {
            aviso(self.estado(true));
        }
    }

    pub fn pausar(&self) {
        self.pausado.store(true, Ordering::Relaxed);
        self.avisar();
    }

    pub fn retomar(&self) {
        self.pausado.store(false, Ordering::Relaxed);
        self.avisar();
    }

    pub fn rodando(&self) -> bool {
        self.rodando.load(Ordering::Relaxed)
    }

    /// Para a indexação em curso e o observador em segundo plano (sem apagar nada).
    pub fn parar(&self) {
        self.cancelar.store(true, Ordering::Relaxed);
        self.parar_monitor.store(true, Ordering::Relaxed);
        self.pausado.store(false, Ordering::Relaxed);
    }

    /// Para e apaga o banco do índice.
    pub fn limpar(&self) -> Result<(), String> {
        self.parar();
        for _ in 0..100 {
            if !self.rodando() && !self.monitorando.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        for sufixo in ["", "-wal", "-shm"] {
            let mut nome = self.banco.as_os_str().to_os_string();
            nome.push(sufixo);
            let caminho = PathBuf::from(nome);
            if caminho.exists() {
                fs::remove_file(&caminho).map_err(|e| e.to_string())?;
            }
        }
        self.arquivos.store(0, Ordering::Relaxed);
        self.com_texto.store(0, Ordering::Relaxed);
        *self.erro.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.avisar();
        Ok(())
    }

    /// Começa uma rodada de indexação em segundo plano (não faz nada se já estiver rodando).
    pub fn iniciar(self: &Arc<Self>, config: ConfigIndiceComputador, raizes: Vec<PathBuf>) {
        if self.rodando.swap(true, Ordering::SeqCst) {
            return;
        }
        self.cancelar.store(false, Ordering::Relaxed);
        self.pausado.store(false, Ordering::Relaxed);
        let eu = Arc::clone(self);
        let iniciado = std::thread::Builder::new()
            .name("busca-indice-pc".to_string())
            .spawn(move || {
                prioridade_baixa();
                let resultado = eu.indexar(&config, &raizes);
                let ok = resultado.is_ok();
                *eu.erro.lock().unwrap_or_else(PoisonError::into_inner) = resultado.err();
                *eu.pasta_atual
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = None;
                eu.rodando.store(false, Ordering::SeqCst);
                eu.avisar();
                if ok && config.ativo && !eu.cancelar.load(Ordering::Relaxed) {
                    eu.iniciar_monitoramento(config, raizes);
                }
            });
        if iniciado.is_err() {
            self.rodando.store(false, Ordering::SeqCst);
        }
    }

    /// Atualiza ou remove um lote de caminhos no banco SQLite FTS5 (usado pelo observador).
    pub fn atualizar_caminhos(
        &self,
        config: &ConfigIndiceComputador,
        caminhos: &[PathBuf],
    ) -> Result<(), String> {
        if caminhos.is_empty() {
            return Ok(());
        }
        let mut banco = abrir_banco(&self.banco)?;
        let marca = agora_segundos();
        let max_bytes = u64::from(config.tamanho_max_mb) * 1024 * 1024;
        let tx = banco.transaction().map_err(|e| e.to_string())?;
        for caminho in caminhos {
            if excluido(caminho, &config.exclusoes) || eh_sensivel(caminho) {
                continue;
            }
            let texto_caminho = caminho.display().to_string();
            let meta = fs::symlink_metadata(caminho).ok();
            match meta {
                Some(m) if m.file_type().is_symlink() => continue,
                Some(m) if m.is_dir() => continue,
                Some(m) if m.is_file() => {
                    let tamanho = m.len();
                    let mtime = m
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0);
                    let existente: Option<(i64, i64, i64)> = tx
                        .query_row(
                            "SELECT id, tamanho, mtime FROM arquivos WHERE caminho = ?1",
                            [&texto_caminho],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()
                        .map_err(|e| e.to_string())?;
                    if let Some((_, t, mt)) = existente {
                        if t as u64 == tamanho && mt == mtime {
                            continue;
                        }
                    }
                    let texto = extrair_texto(caminho, tamanho, max_bytes);
                    let nome = caminho
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let com = texto.is_some();
                    let id = match existente {
                        Some((id, ..)) => {
                            tx.execute(
                                "UPDATE arquivos SET tamanho = ?1, mtime = ?2, com_texto = ?3, visto = ?4 WHERE id = ?5",
                                params![tamanho as i64, mtime, com as i64, marca, id],
                            )
                            .map_err(|e| e.to_string())?;
                            tx.execute("DELETE FROM busca WHERE rowid = ?1", [id])
                                .map_err(|e| e.to_string())?;
                            id
                        }
                        None => {
                            tx.execute(
                                "INSERT INTO arquivos(caminho, tamanho, mtime, com_texto, visto) VALUES (?1, ?2, ?3, ?4, ?5)",
                                params![texto_caminho, tamanho as i64, mtime, com as i64, marca],
                            )
                            .map_err(|e| e.to_string())?;
                            tx.last_insert_rowid()
                        }
                    };
                    tx.execute(
                        "INSERT INTO busca(rowid, nome, caminho, texto) VALUES (?1, ?2, ?3, ?4)",
                        params![id, nome, texto_caminho, texto.unwrap_or_default()],
                    )
                    .map_err(|e| e.to_string())?;
                }
                _ => {
                    let prefixo_barra =
                        format!("{}\\%", texto_caminho.trim_end_matches(['\\', '/']));
                    let prefixo_fwd = format!("{}/%", texto_caminho.trim_end_matches(['\\', '/']));
                    tx.execute(
                        "DELETE FROM busca WHERE rowid IN (SELECT id FROM arquivos WHERE caminho = ?1 OR caminho LIKE ?2 OR caminho LIKE ?3)",
                        params![texto_caminho, prefixo_barra, prefixo_fwd],
                    )
                    .map_err(|e| e.to_string())?;
                    tx.execute(
                        "DELETE FROM arquivos WHERE caminho = ?1 OR caminho LIKE ?2 OR caminho LIKE ?3",
                        params![texto_caminho, prefixo_barra, prefixo_fwd],
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Mantém o índice atualizado via observador (`notify`) nas raízes e varredura incremental
    /// de segurança a cada 10 minutos. Não faz nada se já estiver monitorando.
    pub fn iniciar_monitoramento(
        self: &Arc<Self>,
        config: ConfigIndiceComputador,
        raizes: Vec<PathBuf>,
    ) {
        if !config.ativo || raizes.is_empty() {
            return;
        }
        if self.monitorando.swap(true, Ordering::SeqCst) {
            return;
        }
        self.parar_monitor.store(false, Ordering::Relaxed);
        let eu = Arc::clone(self);
        let iniciado = std::thread::Builder::new()
            .name("busca-indice-pc-vigia".to_string())
            .spawn(move || {
                prioridade_baixa();
                let (tx, rx) = mpsc::channel::<Result<Event, notify::Error>>();
                let mut vigia = notify::recommended_watcher(move |res| {
                    let _ = tx.send(res);
                })
                .ok();
                if let Some(ref mut v) = vigia {
                    for raiz in &raizes {
                        if raiz.is_dir() {
                            let _ = v.watch(raiz, RecursiveMode::Recursive);
                        }
                    }
                }
                let mut pendentes: BTreeSet<PathBuf> = BTreeSet::new();
                let mut primeiro: Option<Instant> = None;
                let mut ultimo: Option<Instant> = None;
                let mut proxima_rede = Instant::now() + REDE_DE_SEGURANCA;

                while !eu.parar_monitor.load(Ordering::Relaxed)
                    && !eu.cancelar.load(Ordering::Relaxed)
                {
                    let agora = Instant::now();
                    let espera_lote = match (primeiro, ultimo) {
                        (Some(p), Some(u)) => {
                            let quieta = ESPERA_QUIETA_WATCHER
                                .saturating_sub(agora.saturating_duration_since(u));
                            let maxima = ESPERA_MAXIMA_WATCHER
                                .saturating_sub(agora.saturating_duration_since(p));
                            quieta.min(maxima)
                        }
                        _ => Duration::from_secs(1),
                    };
                    let espera_rede = proxima_rede.saturating_duration_since(agora);
                    let timeout = espera_lote.min(espera_rede);

                    match rx.recv_timeout(timeout) {
                        Ok(Ok(evento)) => {
                            if matches!(
                                evento.kind,
                                EventKind::Access(
                                    AccessKind::Open(_) | AccessKind::Read | AccessKind::Close(_)
                                )
                            ) {
                                continue;
                            }
                            for p in evento.paths {
                                if !excluido(&p, &config.exclusoes) && !eh_sensivel(&p) {
                                    pendentes.insert(p);
                                }
                            }
                            if !pendentes.is_empty() {
                                let t = Instant::now();
                                primeiro.get_or_insert(t);
                                ultimo = Some(t);
                            }
                        }
                        Ok(Err(_)) | Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }

                    let agora = Instant::now();
                    let aplicar_lote = match (primeiro, ultimo) {
                        (Some(p), Some(u)) => {
                            agora.duration_since(u) >= ESPERA_QUIETA_WATCHER
                                || agora.duration_since(p) >= ESPERA_MAXIMA_WATCHER
                        }
                        _ => false,
                    };
                    if aplicar_lote && !eu.pausado.load(Ordering::Relaxed) {
                        let lote: Vec<PathBuf> =
                            std::mem::take(&mut pendentes).into_iter().collect();
                        primeiro = None;
                        ultimo = None;
                        if let Err(e) = eu.atualizar_caminhos(&config, &lote) {
                            *eu.erro.lock().unwrap_or_else(PoisonError::into_inner) = Some(e);
                        } else {
                            eu.avisar();
                        }
                    }

                    if Instant::now() >= proxima_rede {
                        proxima_rede = Instant::now() + REDE_DE_SEGURANCA;
                        if !eu.pausado.load(Ordering::Relaxed)
                            && !eu.rodando.swap(true, Ordering::SeqCst)
                        {
                            let res = eu.indexar(&config, &raizes);
                            *eu.erro.lock().unwrap_or_else(PoisonError::into_inner) = res.err();
                            *eu.pasta_atual
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner) = None;
                            eu.rodando.store(false, Ordering::SeqCst);
                            eu.avisar();
                        }
                    }
                }
                drop(vigia);
                eu.monitorando.store(false, Ordering::SeqCst);
            });
        if iniciado.is_err() {
            self.monitorando.store(false, Ordering::SeqCst);
        }
    }

    /// Indexa na thread atual (usado pela thread de fundo e pelos testes).
    pub fn indexar(
        &self,
        config: &ConfigIndiceComputador,
        raizes: &[PathBuf],
    ) -> Result<(), String> {
        let mut banco = abrir_banco(&self.banco)?;
        let marca = agora_segundos();
        let max_bytes = u64::from(config.tamanho_max_mb) * 1024 * 1024;
        self.arquivos.store(0, Ordering::Relaxed);
        self.com_texto.store(0, Ordering::Relaxed);
        let mut pilha: Vec<PathBuf> = raizes.to_vec();
        let mut lote = 0usize;
        let mut tx = banco.transaction().map_err(|e| e.to_string())?;
        let mut ultimo_aviso = std::time::Instant::now();
        while let Some(pasta) = pilha.pop() {
            while self.pausado.load(Ordering::Relaxed) && !self.cancelar.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(300));
            }
            if self.cancelar.load(Ordering::Relaxed) {
                tx.commit().map_err(|e| e.to_string())?;
                return Err("Indexação interrompida.".to_string());
            }
            *self
                .pasta_atual
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(pasta.display().to_string());
            let Ok(entradas) = fs::read_dir(&pasta) else {
                continue;
            };
            for entrada in entradas.flatten() {
                let caminho = entrada.path();
                let Ok(tipo) = entrada.file_type() else {
                    continue;
                };
                if tipo.is_symlink()
                    || excluido(&caminho, &config.exclusoes)
                    || eh_sensivel(&caminho)
                {
                    continue;
                }
                if tipo.is_dir() {
                    pilha.push(caminho);
                    continue;
                }
                let Ok(meta) = entrada.metadata() else {
                    continue;
                };
                let tamanho = meta.len();
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                let texto_caminho = caminho.display().to_string();
                let existente: Option<(i64, i64, i64, i64)> = tx
                    .query_row(
                        "SELECT id, tamanho, mtime, com_texto FROM arquivos WHERE caminho = ?1",
                        [&texto_caminho],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?;
                let com_texto = match existente {
                    Some((id, t, m, com)) if t as u64 == tamanho && m == mtime => {
                        tx.execute(
                            "UPDATE arquivos SET visto = ?1 WHERE id = ?2",
                            params![marca, id],
                        )
                        .map_err(|e| e.to_string())?;
                        com == 1
                    }
                    outro => {
                        let texto = extrair_texto(&caminho, tamanho, max_bytes);
                        let nome = caminho
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let com = texto.is_some();
                        let id = match outro {
                            Some((id, ..)) => {
                                tx.execute(
                                    "UPDATE arquivos SET tamanho = ?1, mtime = ?2, com_texto = ?3, visto = ?4 WHERE id = ?5",
                                    params![tamanho as i64, mtime, com as i64, marca, id],
                                )
                                .map_err(|e| e.to_string())?;
                                tx.execute("DELETE FROM busca WHERE rowid = ?1", [id])
                                    .map_err(|e| e.to_string())?;
                                id
                            }
                            None => {
                                tx.execute(
                                    "INSERT INTO arquivos(caminho, tamanho, mtime, com_texto, visto) VALUES (?1, ?2, ?3, ?4, ?5)",
                                    params![texto_caminho, tamanho as i64, mtime, com as i64, marca],
                                )
                                .map_err(|e| e.to_string())?;
                                tx.last_insert_rowid()
                            }
                        };
                        tx.execute(
                            "INSERT INTO busca(rowid, nome, caminho, texto) VALUES (?1, ?2, ?3, ?4)",
                            params![id, nome, texto_caminho, texto.unwrap_or_default()],
                        )
                        .map_err(|e| e.to_string())?;
                        com
                    }
                };
                self.arquivos.fetch_add(1, Ordering::Relaxed);
                if com_texto {
                    self.com_texto.fetch_add(1, Ordering::Relaxed);
                }
                lote += 1;
                if lote >= 1000 {
                    lote = 0;
                    tx.commit().map_err(|e| e.to_string())?;
                    tx = banco.transaction().map_err(|e| e.to_string())?;
                }
            }
            if ultimo_aviso.elapsed() >= Duration::from_secs(2) {
                ultimo_aviso = std::time::Instant::now();
                self.avisar();
            }
        }
        // Arquivos que sumiram desde a última rodada saem do índice.
        tx.execute(
            "DELETE FROM busca WHERE rowid IN (SELECT id FROM arquivos WHERE visto < ?1)",
            [marca],
        )
        .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM arquivos WHERE visto < ?1", [marca])
            .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT OR REPLACE INTO meta(chave, valor) VALUES ('ultima_conclusao', ?1)",
            [chrono::Utc::now().to_rfc3339()],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Busca no índice (nome pesa mais que caminho, que pesa mais que texto).
    pub fn buscar(&self, consulta: &str, limite: usize) -> Result<Vec<Achado>, String> {
        if !self.banco.exists() {
            return Ok(Vec::new());
        }
        let banco = Connection::open(&self.banco).map_err(|e| e.to_string())?;
        // Primeiro o que a consulta cita pelo nome; até 2/3 das vagas, o resto é busca normal.
        let nomes = nomes_na_consulta(consulta);
        let mut por_nome: Vec<(String, String)> = self
            .achar_nas_liberadas(consulta, &nomes)
            .into_iter()
            .filter_map(|c| {
                let nome = c.file_name()?.to_string_lossy().into_owned();
                Some((c.display().to_string(), nome))
            })
            .collect();
        for item in self.buscar_por_nome(&banco, &nomes)? {
            if !por_nome.iter().any(|(c, _)| *c == item.0) {
                por_nome.push(item);
            }
        }
        let mut achados: Vec<Achado> = por_nome
            .into_iter()
            .take((limite * 2 / 3).max(1))
            .map(|(caminho, nome)| achado_por_nome(caminho, nome))
            .collect();
        let so_nome = achados.len();
        for qualquer in [false, true] {
            let Some(expr) = expressao_fts(consulta, qualquer) else {
                return Ok(Vec::new());
            };
            let mut stmt = banco
                .prepare(
                    "SELECT caminho, nome, snippet(busca, 2, '', '', '…', 16)
                     FROM busca WHERE busca MATCH ?1
                     ORDER BY bm25(busca, 10.0, 3.0, 1.0) LIMIT ?2",
                )
                .map_err(|e| e.to_string())?;
            let linhas = stmt
                .query_map(params![expr, limite as i64], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for linha in linhas.flatten() {
                let (caminho, nome, trecho) = linha;
                if eh_sensivel(Path::new(&caminho))
                    || achados.len() >= limite
                    || achados.iter().any(|a| a.link.alvo == caminho)
                {
                    continue;
                }
                achados.push(Achado {
                    origem: Origem::Computador,
                    titulo: nome,
                    trecho: if trecho.trim().is_empty() {
                        caminho.clone()
                    } else {
                        trecho
                    },
                    link: Link {
                        tipo: TipoLink::Arquivo,
                        alvo: caminho,
                    },
                    linha: None,
                });
            }
            if achados.len() > so_nome {
                break;
            }
        }
        Ok(achados)
    }

    /// Texto guardado do arquivo, em volta do trecho achado.
    pub fn ler_texto(&self, achado: &Achado, max: usize) -> Option<String> {
        let banco = Connection::open(&self.banco).ok()?;
        let texto: String = banco
            .query_row(
                "SELECT b.texto FROM arquivos a JOIN busca b ON b.rowid = a.id WHERE a.caminho = ?1",
                [&achado.link.alvo],
                |r| r.get(0),
            )
            .ok()?;
        if texto.is_empty() {
            return None;
        }
        let pista: String = achado.trecho.trim_matches('…').chars().take(24).collect();
        let inicio_byte = if pista.chars().count() >= 8 {
            texto.find(pista.trim()).unwrap_or(0)
        } else {
            0
        };
        let antes: usize = texto[..inicio_byte].chars().count().saturating_sub(max / 4);
        let janela: String = texto.chars().skip(antes).take(max).collect();
        Some(janela)
    }
}

/// Baixa a prioridade da thread de indexação.
fn prioridade_baixa() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
        };
        // SAFETY: a pseudo-alça da thread atual é sempre válida.
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
    }
}

/// Fonte de busca sobre o índice do computador.
pub struct FonteComputador {
    pub indice: Arc<IndicePc>,
}

impl Fonte for FonteComputador {
    fn origem(&self) -> Origem {
        Origem::Computador
    }
    fn buscar(&self, consulta: &str, limite: usize) -> Result<Vec<Achado>, String> {
        self.indice.buscar(consulta, limite)
    }
    fn ler(&self, achado: &Achado, max: usize) -> Option<(String, Option<EnvioExterno>)> {
        self.indice.ler_texto(achado, max).map(|t| (t, None))
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn exclusoes_por_nome_e_por_caminho() {
        let ex = vec!["node_modules".to_string(), "C:\\Windows".to_string()];
        assert!(excluido(Path::new("D:\\proj\\node_modules\\x"), &ex));
        assert!(excluido(Path::new("C:\\Windows\\System32"), &ex));
        assert!(excluido(Path::new("c:\\windows"), &ex));
        assert!(!excluido(Path::new("C:\\WindowsApps2\\x"), &ex));
        assert!(!excluido(Path::new("D:\\proj\\src"), &ex));
    }

    #[test]
    fn nome_citado_aparece_mesmo_com_palavras_a_mais() {
        let dir = tempfile::tempdir().unwrap();
        let raiz = dir.path().join("disco");
        let motor = raiz.join("AppData").join("motor");
        fs::create_dir_all(raiz.join("lm")).unwrap();
        fs::create_dir_all(&motor).unwrap();
        fs::write(raiz.join("lm").join("llama-server.exe"), [0u8, 1]).unwrap();
        fs::write(raiz.join("lm").join("llama-server-impl.dll"), [0u8, 1]).unwrap();
        fs::write(
            raiz.join("motor_local.rs"),
            "o llama-server é o executável do motor local",
        )
        .unwrap();
        fs::write(motor.join("llama-server.exe"), [0u8, 1]).unwrap();
        let indice = IndicePc::novo(dir.path().join("idx.sqlite"));
        let config = ConfigIndiceComputador {
            exclusoes: vec!["motor".to_string()],
            ..ConfigIndiceComputador::default()
        };
        indice
            .indexar(&config, std::slice::from_ref(&raiz))
            .unwrap();
        indice.definir_pastas_liberadas(vec![motor.clone()]);

        for consulta in [
            "llama-server executável",
            "llama server versao instalada",
            "llama-server.exe",
        ] {
            let achados = indice.buscar(consulta, 6).unwrap();
            let caminhos: Vec<&str> = achados.iter().map(|a| a.link.alvo.as_str()).collect();
            // O motor liberado vem primeiro, e a cópia indexada também aparece.
            assert!(
                caminhos[0].starts_with(&motor.display().to_string()),
                "{consulta}: {caminhos:?}"
            );
            assert_eq!(
                caminhos
                    .iter()
                    .filter(|c| c.ends_with("llama-server.exe"))
                    .count(),
                2,
                "{consulta}: {caminhos:?}"
            );
        }
        // A busca por conteúdo continua vindo junto.
        let achados = indice.buscar("llama-server executável", 6).unwrap();
        assert!(achados.iter().any(|a| a.titulo == "motor_local.rs"));
        assert!(indice.buscar("llama-server", 1).unwrap().len() == 1);
    }

    #[test]
    fn expressao_fts_com_prefixo() {
        assert_eq!(
            expressao_fts("relatório de vendas", false).unwrap(),
            "\"relatório\"* \"de\"* \"vendas\"*"
        );
        assert!(expressao_fts("relatório vendas", true)
            .unwrap()
            .contains(" OR "));
        assert!(expressao_fts("a", false).is_none());
    }

    #[test]
    fn indexa_busca_atualiza_e_pula_credenciais() {
        let dir = tempfile::tempdir().unwrap();
        let raiz = dir.path().join("disco");
        fs::create_dir_all(raiz.join("node_modules")).unwrap();
        fs::create_dir_all(raiz.join(".ssh")).unwrap();
        fs::write(
            raiz.join("orcamento.txt"),
            "Planilha de orçamento do projeto Aurora",
        )
        .unwrap();
        fs::write(raiz.join("foto.bin"), [0u8, 1, 2]).unwrap();
        fs::write(raiz.join(".env"), "SENHA=aurora").unwrap();
        fs::write(raiz.join(".ssh").join("config"), "aurora").unwrap();
        fs::write(raiz.join("node_modules").join("aurora.js"), "aurora").unwrap();
        let indice = IndicePc::novo(dir.path().join("idx.sqlite"));
        // A pasta temporária fica dentro de AppData, que a lista padrão pula.
        let config = ConfigIndiceComputador {
            exclusoes: vec!["node_modules".to_string()],
            ..ConfigIndiceComputador::default()
        };
        indice
            .indexar(&config, std::slice::from_ref(&raiz))
            .unwrap();

        let achados = indice.buscar("aurora", 10).unwrap();
        assert_eq!(achados.len(), 1, "{achados:?}");
        assert!(achados[0].link.alvo.ends_with("orcamento.txt"));
        assert!(achados[0].trecho.contains("Aurora"));
        // Busca pelo nome, sem acento.
        assert_eq!(indice.buscar("orcamento", 10).unwrap().len(), 1);
        assert_eq!(indice.buscar("foto", 10).unwrap().len(), 1);
        let estado = indice.estado(true);
        assert_eq!((estado.arquivos, estado.com_texto), (2, 1));
        assert!(estado.ultima_conclusao.is_some());
        let lido = indice.ler_texto(&achados[0], 500).unwrap();
        assert!(lido.contains("orçamento"));

        // Arquivo apagado some na próxima rodada.
        std::thread::sleep(Duration::from_millis(1100));
        fs::remove_file(raiz.join("orcamento.txt")).unwrap();
        indice
            .indexar(&config, std::slice::from_ref(&raiz))
            .unwrap();
        assert!(indice.buscar("aurora", 10).unwrap().is_empty());

        indice.limpar().unwrap();
        assert_eq!(indice.estado(false).arquivos, 0);
    }
}
