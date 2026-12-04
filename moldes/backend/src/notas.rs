//! Planejamento e gravação atômica de notas no cofre com resolução de colisão (`note-creator.ts`).

use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use ai_ecosystem_core::escrita::{
    atualizar_com_releitura, gravar_se_inalterado, ResultadoGravacao, TENTATIVAS_PADRAO,
};

use crate::dados::verificar_caminho_do_cofre;
use crate::tipos::{ErroDeUsuario, RegraDeColisao};

const MAX_INCREMENTOS: usize = 1000;
const MAX_TENTATIVAS_CRIACAO: usize = 5;
const PAUSAS_ENTRADA_MS: [u64; 5] = [2, 5, 10, 20, 40];

/// Resultado do planejamento de escrita de uma nota (`NotePlan` no TS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanoDeNota {
    /// Caminho final onde a nota será gravada.
    pub caminho: String,
    /// Caminho pedido antes de aplicar a regra de colisão.
    pub pedido: String,
    /// Verdadeiro quando o caminho pedido já existia no cofre no momento do planejamento.
    pub existe: bool,
    /// Verdadeiro quando o arquivo existente será substituído (`overwrite`).
    pub sobrescrever: bool,
    /// Verdadeiro quando o caminho final difere do pedido (`incremental`).
    pub renomeado: bool,
}

/// Resultado efetivo da gravação da nota no cofre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EscritaDeNota {
    pub caminho: String,
    pub sobrescreveu: bool,
    pub renomeado: bool,
}

fn dividir_caminho(caminho: &str) -> (&str, &str, &str) {
    let (dir, nome) = match caminho.rfind('/') {
        Some(pos) => (&caminho[..pos], &caminho[pos + 1..]),
        None => ("", caminho),
    };
    match nome.rfind('.') {
        Some(dot) if dot > 0 => (dir, &nome[..dot], &nome[dot..]),
        _ => (dir, nome, ""),
    }
}

fn dir_de(caminho: &str) -> &str {
    match caminho.rfind('/') {
        Some(pos) => &caminho[..pos],
        None => "",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TipoEntrada {
    Arquivo,
    Pasta,
    Ausente,
}

/// Criador de notas e pastas no cofre sobre `ai_ecosystem_core::escrita` (`NoteCreator` no TS).
#[derive(Debug, Clone)]
pub struct CriadorDeNotas {
    pub raiz: PathBuf,
    pub pasta_de_config: String,
}

impl CriadorDeNotas {
    /// Cria um criador de notas apontando para `raiz` com `.obsidian` como pasta de configuração.
    pub fn novo(raiz: impl Into<PathBuf>) -> Self {
        Self {
            raiz: raiz.into(),
            pasta_de_config: ".obsidian".to_string(),
        }
    }

    /// Define uma pasta de configuração customizada do Obsidian (ex.: testes).
    pub fn com_pasta_de_config(mut self, pasta: impl Into<String>) -> Self {
        self.pasta_de_config = pasta.into();
        self
    }

    fn consultar_entrada(&self, relativo: &str) -> Result<TipoEntrada, std::io::Error> {
        let caminho = self.raiz.join(relativo);
        for pausa in PAUSAS_ENTRADA_MS
            .iter()
            .copied()
            .map(Some)
            .chain(std::iter::once(None))
        {
            let erro_pendente = match fs::metadata(&caminho) {
                Ok(meta) => {
                    return Ok(if meta.is_dir() {
                        TipoEntrada::Pasta
                    } else {
                        TipoEntrada::Arquivo
                    });
                }
                Err(e) if e.kind() == ErrorKind::NotFound => match fs::symlink_metadata(&caminho) {
                    Ok(meta) => {
                        return Ok(if meta.is_dir() {
                            TipoEntrada::Pasta
                        } else {
                            TipoEntrada::Arquivo
                        });
                    }
                    Err(sym_err) if sym_err.kind() == ErrorKind::NotFound => {
                        return Ok(TipoEntrada::Ausente);
                    }
                    Err(sym_err) => sym_err,
                },
                Err(e) => e,
            };
            if erro_pendente.kind() == ErrorKind::PermissionDenied {
                if let Some(ms) = pausa {
                    thread::sleep(Duration::from_millis(ms));
                    continue;
                }
            }
            return Err(erro_pendente);
        }
        unreachable!("loop de consulta sempre retorna")
    }

    /// Decide o caminho final respeitando a [`RegraDeColisao`] sem gravar nada (`plan` no TS).
    pub fn planejar(
        &self,
        pedido: &str,
        regra: RegraDeColisao,
    ) -> Result<PlanoDeNota, ErroDeUsuario> {
        let pedido_limpo =
            verificar_caminho_do_cofre(pedido, &self.pasta_de_config, "target_path")?;

        match self.consultar_entrada(&pedido_limpo) {
            Ok(TipoEntrada::Pasta) => {
                return Err(ErroDeUsuario::conflito(format!(
                    "\"{pedido_limpo}\" is a folder. Choose a file path for the note."
                )));
            }
            Ok(TipoEntrada::Ausente) => {
                return Ok(PlanoDeNota {
                    caminho: pedido_limpo.clone(),
                    pedido: pedido_limpo,
                    existe: false,
                    sobrescrever: false,
                    renomeado: false,
                });
            }
            Ok(TipoEntrada::Arquivo) => {}
            Err(erro) => {
                return Err(ErroDeUsuario::conflito(format!(
                    "Could not inspect \"{pedido_limpo}\": {erro}"
                )));
            }
        }

        match regra {
            RegraDeColisao::Error => Err(ErroDeUsuario::conflito(format!(
                "A note already exists at \"{pedido_limpo}\" and the collision rule is \"error\". Choose another target_path or change the template's collision_rule to \"incremental\" or \"overwrite\"."
            ))),
            RegraDeColisao::Overwrite => Ok(PlanoDeNota {
                caminho: pedido_limpo.clone(),
                pedido: pedido_limpo,
                existe: true,
                sobrescrever: true,
                renomeado: false,
            }),
            RegraDeColisao::Incremental => {
                let (dir, base, ext) = dividir_caminho(&pedido_limpo);
                for n in 1..=MAX_INCREMENTOS {
                    let candidato = if dir.is_empty() {
                        format!("{base} {n}{ext}")
                    } else {
                        format!("{dir}/{base} {n}{ext}")
                    };
                    match self.consultar_entrada(&candidato) {
                        Ok(TipoEntrada::Ausente) => {
                            return Ok(PlanoDeNota {
                                caminho: candidato,
                                pedido: pedido_limpo,
                                existe: true,
                                sobrescrever: false,
                                renomeado: true,
                            });
                        }
                        Ok(TipoEntrada::Arquivo | TipoEntrada::Pasta) => {}
                        Err(erro) => {
                            return Err(ErroDeUsuario::conflito(format!(
                                "Could not inspect \"{candidato}\": {erro}"
                            )));
                        }
                    }
                }
                Err(ErroDeUsuario::conflito(format!(
                    "Could not find a free name for \"{pedido_limpo}\" after {MAX_INCREMENTOS} tries."
                )))
            }
        }
    }

    /// Garante que todas as pastas intermediárias de `dir` existam, recusando arquivo no caminho (`ensureFolder` no TS).
    pub fn garantir_pasta(&self, dir: &str) -> Result<(), ErroDeUsuario> {
        if dir.is_empty() {
            return Ok(());
        }
        let mut atual = String::new();
        for segmento in dir.split('/').filter(|s| !s.is_empty()) {
            if atual.is_empty() {
                atual.push_str(segmento);
            } else {
                atual.push('/');
                atual.push_str(segmento);
            }
            match self.consultar_entrada(&atual) {
                Ok(TipoEntrada::Pasta) => continue,
                Ok(TipoEntrada::Arquivo) => {
                    return Err(ErroDeUsuario::conflito(format!(
                        "\"{atual}\" is a file, so the folder \"{dir}\" cannot be created."
                    )));
                }
                Ok(TipoEntrada::Ausente) => {
                    let disco = self.raiz.join(&atual);
                    if let Err(erro) = fs::create_dir(&disco) {
                        match self.consultar_entrada(&atual) {
                            Ok(TipoEntrada::Pasta) => {}
                            Ok(TipoEntrada::Arquivo) => {
                                return Err(ErroDeUsuario::conflito(format!(
                                    "\"{atual}\" is a file, so the folder \"{dir}\" cannot be created."
                                )));
                            }
                            Ok(TipoEntrada::Ausente) | Err(_) => {
                                return Err(ErroDeUsuario::conflito(format!(
                                    "Could not create the folder \"{atual}\": {erro}"
                                )));
                            }
                        }
                    }
                }
                Err(erro) => {
                    return Err(ErroDeUsuario::conflito(format!(
                        "Could not inspect the folder \"{atual}\": {erro}"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Grava a nota no caminho planejado passando por `ai_ecosystem_core::escrita` (`write` no TS).
    pub fn escrever(
        &self,
        plano: &PlanoDeNota,
        conteudo: &str,
        regra: RegraDeColisao,
    ) -> Result<EscritaDeNota, ErroDeUsuario> {
        self.garantir_pasta(dir_de(&plano.caminho))?;
        if plano.sobrescrever {
            let disco = self.raiz.join(&plano.caminho);
            atualizar_com_releitura(&disco, TENTATIVAS_PADRAO, |_| {
                Ok(Some(conteudo.to_string()))
            })
            .map_err(|erro| {
                ErroDeUsuario::conflito(format!("Could not write \"{}\": {erro}", plano.caminho))
            })?;
            return Ok(EscritaDeNota {
                caminho: plano.caminho.clone(),
                sobrescreveu: true,
                renomeado: plano.renomeado,
            });
        }

        let mut atual = plano.clone();
        for tentativa in 0..MAX_TENTATIVAS_CRIACAO {
            if tentativa > 0 {
                atual = self.planejar(&plano.pedido, RegraDeColisao::Incremental)?;
                self.garantir_pasta(dir_de(&atual.caminho))?;
            }
            let disco = self.raiz.join(&atual.caminho);
            match gravar_se_inalterado(&disco, None, conteudo) {
                Ok(ResultadoGravacao::Gravado(_)) => {
                    return Ok(EscritaDeNota {
                        caminho: atual.caminho,
                        sobrescreveu: false,
                        renomeado: atual.renomeado,
                    });
                }
                Ok(ResultadoGravacao::Conflito) => {
                    let ausente = matches!(
                        self.consultar_entrada(&atual.caminho),
                        Ok(TipoEntrada::Ausente)
                    );
                    if regra != RegraDeColisao::Incremental || ausente {
                        return Err(ErroDeUsuario::conflito(format!(
                            "Could not create \"{}\": Already exists: {}",
                            atual.caminho, atual.caminho
                        )));
                    }
                }
                Err(erro) => {
                    return Err(ErroDeUsuario::conflito(format!(
                        "Could not create \"{}\": {erro}",
                        atual.caminho
                    )));
                }
            }
        }

        Err(ErroDeUsuario::conflito(format!(
            "Could not create \"{}\": the path keeps being taken.",
            plano.caminho
        )))
    }
}
