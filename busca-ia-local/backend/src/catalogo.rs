//! Catálogo dos modelos GGUF oferecidos na instalação e a sugestão pelo hardware.
//!
//! Nomes, tamanhos e SHA-256 conferidos na API pública do Hugging Face em 27 e 28/11/2026
//! (`/api/models/<repo>/tree/main`, campo `lfs.oid`). Os pequenos vão em Q4_K_M; os maiores, nas
//! quantizações que o usuário escolheu. As arquiteturas `gemma4`, `gpt-oss`, `mistral3` e `qwen35`
//! existem no llama.cpp fixado em [`crate::motor_local::VERSAO_LLAMA`]. A URL aponta para `main`; o hash fixo garante que o
//! arquivo baixado é exatamente o conferido (se o repositório mudar o arquivo, o download falha
//! na verificação em vez de rodar algo diferente).

use serde::Serialize;

use crate::hardware::Hardware;

/// Um modelo do catálogo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Modelo {
    pub id: &'static str,
    pub nome: &'static str,
    pub repositorio: &'static str,
    pub arquivo: &'static str,
    pub tamanho_bytes: u64,
    pub sha256: &'static str,
    pub parametros: &'static str,
    /// Memória recomendada (RAM livre, ou VRAM com GPU), em GB.
    pub ram_recomendada_gb: u32,
    pub descricao: &'static str,
    pub aviso: Option<&'static str>,
    /// Janela de contexto usada ao iniciar o servidor.
    pub contexto: u32,
    /// Argumentos extras do `llama-server` para este modelo.
    pub argumentos: &'static [&'static str],
}

/// Cache de atenção em 8 bits: é o que faz o gpt-oss 20B caber em 16 GB de placa de vídeo.
const CACHE_EM_8_BITS: &[&str] = &[
    "--flash-attn",
    "on",
    "--cache-type-k",
    "q8_0",
    "--cache-type-v",
    "q8_0",
];

const AVISO_NAO_TESTADO: &str =
    "Ainda não testado na busca deste app. Confira as respostas e as fontes.";

impl Modelo {
    /// URL oficial do arquivo no Hugging Face.
    pub fn url(&self) -> String {
        format!(
            "https://huggingface.co/{}/resolve/main/{}",
            self.repositorio, self.arquivo
        )
    }
}

/// Id do modelo padrão.
pub const PADRAO: &str = "qwen3.5-4b";

pub const MODELOS: &[Modelo] = &[
    Modelo {
        id: "qwen3.5-4b",
        nome: "Qwen3.5 4B",
        repositorio: "unsloth/Qwen3.5-4B-GGUF",
        arquivo: "Qwen3.5-4B-Q4_K_M.gguf",
        tamanho_bytes: 2_740_937_888,
        sha256: "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4",
        parametros: "4B",
        ram_recomendada_gb: 6,
        descricao: "Recomendado. Bom em português, entende bem o que você pede e cita as fontes com poucos erros.",
        aviso: None,
        contexto: 16_384,
        argumentos: &[],
    },
    Modelo {
        id: "qwen3.5-9b",
        nome: "Qwen3.5 9B",
        repositorio: "unsloth/Qwen3.5-9B-GGUF",
        arquivo: "Qwen3.5-9B-Q4_K_M.gguf",
        tamanho_bytes: 5_680_522_464,
        sha256: "03b74727a860a56338e042c4420bb3f04b2fec5734175f4cb9fa853daf52b7e8",
        parametros: "9B",
        ram_recomendada_gb: 10,
        descricao: "Para computador forte: respostas melhores e resumos mais fiéis, mas mais lento sem placa de vídeo.",
        aviso: None,
        contexto: 16_384,
        argumentos: &[],
    },
    Modelo {
        id: "qwen3.5-2b",
        nome: "Qwen3.5 2B",
        repositorio: "unsloth/Qwen3.5-2B-GGUF",
        arquivo: "Qwen3.5-2B-Q4_K_M.gguf",
        tamanho_bytes: 1_280_835_840,
        sha256: "aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223",
        parametros: "2B",
        ram_recomendada_gb: 3,
        descricao: "Leve e rápido, para computador com pouca memória.",
        aviso: Some("Qualidade menor: erra mais ao reescrever a busca e ao resumir. Confira as fontes."),
        contexto: 8_192,
        argumentos: &[],
    },
    Modelo {
        id: "minicpm5-2b",
        nome: "MiniCPM5 2B",
        repositorio: "openbmb/MiniCPM5-2B-GGUF",
        arquivo: "MiniCPM5-2B-Q4_K_M.gguf",
        tamanho_bytes: 1_561_318_368,
        sha256: "ec2d5801640099e97d8d7e8003ad4d81f336e757811f03a26173dddf386602fd",
        parametros: "2B",
        ram_recomendada_gb: 3,
        descricao: "Leve, bom em seguir instruções.",
        aviso: Some("Qualidade menor e idioma: o modelo foi treinado para inglês e chinês; em português pode responder pior ou trocar de idioma."),
        contexto: 8_192,
        argumentos: &[],
    },
    Modelo {
        id: "gemma4-12b-qat",
        nome: "Gemma 4 12B (QAT 4 bits)",
        repositorio: "google/gemma-4-12B-it-qat-q4_0-gguf",
        arquivo: "gemma-4-12b-it-qat-q4_0.gguf",
        tamanho_bytes: 6_975_879_296,
        sha256: "93567e57a8fe10b23569b9d9ec38cd005deedf71e29477c421a4b83f418a538b",
        parametros: "12B",
        ram_recomendada_gb: 10,
        descricao: "Uso geral, com boa escrita em português e chamadas de tools. Versão oficial do Google, a mais leve do 12B, com contexto maior.",
        aviso: Some(AVISO_NAO_TESTADO),
        contexto: 32_768,
        argumentos: &[],
    },
    Modelo {
        id: "gemma4-12b-q6",
        nome: "Gemma 4 12B (Q6_K)",
        repositorio: "unsloth/gemma-4-12b-it-GGUF",
        arquivo: "gemma-4-12b-it-Q6_K.gguf",
        tamanho_bytes: 9_786_022_720,
        sha256: "6f394336500bb5409bd68c31aa9d75097b5e6104f6cf30c82a09a7b64df41faf",
        parametros: "12B",
        ram_recomendada_gb: 14,
        descricao: "O mesmo Gemma 4 12B em 6 bits: arquivo maior e que pede mais memória.",
        aviso: Some(AVISO_NAO_TESTADO),
        contexto: 16_384,
        argumentos: &[],
    },
    Modelo {
        id: "gpt-oss-20b",
        nome: "gpt-oss 20B (MXFP4)",
        repositorio: "ggml-org/gpt-oss-20b-GGUF",
        arquivo: "gpt-oss-20b-MXFP4.gguf",
        tamanho_bytes: 12_109_566_624,
        sha256: "27cd6c432c7672cb812a92f611cf3ba7bbc35928262bb1e1253ff4ee6ae35901",
        parametros: "20B",
        ram_recomendada_gb: 16,
        descricao: "Modelo aberto da OpenAI, voltado a tarefas de várias etapas com tools. O maior da lista: pede placa de vídeo de 16 GB.",
        aviso: Some(AVISO_NAO_TESTADO),
        contexto: 16_384,
        argumentos: CACHE_EM_8_BITS,
    },
    Modelo {
        id: "qwen3.5-9b-q6",
        nome: "Qwen3.5 9B (Q6_K)",
        repositorio: "unsloth/Qwen3.5-9B-GGUF",
        arquivo: "Qwen3.5-9B-Q6_K.gguf",
        tamanho_bytes: 7_458_301_152,
        sha256: "91898433cf5ce0a8f45516a4cc3e9343b6e01d052d01f684309098c66a326c59",
        parametros: "9B",
        ram_recomendada_gb: 11,
        descricao: "Qwen3.5 9B em 6 bits: bom em código e em seguir o formato das tools, com contexto maior.",
        aviso: Some(AVISO_NAO_TESTADO),
        contexto: 32_768,
        argumentos: &[],
    },
    Modelo {
        id: "qwen3.5-9b-q8",
        nome: "Qwen3.5 9B (Q8_0)",
        repositorio: "unsloth/Qwen3.5-9B-GGUF",
        arquivo: "Qwen3.5-9B-Q8_0.gguf",
        tamanho_bytes: 9_527_502_048,
        sha256: "809626574d0cb43d4becfa56169980da2bb448f2299270f7be443cb89d0a6ae4",
        parametros: "9B",
        ram_recomendada_gb: 13,
        descricao: "Qwen3.5 9B em 8 bits: a quantização mais alta do 9B nesta lista.",
        aviso: Some(AVISO_NAO_TESTADO),
        contexto: 16_384,
        argumentos: &[],
    },
    Modelo {
        id: "ministral3-14b",
        nome: "Ministral 3 14B Instruct (Q4_K_M)",
        repositorio: "mistralai/Ministral-3-14B-Instruct-2512-GGUF",
        arquivo: "Ministral-3-14B-Instruct-2512-Q4_K_M.gguf",
        tamanho_bytes: 8_239_593_024,
        sha256: "824e0f3373e69b84f2cae46fdcb9bd1ebc6ab3bfc7acc125d818b7b8178cc613",
        parametros: "14B",
        ram_recomendada_gb: 12,
        descricao: "Alternativa da Mistral, voltada a chamadas de tools e respostas em JSON.",
        aviso: Some(AVISO_NAO_TESTADO),
        contexto: 32_768,
        argumentos: &[],
    },
    Modelo {
        id: "ternary-bonsai-2.5-27b",
        nome: "Ternary Bonsai 2.5 27B (Q2_0)",
        repositorio: "prism-ml/Ternary-Bonsai-2.5-27B-GGUF",
        arquivo: "Ternary-Bonsai-2.5-27B-Q2_0.gguf",
        tamanho_bytes: 7_673_194_848,
        sha256: "84496171ca79d4d33fb45612a2afd8303ec494baf916281023b7dc9cb3b3b9fa",
        parametros: "27B",
        ram_recomendada_gb: 12,
        descricao: "Modelo de 27B comprimido a pesos ternários (cerca de 2 bits): raciocínio e tools de um modelo grande em arquivo de 7,7 GB. Base Qwen3.8 27B, licença Apache 2.0.",
        aviso: Some("Ainda não testado na busca deste app. Na GPU via Vulkan este formato ainda usa um caminho mais lento; confira as respostas e as fontes."),
        contexto: 16_384,
        argumentos: &[],
    },
];

/// Procura um modelo pelo id.
pub fn modelo(id: &str) -> Option<&'static Modelo> {
    MODELOS.iter().find(|m| m.id == id)
}

const GB: u64 = 1024 * 1024 * 1024;

/// Sugere o modelo pelo hardware: com GPU de 10 GB ou mais (ou 32 GB de RAM), o 9B; com 6 GB de
/// memória sobrando, o 4B (padrão); abaixo disso, o 2B.
pub fn sugerir(hw: &Hardware) -> &'static str {
    let vram = hw.gpus.iter().map(|g| g.vram_bytes).max().unwrap_or(0);
    if vram >= 10 * GB || hw.ram_total_bytes >= 32 * GB {
        "qwen3.5-9b"
    } else if vram >= 6 * GB || hw.ram_total_bytes >= 12 * GB {
        PADRAO
    } else {
        "qwen3.5-2b"
    }
}

/// Resumo de um modelo para a interface.
#[derive(Debug, Clone, Serialize)]
pub struct ModeloResumo {
    pub id: String,
    pub nome: String,
    pub arquivo: String,
    pub tamanho_bytes: u64,
    pub ram_recomendada_gb: u32,
    pub parametros: String,
    pub descricao: String,
    pub aviso: Option<String>,
    pub instalado: bool,
    pub ativo: bool,
    pub sugerido: bool,
}

/// Monta o catálogo para a interface.
pub fn resumos(
    hw: &Hardware,
    instalado: impl Fn(&Modelo) -> bool,
    ativo: Option<&str>,
) -> Vec<ModeloResumo> {
    let sugerido = sugerir(hw);
    MODELOS
        .iter()
        .map(|m| ModeloResumo {
            id: m.id.to_string(),
            nome: m.nome.to_string(),
            arquivo: m.arquivo.to_string(),
            tamanho_bytes: m.tamanho_bytes,
            ram_recomendada_gb: m.ram_recomendada_gb,
            parametros: m.parametros.to_string(),
            descricao: m.descricao.to_string(),
            aviso: m.aviso.map(str::to_string),
            instalado: instalado(m),
            ativo: ativo == Some(m.id),
            sugerido: m.id == sugerido,
        })
        .collect()
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::hardware::Gpu;

    fn hw(ram_gb: u64, vram_gb: Option<u64>) -> Hardware {
        Hardware {
            ram_total_bytes: ram_gb * GB,
            ram_livre_bytes: ram_gb * GB / 2,
            gpus: vram_gb
                .map(|v| {
                    vec![Gpu {
                        nome: "GPU".into(),
                        vram_bytes: v * GB,
                    }]
                })
                .unwrap_or_default(),
            nucleos: 8,
        }
    }

    #[test]
    fn sugestao_pelo_hardware() {
        assert_eq!(sugerir(&hw(64, Some(16))), "qwen3.5-9b");
        assert_eq!(sugerir(&hw(16, None)), "qwen3.5-4b");
        assert_eq!(sugerir(&hw(8, Some(8))), "qwen3.5-4b");
        assert_eq!(sugerir(&hw(8, None)), "qwen3.5-2b");
    }

    #[test]
    fn catalogo_tem_padrao_e_avisos() {
        assert!(modelo(PADRAO).is_some());
        assert!(modelo("minicpm5-2b")
            .unwrap()
            .aviso
            .unwrap()
            .contains("idioma"));
        assert!(modelo("qwen3.5-2b")
            .unwrap()
            .aviso
            .unwrap()
            .contains("Qualidade menor"));
        let mut ids = std::collections::HashSet::new();
        let mut arquivos = std::collections::HashSet::new();
        for m in MODELOS {
            // Cada modelo baixa para um arquivo próprio na mesma pasta.
            assert!(ids.insert(m.id) && arquivos.insert(m.arquivo), "{}", m.id);
            assert!(m.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(m.arquivo.ends_with(".gguf") && m.tamanho_bytes > 1_000_000_000);
            assert_eq!(m.argumentos.is_empty(), m.id != "gpt-oss-20b");
            assert_eq!(m.sha256.len(), 64);
            assert!(m.url().starts_with("https://huggingface.co/"));
        }
        let r = resumos(&hw(16, None), |m| m.id == PADRAO, Some(PADRAO));
        assert!(r.iter().any(|m| m.instalado && m.ativo && m.sugerido));
    }
}
