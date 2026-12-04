//! Motor local: o `llama-server` do llama.cpp, baixado da página oficial de releases do projeto
//! (github.com/ggml-org/llama.cpp) numa versão fixa, conferida por SHA-256, e rodando só em
//! 127.0.0.1 numa porta livre escolhida na hora. O app fala com ele pela API compatível com
//! OpenAI (`/v1/chat/completions`). O processo fica preso a um Job Object do Windows que o
//! encerra junto com o app, mesmo se o app cair.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::catalogo::Modelo;
use crate::download::{self, Alvo, Andamento};
use crate::pasta_motor;
use crate::processo::sem_janela;

/// Versão fixa do llama.cpp (build oficial). Para atualizar, troque a versão, os tamanhos e os
/// SHA-256 abaixo pelos da página de releases (campo `digest` de cada asset na API do GitHub).
pub const VERSAO_LLAMA: &str = "b12818";

/// Variante do binário.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Variante {
    /// Usa a placa de vídeo (AMD, NVIDIA e Intel) pelo Vulkan.
    Vulkan,
    /// Só processador.
    Cpu,
}

struct Binario {
    variante: Variante,
    arquivo: &'static str,
    tamanho: u64,
    sha256: &'static str,
}

const BINARIOS: &[Binario] = &[
    Binario {
        variante: Variante::Vulkan,
        arquivo: "llama-b12818-bin-win-vulkan-x64.zip",
        tamanho: 39_346_797,
        sha256: "b4ae261e98b2d74a2fa2167175d5f5441a3219fb2592228d207223cb5e961982",
    },
    Binario {
        variante: Variante::Cpu,
        arquivo: "llama-b12818-bin-win-cpu-x64.zip",
        tamanho: 25_368_893,
        sha256: "cc1e850be7b46be0e1e425c7c6df7eb2608970748862fd120611a1cd263e9d94",
    },
];

fn binario(variante: Variante) -> &'static Binario {
    BINARIOS
        .iter()
        .find(|b| b.variante == variante)
        .unwrap_or(&BINARIOS[1])
}

fn nome_variante(v: Variante) -> &'static str {
    match v {
        Variante::Vulkan => "vulkan",
        Variante::Cpu => "cpu",
    }
}

/// Pasta em que a variante fica extraída.
pub fn pasta_variante(dados: &Path, v: Variante) -> PathBuf {
    pasta_motor(dados).join(format!("{VERSAO_LLAMA}-{}", nome_variante(v)))
}

/// Procura o `llama-server.exe` dentro da pasta extraída (o zip pode ter subpasta).
pub fn executavel(dados: &Path, v: Variante) -> Option<PathBuf> {
    let raiz = pasta_variante(dados, v);
    let direto = raiz.join("llama-server.exe");
    if direto.is_file() {
        return Some(direto);
    }
    fs::read_dir(&raiz).ok()?.flatten().find_map(|e| {
        let candidato = e.path().join("llama-server.exe");
        candidato.is_file().then_some(candidato)
    })
}

/// Variante já instalada, preferindo a pedida.
pub fn instalada(dados: &Path, preferida: Variante) -> Option<Variante> {
    if executavel(dados, preferida).is_some() {
        return Some(preferida);
    }
    let outra = match preferida {
        Variante::Vulkan => Variante::Cpu,
        Variante::Cpu => Variante::Vulkan,
    };
    executavel(dados, outra).map(|_| outra)
}

/// Baixa (com verificação) e extrai o binário da variante.
pub fn instalar_binario(
    dados: &Path,
    v: Variante,
    andamento: &mut dyn FnMut(Andamento),
    cancelar: &AtomicBool,
) -> Result<(), String> {
    if executavel(dados, v).is_some() {
        return Ok(());
    }
    let b = binario(v);
    let pasta = pasta_motor(dados);
    fs::create_dir_all(&pasta).map_err(|e| e.to_string())?;
    let zip = pasta.join(b.arquivo);
    let url = format!(
        "https://github.com/ggml-org/llama.cpp/releases/download/{VERSAO_LLAMA}/{}",
        b.arquivo
    );
    download::baixar(
        &download::cliente()?,
        &Alvo {
            url: &url,
            destino: &zip,
            tamanho: b.tamanho,
            sha256: b.sha256,
        },
        andamento,
        cancelar,
    )?;
    let destino = pasta_variante(dados, v);
    let temporaria = destino.with_extension("extraindo");
    let _ = fs::remove_dir_all(&temporaria);
    extrair_zip(&zip, &temporaria)?;
    let _ = fs::remove_dir_all(&destino);
    fs::rename(&temporaria, &destino).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&zip);
    if executavel(dados, v).is_none() {
        return Err("O pacote do llama.cpp não trouxe o llama-server.exe.".to_string());
    }
    Ok(())
}

/// Extrai o zip sem deixar nenhum caminho escapar da pasta de destino.
pub fn extrair_zip(zip: &Path, destino: &Path) -> Result<(), String> {
    let arquivo = File::open(zip).map_err(|e| e.to_string())?;
    let mut leitor = zip::ZipArchive::new(arquivo).map_err(|e| e.to_string())?;
    fs::create_dir_all(destino).map_err(|e| e.to_string())?;
    for i in 0..leitor.len() {
        let mut item = leitor.by_index(i).map_err(|e| e.to_string())?;
        let Some(relativo) = item.enclosed_name() else {
            return Err("O pacote tem um caminho inválido e foi recusado.".to_string());
        };
        let saida = destino.join(relativo);
        if item.is_dir() {
            fs::create_dir_all(&saida).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(pai) = saida.parent() {
            fs::create_dir_all(pai).map_err(|e| e.to_string())?;
        }
        let mut f = File::create(&saida).map_err(|e| e.to_string())?;
        std::io::copy(&mut item, &mut f).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Estado do motor para a interface.
#[derive(Debug, Clone, Serialize, Default)]
pub struct EstadoMotor {
    pub binario_instalado: bool,
    pub versao_binario: String,
    pub variante: Option<Variante>,
    pub rodando: bool,
    pub carregando: bool,
    pub porta: Option<u16>,
    pub modelo_carregado: Option<String>,
    pub erro: Option<String>,
    /// O servidor está rodando com o raciocínio liberado (AIE-71).
    pub raciocinio_liberado: bool,
}

struct Servidor {
    filho: Child,
    porta: u16,
    modelo_id: String,
    variante: Variante,
    raciocinio: bool,
}

#[derive(Default)]
struct Interno {
    servidor: Option<Servidor>,
    carregando: bool,
    erro: Option<String>,
}

/// Gerenciador do `llama-server` (um por app).
#[derive(Default)]
pub struct MotorLocal {
    interno: Mutex<Interno>,
}

/// Argumentos do `llama-server` sobre raciocínio: desligado (o padrão de sempre) manda o limite
/// zero; liberado não manda nada e o app corta o raciocínio pela cota da pergunta.
pub fn argumentos_de_raciocinio(raciocinio: bool) -> Vec<&'static str> {
    if raciocinio {
        Vec::new()
    } else {
        vec!["--reasoning-budget", "0"]
    }
}

/// Escolhe uma porta livre em 127.0.0.1.
pub fn porta_livre() -> Result<u16, String> {
    let ouvinte = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    ouvinte
        .local_addr()
        .map(|a| a.port())
        .map_err(|e| e.to_string())
}

fn ultimas_linhas(caminho: &Path, bytes: u64) -> String {
    let Ok(mut f) = File::open(caminho) else {
        return String::new();
    };
    let tamanho = f.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(tamanho.saturating_sub(bytes)));
    let mut texto = String::new();
    let _ = f.read_to_string(&mut texto);
    texto
}

impl MotorLocal {
    pub fn novo() -> Self {
        Self::default()
    }

    fn travar(&self) -> std::sync::MutexGuard<'_, Interno> {
        self.interno.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Porta do servidor pronto, se houver.
    pub fn porta(&self) -> Option<u16> {
        let mut g = self.travar();
        let vivo = match g.servidor.as_mut() {
            Some(s) => matches!(s.filho.try_wait(), Ok(None)),
            None => false,
        };
        if !vivo {
            g.servidor = None;
            return None;
        }
        if g.carregando {
            return None;
        }
        g.servidor.as_ref().map(|s| s.porta)
    }

    pub fn estado(&self, dados: &Path, preferida: Variante) -> EstadoMotor {
        let _ = self.porta();
        let g = self.travar();
        let instalada = instalada(dados, preferida);
        EstadoMotor {
            binario_instalado: instalada.is_some(),
            versao_binario: VERSAO_LLAMA.to_string(),
            variante: g.servidor.as_ref().map(|s| s.variante).or(instalada),
            rodando: g.servidor.is_some() && !g.carregando,
            carregando: g.carregando,
            porta: g.servidor.as_ref().map(|s| s.porta),
            modelo_carregado: g.servidor.as_ref().map(|s| s.modelo_id.clone()),
            erro: g.erro.clone(),
            raciocinio_liberado: g.servidor.as_ref().is_some_and(|s| s.raciocinio),
        }
    }

    /// Para o servidor, se estiver rodando.
    pub fn parar(&self) {
        let mut g = self.travar();
        if let Some(mut s) = g.servidor.take() {
            let _ = s.filho.kill();
            let _ = s.filho.wait();
        }
        g.carregando = false;
    }

    /// Inicia o servidor com o modelo (para o anterior, se for outro) e espera ficar pronto.
    /// Devolve a porta. Com `gpu`, descarrega as camadas na placa de vídeo.
    pub fn iniciar(
        &self,
        dados: &Path,
        modelo: &Modelo,
        variante: Variante,
        gpu: bool,
    ) -> Result<u16, String> {
        self.iniciar_com_raciocinio(dados, modelo, variante, gpu, false)
    }

    /// Como [`MotorLocal::iniciar`]. Com `raciocinio`, o servidor sobe sem o limite zero de
    /// raciocínio (`--reasoning-budget 0`): o corte por pergunta é feito pelo app, que conta os
    /// tokens. Se o servidor já roda com a outra escolha, ele reinicia.
    pub fn iniciar_com_raciocinio(
        &self,
        dados: &Path,
        modelo: &Modelo,
        variante: Variante,
        gpu: bool,
        raciocinio: bool,
    ) -> Result<u16, String> {
        {
            let mut g = self.travar();
            if let Some(s) = g.servidor.as_mut() {
                let vivo = matches!(s.filho.try_wait(), Ok(None));
                if vivo && s.modelo_id == modelo.id && s.raciocinio == raciocinio {
                    let porta = s.porta;
                    let carregando = g.carregando;
                    drop(g);
                    if carregando {
                        return self.esperar_pronto(porta, dados);
                    }
                    return Ok(porta);
                }
            }
        }
        self.parar();
        let exe = executavel(dados, variante)
            .ok_or("O motor da IA local não está instalado. Instale um modelo primeiro.")?;
        let caminho_modelo = crate::pasta_modelos(dados).join(modelo.arquivo);
        if !download::ja_baixado(&caminho_modelo, modelo.tamanho_bytes) {
            return Err(format!(
                "O modelo {} não está baixado. Instale-o na tela da busca.",
                modelo.nome
            ));
        }
        let porta = porta_livre()?;
        let log = pasta_motor(dados).join("servidor.log");
        let saida = File::create(&log).map_err(|e| e.to_string())?;
        let erro = saida.try_clone().map_err(|e| e.to_string())?;
        let camadas = if gpu && variante == Variante::Vulkan {
            "99"
        } else {
            "0"
        };
        let mut comando = Command::new(&exe);
        comando
            .arg("-m")
            .arg(&caminho_modelo)
            .args(["--host", "127.0.0.1", "--port", &porta.to_string()])
            .args(["-c", &modelo.contexto.to_string()])
            .args(["-ngl", camadas])
            .args(["--jinja", "--no-webui"])
            .args(argumentos_de_raciocinio(raciocinio))
            .args(modelo.argumentos)
            .current_dir(exe.parent().unwrap_or(Path::new(".")))
            .stdin(Stdio::null())
            .stdout(Stdio::from(saida))
            .stderr(Stdio::from(erro));
        sem_janela(&mut comando);
        let filho = comando
            .spawn()
            .map_err(|e| format!("Não foi possível iniciar a IA local: {e}"))?;
        prender_ao_app(&filho);
        {
            let mut g = self.travar();
            g.servidor = Some(Servidor {
                filho,
                porta,
                modelo_id: modelo.id.to_string(),
                variante,
                raciocinio,
            });
            g.carregando = true;
            g.erro = None;
        }
        self.esperar_pronto(porta, dados)
    }

    fn esperar_pronto(&self, porta: u16, dados: &Path) -> Result<u16, String> {
        let cliente = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| e.to_string())?;
        let url = format!("http://127.0.0.1:{porta}/health");
        let inicio = Instant::now();
        loop {
            {
                let mut g = self.travar();
                let Some(s) = g.servidor.as_mut() else {
                    return Err("A IA local foi parada.".to_string());
                };
                if s.porta != porta {
                    return Err("A IA local foi reiniciada com outro modelo.".to_string());
                }
                if let Ok(Some(status)) = s.filho.try_wait() {
                    g.servidor = None;
                    g.carregando = false;
                    let log = ultimas_linhas(&pasta_motor(dados).join("servidor.log"), 1200);
                    let msg = format!(
                        "A IA local fechou ao carregar o modelo ({status}). Final do registro: {}",
                        crate::cortar(log.trim(), 600)
                    );
                    g.erro = Some(msg.clone());
                    return Err(msg);
                }
            }
            if let Ok(resp) = cliente.get(&url).send() {
                if resp.status().is_success() {
                    let mut g = self.travar();
                    g.carregando = false;
                    return Ok(porta);
                }
            }
            if inicio.elapsed() > Duration::from_secs(240) {
                self.parar();
                let msg =
                    "A IA local demorou demais para carregar o modelo e foi parada.".to_string();
                self.travar().erro = Some(msg.clone());
                return Err(msg);
            }
            std::thread::sleep(Duration::from_millis(400));
        }
    }
}

impl Drop for MotorLocal {
    fn drop(&mut self) {
        self.parar();
    }
}

/// Prende o processo filho a um Job Object que o encerra quando o app fecha (ou cai).
#[cfg(windows)]
fn prender_ao_app(filho: &Child) {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    struct Job(HANDLE);
    // SAFETY: o handle do Job Object pode ser usado de qualquer thread.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}
    static JOB: OnceLock<Option<Job>> = OnceLock::new();

    let job = JOB.get_or_init(|| {
        // SAFETY: cria um Job Object anônimo; o handle vive até o processo do app terminar.
        let handle = unsafe { CreateJobObjectW(None, windows::core::PCWSTR::null()) }.ok()?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: a estrutura e o tamanho correspondem à classe de informação pedida.
        let ok = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        ok.ok().map(|_| Job(handle))
    });
    if let Some(job) = job {
        let processo = HANDLE(filho.as_raw_handle());
        // SAFETY: o handle do processo filho é válido enquanto `filho` existe.
        let _ = unsafe { AssignProcessToJobObject(job.0, processo) };
    }
}

#[cfg(not(windows))]
fn prender_ao_app(_filho: &Child) {}

#[cfg(test)]
mod testes {
    use super::*;
    use std::io::Write;

    #[test]
    fn extrai_zip_e_acha_o_executavel() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("pacote.zip");
        {
            let f = File::create(&zip_path).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let opcoes = zip::write::SimpleFileOptions::default();
            z.start_file("sub/llama-server.exe", opcoes).unwrap();
            z.write_all(b"MZ").unwrap();
            z.finish().unwrap();
        }
        let dados = dir.path().join("dados");
        let destino = pasta_variante(&dados, Variante::Cpu);
        extrair_zip(&zip_path, &destino).unwrap();
        assert!(executavel(&dados, Variante::Cpu).is_some());
        assert_eq!(instalada(&dados, Variante::Vulkan), Some(Variante::Cpu));
    }

    #[test]
    fn zip_com_caminho_que_escapa_e_recusado() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("mal.zip");
        {
            let f = File::create(&zip_path).unwrap();
            let mut z = zip::ZipWriter::new(f);
            z.start_file("../fora.txt", zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(b"x").unwrap();
            z.finish().unwrap();
        }
        assert!(extrair_zip(&zip_path, &dir.path().join("dest")).is_err());
        assert!(!dir.path().join("fora.txt").exists());
    }

    #[test]
    fn estado_sem_nada_instalado() {
        let dir = tempfile::tempdir().unwrap();
        let motor = MotorLocal::novo();
        let e = motor.estado(dir.path(), Variante::Vulkan);
        assert!(!e.binario_instalado && !e.rodando && e.porta.is_none());
        assert!(!e.raciocinio_liberado);
        assert!(porta_livre().unwrap() > 0);
    }

    #[test]
    fn raciocinio_desligado_manda_o_limite_zero() {
        assert_eq!(
            argumentos_de_raciocinio(false),
            vec!["--reasoning-budget", "0"]
        );
        assert!(argumentos_de_raciocinio(true).is_empty());
    }
}
