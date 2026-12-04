//! Download com progresso, retomada (`Range`) e verificação de tamanho e SHA-256. O arquivo só
//! ganha o nome final depois de conferido; até lá fica como `<nome>.parcial`.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use reqwest::blocking::Client;
use reqwest::header::{HeaderValue, RANGE};
use reqwest::StatusCode;
use sha2::{Digest, Sha256};

/// Texto de erro usado quando a pessoa cancela.
pub const CANCELADO: &str = "Download cancelado.";

/// O que baixar.
#[derive(Debug, Clone)]
pub struct Alvo<'a> {
    pub url: &'a str,
    pub destino: &'a Path,
    pub tamanho: u64,
    pub sha256: &'a str,
}

/// Andamento informado ao chamador.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Andamento {
    Baixando { baixados: u64, total: u64 },
    Verificando,
}

/// Cliente HTTP para downloads longos (sem tempo total, com tempo de conexão).
pub fn cliente() -> Result<Client, String> {
    Client::builder()
        .user_agent(concat!("ai-ecosystem-app/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(30))
        .timeout(None)
        .build()
        .map_err(|e| e.to_string())
}

/// Caminho do arquivo parcial de `destino`.
pub fn caminho_parcial(destino: &Path) -> PathBuf {
    let mut nome = destino
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    nome.push(".parcial");
    destino.with_file_name(nome)
}

/// SHA-256 de um arquivo, em hexadecimal minúsculo.
pub fn sha256_arquivo(caminho: &Path, cancelar: &AtomicBool) -> Result<String, String> {
    let mut arquivo = File::open(caminho).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        if cancelar.load(Ordering::Relaxed) {
            return Err(CANCELADO.to_string());
        }
        let lidos = arquivo.read(&mut buffer).map_err(|e| e.to_string())?;
        if lidos == 0 {
            break;
        }
        hash.update(&buffer[..lidos]);
    }
    Ok(hex::encode(hash.finalize()))
}

/// O arquivo final já existe com o tamanho certo (o hash foi conferido quando ele foi gravado).
pub fn ja_baixado(destino: &Path, tamanho: u64) -> bool {
    fs::metadata(destino).is_ok_and(|m| m.is_file() && m.len() == tamanho)
}

/// Baixa `alvo`, retomando um `.parcial` que já exista. Confere tamanho e SHA-256 antes de dar o
/// nome final. Cancelamento pelo `cancelar` deixa o `.parcial` para retomar depois.
pub fn baixar(
    cliente: &Client,
    alvo: &Alvo<'_>,
    andamento: &mut dyn FnMut(Andamento),
    cancelar: &AtomicBool,
) -> Result<(), String> {
    if ja_baixado(alvo.destino, alvo.tamanho) {
        andamento(Andamento::Baixando {
            baixados: alvo.tamanho,
            total: alvo.tamanho,
        });
        return Ok(());
    }
    if let Some(pai) = alvo.destino.parent() {
        fs::create_dir_all(pai).map_err(|e| e.to_string())?;
    }
    let parcial = caminho_parcial(alvo.destino);
    let mut ja_tem = fs::metadata(&parcial).map(|m| m.len()).unwrap_or(0);
    if ja_tem > alvo.tamanho {
        let _ = fs::remove_file(&parcial);
        ja_tem = 0;
    }

    if ja_tem < alvo.tamanho {
        let mut pedido = cliente.get(alvo.url);
        if ja_tem > 0 {
            let faixa =
                HeaderValue::from_str(&format!("bytes={ja_tem}-")).map_err(|e| e.to_string())?;
            pedido = pedido.header(RANGE, faixa);
        }
        let mut resposta = pedido
            .send()
            .map_err(|e| format!("Não foi possível baixar {}: {e}", alvo.url))?;
        let status = resposta.status();
        let anexar = match status {
            StatusCode::PARTIAL_CONTENT => true,
            StatusCode::OK => {
                ja_tem = 0;
                false
            }
            outro => {
                return Err(format!(
                    "O servidor recusou o download ({outro}). Tente de novo mais tarde."
                ))
            }
        };
        let mut arquivo = OpenOptions::new()
            .create(true)
            .write(true)
            .append(anexar)
            .truncate(!anexar)
            .open(&parcial)
            .map_err(|e| e.to_string())?;
        let mut baixados = ja_tem;
        let mut buffer = vec![0u8; 256 * 1024];
        let mut ultimo_aviso = Instant::now() - Duration::from_secs(1);
        andamento(Andamento::Baixando {
            baixados,
            total: alvo.tamanho,
        });
        loop {
            if cancelar.load(Ordering::Relaxed) {
                let _ = arquivo.flush();
                return Err(CANCELADO.to_string());
            }
            let lidos = resposta
                .read(&mut buffer)
                .map_err(|e| format!("A conexão caiu durante o download ({e}). Clique em baixar de novo para continuar de onde parou."))?;
            if lidos == 0 {
                break;
            }
            arquivo
                .write_all(&buffer[..lidos])
                .map_err(|e| format!("Não foi possível gravar no disco: {e}"))?;
            baixados += lidos as u64;
            if baixados > alvo.tamanho {
                drop(arquivo);
                let _ = fs::remove_file(&parcial);
                return Err(
                    "O arquivo baixado é maior que o esperado; o download foi descartado."
                        .to_string(),
                );
            }
            if ultimo_aviso.elapsed() >= Duration::from_millis(250) {
                ultimo_aviso = Instant::now();
                andamento(Andamento::Baixando {
                    baixados,
                    total: alvo.tamanho,
                });
            }
        }
        arquivo.flush().map_err(|e| e.to_string())?;
        drop(arquivo);
        andamento(Andamento::Baixando {
            baixados,
            total: alvo.tamanho,
        });
    }

    let tamanho_final = fs::metadata(&parcial).map(|m| m.len()).unwrap_or(0);
    if tamanho_final != alvo.tamanho {
        return Err(format!(
            "O download terminou incompleto ({tamanho_final} de {} bytes). Clique em baixar de novo para continuar.",
            alvo.tamanho
        ));
    }
    andamento(Andamento::Verificando);
    let hash = sha256_arquivo(&parcial, cancelar)?;
    if !hash.eq_ignore_ascii_case(alvo.sha256) {
        let _ = fs::remove_file(&parcial);
        return Err("O arquivo baixado não confere com a assinatura esperada (SHA-256) e foi apagado. Tente de novo.".to_string());
    }
    fs::rename(&parcial, alvo.destino).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::Arc;

    /// Servidor HTTP mínimo em 127.0.0.1 que entende `Range`.
    fn servidor(conteudo: Vec<u8>) -> (String, std::thread::JoinHandle<()>) {
        let ouvinte = TcpListener::bind("127.0.0.1:0").unwrap();
        let endereco = format!("http://{}/arquivo.bin", ouvinte.local_addr().unwrap());
        let dados = Arc::new(conteudo);
        let alca = std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut conexao, _)) = ouvinte.accept() else {
                    return;
                };
                let mut leitor = BufReader::new(conexao.try_clone().unwrap());
                let mut inicio = 0usize;
                loop {
                    let mut linha = String::new();
                    if leitor.read_line(&mut linha).unwrap_or(0) == 0 || linha == "\r\n" {
                        break;
                    }
                    if let Some(v) = linha.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        inicio = v.trim().trim_end_matches('-').parse().unwrap_or(0);
                    }
                }
                let corpo = &dados[inicio..];
                let status = if inicio > 0 {
                    "206 Partial Content"
                } else {
                    "200 OK"
                };
                let cabecalho = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    corpo.len()
                );
                let _ = conexao.write_all(cabecalho.as_bytes());
                let _ = conexao.write_all(corpo);
            }
        });
        (endereco, alca)
    }

    #[test]
    fn baixa_retoma_e_confere_hash() {
        let conteudo: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let hash = hex::encode(Sha256::digest(&conteudo));
        let dir = tempfile::tempdir().unwrap();
        let destino = dir.path().join("modelo.gguf");
        // Simula um download interrompido: metade já está no .parcial.
        fs::write(caminho_parcial(&destino), &conteudo[..100_000]).unwrap();
        let (url, alca) = servidor(conteudo.clone());
        let cliente = cliente().unwrap();
        let mut ultimo = None;
        baixar(
            &cliente,
            &Alvo {
                url: &url,
                destino: &destino,
                tamanho: conteudo.len() as u64,
                sha256: &hash,
            },
            &mut |a| ultimo = Some(a),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(fs::read(&destino).unwrap(), conteudo);
        assert!(!caminho_parcial(&destino).exists());
        assert_eq!(ultimo, Some(Andamento::Verificando));
        drop(alca);
    }

    #[test]
    fn hash_errado_apaga_o_parcial() {
        let conteudo = vec![7u8; 5000];
        let dir = tempfile::tempdir().unwrap();
        let destino = dir.path().join("x.bin");
        let (url, _alca) = servidor(conteudo.clone());
        let erro = baixar(
            &cliente().unwrap(),
            &Alvo {
                url: &url,
                destino: &destino,
                tamanho: 5000,
                sha256: &"0".repeat(64),
            },
            &mut |_| {},
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(erro.contains("SHA-256"));
        assert!(!destino.exists());
        assert!(!caminho_parcial(&destino).exists());
    }

    #[test]
    fn cancelado_antes_de_comecar() {
        let dir = tempfile::tempdir().unwrap();
        let destino = dir.path().join("x.bin");
        let (url, _alca) = servidor(vec![1u8; 10]);
        let erro = baixar(
            &cliente().unwrap(),
            &Alvo {
                url: &url,
                destino: &destino,
                tamanho: 10,
                sha256: &"0".repeat(64),
            },
            &mut |_| {},
            &AtomicBool::new(true),
        )
        .unwrap_err();
        assert_eq!(erro, CANCELADO);
    }
}
