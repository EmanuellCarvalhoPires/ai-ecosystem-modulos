//! Junta o que o Inspector registrou (tempo e erro de cada chamada da `code_search`, em
//! `uso.sqlite`) às chamadas achadas nas sessões. Só leitura: o banco é aberto para consulta e
//! nada é gravado.

use std::collections::HashSet;
use std::path::Path;

use ai_ecosystem_core::uso::{consultar, ChamadaRegistrada, FiltroChamadas};
use chrono::{DateTime, Utc};

use super::avaliar::ChamadaAvaliada;

/// Diferença máxima, em segundos, entre o momento da chamada na sessão e o do Inspector.
const TOLERANCIA_SEGUNDOS: i64 = 300;
/// Linhas por página da consulta ao Inspector.
const PAGINA: u32 = 500;
/// Máximo de páginas lidas (250.000 chamadas).
const MAXIMO_PAGINAS: usize = 500;

/// O que o Inspector tem das chamadas da `code_search` no período.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResumoInspector {
    /// O banco existe e foi lido.
    pub lido: bool,
    /// Chamadas da `code_search` registradas no período.
    pub registradas: usize,
    /// Chamadas das sessões achadas no Inspector (têm tempo e erro).
    pub casadas: usize,
    /// Registradas sem chamada correspondente nas sessões lidas (log de sessão ausente, de outra
    /// pasta do Claude ou de uma sessão que o agente identifica por outro id).
    pub sem_sessao: usize,
    /// Soma e contagem dos tempos, para a média.
    pub soma_ms: u64,
    pub com_tempo: usize,
}

fn momento_da_linha(linha: &ChamadaRegistrada) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(&linha.momento)
        .ok()
        .map(|m| m.with_timezone(&Utc))
}

/// Chamadas da `code_search` do Inspector entre `desde` e `ate`.
pub fn linhas_da_busca(
    banco: &Path,
    desde: Option<DateTime<Utc>>,
    ate: Option<DateTime<Utc>>,
) -> Vec<ChamadaRegistrada> {
    let mut saida = Vec::new();
    let mut antes_de_id = None;
    for _ in 0..MAXIMO_PAGINAS {
        let filtro = FiltroChamadas {
            tool: Some("code_search".to_string()),
            limite: PAGINA,
            antes_de_id,
            ..FiltroChamadas::default()
        };
        let Ok(pagina) = consultar(banco, &filtro) else {
            break;
        };
        let Some(ultima) = pagina.last() else {
            break;
        };
        antes_de_id = Some(ultima.id);
        let acabou = pagina.len() < PAGINA as usize
            || desde.is_some_and(|d| momento_da_linha(ultima).is_some_and(|m| m < d));
        saida.extend(pagina.into_iter().filter(|linha| {
            linha.tool == "code_search"
                && momento_da_linha(linha)
                    .is_some_and(|m| desde.is_none_or(|d| m >= d) && ate.is_none_or(|a| m <= a))
        }));
        if acabou {
            break;
        }
    }
    saida
}

/// Acrescenta tempo e erro do Inspector às chamadas (mesma sessão, momento mais próximo, cada
/// registro vale uma vez) e conta o que sobrou de cada lado.
pub fn juntar(
    chamadas: &mut [ChamadaAvaliada],
    linhas: &[ChamadaRegistrada],
    resumo: &mut ResumoInspector,
) {
    resumo.lido = true;
    resumo.registradas = linhas.len();
    let mut usadas: HashSet<i64> = HashSet::new();
    for chamada in chamadas.iter_mut() {
        let Some(momento) = chamada.momento else {
            continue;
        };
        let melhor = linhas
            .iter()
            .filter(|l| l.sessao.as_deref() == Some(chamada.sessao.as_str()))
            .filter(|l| !usadas.contains(&l.id))
            .filter_map(|l| {
                let diferenca = (momento_da_linha(l)? - momento).num_seconds().abs();
                (diferenca <= TOLERANCIA_SEGUNDOS).then_some((diferenca, l))
            })
            .min_by_key(|(diferenca, _)| *diferenca);
        if let Some((_, linha)) = melhor {
            usadas.insert(linha.id);
            chamada.duracao_ms = Some(linha.duracao_ms);
            chamada.erro_inspector = linha.erro.clone();
            resumo.casadas += 1;
            resumo.soma_ms += linha.duracao_ms;
            resumo.com_tempo += 1;
        }
    }
    resumo.sem_sessao = linhas.len().saturating_sub(usadas.len());
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::acerto::avaliar::Desfecho;
    use ai_ecosystem_core::uso::{BancoUso, Chamada};

    fn avaliada(sessao: &str, momento: &str) -> ChamadaAvaliada {
        ChamadaAvaliada {
            agente: "claude",
            sessao: sessao.into(),
            subagente: None,
            momento: Some(
                DateTime::parse_from_rfc3339(momento)
                    .unwrap()
                    .with_timezone(&Utc),
            ),
            repositorio: "C:\\r".into(),
            pedido: String::new(),
            termos: 0,
            desfecho: Desfecho::SemAcerto,
            editar: Vec::new(),
            duvidosos: 0,
            testes: 0,
            referencia: 0,
            avisos: Vec::new(),
            editados: Vec::new(),
            editados_codigo: Vec::new(),
            acertos: Vec::new(),
            lidos_ou_editados: Vec::new(),
            editados_em_outro_grupo: Vec::new(),
            faltaram: Vec::new(),
            duracao_ms: None,
            erro_inspector: None,
        }
    }

    fn registrar(banco: &BancoUso, sessao: &str, tool: &str, momento: &str, ms: u64) {
        banco
            .registrar(&Chamada {
                momento: DateTime::parse_from_rfc3339(momento)
                    .unwrap()
                    .with_timezone(&Utc),
                agente: Some("claude".into()),
                sessao: Some(sessao.into()),
                tool: tool.into(),
                destino: "servico".into(),
                duracao_ms: ms,
                erro: None,
                bytes_resposta: 10,
            })
            .unwrap();
    }

    #[test]
    fn junta_tempo_pela_sessao_e_momento_mais_proximo_e_conta_o_que_sobrou() {
        let pasta = tempfile::tempdir().unwrap();
        let caminho = pasta.path().join("uso.sqlite");
        {
            let banco = BancoUso::abrir(&caminho).unwrap();
            registrar(&banco, "s1", "code_search", "2026-12-01T10:00:02Z", 8);
            registrar(&banco, "s1", "code_search", "2026-12-01T11:00:01Z", 12);
            registrar(&banco, "s2", "code_search", "2026-12-01T10:00:03Z", 99);
            registrar(&banco, "s1", "code_impact", "2026-12-01T10:00:02Z", 5);
            registrar(&banco, "s1", "code_search", "2026-10-01T10:00:00Z", 1);
        }
        let desde = Some(
            DateTime::parse_from_rfc3339("2026-11-01T00:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
        );
        let linhas = linhas_da_busca(&caminho, desde, None);
        assert_eq!(linhas.len(), 3, "só code_search dentro do período");
        let mut chamadas = vec![
            avaliada("s1", "2026-12-01T10:00:00Z"),
            avaliada("s1", "2026-12-01T11:00:00Z"),
            avaliada("s1", "2026-12-01T12:00:00Z"),
        ];
        let mut resumo = ResumoInspector::default();
        juntar(&mut chamadas, &linhas, &mut resumo);
        assert_eq!(chamadas[0].duracao_ms, Some(8));
        assert_eq!(chamadas[1].duracao_ms, Some(12));
        assert_eq!(chamadas[2].duracao_ms, None);
        assert_eq!(
            (resumo.registradas, resumo.casadas, resumo.sem_sessao),
            (3, 2, 1)
        );
        assert_eq!((resumo.soma_ms, resumo.com_tempo), (20, 2));
        // Sem o banco, nada quebra.
        assert!(linhas_da_busca(&pasta.path().join("nao.sqlite"), None, None).is_empty());
    }
}
