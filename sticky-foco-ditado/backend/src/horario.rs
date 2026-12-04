//! Horário do dia de uma tarefa da Fila de Foco (`HH:MM`, relógio local, 24 h) e a lógica pura de
//! "chegou a hora". O "agora" é sempre parâmetro, então tudo é testável sem relógio.
//!
//! O aviso vale uma vez por tarefa por dia: as chaves já avisadas ficam em `AvisosHorario`
//! (`sticky-notes.json`). Trocar o horário muda a chave (rearma); tarefa concluída ou removida
//! sai da fila e a chave dela é descartada.

use chrono::{DateTime, FixedOffset, Timelike};

use crate::erro::{ErroSticky, ResultadoSticky};
use crate::tipos::{AvisosHorario, TarefaFoco};

/// Horário que chegou: índice da tarefa nas pendentes e título.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HorarioChegou {
    pub indice: usize,
    pub titulo: String,
}

/// Hora e minuto de um texto `HH:MM` (dois dígitos cada, 00:00 a 23:59).
pub fn interpretar(texto: &str) -> Option<(u32, u32)> {
    let bytes = texto.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return None;
    }
    let numero = |parte: &str| {
        if parte.bytes().all(|b| b.is_ascii_digit()) {
            parte.parse::<u32>().ok()
        } else {
            None
        }
    };
    let hora = numero(&texto[..2])?;
    let minuto = numero(&texto[3..])?;
    (hora < 24 && minuto < 60).then_some((hora, minuto))
}

/// Confere o horário recebido da interface: vazio vira "sem horário"; formato ou faixa errados
/// são `Invalido`.
pub fn validar(horario: Option<&str>) -> ResultadoSticky<Option<String>> {
    let Some(texto) = horario.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    match interpretar(texto) {
        Some(_) => Ok(Some(texto.to_string())),
        None => Err(ErroSticky::Invalido(
            "O horário precisa estar no formato HH:MM, de 00:00 a 23:59.".to_string(),
        )),
    }
}

/// Minutos desde a meia-noite local de `agora`.
pub fn minuto_do_dia(agora: DateTime<FixedOffset>) -> u32 {
    agora.hour() * 60 + agora.minute()
}

/// O relógio local já chegou (ou passou) do horário, no mesmo dia.
pub fn chegou(horario: &str, agora: DateTime<FixedOffset>) -> bool {
    interpretar(horario).is_some_and(|(h, m)| minuto_do_dia(agora) >= h * 60 + m)
}

/// Chave de aviso da tarefa (só existe quando ela tem horário válido).
pub fn chave(tarefa: &TarefaFoco) -> Option<String> {
    let horario = tarefa.horario.as_deref()?;
    interpretar(horario)?;
    Some(format!("{horario}|{}", tarefa.titulo))
}

/// Descarta as chaves de tarefas que já não estão pendentes com aquele horário (concluída,
/// removida ou com o horário trocado), o que rearma o aviso.
pub fn podar(avisos: &mut AvisosHorario, pendentes: &[TarefaFoco]) {
    let vigentes: Vec<String> = pendentes.iter().filter_map(chave).collect();
    avisos.chaves.retain(|c| vigentes.contains(c));
}

/// Tarefas pendentes cujo horário chegou e ainda não foram avisadas hoje. Marca cada uma como
/// avisada em `avisos` (o chamador grava). Virou o dia: as marcas antigas são descartadas.
pub fn vencidos(
    pendentes: &[TarefaFoco],
    avisos: &mut AvisosHorario,
    agora: DateTime<FixedOffset>,
) -> Vec<HorarioChegou> {
    let hoje = agora.format("%Y-%m-%d").to_string();
    if avisos.data != hoje {
        avisos.data = hoje;
        avisos.chaves.clear();
    }
    podar(avisos, pendentes);
    let mut chegaram = Vec::new();
    for (indice, tarefa) in pendentes.iter().enumerate() {
        let (Some(chave), Some(horario)) = (chave(tarefa), tarefa.horario.as_deref()) else {
            continue;
        };
        if chegou(horario, agora) && !avisos.chaves.contains(&chave) {
            avisos.chaves.push(chave);
            chegaram.push(HorarioChegou {
                indice,
                titulo: tarefa.titulo.clone(),
            });
        }
    }
    chegaram
}

#[cfg(test)]
mod testes {
    use super::*;

    fn em(texto: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(texto).unwrap()
    }

    fn tarefa(titulo: &str, horario: Option<&str>) -> TarefaFoco {
        TarefaFoco {
            titulo: titulo.to_string(),
            duracao_min: None,
            horario: horario.map(str::to_string),
        }
    }

    #[test]
    fn interpreta_so_hh_mm_de_24_horas() {
        assert_eq!(interpretar("00:00"), Some((0, 0)));
        assert_eq!(interpretar("15:30"), Some((15, 30)));
        assert_eq!(interpretar("23:59"), Some((23, 59)));
        for invalido in [
            "24:00", "12:60", "9:05", "09:5", "0905", "09-05", "ab:cd", "+9:05", "09:05:00", "",
            " 9:05",
        ] {
            assert_eq!(interpretar(invalido), None, "{invalido}");
        }
    }

    #[test]
    fn validar_aceita_vazio_como_sem_horario_e_recusa_formato_errado() {
        assert_eq!(validar(None).unwrap(), None);
        assert_eq!(validar(Some("")).unwrap(), None);
        assert_eq!(validar(Some("  ")).unwrap(), None);
        assert_eq!(validar(Some(" 15:30 ")).unwrap().as_deref(), Some("15:30"));
        for invalido in ["24:00", "7:5", "15h30", "15:60"] {
            assert!(
                matches!(validar(Some(invalido)), Err(ErroSticky::Invalido(_))),
                "{invalido}"
            );
        }
    }

    #[test]
    fn chegou_compara_o_minuto_do_dia() {
        assert!(!chegou("15:30", em("2026-11-26T15:29:59-03:00")));
        assert!(chegou("15:30", em("2026-11-26T15:30:00-03:00")));
        assert!(chegou("15:30", em("2026-11-26T18:00:00-03:00")));
        assert!(chegou("00:00", em("2026-11-26T00:00:00-03:00")));
        assert!(!chegou("lixo", em("2026-11-26T23:59:00-03:00")));
        assert_eq!(minuto_do_dia(em("2026-11-26T15:30:59-03:00")), 15 * 60 + 30);
    }

    #[test]
    fn vence_uma_vez_por_tarefa_em_qualquer_posicao_da_fila() {
        let fila = vec![
            tarefa("A", None),
            tarefa("B", Some("15:30")),
            tarefa("C", Some("16:00")),
        ];
        let mut avisos = AvisosHorario::default();
        assert!(vencidos(&fila, &mut avisos, em("2026-11-26T15:29:00-03:00")).is_empty());

        let chegou_b = vencidos(&fila, &mut avisos, em("2026-11-26T15:30:00-03:00"));
        assert_eq!(
            chegou_b,
            vec![HorarioChegou {
                indice: 1,
                titulo: "B".to_string()
            }]
        );
        assert!(vencidos(&fila, &mut avisos, em("2026-11-26T15:31:00-03:00")).is_empty());

        let chegou_c = vencidos(&fila, &mut avisos, em("2026-11-26T16:00:00-03:00"));
        assert_eq!(chegou_c.len(), 1);
        assert_eq!(chegou_c[0].indice, 2);
    }

    #[test]
    fn mudar_o_horario_rearma_e_concluir_cancela() {
        let mut avisos = AvisosHorario::default();
        let fila = vec![tarefa("B", Some("15:30"))];
        assert_eq!(
            vencidos(&fila, &mut avisos, em("2026-11-26T15:30:00-03:00")).len(),
            1
        );

        // Horário trocado para um que também já passou: avisa de novo.
        let trocada = vec![tarefa("B", Some("15:35"))];
        assert_eq!(
            vencidos(&trocada, &mut avisos, em("2026-11-26T15:36:00-03:00")).len(),
            1
        );
        assert_eq!(avisos.chaves, vec!["15:35|B".to_string()]);

        // Concluída (saiu das pendentes): a marca some.
        assert!(vencidos(&[], &mut avisos, em("2026-11-26T15:37:00-03:00")).is_empty());
        assert!(avisos.chaves.is_empty());
    }

    #[test]
    fn virar_o_dia_descarta_as_marcas_e_avisa_de_novo() {
        let fila = vec![tarefa("B", Some("09:00"))];
        let mut avisos = AvisosHorario::default();
        assert_eq!(
            vencidos(&fila, &mut avisos, em("2026-11-26T09:00:00-03:00")).len(),
            1
        );
        assert_eq!(avisos.data, "2026-11-26");
        assert!(vencidos(&fila, &mut avisos, em("2026-11-26T23:00:00-03:00")).is_empty());
        assert_eq!(
            vencidos(&fila, &mut avisos, em("2026-11-27T09:00:00-03:00")).len(),
            1
        );
        assert_eq!(avisos.data, "2026-11-27");
    }

    #[test]
    fn tarefa_sem_horario_ou_com_horario_invalido_nunca_vence() {
        let fila = vec![tarefa("A", None), tarefa("B", Some("99:99"))];
        let mut avisos = AvisosHorario::default();
        assert!(vencidos(&fila, &mut avisos, em("2026-11-26T23:59:00-03:00")).is_empty());
        assert!(avisos.chaves.is_empty());
        assert_eq!(chave(&fila[0]), None);
        assert_eq!(chave(&fila[1]), None);
    }

    #[test]
    fn titulos_iguais_com_horarios_diferentes_tem_chaves_diferentes() {
        let a = tarefa("Mesma", Some("10:00"));
        let b = tarefa("Mesma", Some("11:00"));
        assert_ne!(chave(&a), chave(&b));
    }
}
