//! Lógica pura do timer de Foco. O "agora" (milissegundos desde 1970) é sempre parâmetro.
//!
//! Tempo restante = `duracao_seg - (acumulado_seg + agora - iniciado_em)`; `iniciado_em_ms`
//! nulo significa pausado. Restante zero ou negativo é tempo esgotado.

use crate::tipos::EstadoTimer;

/// Timer novo, parado, com a duração em segundos.
pub fn novo(titulo: &str, duracao_seg: u64) -> EstadoTimer {
    EstadoTimer {
        titulo: titulo.to_string(),
        duracao_seg,
        acumulado_seg: 0,
        iniciado_em_ms: None,
        esgotado_avisado: false,
    }
}

/// Segundos corridos até `agora_ms`, com fração.
fn corrido_seg(timer: &EstadoTimer, agora_ms: i64) -> f64 {
    let rodando = timer
        .iniciado_em_ms
        .map(|inicio| (agora_ms - inicio).max(0) as f64 / 1000.0)
        .unwrap_or(0.0);
    timer.acumulado_seg as f64 + rodando
}

/// Segundos já usados (arredondados ao mais próximo).
pub fn decorrido_seg(timer: &EstadoTimer, agora_ms: i64) -> u64 {
    corrido_seg(timer, agora_ms).round() as u64
}

/// Segundos restantes (negativo: passou do tempo), igual a `restanteSeg` de `apiSticky.ts`.
pub fn restante_seg(timer: &EstadoTimer, agora_ms: i64) -> i64 {
    (timer.duracao_seg as f64 - corrido_seg(timer, agora_ms)).round() as i64
}

/// O timer está contando.
pub fn rodando(timer: &EstadoTimer) -> bool {
    timer.iniciado_em_ms.is_some()
}

/// O tempo acabou (restante zero ou negativo).
pub fn esgotado(timer: &EstadoTimer, agora_ms: i64) -> bool {
    restante_seg(timer, agora_ms) <= 0
}

/// Começa ou retoma a contagem; se já estava contando, não muda nada.
pub fn iniciar(timer: &mut EstadoTimer, agora_ms: i64) {
    if timer.iniciado_em_ms.is_none() {
        timer.iniciado_em_ms = Some(agora_ms);
    }
}

/// Pausa e guarda o tempo corrido; se já estava pausado, não muda nada.
pub fn pausar(timer: &mut EstadoTimer, agora_ms: i64) {
    if timer.iniciado_em_ms.is_some() {
        timer.acumulado_seg = decorrido_seg(timer, agora_ms);
        timer.iniciado_em_ms = None;
    }
}

/// Zera o tempo corrido e deixa o timer parado.
pub fn reiniciar(timer: &mut EstadoTimer) {
    timer.acumulado_seg = 0;
    timer.iniciado_em_ms = None;
    timer.esgotado_avisado = false;
}

/// Soma minutos à duração; o aviso de tempo esgotado volta a valer.
pub fn estender(timer: &mut EstadoTimer, minutos: u32) {
    timer.duracao_seg += u64::from(minutos) * 60;
    timer.esgotado_avisado = false;
}

/// Troca a duração total (o tempo já corrido continua contando).
pub fn definir(timer: &mut EstadoTimer, minutos: u32) {
    timer.duracao_seg = u64::from(minutos) * 60;
    timer.esgotado_avisado = false;
}

#[cfg(test)]
mod testes {
    use super::*;

    const T0: i64 = 1_795_697_000_000;

    #[test]
    fn timer_novo_esta_parado_com_a_duracao_cheia() {
        let t = novo("Tarefa", 3600);
        assert!(!rodando(&t));
        assert_eq!(restante_seg(&t, T0), 3600);
        assert!(!esgotado(&t, T0));
    }

    #[test]
    fn restante_segue_a_formula_do_adr() {
        let t = EstadoTimer {
            titulo: "T".to_string(),
            duracao_seg: 3600,
            acumulado_seg: 1308,
            iniciado_em_ms: Some(T0),
            esgotado_avisado: false,
        };
        assert_eq!(restante_seg(&t, T0 + 92_000), 3600 - 1308 - 92);
    }

    #[test]
    fn iniciar_e_pausar_acumulam_o_tempo() {
        let mut t = novo("T", 600);
        iniciar(&mut t, T0);
        iniciar(&mut t, T0 + 5_000);
        assert_eq!(t.iniciado_em_ms, Some(T0));
        pausar(&mut t, T0 + 120_000);
        assert_eq!(t.acumulado_seg, 120);
        assert!(!rodando(&t));
        assert_eq!(restante_seg(&t, T0 + 999_000), 480);
        iniciar(&mut t, T0 + 1_000_000);
        assert_eq!(restante_seg(&t, T0 + 1_030_000), 450);
    }

    #[test]
    fn esgotado_a_partir_do_zero_e_o_restante_fica_negativo() {
        let mut t = novo("T", 60);
        iniciar(&mut t, T0);
        assert!(!esgotado(&t, T0 + 59_000));
        assert!(esgotado(&t, T0 + 60_000));
        assert_eq!(restante_seg(&t, T0 + 90_000), -30);
    }

    #[test]
    fn reiniciar_zera_e_para() {
        let mut t = novo("T", 60);
        iniciar(&mut t, T0);
        t.esgotado_avisado = true;
        reiniciar(&mut t);
        assert_eq!(t.acumulado_seg, 0);
        assert!(!rodando(&t));
        assert!(!t.esgotado_avisado);
        assert_eq!(restante_seg(&t, T0 + 10_000), 60);
    }

    #[test]
    fn estender_soma_e_rearma_o_aviso() {
        let mut t = novo("T", 60);
        t.esgotado_avisado = true;
        estender(&mut t, 5);
        assert_eq!(t.duracao_seg, 360);
        assert!(!t.esgotado_avisado);
    }

    #[test]
    fn definir_troca_a_duracao_e_mantem_o_corrido() {
        let mut t = novo("T", 60);
        iniciar(&mut t, T0);
        pausar(&mut t, T0 + 30_000);
        definir(&mut t, 10);
        assert_eq!(t.duracao_seg, 600);
        assert_eq!(restante_seg(&t, T0 + 99_000), 570);
    }

    #[test]
    fn relogio_que_volta_nao_gera_tempo_negativo() {
        let mut t = novo("T", 60);
        iniciar(&mut t, T0);
        assert_eq!(restante_seg(&t, T0 - 5_000), 60);
        pausar(&mut t, T0 - 5_000);
        assert_eq!(t.acumulado_seg, 0);
    }
}
