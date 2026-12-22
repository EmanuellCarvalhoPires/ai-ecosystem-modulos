//! Configuração da busca com IA (`<dados>/busca/config.json`). Nada aqui guarda segredo: a chave do
//! Claude Code e a do serviço de busca ficam no cofre de segredos, e aqui só o nome delas.

use std::path::Path;

use ai_ecosystem_core::pastas;
use serde::{Deserialize, Serialize};

use crate::motor_local::Variante;
use crate::raciocinio::{nivel_valido, ConfigRaciocinio};
use crate::{pasta_busca, ARQUIVO_CONFIG};

/// Onde a busca procura.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Escopo {
    /// Pastas do app (o cofre).
    #[default]
    App,
    /// Cofre e todas as pastas indexadas pelo app (AIE-9).
    Indexadas,
    /// Computador todo (índice próprio do app, se ativado) mais o cofre e as indexadas.
    Computador,
    /// Computador todo mais Atlassian (twg) e internet.
    Tudo,
}

/// Quem escreve a resposta.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Motor {
    #[default]
    Local,
    Claude,
    Antigravity,
}

/// Serviço de busca na internet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ServicoInternet {
    /// Busca pública gratuita, sem cadastro.
    #[default]
    Duckduckgo,
    /// Brave Search API (precisa de chave no Environment Keys).
    Brave,
}

/// Pastas e nomes que o índice do computador pula por padrão (além de credenciais, sempre fora).
pub const EXCLUSOES_PADRAO: &[&str] = &[
    "C:\\Windows",
    "C:\\Program Files",
    "C:\\Program Files (x86)",
    "C:\\ProgramData",
    "AppData",
    "node_modules",
    "$Recycle.Bin",
    "System Volume Information",
    ".git",
    "target",
    ".cache",
    "__pycache__",
    ".venv",
];

/// Tamanho máximo padrão, em MB, para ler o texto de um arquivo no índice do computador.
pub const TAMANHO_MAX_MB_PADRAO: u32 = 5;
/// Limite máximo aceito, em MB, para `tamanho_max_mb` (alinhado com a interface).
pub const TAMANHO_MAX_MB_LIMITE: u32 = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConfigIndiceComputador {
    pub ativo: bool,
    pub exclusoes: Vec<String>,
    pub tamanho_max_mb: u32,
}

impl Default for ConfigIndiceComputador {
    fn default() -> Self {
        Self {
            ativo: false,
            exclusoes: EXCLUSOES_PADRAO.iter().map(|s| s.to_string()).collect(),
            tamanho_max_mb: TAMANHO_MAX_MB_PADRAO,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ConfigInternet {
    pub ligada: bool,
    pub servico: ServicoInternet,
    /// Nome do segredo com a chave do serviço de busca (opcional).
    pub segredo_chave: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ConfigBusca {
    /// Id do modelo do catálogo em uso (já baixado).
    pub modelo_ativo: Option<String>,
    pub motor_padrao: Motor,
    pub escopo_padrao: Escopo,
    /// Nome do segredo com o token do `claude setup-token` em uso (troca manual).
    pub chave_claude_ativa: Option<String>,
    pub indice_computador: ConfigIndiceComputador,
    pub internet: ConfigInternet,
    /// Raciocínio da IA local (AIE-71): limite por pergunta e medição do modelo.
    pub raciocinio: ConfigRaciocinio,
    /// Variante funcional do motor local persistida após instalação ou fallback Vulkan -> CPU.
    pub variante_motor: Option<Variante>,
}

/// Alteração parcial vinda da interface.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AlteracaoConfig {
    pub motor_padrao: Option<Motor>,
    pub escopo_padrao: Option<Escopo>,
    pub indice_computador: Option<AlteracaoIndice>,
    pub internet: Option<AlteracaoInternet>,
    /// Novo limite de raciocínio por pergunta (zero desliga).
    pub raciocinio_tokens: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AlteracaoIndice {
    pub ativo: Option<bool>,
    pub exclusoes: Option<Vec<String>>,
    pub tamanho_max_mb: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AlteracaoInternet {
    pub ligada: Option<bool>,
    pub servico: Option<ServicoInternet>,
    /// Ausente: não muda; `null` ou texto vazio: limpa o nome.
    #[serde(deserialize_with = "presente_ou_nulo")]
    pub segredo_chave: Option<Option<String>>,
}

/// Distingue campo ausente (`None`) de campo `null` (`Some(None)`).
fn presente_ou_nulo<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<String>>, D::Error> {
    Ok(Some(Option::<String>::deserialize(d)?))
}

impl ConfigBusca {
    /// Lê a configuração; arquivo ausente ou inválido devolve o padrão.
    pub fn carregar(dados: &Path) -> Self {
        let caminho = pasta_busca(dados).join(ARQUIVO_CONFIG);
        std::fs::read(&caminho)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Grava de forma atômica.
    pub fn salvar(&self, dados: &Path) -> Result<(), String> {
        let pasta = pasta_busca(dados);
        pastas::garantir_pasta(&pasta).map_err(|e| e.to_string())?;
        let json = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        pastas::gravar_atomico(&pasta.join(ARQUIVO_CONFIG), &json).map_err(|e| e.to_string())
    }

    /// Aplica a alteração, validando os valores.
    pub fn aplicar(&mut self, alteracao: AlteracaoConfig) -> Result<(), String> {
        if let Some(m) = alteracao.motor_padrao {
            self.motor_padrao = m;
        }
        if let Some(e) = alteracao.escopo_padrao {
            self.escopo_padrao = e;
        }
        if let Some(tokens) = alteracao.raciocinio_tokens {
            if !nivel_valido(tokens) {
                return Err(
                    "O limite de raciocínio precisa ser Desligado, entre 100 e 6.000 tokens ou completo (sem limite)."
                        .to_string(),
                );
            }
            self.raciocinio.tokens_por_pergunta = tokens;
        }
        if let Some(indice) = alteracao.indice_computador {
            if let Some(ativo) = indice.ativo {
                self.indice_computador.ativo = ativo;
            }
            if let Some(lista) = indice.exclusoes {
                let mut limpa: Vec<String> = Vec::new();
                for item in lista {
                    let item = item.trim().to_string();
                    if item.is_empty() || limpa.contains(&item) {
                        continue;
                    }
                    if item.chars().count() > 260 {
                        return Err("Uma exclusão passa de 260 caracteres.".to_string());
                    }
                    limpa.push(item);
                }
                if limpa.len() > 200 {
                    return Err("A lista de exclusões passa de 200 itens.".to_string());
                }
                self.indice_computador.exclusoes = limpa;
            }
            if let Some(mb) = indice.tamanho_max_mb {
                if !(1..=TAMANHO_MAX_MB_LIMITE).contains(&mb) {
                    return Err(format!(
                        "O tamanho máximo precisa ficar entre 1 e {TAMANHO_MAX_MB_LIMITE} MB."
                    ));
                }
                self.indice_computador.tamanho_max_mb = mb;
            }
        }
        if let Some(internet) = alteracao.internet {
            if let Some(ligada) = internet.ligada {
                self.internet.ligada = ligada;
            }
            if let Some(servico) = internet.servico {
                self.internet.servico = servico;
            }
            if let Some(nome) = internet.segredo_chave {
                self.internet.segredo_chave =
                    nome.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn padrao_tem_exclusoes_e_indice_desligado() {
        let c = ConfigBusca::default();
        assert!(!c.indice_computador.ativo);
        assert!(c
            .indice_computador
            .exclusoes
            .iter()
            .any(|e| e == "node_modules"));
        assert_eq!(c.escopo_padrao, Escopo::App);
        assert_eq!(c.motor_padrao, Motor::Local);
    }

    #[test]
    fn grava_e_le_de_volta() {
        let dir = tempfile::tempdir().unwrap();
        let c = ConfigBusca {
            modelo_ativo: Some("qwen3.5-4b".into()),
            ..ConfigBusca::default()
        };
        c.salvar(dir.path()).unwrap();
        assert_eq!(ConfigBusca::carregar(dir.path()), c);
    }

    #[test]
    fn aplica_alteracao_e_valida() {
        let mut c = ConfigBusca::default();
        let alt: AlteracaoConfig = serde_json::from_value(serde_json::json!({
            "escopo_padrao": "tudo",
            "indice_computador": {"exclusoes": [" a ", "a", "", "b"], "tamanho_max_mb": 10},
            "internet": {"ligada": true, "segredo_chave": "  BRAVE  "}
        }))
        .unwrap();
        c.aplicar(alt).unwrap();
        assert_eq!(c.escopo_padrao, Escopo::Tudo);
        assert_eq!(c.indice_computador.exclusoes, vec!["a", "b"]);
        assert_eq!(c.indice_computador.tamanho_max_mb, 10);
        assert!(c.internet.ligada);
        assert_eq!(c.internet.segredo_chave.as_deref(), Some("BRAVE"));
        let limpar: AlteracaoConfig =
            serde_json::from_value(serde_json::json!({"internet": {"segredo_chave": null}}))
                .unwrap();
        c.aplicar(limpar).unwrap();
        assert_eq!(c.internet.segredo_chave, None);
        let sem_mudar: AlteracaoConfig =
            serde_json::from_value(serde_json::json!({"internet": {"ligada": false}})).unwrap();
        assert!(sem_mudar.internet.unwrap().segredo_chave.is_none());
        let ruim: AlteracaoConfig =
            serde_json::from_value(serde_json::json!({"indice_computador": {"tamanho_max_mb": 0}}))
                .unwrap();
        assert!(c.aplicar(ruim).is_err());
    }

    #[test]
    fn raciocinio_comeca_desligado_e_aceita_faixa_ou_ilimitado() {
        let mut c = ConfigBusca::default();
        assert_eq!(c.raciocinio.tokens_por_pergunta, 0);
        assert!(c.raciocinio.medicao.is_none());
        let valido: AlteracaoConfig =
            serde_json::from_value(serde_json::json!({"raciocinio_tokens": 1500})).unwrap();
        c.aplicar(valido).unwrap();
        assert_eq!(c.raciocinio.tokens_por_pergunta, 1500);
        let intermediario: AlteracaoConfig =
            serde_json::from_value(serde_json::json!({"raciocinio_tokens": 2300})).unwrap();
        c.aplicar(intermediario).unwrap();
        assert_eq!(c.raciocinio.tokens_por_pergunta, 2300);
        let ilimitado: AlteracaoConfig = serde_json::from_value(
            serde_json::json!({"raciocinio_tokens": crate::raciocinio::LIMITE_ILIMITADO}),
        )
        .unwrap();
        c.aplicar(ilimitado).unwrap();
        assert_eq!(
            c.raciocinio.tokens_por_pergunta,
            crate::raciocinio::LIMITE_ILIMITADO
        );
        let ruim: AlteracaoConfig =
            serde_json::from_value(serde_json::json!({"raciocinio_tokens": 7000})).unwrap();
        assert!(c.aplicar(ruim).is_err());
        assert_eq!(
            c.raciocinio.tokens_por_pergunta,
            crate::raciocinio::LIMITE_ILIMITADO
        );
        // Configuração antiga, sem o campo, continua valendo.
        let antiga: ConfigBusca = serde_json::from_str("{\"modelo_ativo\": \"x\"}").unwrap();
        assert_eq!(antiga.raciocinio, ConfigRaciocinio::default());
        assert_eq!(antiga.variante_motor, None);
    }

    #[test]
    fn tamanho_max_mb_respeita_limite_200_mb() {
        let mut c = ConfigBusca::default();
        let ok: AlteracaoConfig = serde_json::from_value(serde_json::json!({
            "indice_computador": {"tamanho_max_mb": TAMANHO_MAX_MB_LIMITE}
        }))
        .unwrap();
        c.aplicar(ok).unwrap();
        assert_eq!(c.indice_computador.tamanho_max_mb, 200);

        let acima: AlteracaoConfig = serde_json::from_value(serde_json::json!({
            "indice_computador": {"tamanho_max_mb": TAMANHO_MAX_MB_LIMITE + 1}
        }))
        .unwrap();
        assert!(c.aplicar(acima).is_err());
        assert_eq!(c.indice_computador.tamanho_max_mb, 200);
    }

    #[test]
    fn variante_motor_persiste_em_config() {
        let dir = tempfile::tempdir().unwrap();
        let c = ConfigBusca {
            variante_motor: Some(Variante::Cpu),
            ..ConfigBusca::default()
        };
        c.salvar(dir.path()).unwrap();
        assert_eq!(
            ConfigBusca::carregar(dir.path()).variante_motor,
            Some(Variante::Cpu)
        );
    }
}
