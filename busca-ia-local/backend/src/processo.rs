//! Execução de processos filhos sem janela de console, com tempo limite e saída capturada.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Limite de bytes guardados de cada saída (stdout e stderr).
pub const LIMITE_SAIDA: usize = 4 * 1024 * 1024;

/// Resultado de um processo que terminou (ou foi encerrado pelo tempo limite).
#[derive(Debug, Clone)]
pub struct Saida {
    pub codigo: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub estourou_tempo: bool,
}

impl Saida {
    pub fn sucesso(&self) -> bool {
        self.codigo == Some(0) && !self.estourou_tempo
    }
}

/// Esconde a janela de console do processo filho no Windows.
pub fn sem_janela(comando: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        comando.creation_flags(CREATE_NO_WINDOW);
    }
    comando
}

fn ler_tudo(mut fonte: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut tudo = Vec::new();
        let mut buffer = [0u8; 16 * 1024];
        while let Ok(n) = fonte.read(&mut buffer) {
            if n == 0 {
                break;
            }
            if tudo.len() < LIMITE_SAIDA {
                let cabe = (LIMITE_SAIDA - tudo.len()).min(n);
                tudo.extend_from_slice(&buffer[..cabe]);
            }
        }
        tudo
    })
}

/// Roda o comando, escreve `entrada` no stdin (se houver) e espera até `limite`. O processo é
/// encerrado quando estoura o tempo ou quando `cancelar` vira verdadeiro.
pub fn rodar(
    comando: &mut Command,
    entrada: Option<&str>,
    limite: Duration,
    cancelar: Option<Arc<AtomicBool>>,
) -> Result<Saida, String> {
    sem_janela(comando);
    comando
        .stdin(if entrada.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut filho: Child = comando
        .spawn()
        .map_err(|e| format!("Não foi possível iniciar o programa: {e}"))?;
    if let Some(texto) = entrada {
        if let Some(mut stdin) = filho.stdin.take() {
            let texto = texto.to_string();
            std::thread::spawn(move || {
                let _ = stdin.write_all(texto.as_bytes());
            });
        }
    }
    let leitor_out = ler_tudo(filho.stdout.take().ok_or("stdout indisponível")?);
    let leitor_err = ler_tudo(filho.stderr.take().ok_or("stderr indisponível")?);
    let inicio = Instant::now();
    let mut estourou_tempo = false;
    let status = loop {
        if let Some(status) = filho.try_wait().map_err(|e| e.to_string())? {
            break Some(status);
        }
        let cancelado = cancelar.as_ref().is_some_and(|c| c.load(Ordering::Relaxed));
        if inicio.elapsed() >= limite || cancelado {
            estourou_tempo = true;
            let _ = filho.kill();
            let _ = filho.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let stdout = String::from_utf8_lossy(&leitor_out.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&leitor_err.join().unwrap_or_default()).into_owned();
    Ok(Saida {
        codigo: status.and_then(|s| s.code()),
        stdout,
        stderr,
        estourou_tempo,
    })
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn roda_e_captura() {
        #[cfg(windows)]
        let mut c = {
            let mut c = Command::new("cmd");
            c.args(["/C", "echo ola"]);
            c
        };
        #[cfg(not(windows))]
        let mut c = {
            let mut c = Command::new("sh");
            c.args(["-c", "echo ola"]);
            c
        };
        let s = rodar(&mut c, None, Duration::from_secs(20), None).unwrap();
        assert!(s.sucesso());
        assert!(s.stdout.contains("ola"));
    }
}
