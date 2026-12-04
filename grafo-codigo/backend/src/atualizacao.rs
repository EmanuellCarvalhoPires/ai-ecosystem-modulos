//! Atualização do grafo a pedido (`code_graph_update`), em segundo plano, uma por repositório,
//! com tempo-limite; a situação e as últimas linhas da saída ficam para o `code_graph_status`.
//! Nunca roda sozinha.
//!
//! Modo padrão, por blocos: o `graphify update` do repositório inteiro trava no resolvedor de
//! chamadas cruzadas (medido: 15 min sem terminar, com ~1.000 arquivos Rust + TS). O script
//! [`SCRIPT_BLOCOS`] chama a API do próprio Graphify (`_rebuild_code` com `changed_paths`) para
//! cada bloco de arquivos mudados: reextrai só esses arquivos, com os demais nós como contexto de
//! resolução, e reagrupa as comunidades reaproveitando as anteriores (medido: ~65 s por bloco).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::arquivos::comando_oculto;

/// Tempo-limite padrão de uma atualização.
pub const LIMITE_PADRAO: Duration = Duration::from_secs(20 * 60);
/// Linhas finais da saída guardadas.
const LINHAS_GUARDADAS: usize = 15;
/// Script de atualização por blocos, gravado numa pasta temporária a cada uso.
const SCRIPT_BLOCOS: &str = include_str!("atualizar_por_blocos.py");
/// Máximo de arquivos por bloco.
const MAXIMO_POR_BLOCO: usize = 40;

/// Situação de uma atualização.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Situacao {
    Rodando,
    Concluida { codigo: i32 },
    Falhou(String),
    TempoEsgotado,
}

/// Estado da última atualização de um repositório.
#[derive(Debug, Clone)]
pub struct Trabalho {
    pub situacao: Situacao,
    pub inicio: SystemTime,
    pub segundos: u64,
    pub saida: VecDeque<String>,
}

impl Trabalho {
    /// Texto curto para o status.
    pub fn resumo(&self) -> String {
        let situacao = match &self.situacao {
            Situacao::Rodando => format!("rodando há {} s", self.segundos),
            Situacao::Concluida { codigo: 0 } => format!("concluída em {} s", self.segundos),
            Situacao::Concluida { codigo } => {
                format!("terminou com código {codigo} em {} s", self.segundos)
            }
            Situacao::Falhou(motivo) => format!("falhou: {motivo}"),
            Situacao::TempoEsgotado => format!("interrompida por tempo ({} s)", self.segundos),
        };
        let ultimas: Vec<&str> = self
            .saida
            .iter()
            .rev()
            .take(5)
            .rev()
            .map(String::as_str)
            .collect();
        if ultimas.is_empty() {
            format!("Última atualização: {situacao}.")
        } else {
            format!(
                "Última atualização: {situacao}. Saída final:\n  {}",
                ultimas.join("\n  ")
            )
        }
    }
}

/// Atualizações por repositório.
#[derive(Default)]
pub struct Atualizacoes {
    trabalhos: Mutex<HashMap<PathBuf, Arc<Mutex<Trabalho>>>>,
}

/// Caminho da CLI do Graphify: o `PATH` ou a instalação padrão do pipx/uv (`~/.local/bin`),
/// que o app aberto pelo instalador nem sempre herda no `PATH`.
pub fn localizar_cli() -> PathBuf {
    let nome = if cfg!(windows) {
        "graphify.exe"
    } else {
        "graphify"
    };
    if let Some(caminho) = std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join(nome))
            .find(|c| c.is_file())
    }) {
        return caminho;
    }
    let casa = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    if let Some(casa) = casa {
        let local = PathBuf::from(casa).join(".local").join("bin").join(nome);
        if local.is_file() {
            return local;
        }
    }
    PathBuf::from(nome)
}

/// Python do Graphify: o que ele gravou em `graphify-out/.graphify_python` ou, na instalação
/// pelo uv, o `python.exe` do ambiente da ferramenta.
pub fn localizar_python(raiz: &Path) -> Option<PathBuf> {
    let registrado = raiz.join("graphify-out").join(".graphify_python");
    if let Ok(texto) = fs::read_to_string(&registrado) {
        let caminho = PathBuf::from(texto.trim().trim_start_matches('\u{feff}'));
        if caminho.is_file() {
            return Some(caminho);
        }
    }
    let dados = std::env::var_os("APPDATA")?;
    let uv = PathBuf::from(dados)
        .join("uv")
        .join("tools")
        .join("graphifyy")
        .join("Scripts")
        .join("python.exe");
    uv.is_file().then_some(uv)
}

/// Bloco lógico do arquivo: `crates/<nome>`, `src-tauri`, `ui/src/<pasta>` ou a primeira pasta.
pub fn bloco_de(arquivo: &str) -> String {
    let partes: Vec<&str> = arquivo.split('/').collect();
    match partes.as_slice() {
        ["crates", nome, _, ..] => format!("crates/{nome}"),
        ["ui", "src", pasta, _, ..] => format!("ui/src/{pasta}"),
        [primeira, _, ..] => (*primeira).to_string(),
        _ => ".".to_string(),
    }
}

/// Agrupa os arquivos em blocos de até [`MAXIMO_POR_BLOCO`], na ordem dos nomes dos blocos.
pub fn agrupar_em_blocos(arquivos: &[String]) -> Vec<Vec<String>> {
    let mut por_bloco: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for arquivo in arquivos {
        por_bloco
            .entry(bloco_de(arquivo))
            .or_default()
            .push(arquivo.clone());
    }
    por_bloco
        .into_values()
        .flat_map(|lista| {
            lista
                .chunks(MAXIMO_POR_BLOCO)
                .map(<[String]>::to_vec)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Grava o script e a lista de blocos numa pasta temporária e devolve os argumentos para o
/// Python do Graphify.
pub fn preparar_blocos(raiz: &Path, blocos: &[Vec<String>]) -> Result<Vec<OsString>, String> {
    let pasta = std::env::temp_dir().join("ai-ecosystem-codigo");
    fs::create_dir_all(&pasta)
        .map_err(|e| format!("não consegui criar {}: {e}", pasta.display()))?;
    let script = pasta.join("atualizar_por_blocos.py");
    fs::write(&script, SCRIPT_BLOCOS)
        .map_err(|e| format!("não consegui gravar {}: {e}", script.display()))?;
    let marca = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    let lista = pasta.join(format!("blocos-{marca}.json"));
    let json = serde_json::to_string(blocos).map_err(|e| e.to_string())?;
    fs::write(&lista, json).map_err(|e| format!("não consegui gravar {}: {e}", lista.display()))?;
    Ok(vec![
        OsString::from("-I"),
        script.into_os_string(),
        raiz.as_os_str().to_owned(),
        lista.into_os_string(),
    ])
}

fn guardar(trabalho: &Arc<Mutex<Trabalho>>, linha: String) {
    if let Ok(mut t) = trabalho.lock() {
        if t.saida.len() >= LINHAS_GUARDADAS {
            t.saida.pop_front();
        }
        t.saida.push_back(linha);
    }
}

fn ler_saida(trabalho: Arc<Mutex<Trabalho>>, leitor: impl std::io::Read + Send + 'static) {
    thread::spawn(move || {
        let mut leitor = BufReader::new(leitor);
        let mut bruto = Vec::new();
        while leitor.read_until(b'\n', &mut bruto).is_ok_and(|n| n > 0) {
            let linha = String::from_utf8_lossy(&bruto).trim().to_string();
            if !linha.is_empty() {
                guardar(&trabalho, linha);
            }
            bruto.clear();
        }
    });
}

fn vigiar(trabalho: Arc<Mutex<Trabalho>>, mut filho: Child, limite: Duration) {
    thread::spawn(move || {
        let inicio = Instant::now();
        let fim = loop {
            match filho.try_wait() {
                Ok(Some(status)) => {
                    break Situacao::Concluida {
                        codigo: status.code().unwrap_or(-1),
                    }
                }
                Ok(None) if inicio.elapsed() >= limite => {
                    let _ = filho.kill();
                    let _ = filho.wait();
                    break Situacao::TempoEsgotado;
                }
                Ok(None) => {
                    if let Ok(mut t) = trabalho.lock() {
                        t.segundos = inicio.elapsed().as_secs();
                    }
                    thread::sleep(Duration::from_millis(500));
                }
                Err(e) => break Situacao::Falhou(e.to_string()),
            }
        };
        if let Ok(mut t) = trabalho.lock() {
            t.segundos = inicio.elapsed().as_secs();
            t.situacao = fim;
        }
    });
}

impl Atualizacoes {
    /// Estado da última atualização do repositório, se houve alguma nesta sessão do app.
    pub fn estado(&self, raiz: &Path) -> Option<Trabalho> {
        let trabalhos = self.trabalhos.lock().ok()?;
        let trabalho = trabalhos.get(raiz)?;
        let copia = trabalho.lock().ok()?.clone();
        Some(copia)
    }

    /// Começa o processo de atualização (`programa` com `args`, na raiz). Erro se já houver um
    /// rodando para o mesmo repositório ou se o programa não abrir.
    pub fn iniciar(
        &self,
        raiz: &Path,
        programa: &Path,
        args: &[OsString],
        limite: Duration,
    ) -> Result<(), String> {
        let mut trabalhos = self
            .trabalhos
            .lock()
            .map_err(|_| "estado das atualizações indisponível".to_string())?;
        if let Some(atual) = trabalhos.get(raiz) {
            if atual.lock().is_ok_and(|t| t.situacao == Situacao::Rodando) {
                return Err(
                    "já há uma atualização rodando neste repositório; acompanhe com code_graph_status"
                        .into(),
                );
            }
        }
        let mut filho = comando_oculto(programa)
            .args(args)
            .current_dir(raiz)
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUTF8", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                format!(
                    "não consegui rodar {} ({e}). Instale o Graphify (`uv tool install graphifyy` ou `pip install graphifyy`) ou ponha a CLI no PATH.",
                    programa.display()
                )
            })?;
        let trabalho = Arc::new(Mutex::new(Trabalho {
            situacao: Situacao::Rodando,
            inicio: SystemTime::now(),
            segundos: 0,
            saida: VecDeque::new(),
        }));
        if let Some(saida) = filho.stdout.take() {
            ler_saida(Arc::clone(&trabalho), saida);
        }
        if let Some(erros) = filho.stderr.take() {
            ler_saida(Arc::clone(&trabalho), erros);
        }
        vigiar(Arc::clone(&trabalho), filho, limite);
        trabalhos.insert(raiz.to_path_buf(), trabalho);
        Ok(())
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn programa_inexistente_vira_erro_explicado() {
        let atualizacoes = Atualizacoes::default();
        let dir = tempfile::TempDir::new().unwrap();
        let erro = atualizacoes
            .iniciar(
                dir.path(),
                Path::new("graphify-que-nao-existe-xyz"),
                &[OsString::from("update")],
                LIMITE_PADRAO,
            )
            .unwrap_err();
        assert!(erro.contains("Instale o Graphify"), "{erro}");
        assert!(atualizacoes.estado(dir.path()).is_none());
    }

    #[test]
    fn blocos_por_crate_interface_e_tamanho() {
        assert_eq!(bloco_de("crates/core/src/lib.rs"), "crates/core");
        assert_eq!(bloco_de("ui/src/telas/kanban/a.tsx"), "ui/src/telas");
        assert_eq!(bloco_de("src-tauri/src/lib.rs"), "src-tauri");
        assert_eq!(bloco_de("build.rs"), ".");
        let mut arquivos: Vec<String> = (0..45).map(|i| format!("crates/x/src/a{i}.rs")).collect();
        arquivos.push("src-tauri/src/lib.rs".into());
        let blocos = agrupar_em_blocos(&arquivos);
        assert_eq!(blocos.len(), 3);
        assert_eq!(blocos[0].len(), 40);
        assert_eq!(blocos[1].len(), 5);
        assert_eq!(blocos[2], vec!["src-tauri/src/lib.rs".to_string()]);
    }

    #[test]
    fn script_de_blocos_e_gravado_com_a_lista() {
        let dir = tempfile::TempDir::new().unwrap();
        let args = preparar_blocos(dir.path(), &[vec!["src/a.rs".into()]]).unwrap();
        assert_eq!(args[0], OsString::from("-I"));
        let lista = fs::read_to_string(PathBuf::from(&args[3])).unwrap();
        assert_eq!(lista, r#"[["src/a.rs"]]"#);
        assert!(PathBuf::from(&args[1]).is_file());
        let _ = fs::remove_file(PathBuf::from(&args[3]));
    }

    #[test]
    fn resumo_mostra_situacao_e_saida() {
        let trabalho = Trabalho {
            situacao: Situacao::Concluida { codigo: 0 },
            inicio: SystemTime::now(),
            segundos: 42,
            saida: VecDeque::from(vec!["19286 nodes".to_string()]),
        };
        let texto = trabalho.resumo();
        assert!(texto.contains("concluída em 42 s"));
        assert!(texto.contains("19286 nodes"));
    }
}
