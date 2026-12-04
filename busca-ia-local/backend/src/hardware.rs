//! Detecção do hardware para sugerir o modelo: memória (RAM) e placas de vídeo com a memória
//! dedicada (DXGI no Windows).

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Gpu {
    pub nome: String,
    pub vram_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct Hardware {
    pub ram_total_bytes: u64,
    pub ram_livre_bytes: u64,
    pub gpus: Vec<Gpu>,
    pub nucleos: u32,
}

impl Hardware {
    /// Há placa de vídeo com pelo menos 2 GB dedicados (vale usar a GPU no llama.cpp).
    pub fn tem_gpu_util(&self) -> bool {
        self.gpus
            .iter()
            .any(|g| g.vram_bytes >= 2 * 1024 * 1024 * 1024)
    }
}

/// Detecta o hardware desta máquina. Falhas viram zero (a sugestão cai no modelo menor).
pub fn detectar() -> Hardware {
    let nucleos = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);
    let (ram_total_bytes, ram_livre_bytes) = memoria();
    Hardware {
        ram_total_bytes,
        ram_livre_bytes,
        gpus: placas(),
        nucleos,
    }
}

#[cfg(windows)]
fn memoria() -> (u64, u64) {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: a estrutura é válida, com o tamanho preenchido como a API exige.
    match unsafe { GlobalMemoryStatusEx(&mut status) } {
        Ok(()) => (status.ullTotalPhys, status.ullAvailPhys),
        Err(_) => (0, 0),
    }
}

#[cfg(not(windows))]
fn memoria() -> (u64, u64) {
    (0, 0)
}

#[cfg(windows)]
fn placas() -> Vec<Gpu> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
    };
    let mut lista = Vec::new();
    // SAFETY: chamadas COM simples; os objetos são soltos pelo Drop do windows-rs.
    let Ok(fabrica) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return lista;
    };
    let mut indice = 0u32;
    // SAFETY: EnumAdapters1 devolve erro quando acabam os adaptadores.
    while let Ok(adaptador) = unsafe { fabrica.EnumAdapters1(indice) } {
        indice += 1;
        // SAFETY: o adaptador é válido enquanto a variável existe.
        let Ok(desc) = (unsafe { adaptador.GetDesc1() }) else {
            continue;
        };
        if desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
            continue;
        }
        let fim = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let nome = String::from_utf16_lossy(&desc.Description[..fim])
            .trim()
            .to_string();
        let vram = desc.DedicatedVideoMemory as u64;
        if lista
            .iter()
            .any(|g: &Gpu| g.nome == nome && g.vram_bytes == vram)
        {
            continue;
        }
        lista.push(Gpu {
            nome,
            vram_bytes: vram,
        });
        if indice > 16 {
            break;
        }
    }
    lista
}

#[cfg(not(windows))]
fn placas() -> Vec<Gpu> {
    Vec::new()
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn detecta_sem_panico() {
        let hw = detectar();
        assert!(hw.nucleos >= 1);
        #[cfg(windows)]
        assert!(hw.ram_total_bytes > 0);
    }
}
