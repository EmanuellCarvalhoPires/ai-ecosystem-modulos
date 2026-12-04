//! Exclusão para a Lixeira do Windows (nunca apaga de vez). Dentro do cofre, o app usa a lixeira do
//! próprio cofre (`.trash`), como o Obsidian; isso fica no chamador.

use std::path::Path;

/// Manda o arquivo ou a pasta para a Lixeira do Windows.
#[cfg(windows)]
pub fn mandar_para_lixeira(caminho: &Path) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{SHFileOperationW, SHFILEOPSTRUCTW};

    if !caminho.is_absolute() {
        return Err("A exclusão precisa de um caminho absoluto.".to_string());
    }
    if !caminho.exists() {
        return Err(format!("{} não existe.", caminho.display()));
    }
    // Lista terminada por dois NULs, como a API exige.
    let mut origem: Vec<u16> = caminho.as_os_str().encode_wide_vec();
    origem.push(0);
    origem.push(0);
    const FO_DELETE: u32 = 0x0003;
    const FOF_SILENT: u16 = 0x0004;
    const FOF_NOCONFIRMATION: u16 = 0x0010;
    const FOF_ALLOWUNDO: u16 = 0x0040;
    const FOF_NOERRORUI: u16 = 0x0400;
    let mut operacao = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(origem.as_ptr()),
        fFlags: FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI,
        ..Default::default()
    };
    // SAFETY: a estrutura aponta para um buffer válido até o fim da chamada.
    let codigo = unsafe { SHFileOperationW(&mut operacao) };
    if codigo != 0 || operacao.fAnyOperationsAborted.as_bool() {
        return Err(format!(
            "O Windows não conseguiu mandar {} para a Lixeira (código {codigo}).",
            caminho.display()
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn mandar_para_lixeira(caminho: &Path) -> Result<(), String> {
    Err(format!(
        "Lixeira indisponível neste sistema; {} não foi apagado.",
        caminho.display()
    ))
}

#[cfg(windows)]
trait ParaWide {
    fn encode_wide_vec(&self) -> Vec<u16>;
}

#[cfg(windows)]
impl ParaWide for std::ffi::OsStr {
    fn encode_wide_vec(&self) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        self.encode_wide().collect()
    }
}

#[cfg(all(test, windows))]
mod testes {
    use super::*;

    #[test]
    fn caminho_relativo_e_recusado() {
        assert!(mandar_para_lixeira(Path::new("relativo.txt")).is_err());
    }

    /// Deixa um arquivo pequeno na Lixeira real a cada execução: rode à mão com `--ignored`.
    #[test]
    #[ignore]
    fn manda_arquivo_temporario_para_a_lixeira() {
        let dir = tempfile::tempdir().unwrap();
        let arquivo = dir.path().join("ai-ecosystem-teste-lixeira.txt");
        std::fs::write(&arquivo, b"x").unwrap();
        mandar_para_lixeira(&arquivo).unwrap();
        assert!(!arquivo.exists());
    }
}
