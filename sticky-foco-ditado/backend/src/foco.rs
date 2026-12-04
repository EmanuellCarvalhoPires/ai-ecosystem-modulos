//! Foco: junta a Fila de Foco (no cofre) e o timer (estado local) nas operações que a interface
//! chama. O "agora" é sempre parâmetro, então tudo é testável sem relógio.
//!
//! O timer pertence à tarefa atual (a primeira pendente): se o título da primeira pendente
//! mudar, o timer guardado deixa de valer e é descartado.

use std::path::PathBuf;

use chrono::{DateTime, FixedOffset};

use crate::erro::{ErroSticky, ResultadoSticky};
use crate::estado_local::{self, EstadoLocal};
use crate::fila::{Fila, DURACAO_MAXIMA_MIN};
use crate::horario::{self, HorarioChegou};
use crate::timer;
use crate::tipos::{AcaoTimer, EstadoFoco, EstadoTimer, FilaFoco};

/// Timer que acabou de esgotar (devolvido uma vez por timer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Esgotado {
    pub titulo: String,
    pub duracao_seg: u64,
}

/// Operações de Foco sobre um cofre e uma pasta de dados.
#[derive(Debug, Clone)]
pub struct Foco {
    fila: Fila,
    pasta_dados: PathBuf,
    /// Duração usada quando a tarefa não tem timer próprio (`ConfigSticky.duracao_padrao_min`).
    duracao_padrao_min: Option<u32>,
}

impl Foco {
    pub fn novo(
        cofre: impl Into<PathBuf>,
        pasta: &str,
        pasta_dados: impl Into<PathBuf>,
        duracao_padrao_min: Option<u32>,
    ) -> ResultadoSticky<Self> {
        Ok(Self {
            fila: Fila::novo(cofre, pasta)?,
            pasta_dados: pasta_dados.into(),
            duracao_padrao_min,
        })
    }

    /// A fila e o timer da tarefa atual, sem gravar nada.
    pub fn estado(&self, agora: DateTime<FixedOffset>) -> ResultadoSticky<EstadoFoco> {
        let fila = self.fila.ler()?;
        let local = estado_local::carregar(&self.pasta_dados);
        Ok(montar(fila, &local, agora))
    }

    /// Acrescenta uma tarefa no fim das pendentes; um horário que já passou hoje não avisa.
    pub fn adicionar(
        &self,
        titulo: &str,
        duracao_min: Option<u32>,
        horario: Option<&str>,
        agora: DateTime<FixedOffset>,
    ) -> ResultadoSticky<EstadoFoco> {
        let fila = self.fila.adicionar(titulo, duracao_min, horario)?;
        self.sincronizar(fila, agora, true)
    }

    /// Edita a tarefa; `horario` `None` remove o horário. Horário novo que já passou hoje não avisa.
    pub fn editar(
        &self,
        indice: usize,
        titulo_esperado: &str,
        titulo: &str,
        duracao_min: Option<u32>,
        horario: Option<&str>,
        agora: DateTime<FixedOffset>,
    ) -> ResultadoSticky<EstadoFoco> {
        let fila = self
            .fila
            .editar(indice, titulo_esperado, titulo, duracao_min, horario)?;
        let estado = self.sincronizar(fila, agora, true)?;
        // Mudar só a duração da tarefa atual muda o total do timer dela.
        if indice == 0
            && estado
                .timer
                .as_ref()
                .is_some_and(|t| t.titulo == titulo_esperado)
        {
            if let Some(minutos) = duracao_min {
                let novo_titulo = estado.fila.pendentes[0].titulo.clone();
                estado_local::atualizar(&self.pasta_dados, |local| {
                    if let Some(t) = local.timer.as_mut().filter(|t| t.titulo == novo_titulo) {
                        timer::definir(t, minutos);
                    }
                })?;
                return self.estado(agora);
            }
        }
        Ok(estado)
    }

    pub fn remover(
        &self,
        indice: usize,
        titulo_esperado: &str,
        agora: DateTime<FixedOffset>,
    ) -> ResultadoSticky<EstadoFoco> {
        let fila = self.fila.remover(indice, titulo_esperado)?;
        self.sincronizar(fila, agora, false)
    }

    pub fn mover(
        &self,
        de: usize,
        para: usize,
        titulo_esperado: &str,
        agora: DateTime<FixedOffset>,
    ) -> ResultadoSticky<EstadoFoco> {
        let fila = self.fila.mover(de, para, titulo_esperado)?;
        self.sincronizar(fila, agora, false)
    }

    /// Manda a tarefa atual para o fim da fila (o timer dela é descartado).
    pub fn pular(
        &self,
        titulo_esperado: &str,
        agora: DateTime<FixedOffset>,
    ) -> ResultadoSticky<EstadoFoco> {
        let fila = self.fila.pular(titulo_esperado)?;
        self.sincronizar(fila, agora, false)
    }

    /// Conclui a tarefa atual; o tempo gasto vem do timer (sem timer, conta 1 minuto).
    pub fn concluir(
        &self,
        titulo_esperado: &str,
        agora: DateTime<FixedOffset>,
    ) -> ResultadoSticky<EstadoFoco> {
        let agora_ms = agora.timestamp_millis();
        let local = estado_local::carregar(&self.pasta_dados);
        let do_timer = local
            .timer
            .filter(|t| t.titulo == titulo_esperado)
            .map(|t| {
                (
                    timer::decorrido_seg(&t, agora_ms),
                    u32::try_from(t.duracao_seg.div_ceil(60)).ok(),
                )
            });
        let (gasto_seg, duracao_min) = do_timer.unwrap_or((0, None));
        let fila = self
            .fila
            .concluir(titulo_esperado, gasto_seg, duracao_min, agora)?;
        self.sincronizar(fila, agora, false)
    }

    /// Conclui a pendente de qualquer posição (AIE-47). No índice 0 é [`Foco::concluir`] (o
    /// tempo gasto vem do timer); nas outras posições a tarefa não tem timer e conta 1 minuto,
    /// e o timer da tarefa atual continua intacto.
    pub fn concluir_indice(
        &self,
        indice: usize,
        titulo_esperado: &str,
        agora: DateTime<FixedOffset>,
    ) -> ResultadoSticky<EstadoFoco> {
        if indice == 0 {
            return self.concluir(titulo_esperado, agora);
        }
        let fila = self
            .fila
            .concluir_indice(indice, titulo_esperado, 0, None, agora)?;
        self.sincronizar(fila, agora, false)
    }

    /// Executa uma ação do timer da tarefa atual.
    pub fn timer(
        &self,
        acao: AcaoTimer,
        minutos: Option<u32>,
        agora: DateTime<FixedOffset>,
    ) -> ResultadoSticky<EstadoFoco> {
        let agora_ms = agora.timestamp_millis();
        let fila = self.fila.ler()?;
        let atual = fila.pendentes.first().ok_or_else(|| {
            ErroSticky::Invalido("Não há tarefa atual na Fila de Foco.".to_string())
        })?;
        let minutos = validar_minutos(acao, minutos)?;
        let duracao_base = minutos.or(atual.duracao_min).or(self.duracao_padrao_min);

        let resultado = estado_local::atualizar(&self.pasta_dados, |local| {
            let original = local.timer.clone();
            let existente = local.timer.take().filter(|t| t.titulo == atual.titulo);
            let novo = |segundos: Option<u32>| {
                segundos.map(|m| timer::novo(&atual.titulo, u64::from(m) * 60))
            };
            let resultado: ResultadoSticky<Option<EstadoTimer>> = match acao {
                AcaoTimer::Iniciar => existente
                    .or_else(|| novo(duracao_base))
                    .map(|mut t| {
                        timer::iniciar(&mut t, agora_ms);
                        Some(t)
                    })
                    .ok_or_else(sem_duracao),
                AcaoTimer::Pausar => Ok(existente.map(|mut t| {
                    timer::pausar(&mut t, agora_ms);
                    t
                })),
                AcaoTimer::Reiniciar => Ok(existente.map(|mut t| {
                    timer::reiniciar(&mut t);
                    t
                })),
                AcaoTimer::Estender => existente
                    .or_else(|| novo(atual.duracao_min.or(self.duracao_padrao_min)))
                    .map(|mut t| {
                        timer::estender(&mut t, minutos.unwrap_or(0));
                        Some(t)
                    })
                    .ok_or_else(sem_duracao),
                AcaoTimer::Definir => {
                    let mut t = existente.unwrap_or_else(|| timer::novo(&atual.titulo, 0));
                    timer::definir(&mut t, minutos.unwrap_or(0));
                    Ok(Some(t))
                }
            };
            match &resultado {
                Ok(novo_timer) => local.timer = novo_timer.clone(),
                // Em erro, o timer anterior continua como estava.
                Err(_) => local.timer = original,
            }
            resultado
        })?;
        resultado?;
        self.estado(agora)
    }

    /// Se o timer da tarefa atual esgotou e ainda não foi avisado, marca como avisado e devolve
    /// o aviso (uma vez por timer). Timer de uma tarefa que já não é a atual é descartado.
    pub fn verificar_esgotado(
        &self,
        agora: DateTime<FixedOffset>,
    ) -> ResultadoSticky<Option<Esgotado>> {
        let agora_ms = agora.timestamp_millis();
        let candidato = estado_local::carregar(&self.pasta_dados)
            .timer
            .filter(|t| timer::rodando(t) && !t.esgotado_avisado && timer::esgotado(t, agora_ms));
        let Some(candidato) = candidato else {
            return Ok(None);
        };
        let fila = self.fila.ler()?;
        let e_da_atual = fila
            .pendentes
            .first()
            .is_some_and(|t| t.titulo == candidato.titulo);
        estado_local::atualizar(&self.pasta_dados, |local| match local.timer.as_mut() {
            Some(t) if !e_da_atual && t.titulo == candidato.titulo => {
                local.timer = None;
                None
            }
            Some(t) if e_da_atual && t.titulo == candidato.titulo && !t.esgotado_avisado => {
                t.esgotado_avisado = true;
                Some(Esgotado {
                    titulo: t.titulo.clone(),
                    duracao_seg: t.duracao_seg,
                })
            }
            _ => None,
        })
    }

    /// Horários de tarefa que chegaram (qualquer posição da fila) e ainda não foram avisados
    /// hoje; cada um é devolvido uma vez. Com `avisar` falso (início do app), só marca como
    /// avisados os que já passaram e devolve a lista vazia.
    pub fn verificar_horarios(
        &self,
        agora: DateTime<FixedOffset>,
        avisar: bool,
    ) -> ResultadoSticky<Vec<HorarioChegou>> {
        let fila = self.fila.ler()?;
        let chegaram = estado_local::atualizar(&self.pasta_dados, |local| {
            horario::vencidos(&fila.pendentes, &mut local.horarios_avisados, agora)
        })?;
        Ok(if avisar { chegaram } else { Vec::new() })
    }

    /// Descarta o timer que não é da tarefa atual e as marcas de aviso de horário de tarefas que
    /// saíram da fila (o que rearma o aviso) e devolve o estado resultante. Com
    /// `silenciar_passados`, os horários que já passaram hoje são marcados como avisados sem
    /// avisar (tarefa nova ou editada com horário no passado não dispara notificação).
    fn sincronizar(
        &self,
        fila: FilaFoco,
        agora: DateTime<FixedOffset>,
        silenciar_passados: bool,
    ) -> ResultadoSticky<EstadoFoco> {
        let atual = fila.pendentes.first().map(|t| t.titulo.clone());
        let local = estado_local::atualizar(&self.pasta_dados, |local| {
            if local.timer.as_ref().map(|t| &t.titulo) != atual.as_ref() {
                local.timer = None;
            }
            if silenciar_passados {
                horario::vencidos(&fila.pendentes, &mut local.horarios_avisados, agora);
            } else {
                horario::podar(&mut local.horarios_avisados, &fila.pendentes);
            }
            local.clone()
        })?;
        Ok(montar(fila, &local, agora))
    }
}

fn sem_duracao() -> ErroSticky {
    ErroSticky::Invalido(
        "Esta tarefa não tem duração. Defina o tempo do timer para iniciar.".to_string(),
    )
}

/// Confere os minutos que cada ação exige.
fn validar_minutos(acao: AcaoTimer, minutos: Option<u32>) -> ResultadoSticky<Option<u32>> {
    match (acao, minutos) {
        (AcaoTimer::Estender | AcaoTimer::Definir, None | Some(0)) => Err(ErroSticky::Invalido(
            "Informe os minutos do timer (pelo menos 1).".to_string(),
        )),
        (_, Some(m)) if m > DURACAO_MAXIMA_MIN => Err(ErroSticky::Invalido(
            "O timer passa de 24 horas.".to_string(),
        )),
        (_, outro) => Ok(outro),
    }
}

fn montar(fila: FilaFoco, local: &EstadoLocal, agora: DateTime<FixedOffset>) -> EstadoFoco {
    let atual = fila.pendentes.first().map(|t| t.titulo.as_str());
    let timer = local
        .timer
        .clone()
        .filter(|t| Some(t.titulo.as_str()) == atual);
    EstadoFoco {
        fila,
        timer,
        agora_ms: agora.timestamp_millis(),
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn em(texto: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(texto).unwrap()
    }

    struct Ambiente {
        _cofre: tempfile::TempDir,
        dados: tempfile::TempDir,
        foco: Foco,
    }

    fn ambiente(padrao: Option<u32>) -> Ambiente {
        let cofre = tempfile::tempdir().unwrap();
        let dados = tempfile::tempdir().unwrap();
        let foco = Foco::novo(cofre.path(), "Sticky Notes", dados.path(), padrao).unwrap();
        Ambiente {
            _cofre: cofre,
            dados,
            foco,
        }
    }

    const T0: &str = "2026-11-26T10:00:00-03:00";
    const T1: &str = "2026-11-26T10:10:00-03:00";

    #[test]
    fn sem_tarefas_o_estado_e_vazio_e_o_timer_recusa() {
        let a = ambiente(None);
        let estado = a.foco.estado(em(T0)).unwrap();
        assert!(estado.fila.pendentes.is_empty());
        assert!(estado.timer.is_none());
        assert_eq!(estado.agora_ms, em(T0).timestamp_millis());
        assert!(a.foco.timer(AcaoTimer::Iniciar, None, em(T0)).is_err());
    }

    #[test]
    fn iniciar_usa_a_duracao_da_tarefa_e_pausar_acumula() {
        let a = ambiente(None);
        a.foco
            .adicionar("Revisar PR", Some(30), None, em(T0))
            .unwrap();

        let rodando = a.foco.timer(AcaoTimer::Iniciar, None, em(T0)).unwrap();
        let t = rodando.timer.unwrap();
        assert_eq!(t.titulo, "Revisar PR");
        assert_eq!(t.duracao_seg, 1800);
        assert_eq!(t.iniciado_em_ms, Some(em(T0).timestamp_millis()));

        let pausado = a.foco.timer(AcaoTimer::Pausar, None, em(T1)).unwrap();
        let t = pausado.timer.unwrap();
        assert_eq!(t.acumulado_seg, 600);
        assert!(t.iniciado_em_ms.is_none());

        let zerado = a.foco.timer(AcaoTimer::Reiniciar, None, em(T1)).unwrap();
        assert_eq!(zerado.timer.unwrap().acumulado_seg, 0);
    }

    #[test]
    fn tarefa_sem_duracao_usa_o_padrao_ou_pede_a_duracao() {
        let sem_padrao = ambiente(None);
        sem_padrao
            .foco
            .adicionar("Livre", None, None, em(T0))
            .unwrap();
        let erro = sem_padrao
            .foco
            .timer(AcaoTimer::Iniciar, None, em(T0))
            .unwrap_err();
        assert!(matches!(erro, ErroSticky::Invalido(_)));

        let com_padrao = ambiente(Some(25));
        com_padrao
            .foco
            .adicionar("Livre", None, None, em(T0))
            .unwrap();
        let estado = com_padrao
            .foco
            .timer(AcaoTimer::Iniciar, None, em(T0))
            .unwrap();
        assert_eq!(estado.timer.unwrap().duracao_seg, 1500);
    }

    #[test]
    fn definir_cria_timer_e_estender_soma() {
        let a = ambiente(None);
        a.foco.adicionar("Livre", None, None, em(T0)).unwrap();
        let definido = a.foco.timer(AcaoTimer::Definir, Some(45), em(T0)).unwrap();
        assert_eq!(definido.timer.unwrap().duracao_seg, 2700);
        let estendido = a.foco.timer(AcaoTimer::Estender, Some(5), em(T0)).unwrap();
        assert_eq!(estendido.timer.unwrap().duracao_seg, 3000);
        assert!(a.foco.timer(AcaoTimer::Estender, None, em(T0)).is_err());
        assert!(a.foco.timer(AcaoTimer::Definir, Some(0), em(T0)).is_err());
    }

    #[test]
    fn timer_de_outra_tarefa_nao_vale_e_pular_descarta() {
        let a = ambiente(None);
        a.foco
            .adicionar("Primeira", Some(10), None, em(T0))
            .unwrap();
        a.foco.adicionar("Segunda", Some(20), None, em(T0)).unwrap();
        a.foco.timer(AcaoTimer::Iniciar, None, em(T0)).unwrap();

        let depois = a.foco.pular("Primeira", em(T1)).unwrap();

        assert_eq!(depois.fila.pendentes[0].titulo, "Segunda");
        assert!(depois.timer.is_none());
        assert!(estado_local::carregar(a.dados.path()).timer.is_none());
    }

    #[test]
    fn adicionar_nao_mexe_no_timer_da_atual() {
        let a = ambiente(None);
        a.foco
            .adicionar("Primeira", Some(10), None, em(T0))
            .unwrap();
        a.foco.timer(AcaoTimer::Iniciar, None, em(T0)).unwrap();
        let depois = a.foco.adicionar("Segunda", None, None, em(T1)).unwrap();
        assert!(depois.timer.is_some());
    }

    #[test]
    fn editar_a_duracao_da_atual_atualiza_o_total_do_timer() {
        let a = ambiente(None);
        a.foco
            .adicionar("Primeira", Some(10), None, em(T0))
            .unwrap();
        a.foco.timer(AcaoTimer::Iniciar, None, em(T0)).unwrap();
        let depois = a
            .foco
            .editar(0, "Primeira", "Primeira", Some(40), None, em(T1))
            .unwrap();
        let t = depois.timer.unwrap();
        assert_eq!(t.duracao_seg, 2400);
        assert!(t.iniciado_em_ms.is_some());
    }

    #[test]
    fn concluir_grava_gasto_do_timer_e_zera_o_timer() {
        let a = ambiente(None);
        a.foco
            .adicionar("Primeira", Some(30), None, em(T0))
            .unwrap();
        a.foco.adicionar("Segunda", None, None, em(T0)).unwrap();
        a.foco.timer(AcaoTimer::Iniciar, None, em(T0)).unwrap();

        let depois = a.foco.concluir("Primeira", em(T1)).unwrap();

        assert_eq!(depois.fila.pendentes.len(), 1);
        assert!(depois.timer.is_none());
        let feita = &depois.fila.concluidas[0];
        assert_eq!(feita.gasto_min, 10);
        assert_eq!(feita.duracao_min, Some(30));
        assert_eq!(feita.concluida_em, "2026-11-26T10:10:00-03:00");
    }

    #[test]
    fn concluir_sem_timer_conta_um_minuto() {
        let a = ambiente(None);
        a.foco.adicionar("Sem timer", None, None, em(T0)).unwrap();
        let depois = a.foco.concluir("Sem timer", em(T1)).unwrap();
        assert_eq!(depois.fila.concluidas[0].gasto_min, 1);
        assert_eq!(depois.fila.concluidas[0].duracao_min, None);
    }

    #[test]
    fn concluir_usa_a_duracao_do_timer_alterado() {
        let a = ambiente(None);
        a.foco
            .adicionar("Primeira", Some(30), None, em(T0))
            .unwrap();
        a.foco.timer(AcaoTimer::Iniciar, None, em(T0)).unwrap();
        a.foco.timer(AcaoTimer::Estender, Some(15), em(T0)).unwrap();
        let depois = a.foco.concluir("Primeira", em(T1)).unwrap();
        assert_eq!(depois.fila.concluidas[0].duracao_min, Some(45));
    }

    #[test]
    fn conflito_da_fila_nao_mexe_no_estado_local() {
        let a = ambiente(None);
        a.foco
            .adicionar("Primeira", Some(30), None, em(T0))
            .unwrap();
        a.foco.timer(AcaoTimer::Iniciar, None, em(T0)).unwrap();
        let erro = a.foco.concluir("Outra", em(T1)).unwrap_err();
        assert!(matches!(erro, ErroSticky::Conflito(_)));
        assert!(estado_local::carregar(a.dados.path()).timer.is_some());
    }

    #[test]
    fn esgotado_e_avisado_uma_vez_so() {
        let a = ambiente(None);
        a.foco.adicionar("Curta", Some(1), None, em(T0)).unwrap();
        a.foco.timer(AcaoTimer::Iniciar, None, em(T0)).unwrap();

        assert_eq!(
            a.foco
                .verificar_esgotado(em("2026-11-26T10:00:30-03:00"))
                .unwrap(),
            None
        );
        let aviso = a
            .foco
            .verificar_esgotado(em("2026-11-26T10:01:00-03:00"))
            .unwrap();
        assert_eq!(
            aviso,
            Some(Esgotado {
                titulo: "Curta".to_string(),
                duracao_seg: 60
            })
        );
        assert_eq!(
            a.foco
                .verificar_esgotado(em("2026-11-26T10:01:05-03:00"))
                .unwrap(),
            None
        );
        let estado = a.foco.estado(em("2026-11-26T10:01:05-03:00")).unwrap();
        assert!(estado.timer.unwrap().esgotado_avisado);
    }

    #[test]
    fn estender_rearma_o_aviso() {
        let a = ambiente(None);
        a.foco.adicionar("Curta", Some(1), None, em(T0)).unwrap();
        a.foco.timer(AcaoTimer::Iniciar, None, em(T0)).unwrap();
        a.foco
            .verificar_esgotado(em("2026-11-26T10:01:00-03:00"))
            .unwrap();
        a.foco
            .timer(
                AcaoTimer::Estender,
                Some(1),
                em("2026-11-26T10:01:01-03:00"),
            )
            .unwrap();
        assert!(a
            .foco
            .verificar_esgotado(em("2026-11-26T10:02:01-03:00"))
            .unwrap()
            .is_some());
    }

    #[test]
    fn timer_pausado_ou_de_tarefa_antiga_nao_avisa() {
        let a = ambiente(None);
        a.foco.adicionar("Curta", Some(1), None, em(T0)).unwrap();
        a.foco.timer(AcaoTimer::Iniciar, None, em(T0)).unwrap();
        a.foco
            .timer(AcaoTimer::Pausar, None, em("2026-11-26T10:00:10-03:00"))
            .unwrap();
        assert_eq!(
            a.foco
                .verificar_esgotado(em("2026-11-26T11:00:00-03:00"))
                .unwrap(),
            None
        );

        // Fila mudou fora do app: o timer em andamento era de outra tarefa.
        a.foco
            .timer(AcaoTimer::Iniciar, None, em("2026-11-26T11:00:00-03:00"))
            .unwrap();
        let cofre = a
            ._cofre
            .path()
            .join("Sticky Notes")
            .join(crate::fila::ARQUIVO_FILA);
        let texto = std::fs::read_to_string(&cofre)
            .unwrap()
            .replace("Curta", "Trocada");
        std::fs::write(&cofre, texto).unwrap();
        assert_eq!(
            a.foco
                .verificar_esgotado(em("2026-11-26T12:00:00-03:00"))
                .unwrap(),
            None
        );
        assert!(estado_local::carregar(a.dados.path()).timer.is_none());
    }

    #[test]
    fn horario_avisa_uma_vez_em_qualquer_posicao_e_persiste_apos_reiniciar() {
        let a = ambiente(None);
        a.foco.adicionar("Atual", None, None, em(T0)).unwrap();
        a.foco
            .adicionar("Depois", None, Some("15:30"), em(T0))
            .unwrap();

        assert!(a
            .foco
            .verificar_horarios(em("2026-11-26T15:29:00-03:00"), true)
            .unwrap()
            .is_empty());
        let chegou = a
            .foco
            .verificar_horarios(em("2026-11-26T15:30:00-03:00"), true)
            .unwrap();
        assert_eq!(
            chegou,
            vec![HorarioChegou {
                indice: 1,
                titulo: "Depois".to_string()
            }]
        );
        assert!(a
            .foco
            .verificar_horarios(em("2026-11-26T15:31:00-03:00"), true)
            .unwrap()
            .is_empty());

        // "Reiniciar o app": novo Foco sobre as mesmas pastas não repete o aviso.
        let reaberto = Foco::novo(a._cofre.path(), "Sticky Notes", a.dados.path(), None).unwrap();
        assert!(reaberto
            .verificar_horarios(em("2026-11-26T15:40:00-03:00"), true)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn na_inicializacao_horarios_que_ja_passaram_nao_avisam() {
        let a = ambiente(None);
        a.foco
            .adicionar(
                "Perdida",
                None,
                Some("09:00"),
                em("2026-11-26T08:00:00-03:00"),
            )
            .unwrap();
        let silencioso = a
            .foco
            .verificar_horarios(em("2026-11-26T10:00:00-03:00"), false)
            .unwrap();
        assert!(silencioso.is_empty());
        assert!(a
            .foco
            .verificar_horarios(em("2026-11-26T10:01:00-03:00"), true)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn tarefa_adicionada_ou_editada_com_horario_no_passado_nao_dispara() {
        let a = ambiente(None);
        let agora = em("2026-11-26T15:00:00-03:00");
        a.foco
            .adicionar("Antiga", None, Some("09:00"), agora)
            .unwrap();
        a.foco.adicionar("Livre", None, None, agora).unwrap();
        a.foco
            .editar(1, "Livre", "Livre", None, Some("10:00"), agora)
            .unwrap();
        assert!(a
            .foco
            .verificar_horarios(em("2026-11-26T15:01:00-03:00"), true)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn mudar_o_horario_rearma_e_concluir_cancela() {
        let a = ambiente(None);
        a.foco
            .adicionar(
                "Reunião",
                None,
                Some("15:30"),
                em("2026-11-26T15:00:00-03:00"),
            )
            .unwrap();
        assert_eq!(
            a.foco
                .verificar_horarios(em("2026-11-26T15:30:00-03:00"), true)
                .unwrap()
                .len(),
            1
        );

        // Move o horário para mais tarde: avisa de novo quando chegar.
        a.foco
            .editar(
                0,
                "Reunião",
                "Reunião",
                None,
                Some("16:00"),
                em("2026-11-26T15:31:00-03:00"),
            )
            .unwrap();
        assert!(a
            .foco
            .verificar_horarios(em("2026-11-26T15:45:00-03:00"), true)
            .unwrap()
            .is_empty());
        assert_eq!(
            a.foco
                .verificar_horarios(em("2026-11-26T16:00:00-03:00"), true)
                .unwrap()
                .len(),
            1
        );

        // Concluída: some das pendentes e a marca é descartada; nada mais avisa.
        let estado = a
            .foco
            .concluir("Reunião", em("2026-11-26T16:01:00-03:00"))
            .unwrap();
        assert!(estado.fila.pendentes.is_empty());
        assert!(estado_local::carregar(a.dados.path())
            .horarios_avisados
            .chaves
            .is_empty());
        assert!(a
            .foco
            .verificar_horarios(em("2026-11-26T17:00:00-03:00"), true)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn horario_invalido_nao_grava_nada() {
        let a = ambiente(None);
        let erro = a
            .foco
            .adicionar("X", None, Some("25:00"), em(T0))
            .unwrap_err();
        assert!(matches!(erro, ErroSticky::Invalido(_)));
        assert!(a.foco.estado(em(T0)).unwrap().fila.pendentes.is_empty());
    }
}
