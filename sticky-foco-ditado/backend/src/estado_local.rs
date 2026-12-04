//! Estado local (fora do cofre): janelas flutuantes e timer, em `sticky-notes.json` na pasta de
//! dados do app. Sempre gravado por `pastas::gravar_atomico`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ai_ecosystem_core::pastas;

use crate::erro::ResultadoSticky;
pub use crate::tipos::EstadoLocal;

/// Nome do arquivo na pasta de dados.
pub const ARQUIVO_ESTADO: &str = "sticky-notes.json";

/// Serializa as leituras-alterações-gravações do arquivo: as janelas (debounce das posições), o
/// laço do timer e os comandos gravam o mesmo arquivo de threads diferentes.
static BLOQUEIO: Mutex<()> = Mutex::new(());

/// Caminho do arquivo de estado.
pub fn caminho(pasta_dados: &Path) -> PathBuf {
    pasta_dados.join(ARQUIVO_ESTADO)
}

/// Lê o estado; arquivo ausente ou ilegível devolve o estado vazio (o app nunca falha por isso).
pub fn carregar(pasta_dados: &Path) -> EstadoLocal {
    std::fs::read(caminho(pasta_dados))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Grava o estado.
pub fn salvar(pasta_dados: &Path, estado: &EstadoLocal) -> ResultadoSticky<()> {
    let bytes = serde_json::to_vec_pretty(estado)
        .map_err(|erro| crate::ErroSticky::Disco(erro.to_string()))?;
    pastas::gravar_atomico(&caminho(pasta_dados), &bytes)?;
    Ok(())
}

/// Lê, altera e grava o estado sob o bloqueio; devolve o que a alteração devolveu.
pub fn atualizar<T>(
    pasta_dados: &Path,
    alteracao: impl FnOnce(&mut EstadoLocal) -> T,
) -> ResultadoSticky<T> {
    let _guarda = BLOQUEIO.lock().unwrap_or_else(|e| e.into_inner());
    let mut estado = carregar(pasta_dados);
    let resultado = alteracao(&mut estado);
    salvar(pasta_dados, &estado)?;
    Ok(resultado)
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::tipos::{EstadoJanela, EstadoTimer, TipoJanela};

    fn janela(rotulo: &str) -> EstadoJanela {
        EstadoJanela {
            rotulo: rotulo.to_string(),
            tipo: TipoJanela::Foco,
            nota_id: None,
            x: 10,
            y: 20,
            largura: 320.0,
            altura: 190.0,
            largura_normal: None,
            altura_normal: None,
            monitor: Some("\\\\.\\DISPLAY1".to_string()),
            aberta: true,
            fixada: true,
            protegida: true,
            protecao_suportada: false,
            bolinha: false,
        }
    }

    #[test]
    fn arquivo_ausente_ou_corrompido_devolve_estado_vazio() {
        let pasta = tempfile::tempdir().unwrap();
        assert_eq!(carregar(pasta.path()), EstadoLocal::default());
        std::fs::write(caminho(pasta.path()), "{ nao e json").unwrap();
        assert_eq!(carregar(pasta.path()), EstadoLocal::default());
    }

    #[test]
    fn atualizar_grava_e_a_leitura_devolve_o_mesmo() {
        let pasta = tempfile::tempdir().unwrap();
        atualizar(pasta.path(), |estado| {
            estado.janelas.push(janela("foco"));
            estado.timer = Some(EstadoTimer {
                titulo: "T".to_string(),
                duracao_seg: 60,
                acumulado_seg: 5,
                iniciado_em_ms: Some(1_000),
                esgotado_avisado: false,
            });
        })
        .unwrap();

        let lido = carregar(pasta.path());
        assert_eq!(lido.versao, 1);
        assert_eq!(lido.janelas.len(), 1);
        assert_eq!(lido.janelas[0].rotulo, "foco");
        assert_eq!(lido.timer.unwrap().acumulado_seg, 5);
        let nomes: Vec<_> = std::fs::read_dir(pasta.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(nomes, vec![ARQUIVO_ESTADO.to_string()]);
    }

    #[test]
    fn atualizacoes_concorrentes_nao_perdem_janelas() {
        let pasta = tempfile::tempdir().unwrap();
        let caminho_pasta = std::sync::Arc::new(pasta.path().to_path_buf());
        let tarefas: Vec<_> = (0..6)
            .map(|i| {
                let p = std::sync::Arc::clone(&caminho_pasta);
                std::thread::spawn(move || {
                    atualizar(&p, |e| e.janelas.push(janela(&format!("sticky-{i}")))).unwrap();
                })
            })
            .collect();
        for t in tarefas {
            t.join().unwrap();
        }
        assert_eq!(carregar(pasta.path()).janelas.len(), 6);
    }
}
