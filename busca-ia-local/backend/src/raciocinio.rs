//! Raciocínio da IA local (AIE-71): o limite de tokens por pergunta, a divisão dessa cota entre as
//! chamadas ao modelo de uma mesma pergunta, a leitura do raciocínio que o modelo devolve e o
//! custo (tempo extra máximo) de cada nível a partir da velocidade medida.
//!
//! Tudo aqui é lógica pura, testável sem o `llama-server`.

use serde::{Deserialize, Serialize};

/// Limites de referência (em tokens por pergunta). Zero é "Desligado" (o motor roda com
/// `--reasoning-budget 0`).
pub const NIVEIS: [u32; 4] = [500, 1500, 3000, 6000];
/// Menor limite finito aceito no controle deslizante, em tokens por pergunta.
pub const LIMITE_MINIMO: u32 = 100;
/// Maior limite finito antes de liberar o raciocínio completo, em tokens por pergunta.
pub const LIMITE_MAXIMO: u32 = 6000;
/// Passo do controle deslizante, em tokens.
pub const LIMITE_PASSO: u32 = 100;
/// Valor sentinela para "raciocínio completo": não impõe limite de tokens ao agente.
pub const LIMITE_ILIMITADO: u32 = u32::MAX;
/// Nível sugerido na interface.
pub const NIVEL_SUGERIDO: u32 = 1500;
/// Menor fatia de raciocínio que vale a pena pedir ao modelo numa chamada.
pub const MINIMO_CHAMADA: u32 = 64;

/// Verdadeiro quando o limite libera o raciocínio completo, sem restrição.
pub fn eh_ilimitado(tokens: u32) -> bool {
    tokens == LIMITE_ILIMITADO
}

/// Confere se o valor é válido: desligado (0), dentro da faixa do slider ou completo (ilimitado).
pub fn nivel_valido(tokens: u32) -> bool {
    tokens == 0 || tokens == LIMITE_ILIMITADO || (LIMITE_MINIMO..=LIMITE_MAXIMO).contains(&tokens)
}

/// Medição de velocidade e de exposição do raciocínio feita uma vez com o modelo em uso.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MedicaoRaciocinio {
    /// Tokens gerados por segundo, medidos neste computador.
    pub tokens_por_segundo: f64,
    /// Instante da medição, em RFC 3339.
    pub medido_em: String,
    /// Modelo que foi medido (a medição não vale para outro).
    pub modelo_id: String,
    /// O modelo devolve o texto do raciocínio (separado da resposta).
    pub expoe_raciocinio: bool,
}

/// Configuração do raciocínio, guardada no `config.json` da busca.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ConfigRaciocinio {
    /// Limite por pergunta; zero é desligado.
    pub tokens_por_pergunta: u32,
    pub medicao: Option<MedicaoRaciocinio>,
}

impl ConfigRaciocinio {
    /// Medição que vale para o modelo em uso (a de outro modelo não conta).
    pub fn medicao_de(&self, modelo_id: Option<&str>) -> Option<&MedicaoRaciocinio> {
        match (&self.medicao, modelo_id) {
            (Some(m), Some(id)) if m.modelo_id == id => Some(m),
            _ => None,
        }
    }

    /// Limite que vale de verdade: zero sem GPU identificada ou com modelo que sabidamente não
    /// expõe raciocínio.
    pub fn limite_efetivo(&self, tem_gpu: bool, modelo_id: Option<&str>) -> u32 {
        if !tem_gpu || !nivel_valido(self.tokens_por_pergunta) {
            return 0;
        }
        if self
            .medicao_de(modelo_id)
            .is_some_and(|m| !m.expoe_raciocinio)
        {
            return 0;
        }
        self.tokens_por_pergunta
    }
}

/// Cota de raciocínio de UMA pergunta: recomeça a cada pergunta e é dividida entre as chamadas ao
/// modelo, sempre guardando uma parte para o resumo final.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CotaPergunta {
    total: u32,
    usados: u32,
}

impl CotaPergunta {
    pub fn nova(total: u32) -> Self {
        Self { total, usados: 0 }
    }

    pub fn total(&self) -> u32 {
        self.total
    }

    pub fn usados(&self) -> u32 {
        self.usados
    }

    pub fn ilimitada(&self) -> bool {
        self.total == LIMITE_ILIMITADO
    }

    pub fn restante(&self) -> u32 {
        if self.ilimitada() {
            return LIMITE_ILIMITADO;
        }
        self.total.saturating_sub(self.usados)
    }

    /// Parte reservada ao resumo final (um quarto da cota, no mínimo [`MINIMO_CHAMADA`]).
    pub fn reserva_final(&self) -> u32 {
        if self.ilimitada() {
            return LIMITE_ILIMITADO;
        }
        (self.total / 4).max(MINIMO_CHAMADA).min(self.total)
    }

    /// A cota acabou: a IA segue sem raciocinar. Nunca esgota no modo completo.
    pub fn esgotada(&self) -> bool {
        if self.ilimitada() {
            return false;
        }
        self.total > 0 && self.restante() < MINIMO_CHAMADA
    }

    /// Quantos tokens de raciocínio a próxima chamada pode usar. No modo completo devolve
    /// [`LIMITE_ILIMITADO`] sem dividir nem restringir. Nos demais casos, cada chamada leva metade
    /// do que sobra fora da reserva; quando só resta a reserva, a chamada pode usá-la inteira.
    pub fn limite_chamada(&self) -> u32 {
        if self.ilimitada() {
            return LIMITE_ILIMITADO;
        }
        if self.total == 0 || self.esgotada() {
            return 0;
        }
        let livre = self.restante().saturating_sub(self.reserva_final());
        if livre >= 2 * MINIMO_CHAMADA {
            livre / 2
        } else {
            self.restante().min(self.reserva_final())
        }
    }

    /// Soma o que a chamada usou (nunca passa do total).
    pub fn registrar(&mut self, tokens: u32) {
        self.usados = self.usados.saturating_add(tokens).min(self.total);
    }
}

/// Tempo extra máximo de um nível, em segundos, à velocidade medida. `None` sem velocidade válida,
/// quando desligado ou no modo completo (sem limite).
pub fn custo_maximo_segundos(tokens: u32, tokens_por_segundo: f64) -> Option<f64> {
    if tokens == 0
        || eh_ilimitado(tokens)
        || !tokens_por_segundo.is_finite()
        || tokens_por_segundo <= 0.0
    {
        return None;
    }
    Some(f64::from(tokens) / tokens_por_segundo)
}

/// Estimativa de tokens de um texto (cerca de 3 caracteres por token em português).
pub fn estimar_tokens(texto: &str) -> u32 {
    u32::try_from(texto.chars().count().div_ceil(3)).unwrap_or(u32::MAX)
}

const ABRE: &str = "<think>";
const FECHA: &str = "</think>";

/// Separa o raciocínio (`<think>...</think>`) do resto do texto, para modelos que o devolvem junto
/// da resposta. Devolve `(raciocinio, texto_sem_raciocinio)`.
pub fn separar_raciocinio(texto: &str) -> (Option<String>, String) {
    let mut raciocinio = String::new();
    let mut resto = String::new();
    let mut atual = texto;
    loop {
        match (atual.find(ABRE), atual.find(FECHA)) {
            (Some(i), Some(f)) if i < f => {
                resto.push_str(&atual[..i]);
                raciocinio.push_str(atual[i + ABRE.len()..f].trim());
                raciocinio.push('\n');
                atual = &atual[f + FECHA.len()..];
            }
            // Só o fechamento: tudo antes dele é raciocínio (o molde já abriu o bloco).
            (_, Some(f)) => {
                raciocinio.push_str(atual[..f].trim());
                raciocinio.push('\n');
                atual = &atual[f + FECHA.len()..];
            }
            // Abriu e não fechou (cortado pelo limite): o resto é raciocínio.
            (Some(i), None) => {
                resto.push_str(&atual[..i]);
                raciocinio.push_str(atual[i + ABRE.len()..].trim());
                raciocinio.push('\n');
                atual = "";
            }
            (None, None) => {
                resto.push_str(atual);
                break;
            }
        }
        if atual.is_empty() {
            break;
        }
    }
    let raciocinio = raciocinio.trim().to_string();
    (
        (!raciocinio.is_empty()).then_some(raciocinio),
        resto.trim().to_string(),
    )
}

/// Corpo do teste de velocidade: o que o modelo respondeu e a velocidade que o servidor mediu.
#[derive(Debug, Clone, PartialEq)]
pub struct ResultadoTeste {
    pub tokens_por_segundo: f64,
    pub expoe_raciocinio: bool,
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn niveis_validos() {
        assert!(nivel_valido(0) && nivel_valido(100) && nivel_valido(1500) && nivel_valido(6000));
        assert!(nivel_valido(2300) && nivel_valido(LIMITE_ILIMITADO));
        assert!(!nivel_valido(50) && !nivel_valido(7000));
    }

    #[test]
    fn cota_ilimitada_nao_restringe_nem_esgota() {
        let mut c = CotaPergunta::nova(LIMITE_ILIMITADO);
        assert!(c.ilimitada());
        assert!(!c.esgotada());
        assert_eq!(c.limite_chamada(), LIMITE_ILIMITADO);
        c.registrar(50_000);
        assert_eq!(c.usados(), 50_000);
        assert!(!c.esgotada());
        assert_eq!(c.limite_chamada(), LIMITE_ILIMITADO);
    }

    #[test]
    fn cota_divide_e_guarda_reserva() {
        let mut c = CotaPergunta::nova(1500);
        assert_eq!(c.reserva_final(), 375);
        // livre = 1125; metade = 562
        assert_eq!(c.limite_chamada(), 562);
        c.registrar(562);
        assert_eq!(c.restante(), 938);
        // livre = 563; metade = 281
        assert_eq!(c.limite_chamada(), 281);
        c.registrar(281);
        // livre = 282; metade = 141
        assert_eq!(c.limite_chamada(), 141);
        c.registrar(141);
        // livre = 141 >= 128: metade = 70
        assert_eq!(c.limite_chamada(), 70);
        c.registrar(70);
        // livre = 71 < 128: o resumo final pode usar a reserva (375 de 375)
        assert_eq!(c.restante(), 446);
        assert!(c.limite_chamada() <= c.reserva_final());
        assert!(c.limite_chamada() >= MINIMO_CHAMADA);
    }

    #[test]
    fn cota_esgota_e_nao_passa_do_total() {
        let mut c = CotaPergunta::nova(500);
        c.registrar(480);
        assert!(c.esgotada());
        assert_eq!(c.limite_chamada(), 0);
        c.registrar(9999);
        assert_eq!(c.usados(), 500);
        assert_eq!(c.restante(), 0);
    }

    #[test]
    fn cota_zero_e_desligada() {
        let c = CotaPergunta::nova(0);
        assert_eq!(c.limite_chamada(), 0);
        assert!(!c.esgotada());
    }

    #[test]
    fn cota_recomeca_a_cada_pergunta() {
        let mut c = CotaPergunta::nova(3000);
        c.registrar(2900);
        let nova = CotaPergunta::nova(c.total());
        assert_eq!(nova.usados(), 0);
        assert!(nova.limite_chamada() > 0);
    }

    #[test]
    fn custo_segue_a_velocidade() {
        assert_eq!(custo_maximo_segundos(1500, 40.0), Some(37.5));
        assert_eq!(custo_maximo_segundos(6000, 40.0), Some(150.0));
        assert_eq!(custo_maximo_segundos(0, 40.0), None);
        assert_eq!(custo_maximo_segundos(500, 0.0), None);
        assert_eq!(custo_maximo_segundos(500, f64::NAN), None);
    }

    #[test]
    fn limite_efetivo_respeita_gpu_e_exposicao() {
        let mut c = ConfigRaciocinio {
            tokens_por_pergunta: 1500,
            medicao: None,
        };
        assert_eq!(c.limite_efetivo(true, Some("a")), 1500);
        assert_eq!(c.limite_efetivo(false, Some("a")), 0);
        c.medicao = Some(MedicaoRaciocinio {
            tokens_por_segundo: 40.0,
            medido_em: "2026-11-29T12:00:00Z".into(),
            modelo_id: "a".into(),
            expoe_raciocinio: false,
        });
        assert_eq!(c.limite_efetivo(true, Some("a")), 0);
        // A medição de outro modelo não vale.
        assert_eq!(c.limite_efetivo(true, Some("b")), 1500);
        assert!(c.medicao_de(Some("b")).is_none());
        c.tokens_por_pergunta = 7000;
        assert_eq!(c.limite_efetivo(true, Some("b")), 0);
        c.tokens_por_pergunta = LIMITE_ILIMITADO;
        assert_eq!(c.limite_efetivo(true, Some("b")), LIMITE_ILIMITADO);
        assert_eq!(c.limite_efetivo(false, Some("b")), 0);
        assert_eq!(c.limite_efetivo(true, Some("a")), 0);
    }

    #[test]
    fn separa_raciocinio_de_varios_formatos() {
        let (r, t) = separar_raciocinio("<think>a\nb</think>\n\nOi");
        assert_eq!(r.as_deref(), Some("a\nb"));
        assert_eq!(t, "Oi");
        let (r, t) = separar_raciocinio("pensei</think> resposta");
        assert_eq!(r.as_deref(), Some("pensei"));
        assert_eq!(t, "resposta");
        let (r, t) = separar_raciocinio("só texto");
        assert!(r.is_none());
        assert_eq!(t, "só texto");
        let (r, t) = separar_raciocinio("<think>cortado pelo limite");
        assert_eq!(r.as_deref(), Some("cortado pelo limite"));
        assert_eq!(t, "");
        let (r, t) = separar_raciocinio("<think>um</think>x<think>dois</think>y");
        assert_eq!(r.as_deref(), Some("um\ndois"));
        assert_eq!(t, "xy");
    }

    #[test]
    fn estimativa_de_tokens() {
        assert_eq!(estimar_tokens(""), 0);
        assert_eq!(estimar_tokens("abc"), 1);
        assert_eq!(estimar_tokens("abcd"), 2);
    }
}
