//! `code_impact`: o que pode quebrar se um símbolo ou arquivo mudar. Junta a travessia reversa do
//! grafo (quem chama, importa ou referencia), as pontes Tauri (a interface que chama o comando) e
//! a busca do nome no código real (usos que o grafo não ligou), sem o ruído de bibliotecas
//! externas e referências não resolvidas.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::path::Path;

use regex::Regex;

use crate::arquivos::{arquivos_de_codigo, relativo};
use crate::grafo::{normalizar_arquivo, Grafo};
use crate::pontes::{Pontes, Ponto};

/// Relações seguidas ao contrário: quem está na origem depende de quem está no destino.
/// `contains` e `method` são estruturais (arquivo contém função) e ficam de fora.
pub const RELACOES_IMPACTO: &[&str] = &[
    "calls",
    "indirect_call",
    "references",
    "imports_from",
    "imports",
    "implements",
    "inherits",
    "re_exports",
    "dynamic_import",
    "case_of",
];

/// Relação sintética das pontes Tauri.
pub const RELACAO_INVOKE: &str = "tauri_invoke";

/// Opções da análise.
#[derive(Debug, Clone)]
pub struct Opcoes {
    pub profundidade: usize,
    pub incluir_ruido: bool,
    pub todos_os_candidatos: bool,
    pub limite: usize,
    pub busca_no_codigo: bool,
}

impl Default for Opcoes {
    fn default() -> Self {
        Self {
            profundidade: 2,
            incluir_ruido: false,
            todos_os_candidatos: false,
            limite: 80,
            busca_no_codigo: true,
        }
    }
}

/// Um nó alcançado pela travessia.
#[derive(Debug, Clone)]
pub struct Impactado {
    pub no: usize,
    pub profundidade: usize,
    pub relacao: String,
    pub via: usize,
}

/// Uso do nome achado só no código (o grafo não tem a aresta).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct UsoNoCodigo {
    pub arquivo: String,
    pub linha: u32,
    pub trecho: String,
}

/// Resultado da análise.
#[derive(Debug, Default)]
pub struct Analise {
    pub alvos: Vec<usize>,
    pub impactados: Vec<Impactado>,
    /// `invoke` da interface cujo trecho não tem nó no grafo (arquivo novo ou não extraído).
    pub invokes_sem_no: Vec<Ponto>,
    pub usos_no_codigo: Vec<UsoNoCodigo>,
    pub total_usos_no_codigo: usize,
    pub alvo_eh_arquivo: bool,
}

fn parece_arquivo(texto: &str) -> bool {
    texto.contains('/') || texto.contains('\\') || {
        let ext = texto.rsplit('.').next().unwrap_or("");
        texto.contains('.') && crate::arquivos::EXTENSOES_CODIGO.contains(&ext)
    }
}

fn arquivo_relativo(raiz: &Path, texto: &str) -> String {
    let caminho = Path::new(texto.trim());
    if caminho.is_absolute() {
        relativo(raiz, caminho)
    } else {
        normalizar_arquivo(texto)
    }
}

fn descrever(grafo: &Grafo, no: usize) -> String {
    let n = &grafo.nos[no];
    match (&n.arquivo, n.linha) {
        (Some(a), Some(l)) => format!("{}::{} ({a}:{l})", a, n.rotulo),
        (Some(a), None) => format!("{a}::{}", n.rotulo),
        _ => format!("{} (id {})", n.rotulo, n.id),
    }
}

/// Resolve o alvo: id exato, `arquivo::símbolo`, caminho de arquivo ou nome do símbolo.
/// Mais de um candidato vira erro com a lista, salvo `todos_os_candidatos`.
pub fn resolver_alvo(
    grafo: &Grafo,
    raiz: &Path,
    alvo: &str,
    opcoes: &Opcoes,
) -> Result<(Vec<usize>, bool), String> {
    let alvo = alvo.trim();
    if alvo.is_empty() {
        return Err("`target` vazio: informe um símbolo, `arquivo::símbolo` ou um caminho".into());
    }
    if let Some(no) = grafo.indice(alvo) {
        return Ok((vec![no], false));
    }
    let (arquivo, simbolo) = match alvo.rsplit_once("::") {
        Some((a, s)) if parece_arquivo(a) => (Some(arquivo_relativo(raiz, a)), Some(s)),
        _ if parece_arquivo(alvo) => (Some(arquivo_relativo(raiz, alvo)), None),
        _ => (None, Some(alvo)),
    };
    let valido = |no: usize| opcoes.incluir_ruido || !grafo.eh_ruido(no);
    if let (Some(arquivo), None) = (&arquivo, simbolo) {
        let nos: Vec<usize> = grafo
            .nos_do_arquivo(arquivo)
            .iter()
            .copied()
            .filter(|n| valido(*n))
            .collect();
        if nos.is_empty() {
            return Err(format!(
                "o grafo não tem nós do arquivo {arquivo} (arquivo novo depois do grafo, fora da extração ou caminho errado)"
            ));
        }
        return Ok((nos, true));
    }
    let simbolo = simbolo.unwrap_or_default();
    let simples = Grafo::nome_simples(simbolo);
    let universo: Vec<usize> = match &arquivo {
        Some(a) => grafo.nos_do_arquivo(a).to_vec(),
        None => (0..grafo.nos.len()).collect(),
    };
    let casa = |no: &usize, sem_caixa: bool| {
        let rotulo = &grafo.nos[*no].rotulo;
        if sem_caixa {
            Grafo::nome_simples(rotulo).eq_ignore_ascii_case(simples)
        } else {
            rotulo == simbolo || Grafo::nome_simples(rotulo) == simples
        }
    };
    let mut candidatos: Vec<usize> = universo
        .iter()
        .copied()
        .filter(|n| valido(*n) && casa(n, false))
        .collect();
    if candidatos.is_empty() {
        candidatos = universo
            .iter()
            .copied()
            .filter(|n| valido(*n) && casa(n, true))
            .collect();
    }
    match candidatos.len() {
        0 => Err(format!(
            "nenhum nó do grafo se chama \"{simbolo}\"{}. Se o símbolo é novo, o grafo está velho (veja code_graph_status).",
            arquivo.map(|a| format!(" em {a}")).unwrap_or_default()
        )),
        1 => Ok((candidatos, false)),
        n if opcoes.todos_os_candidatos => {
            let _ = n;
            Ok((candidatos, false))
        }
        n => {
            let lista: Vec<String> = candidatos
                .iter()
                .take(15)
                .map(|c| format!("- {}", descrever(grafo, *c)))
                .collect();
            Err(format!(
                "\"{simbolo}\" corresponde a {n} nós. Repita com `target` no formato `arquivo::símbolo` ou passe `all_matches: true`:\n{}{}",
                lista.join("\n"),
                if n > 15 { format!("\n(+{} omitidos)", n - 15) } else { String::new() }
            ))
        }
    }
}

/// Nó do grafo que contém a linha do arquivo (o mais próximo acima, preferindo funções).
fn no_que_contem(grafo: &Grafo, arquivo: &str, linha: u32, incluir_ruido: bool) -> Option<usize> {
    let nos = grafo.nos_do_arquivo(arquivo);
    let acima = |no: &&usize| {
        let n = &grafo.nos[**no];
        (incluir_ruido || !grafo.eh_ruido(**no)) && n.linha.is_some_and(|l| l <= linha)
    };
    nos.iter()
        .filter(acima)
        .filter(|no| grafo.nos[**no].rotulo.ends_with("()"))
        .max_by_key(|no| grafo.nos[**no].linha)
        .or_else(|| {
            nos.iter()
                .filter(acima)
                .max_by_key(|no| grafo.nos[**no].linha)
        })
        .copied()
}

/// Diz se o arquivo é de teste.
pub fn eh_teste(arquivo: &str) -> bool {
    arquivo.starts_with("tests/")
        || arquivo.contains("/tests/")
        || arquivo.contains("/__tests__/")
        || arquivo.contains(".test.")
        || arquivo.contains(".spec.")
        || arquivo.ends_with("_test.rs")
        || arquivo.ends_with("_tests.rs")
}

/// Travessia reversa a partir dos alvos, atravessando as pontes Tauri.
pub fn analisar(
    grafo: &Grafo,
    raiz: &Path,
    pontes: &Pontes,
    alvo: &str,
    opcoes: &Opcoes,
) -> Result<Analise, String> {
    let (alvos, alvo_eh_arquivo) = resolver_alvo(grafo, raiz, alvo, opcoes)?;
    let profundidade = opcoes.profundidade.clamp(1, 6);
    let mut analise = Analise {
        alvos: alvos.clone(),
        alvo_eh_arquivo,
        ..Analise::default()
    };
    let mut vistos: HashMap<usize, usize> = alvos.iter().map(|a| (*a, 0)).collect();
    let mut fila: VecDeque<(usize, usize)> = alvos.iter().map(|a| (*a, 0)).collect();
    let mut invokes_vistos: BTreeSet<Ponto> = BTreeSet::new();
    let comandos_por_lugar: HashMap<(&str, &str), ()> = pontes
        .comandos
        .iter()
        .map(|c| ((c.arquivo.as_str(), c.nome.as_str()), ()))
        .collect();
    while let Some((atual, nivel)) = fila.pop_front() {
        if nivel >= profundidade {
            continue;
        }
        let mut proximos: Vec<(usize, String)> = Vec::new();
        for indice in &grafo.entrada[atual] {
            let aresta = &grafo.arestas[*indice];
            if !RELACOES_IMPACTO.contains(&aresta.relacao.as_str()) {
                continue;
            }
            proximos.push((aresta.origem, aresta.relacao.clone()));
        }
        let no = &grafo.nos[atual];
        if let Some(arquivo) = no.arquivo.as_deref().filter(|a| a.ends_with(".rs")) {
            let nome = Grafo::nome_simples(&no.rotulo);
            if comandos_por_lugar.contains_key(&(arquivo, nome)) {
                for chamada in pontes.chamadas_de(nome) {
                    match no_que_contem(
                        grafo,
                        &chamada.arquivo,
                        chamada.linha,
                        opcoes.incluir_ruido,
                    ) {
                        Some(origem) => proximos.push((origem, RELACAO_INVOKE.to_string())),
                        None => {
                            if invokes_vistos.insert(chamada.clone()) {
                                analise.invokes_sem_no.push(chamada.clone());
                            }
                        }
                    }
                }
            }
        }
        for (origem, relacao) in proximos {
            if !opcoes.incluir_ruido && grafo.eh_ruido(origem) {
                continue;
            }
            if vistos.contains_key(&origem) {
                continue;
            }
            vistos.insert(origem, nivel + 1);
            analise.impactados.push(Impactado {
                no: origem,
                profundidade: nivel + 1,
                relacao,
                via: atual,
            });
            fila.push_back((origem, nivel + 1));
        }
    }
    if opcoes.busca_no_codigo && !alvo_eh_arquivo {
        buscar_no_codigo(grafo, raiz, &mut analise);
    }
    Ok(analise)
}

fn buscar_no_codigo(grafo: &Grafo, raiz: &Path, analise: &mut Analise) {
    let nomes: BTreeSet<String> = analise
        .alvos
        .iter()
        .map(|a| Grafo::nome_simples(&grafo.nos[*a].rotulo).to_string())
        .filter(|n| n.chars().count() >= 3 && n.chars().all(|c| c.is_alphanumeric() || c == '_'))
        .collect();
    if nomes.is_empty() {
        return;
    }
    let padrao = nomes
        .iter()
        .map(|n| regex::escape(n))
        .collect::<Vec<_>>()
        .join("|");
    let Ok(regex) = Regex::new(&format!(r"\b(?:{padrao})\b")) else {
        return;
    };
    let cobertos: BTreeSet<&str> = analise
        .alvos
        .iter()
        .chain(analise.impactados.iter().map(|i| &i.no))
        .filter_map(|n| grafo.nos[*n].arquivo.as_deref())
        .collect();
    for caminho in arquivos_de_codigo(raiz) {
        let arquivo = relativo(raiz, &caminho);
        if cobertos.contains(arquivo.as_str()) {
            continue;
        }
        let Ok(texto) = fs::read_to_string(&caminho) else {
            continue;
        };
        if !regex.is_match(&texto) {
            continue;
        }
        for (numero, linha) in texto.lines().enumerate() {
            if !regex.is_match(linha) {
                continue;
            }
            analise.total_usos_no_codigo += 1;
            if analise.usos_no_codigo.len() < 40 {
                analise.usos_no_codigo.push(UsoNoCodigo {
                    arquivo: arquivo.clone(),
                    linha: u32::try_from(numero + 1).unwrap_or(u32::MAX),
                    trecho: linha.trim().chars().take(140).collect(),
                });
            }
        }
    }
}

/// Texto compacto, agrupado por arquivo, com testes e usos fora do grafo em seções próprias.
pub fn formatar(grafo: &Grafo, analise: &Analise, opcoes: &Opcoes) -> String {
    let mut texto = String::new();
    if analise.alvo_eh_arquivo {
        let arquivo = grafo.nos[analise.alvos[0]]
            .arquivo
            .clone()
            .unwrap_or_default();
        texto.push_str(&format!(
            "Alvo: arquivo {arquivo} ({} símbolos)\n",
            analise.alvos.len()
        ));
    } else {
        let alvos: Vec<String> = analise.alvos.iter().map(|a| descrever(grafo, *a)).collect();
        texto.push_str(&format!("Alvo: {}\n", alvos.join("; ")));
    }
    let (testes, codigo): (Vec<&Impactado>, Vec<&Impactado>) = analise
        .impactados
        .iter()
        .partition(|i| grafo.nos[i.no].arquivo.as_deref().is_some_and(eh_teste));
    texto.push_str(&format!(
        "Impactados: {} no código e {} em testes (profundidade {}{}).\n",
        codigo.len(),
        testes.len(),
        opcoes.profundidade.clamp(1, 6),
        if opcoes.incluir_ruido {
            ", com ruído"
        } else {
            ", sem bibliotecas externas"
        }
    ));
    let mut por_arquivo: BTreeMap<String, Vec<&Impactado>> = BTreeMap::new();
    for item in &codigo {
        let arquivo = grafo.nos[item.no]
            .arquivo
            .clone()
            .unwrap_or_else(|| "(sem arquivo)".into());
        por_arquivo.entry(arquivo).or_default().push(item);
    }
    let mut escritos = 0usize;
    let mut omitidos = 0usize;
    let mut ordenados: Vec<(String, Vec<&Impactado>)> = por_arquivo.into_iter().collect();
    ordenados.sort_by_key(|(arquivo, itens)| {
        (
            itens.iter().map(|i| i.profundidade).min().unwrap_or(9),
            arquivo.clone(),
        )
    });
    for (arquivo, mut itens) in ordenados {
        itens.sort_by_key(|i| (i.profundidade, grafo.nos[i.no].linha));
        let cabem = opcoes.limite.saturating_sub(escritos);
        if cabem == 0 {
            omitidos += itens.len();
            continue;
        }
        texto.push_str(&format!("\n{arquivo}\n"));
        for item in itens.iter().take(cabem) {
            let n = &grafo.nos[item.no];
            let linha = n.linha.map(|l| format!("L{l} ")).unwrap_or_default();
            let via = if item.profundidade > 1 {
                format!(", via {}", grafo.nos[item.via].rotulo)
            } else {
                String::new()
            };
            texto.push_str(&format!(
                "  {linha}{} [{} {}{via}]\n",
                n.rotulo, item.relacao, item.profundidade
            ));
        }
        escritos += itens.len().min(cabem);
        omitidos += itens.len().saturating_sub(cabem);
    }
    if omitidos > 0 {
        texto.push_str(&format!(
            "\n(+{omitidos} impactados omitidos; aumente `limit` ou use `depth: 1`)\n"
        ));
    }
    if !testes.is_empty() {
        let mut arquivos: BTreeMap<String, usize> = BTreeMap::new();
        for item in &testes {
            if let Some(a) = &grafo.nos[item.no].arquivo {
                *arquivos.entry(a.clone()).or_default() += 1;
            }
        }
        texto.push_str("\nTestes que passam pelo alvo:\n");
        for (arquivo, quantos) in arquivos {
            texto.push_str(&format!("  {arquivo} ({quantos})\n"));
        }
    }
    if !analise.invokes_sem_no.is_empty() {
        texto.push_str("\nChamadas da interface (invoke) sem nó no grafo:\n");
        for p in &analise.invokes_sem_no {
            texto.push_str(&format!(
                "  {}:{} invoke(\"{}\")\n",
                p.arquivo, p.linha, p.nome
            ));
        }
    }
    if analise.total_usos_no_codigo > 0 {
        texto.push_str(&format!(
            "\nUsos do nome só no código ({}; o grafo não os ligou: confira à mão, podem ser homônimos):\n",
            analise.total_usos_no_codigo
        ));
        for uso in &analise.usos_no_codigo {
            texto.push_str(&format!("  {}:{} {}\n", uso.arquivo, uso.linha, uso.trecho));
        }
        if analise.total_usos_no_codigo > analise.usos_no_codigo.len() {
            texto.push_str(&format!(
                "  (+{} omitidos)\n",
                analise.total_usos_no_codigo - analise.usos_no_codigo.len()
            ));
        }
    }
    texto
}

#[cfg(test)]
mod testes {
    use super::*;

    fn grafo() -> Grafo {
        Grafo::de_json(
            r#"{
          "nodes": [
            {"id": "alvo", "label": "estado_app()", "source_file": "src-tauri/src/lib.rs", "source_location": "L10", "file_type": "code"},
            {"id": "chamador", "label": "iniciar()", "source_file": "src-tauri/src/main.rs", "source_location": "L5", "file_type": "code"},
            {"id": "neto", "label": "main()", "source_file": "src-tauri/src/main.rs", "source_location": "L1", "file_type": "code"},
            {"id": "tela", "label": "carregar()", "source_file": "ui/src/App.tsx", "source_location": "L20", "file_type": "code"},
            {"id": "teste", "label": "testa_estado()", "source_file": "src-tauri/tests/estado.rs", "source_location": "L3", "file_type": "code"},
            {"id": "T", "label": "T", "file_type": "code"},
            {"id": "ref_react", "label": "react", "source_file": "package.json", "file_type": "concept"},
            {"id": "outro", "label": "estado_app()", "source_file": "crates/x/src/lib.rs", "source_location": "L2", "file_type": "code"}
          ],
          "links": [
            {"source": "chamador", "target": "alvo", "relation": "calls"},
            {"source": "neto", "target": "chamador", "relation": "calls"},
            {"source": "teste", "target": "alvo", "relation": "calls"},
            {"source": "T", "target": "alvo", "relation": "references"},
            {"source": "ref_react", "target": "alvo", "relation": "imports"},
            {"source": "alvo", "target": "neto", "relation": "contains"}
          ]
        }"#,
        )
        .unwrap()
    }

    fn pontes() -> Pontes {
        Pontes {
            comandos: vec![Ponto {
                nome: "estado_app".into(),
                arquivo: "src-tauri/src/lib.rs".into(),
                linha: 10,
            }],
            chamadas: vec![
                Ponto {
                    nome: "estado_app".into(),
                    arquivo: "ui/src/App.tsx".into(),
                    linha: 25,
                },
                Ponto {
                    nome: "estado_app".into(),
                    arquivo: "ui/src/novo.ts".into(),
                    linha: 3,
                },
            ],
        }
    }

    fn opcoes() -> Opcoes {
        Opcoes {
            busca_no_codigo: false,
            ..Opcoes::default()
        }
    }

    #[test]
    fn nome_ambiguo_pede_arquivo() {
        let erro = resolver_alvo(&grafo(), Path::new("/r"), "estado_app", &opcoes()).unwrap_err();
        assert!(erro.contains("corresponde a 2 nós"), "{erro}");
        assert!(
            erro.contains("src-tauri/src/lib.rs::estado_app()"),
            "{erro}"
        );
        let (alvos, _) = resolver_alvo(
            &grafo(),
            Path::new("/r"),
            "src-tauri/src/lib.rs::estado_app",
            &opcoes(),
        )
        .unwrap();
        assert_eq!(alvos.len(), 1);
    }

    #[test]
    fn travessia_sem_ruido_com_ponte_tauri_e_testes() {
        let g = grafo();
        let analise = analisar(
            &g,
            Path::new("/r"),
            &pontes(),
            "src-tauri/src/lib.rs::estado_app",
            &opcoes(),
        )
        .unwrap();
        let rotulos: BTreeSet<&str> = analise
            .impactados
            .iter()
            .map(|i| g.nos[i.no].rotulo.as_str())
            .collect();
        assert!(rotulos.contains("iniciar()"));
        assert!(rotulos.contains("main()"), "profundidade 2 alcança o neto");
        assert!(
            rotulos.contains("carregar()"),
            "a ponte Tauri liga a interface"
        );
        assert!(rotulos.contains("testa_estado()"));
        assert!(
            !rotulos.contains("T") && !rotulos.contains("react"),
            "ruído fora"
        );
        assert_eq!(
            analise.invokes_sem_no.len(),
            1,
            "invoke em arquivo fora do grafo"
        );
        let texto = formatar(&g, &analise, &opcoes());
        assert!(texto.contains("carregar() [tauri_invoke 1]"), "{texto}");
        assert!(texto.contains("Testes que passam pelo alvo"), "{texto}");
        assert!(texto.contains("ui/src/novo.ts:3"), "{texto}");
    }

    #[test]
    fn profundidade_um_para_no_primeiro_nivel() {
        let g = grafo();
        let opcoes = Opcoes {
            profundidade: 1,
            ..opcoes()
        };
        let analise = analisar(
            &g,
            Path::new("/r"),
            &Pontes::default(),
            "src-tauri/src/lib.rs::estado_app",
            &opcoes,
        )
        .unwrap();
        assert!(analise.impactados.iter().all(|i| i.profundidade == 1));
    }

    #[test]
    fn arquivo_inteiro_como_alvo() {
        let (alvos, eh_arquivo) = resolver_alvo(
            &grafo(),
            Path::new("/r"),
            "src-tauri/src/main.rs",
            &opcoes(),
        )
        .unwrap();
        assert!(eh_arquivo);
        assert_eq!(alvos.len(), 2);
    }

    #[test]
    fn reconhece_arquivos_de_teste() {
        assert!(eh_teste("crates/core/tests/porteiro.rs"));
        assert!(eh_teste("ui/src/casca/modulos.test.ts"));
        assert!(!eh_teste("crates/core/src/porteiro.rs"));
    }
}
