//! Arquivos ligados no grafo a outros arquivos (AIE-219): o que a `code_search` usa para o grupo
//! "ler como referência" (os mais ligados aos primeiros do editar, sem testes) e para os testes
//! ligados aos arquivos do editar. É puro: recebe o grafo já lido e devolve caminhos ordenados.
//!
//! A ligação é a do grafo, nos dois sentidos: quem chama, importa ou referencia o arquivo e quem
//! ele chama, importa ou referencia (as mesmas relações do `code_impact`; `contains` e `method`
//! são estruturais e ficam de fora). Nós de ruído (bibliotecas externas, referências sem arquivo,
//! `.specify/`) nunca contam, pelo mesmo filtro do AIE-211.

use std::collections::{HashMap, HashSet};

use crate::grafo::Grafo;
use crate::impacto::RELACOES_IMPACTO;
use crate::texto::eh_teste;

/// Um arquivo ligado no grafo aos arquivos de partida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ligado {
    /// Caminho relativo à raiz, com `/`.
    pub caminho: String,
    /// Total de ligações com os arquivos de partida.
    pub ligacoes: usize,
    /// Posição (0-based, na lista de partida) do arquivo com mais ligações; empate fica com o
    /// mais bem colocado.
    pub partida: usize,
    /// Relações com esse arquivo de partida, da mais frequente para a menos.
    pub relacoes: Vec<(String, usize)>,
    /// Em quantos outros arquivos de partida ele também aparece ligado.
    pub outras_partidas: usize,
}

/// Arquivos mais ligados no grafo aos arquivos de `partidas` (a ordem importa: a posição diz
/// qual é o mais provável).
///
/// - `testes`: `false` devolve só código (sem testes), `true` só testes.
/// - `excluir`: caminhos que não entram (os que já estão em outro grupo).
/// - `aceita`: filtro dos demais caminhos (existe no índice, pasta e extensão pedidas).
///
/// Ordem: mais ligações primeiro; empate pelo arquivo de partida mais bem colocado e depois pelo
/// caminho. Fica no máximo `limite`.
pub fn mais_ligados(
    grafo: &Grafo,
    partidas: &[&str],
    excluir: &HashSet<&str>,
    testes: bool,
    aceita: &dyn Fn(&str) -> bool,
    limite: usize,
) -> Vec<Ligado> {
    // caminho -> (para cada partida: relação -> ligações)
    let mut achados: HashMap<String, Vec<HashMap<&str, usize>>> = HashMap::new();
    for (posicao, partida) in partidas.iter().enumerate() {
        for &no in grafo.nos_do_arquivo(partida) {
            let arestas = grafo.saida[no].iter().chain(&grafo.entrada[no]);
            for &indice in arestas {
                let aresta = &grafo.arestas[indice];
                if !RELACOES_IMPACTO.contains(&aresta.relacao.as_str()) {
                    continue;
                }
                let outro = if aresta.origem == no {
                    aresta.destino
                } else {
                    aresta.origem
                };
                if grafo.eh_ruido(outro) {
                    continue;
                }
                let Some(arquivo) = grafo.nos[outro].arquivo.as_deref() else {
                    continue;
                };
                if arquivo == *partida
                    || excluir.contains(arquivo)
                    || eh_teste(arquivo) != testes
                    || !aceita(arquivo)
                {
                    continue;
                }
                let por_partida = achados
                    .entry(arquivo.to_string())
                    .or_insert_with(|| vec![HashMap::new(); partidas.len()]);
                *por_partida[posicao]
                    .entry(aresta.relacao.as_str())
                    .or_insert(0) += 1;
            }
        }
    }
    let mut saida: Vec<Ligado> = achados
        .into_iter()
        .map(|(caminho, por_partida)| {
            let totais: Vec<usize> = por_partida.iter().map(|m| m.values().sum()).collect();
            let ligacoes = totais.iter().sum();
            // A partida com mais ligações; no empate, a primeira (mais bem colocada).
            let partida = totais
                .iter()
                .enumerate()
                .max_by(|(ia, a), (ib, b)| a.cmp(b).then(ib.cmp(ia)))
                .map_or(0, |(i, _)| i);
            let mut relacoes: Vec<(String, usize)> = por_partida[partida]
                .iter()
                .map(|(r, n)| ((*r).to_string(), *n))
                .collect();
            relacoes.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let outras_partidas = totais
                .iter()
                .enumerate()
                .filter(|(i, n)| *i != partida && **n > 0)
                .count();
            Ligado {
                caminho,
                ligacoes,
                partida,
                relacoes,
                outras_partidas,
            }
        })
        .collect();
    saida.sort_by(|a, b| {
        b.ligacoes
            .cmp(&a.ligacoes)
            .then(a.partida.cmp(&b.partida))
            .then_with(|| a.caminho.cmp(&b.caminho))
    });
    saida.truncate(limite);
    saida
}

#[cfg(test)]
mod testes {
    use super::*;

    /// Grafo pequeno: `a.rs` (partida 0) e `b.rs` (partida 1); `c.rs` liga a `a.rs` com 3
    /// chamadas e a `b.rs` com 1; `d.rs` liga a `b.rs` com 3; `teste.rs` liga a `a.rs`.
    fn grafo() -> Grafo {
        Grafo::de_json(
            r#"{
              "nodes": [
                {"id": "a1", "label": "a1()", "source_file": "src/a.rs", "file_type": "code"},
                {"id": "a2", "label": "a2()", "source_file": "src/a.rs", "file_type": "code"},
                {"id": "b1", "label": "b1()", "source_file": "src/b.rs", "file_type": "code"},
                {"id": "c1", "label": "c1()", "source_file": "src/c.rs", "file_type": "code"},
                {"id": "d1", "label": "d1()", "source_file": "src/d.rs", "file_type": "code"},
                {"id": "t1", "label": "t1()", "source_file": "tests/teste.rs", "file_type": "code"},
                {"id": "e1", "label": "e1()", "source_file": "src/solto.rs", "file_type": "code"},
                {"id": "ref_react", "label": "react", "source_file": "package.json", "file_type": "concept"},
                {"id": "esp", "label": "x()", "source_file": ".specify/x.rs", "file_type": "code"},
                {"id": "sem", "label": "sem()", "file_type": "code"}
              ],
              "links": [
                {"source": "c1", "target": "a1", "relation": "calls"},
                {"source": "c1", "target": "a2", "relation": "calls"},
                {"source": "a1", "target": "c1", "relation": "references"},
                {"source": "c1", "target": "b1", "relation": "imports"},
                {"source": "d1", "target": "b1", "relation": "calls"},
                {"source": "b1", "target": "d1", "relation": "calls"},
                {"source": "d1", "target": "b1", "relation": "references"},
                {"source": "t1", "target": "a1", "relation": "calls"},
                {"source": "a1", "target": "e1", "relation": "contains"},
                {"source": "a1", "target": "ref_react", "relation": "imports"},
                {"source": "a1", "target": "esp", "relation": "calls"},
                {"source": "a1", "target": "sem", "relation": "calls"},
                {"source": "a1", "target": "a2", "relation": "calls"}
              ]
            }"#,
        )
        .unwrap()
    }

    fn tudo(_: &str) -> bool {
        true
    }

    fn rodar(testes: bool, excluir: &[&str], limite: usize) -> Vec<Ligado> {
        let excluir: HashSet<&str> = excluir.iter().copied().collect();
        mais_ligados(
            &grafo(),
            &["src/a.rs", "src/b.rs"],
            &excluir,
            testes,
            &tudo,
            limite,
        )
    }

    #[test]
    fn ordena_pelo_numero_de_ligacoes_nos_dois_sentidos() {
        let achados = rodar(false, &[], 8);
        let caminhos: Vec<&str> = achados.iter().map(|l| l.caminho.as_str()).collect();
        // c.rs: 3 com a.rs (2 chamadas e 1 referência de volta) + 1 com b.rs = 4;
        // d.rs: 3 com b.rs (chama, é chamado e referencia) = 3.
        assert_eq!(caminhos, ["src/c.rs", "src/d.rs"]);
        assert_eq!(achados[0].ligacoes, 4);
        assert_eq!(achados[1].ligacoes, 3);
    }

    #[test]
    fn diz_a_partida_mais_ligada_e_as_relacoes_dela() {
        let achados = rodar(false, &[], 8);
        let c = &achados[0];
        assert_eq!(c.partida, 0, "c.rs liga mais a a.rs");
        assert_eq!(
            c.relacoes,
            [("calls".to_string(), 2), ("references".to_string(), 1)]
        );
        assert_eq!(c.outras_partidas, 1, "também liga a b.rs");
        let d = &achados[1];
        assert_eq!(d.partida, 1);
        assert_eq!(d.outras_partidas, 0);
    }

    #[test]
    fn ruido_estrutural_e_o_proprio_arquivo_ficam_de_fora() {
        let achados = rodar(false, &[], 8);
        let caminhos: Vec<&str> = achados.iter().map(|l| l.caminho.as_str()).collect();
        // `contains` (solto.rs), biblioteca externa, `.specify/`, nó sem arquivo, testes e as
        // chamadas de a.rs para si mesmo não entram.
        for fora in [
            "src/solto.rs",
            "package.json",
            ".specify/x.rs",
            "tests/teste.rs",
            "src/a.rs",
            "src/b.rs",
        ] {
            assert!(!caminhos.contains(&fora), "{fora}: {caminhos:?}");
        }
    }

    #[test]
    fn testes_so_com_testes_e_codigo_so_sem_testes() {
        let testes = rodar(true, &[], 8);
        assert_eq!(testes.len(), 1);
        assert_eq!(testes[0].caminho, "tests/teste.rs");
        assert_eq!(testes[0].partida, 0);
    }

    #[test]
    fn exclui_os_que_ja_estao_em_outro_grupo_e_respeita_o_limite() {
        let achados = rodar(false, &["src/c.rs"], 8);
        assert_eq!(achados.len(), 1);
        assert_eq!(achados[0].caminho, "src/d.rs");
        assert_eq!(rodar(false, &[], 1).len(), 1);
    }

    #[test]
    fn aceita_filtra_pasta_e_extensao() {
        let excluir = HashSet::new();
        let so_d = |c: &str| c == "src/d.rs";
        let achados = mais_ligados(
            &grafo(),
            &["src/a.rs", "src/b.rs"],
            &excluir,
            false,
            &so_d,
            8,
        );
        assert_eq!(achados.len(), 1);
        assert_eq!(achados[0].caminho, "src/d.rs");
    }

    #[test]
    fn partida_sem_nos_no_grafo_nao_liga_a_nada() {
        let excluir = HashSet::new();
        let achados = mais_ligados(&grafo(), &["src/novo.rs"], &excluir, false, &tudo, 8);
        assert!(achados.is_empty());
    }
}
