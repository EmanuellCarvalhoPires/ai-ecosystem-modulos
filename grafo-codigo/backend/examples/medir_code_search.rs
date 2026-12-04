//! Mede o índice de texto da `code_search` (AIE-217) contra os casos de teste do cofre
//! (`casos.json` e `termos-ia.json` do protótipo descartável do WFAE-6).
//!
//! Uso:
//!   cargo run --release -p ai-ecosystem-codigo --example medir_code_search -- \
//!     <casos.json> <termos-ia.json> "<Nome do repo>=<pasta>" ["<Nome>=<pasta>" ...] [--base | --tool]
//!
//! Sem `--base` o índice é o da árvore de trabalho atual; com `--base` o índice de cada caso é
//! montado sobre o commit anterior ao ticket (lido do git, só leitura). A verdade de cada caso é
//! a lista "editar" que existe hoje no repositório; testes e arquivos novos ficam de fora.
//!
//! Com `--tool` (AIE-218) a medição passa pela própria `code_search` (`busca::buscar`, limite 12,
//! sobre o código atual): recall do grupo editar como a tool o devolve (sem os duvidosos), do
//! editar mais os duvidosos, tamanho da resposta e avisos.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use ai_ecosystem_codigo::busca::{self, EstadoGrafo, Pedido};
use ai_ecosystem_codigo::grafo::Grafo;
use ai_ecosystem_codigo::referencia::mais_ligados;
use ai_ecosystem_codigo::texto::{
    termos_da_consulta, CacheTexto, Filtro, Grupo, IndiceTexto, EXTENSOES_TEXTO,
    PASTAS_IGNORADAS_TEXTO, TAMANHO_MAXIMO,
};
use ai_ecosystem_codigo::{frescor, localizar};
use serde_json::Value;

struct Caso {
    id: String,
    repo: String,
    pedido: String,
    base: Option<String>,
    editar: Vec<String>,
    teste: Vec<String>,
    ausentes: Vec<String>,
}

fn lista(v: &Value, chave: &str) -> Vec<String> {
    v[chave]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// Texto de todos os arquivos indexáveis de um commit (`git ls-tree` + `git cat-file --batch`).
fn arquivos_do_commit(repo: &Path, base: &str) -> Vec<(String, String)> {
    let git = |args: &[&str]| {
        Command::new("git")
            .args(["-c", "core.quotepath=false", "-C"])
            .arg(repo)
            .args(args)
            .output()
            .expect("git")
    };
    let nomes =
        String::from_utf8_lossy(&git(&["ls-tree", "-r", "--name-only", base]).stdout).to_string();
    let alvo: Vec<String> = nomes
        .lines()
        .filter(|p| {
            let ext = p.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            EXTENSOES_TEXTO.contains(&ext.as_str())
                && !p
                    .split('/')
                    .any(|parte| PASTAS_IGNORADAS_TEXTO.contains(&parte))
        })
        .map(String::from)
        .collect();
    let mut filho = Command::new("git")
        .args(["-C"])
        .arg(repo)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("git cat-file");
    let mut entrada = filho.stdin.take().unwrap();
    let pedidos: String = alvo.iter().map(|p| format!("{base}:{p}\n")).collect();
    let escritor = std::thread::spawn(move || {
        let _ = entrada.write_all(pedidos.as_bytes());
    });
    let saida = filho.wait_with_output().expect("git cat-file").stdout;
    let _ = escritor.join();
    let mut posicao = 0usize;
    let mut resultado = Vec::new();
    for caminho in alvo {
        let Some(fim) = saida[posicao..].iter().position(|&b| b == b'\n') else {
            break;
        };
        let cabecalho = String::from_utf8_lossy(&saida[posicao..posicao + fim]).to_string();
        posicao += fim + 1;
        let partes: Vec<&str> = cabecalho.split_whitespace().collect();
        if partes.len() < 3 || partes[1] != "blob" {
            continue;
        }
        let tamanho: usize = partes[2].parse().unwrap_or(0);
        let corpo = &saida[posicao..posicao + tamanho];
        posicao += tamanho + 1;
        if tamanho as u64 <= TAMANHO_MAXIMO {
            resultado.push((caminho, String::from_utf8_lossy(corpo).to_string()));
        }
    }
    resultado
}

#[derive(Default)]
struct Soma {
    r8: f64,
    r12: f64,
    p8: f64,
    com_acerto: usize,
    casos: usize,
    consulta_us: u128,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let base = args.iter().any(|a| a == "--base");
    let tool = args.iter().any(|a| a == "--tool");
    let posicionais: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    if posicionais.len() < 3 {
        eprintln!(
            "uso: medir_code_search <casos.json> <termos-ia.json> \"Nome=pasta\"... [--base]"
        );
        std::process::exit(2);
    }
    let casos_json: Value =
        serde_json::from_str(&std::fs::read_to_string(posicionais[0]).unwrap()).unwrap();
    let termos_ia: Value =
        serde_json::from_str(&std::fs::read_to_string(posicionais[1]).unwrap()).unwrap();
    let repos: HashMap<String, PathBuf> = posicionais[2..]
        .iter()
        .filter_map(|a| {
            a.split_once('=')
                .map(|(n, p)| (n.to_string(), PathBuf::from(p)))
        })
        .collect();
    let casos: Vec<Caso> = casos_json
        .as_array()
        .unwrap()
        .iter()
        .map(|c| Caso {
            id: c["id"].as_str().unwrap().into(),
            repo: c["repo"].as_str().unwrap().into(),
            pedido: c["pedido"].as_str().unwrap().into(),
            base: c["base"].as_str().map(String::from),
            editar: lista(c, "editar"),
            teste: lista(c, "teste"),
            ausentes: lista(c, "nao_existe_no_head"),
        })
        .collect();

    // Índice da árvore de trabalho de cada repositório (montagem medida, depois cache).
    let cache = CacheTexto::novo();
    let mut cabeca: HashMap<String, std::sync::Arc<IndiceTexto>> = HashMap::new();
    for (nome, pasta) in &repos {
        let (indice, _, m) = cache.obter(pasta);
        println!(
            "[{nome}] {} arquivos indexados; montagem {} ms (varredura {} ms)",
            m.arquivos, m.total_ms, m.varredura_ms
        );
        let (_, situacao, m2) = cache.obter(pasta);
        println!(
            "[{nome}] segunda chamada do cache: {situacao:?} em {} ms",
            m2.total_ms
        );
        cabeca.insert(nome.clone(), indice);
    }

    if tool {
        medir_a_tool(&casos, &cabeca, &termos_ia);
        return;
    }

    let filtro = Filtro {
        grupo: Grupo::Codigo,
        ..Filtro::default()
    };
    let mut somas: HashMap<&str, Soma> = HashMap::new();
    for caso in &casos {
        let Some(pasta) = repos.get(&caso.repo) else {
            continue;
        };
        let head = &cabeca[&caso.repo];
        let verdade: Vec<&String> = caso
            .editar
            .iter()
            .filter(|f| head.contem(f) && !caso.ausentes.contains(f))
            .collect();
        if verdade.is_empty() {
            continue;
        }
        let indice_base;
        let indice: &IndiceTexto = if base {
            let Some(commit) = &caso.base else { continue };
            let arquivos = arquivos_do_commit(pasta, commit);
            indice_base = IndiceTexto::de_arquivos(
                pasta,
                arquivos.iter().map(|(c, t)| (c.as_str(), t.as_str())),
            );
            &indice_base
        } else {
            head
        };
        let ia: Vec<String> = termos_ia[&caso.id]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        for (entrada, extras) in [("pedido", Vec::new()), ("pedido+termos", ia)] {
            let termos = termos_da_consulta(&caso.pedido, &extras);
            let t0 = Instant::now();
            let ranking = indice.ranquear(&termos, &filtro, 12);
            let micros = t0.elapsed().as_micros();
            let acertos = |k: usize| {
                ranking
                    .iter()
                    .take(k)
                    .filter(|c| verdade.iter().any(|v| **v == c.caminho))
                    .count()
            };
            let (a8, a12) = (acertos(8), acertos(12));
            let soma = somas.entry(entrada).or_default();
            soma.casos += 1;
            soma.r8 += a8 as f64 / verdade.len() as f64;
            soma.r12 += a12 as f64 / verdade.len() as f64;
            soma.p8 += a8 as f64 / ranking.len().clamp(1, 8) as f64;
            soma.com_acerto += usize::from(a8 > 0);
            soma.consulta_us += micros;
            if entrada == "pedido+termos" {
                println!(
                    "{} verdade {:>2} | acertos@8 {} @12 {} | {} us",
                    caso.id,
                    verdade.len(),
                    a8,
                    a12,
                    micros
                );
            }
        }
    }
    let rotulo = if base { "commit base" } else { "código atual" };
    println!("\nMédias dos casos ({rotulo}), grupo editar:");
    for entrada in ["pedido", "pedido+termos"] {
        if let Some(s) = somas.get(entrada) {
            let n = s.casos as f64;
            println!(
                "{entrada:>14}: recall@8 {:.3} | recall@12 {:.3} | precisão@8 {:.3} | casos com acerto@8 {}/{} | consulta {} us",
                s.r8 / n,
                s.r12 / n,
                s.p8 / n,
                s.com_acerto,
                s.casos,
                s.consulta_us / s.casos as u128
            );
        }
    }
}

/// Estado do grafo de um repositório medido: o grafo lido e os arquivos mudados depois dele.
struct GrafoMedido {
    grafo: Grafo,
    alterados: Vec<String>,
}

fn ler_grafo(raiz: &Path) -> Option<GrafoMedido> {
    let repo =
        localizar::resolver_para_busca(Some(&raiz.to_string_lossy()), Path::new("."), &[]).ok()?;
    if !repo.tem_grafo() {
        return None;
    }
    let grafo = Grafo::ler(&repo.grafo).ok()?;
    let alterados = frescor::avaliar(&repo, &grafo).alterados;
    Some(GrafoMedido { grafo, alterados })
}

/// Vizinhos de código (sem testes) dos arquivos da verdade no grafo, fora a própria verdade: o
/// que um agente que implementa o caso tem boa chance de precisar ler.
fn vizinhos_da_verdade(
    grafo: &Grafo,
    verdade: &[&String],
    indice: &IndiceTexto,
) -> HashSet<String> {
    let partidas: Vec<&str> = verdade.iter().map(|v| v.as_str()).collect();
    let excluir: HashSet<&str> = partidas.iter().copied().collect();
    let aceita = |c: &str| indice.contem(c);
    mais_ligados(grafo, &partidas, &excluir, false, &aceita, usize::MAX)
        .into_iter()
        .map(|l| l.caminho)
        .collect()
}

/// Mede a `code_search` inteira (editar, duvidosos, ler como referência e teste) nos casos, sobre
/// o código atual e o grafo que cada repositório tem hoje.
fn medir_a_tool(
    casos: &[Caso],
    indices: &HashMap<String, std::sync::Arc<IndiceTexto>>,
    termos_ia: &Value,
) {
    #[derive(Default)]
    struct Medias {
        r8: f64,
        r12: f64,
        r12_com_duvidosos: f64,
        casos: usize,
        com_acerto: usize,
        editar: usize,
        duvidosos: usize,
        caracteres: usize,
        maior: usize,
        truncadas: usize,
        micros: u128,
        // referência
        ref_total: usize,
        ref_tocados: usize,
        ref_vizinhos: usize,
        ref_casos_com_vizinhos: usize,
        ref_cobertura: f64,
        perdidos_total: usize,
        perdidos_na_referencia: usize,
        // testes
        casos_com_teste: usize,
        t_texto: f64,
        t_grafo: f64,
        t_juntos: f64,
        t_total_juntos: usize,
    }
    let mut m = Medias::default();
    let mut grafos: HashMap<String, Option<GrafoMedido>> = HashMap::new();
    for caso in casos {
        let Some(indice) = indices.get(&caso.repo) else {
            continue;
        };
        let medido = grafos
            .entry(caso.repo.clone())
            .or_insert_with(|| ler_grafo(indice.raiz()));
        let estado = match medido {
            Some(g) => EstadoGrafo::Presente {
                grafo: &g.grafo,
                alterados: &g.alterados,
            },
            None => EstadoGrafo::Ausente(None),
        };
        let verdade: Vec<&String> = caso
            .editar
            .iter()
            .filter(|f| indice.contem(f) && !caso.ausentes.contains(f))
            .collect();
        if verdade.is_empty() {
            continue;
        }
        let testes_verdade: Vec<&String> = caso.teste.iter().filter(|f| indice.contem(f)).collect();
        let ia: Vec<String> = termos_ia[&caso.id]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let pedido = Pedido {
            pedido: caso.pedido.clone(),
            termos: ia,
            ..Pedido::default()
        };
        let t0 = Instant::now();
        let resposta = busca::buscar(
            indice,
            "Repositório: medição",
            &pedido,
            &estado,
            busca::MAXIMO_CARACTERES,
        )
        .expect("code_search");
        let micros = t0.elapsed().as_micros();
        let caminhos = |chave: &str| -> Vec<String> {
            resposta.estruturado[chave]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().or_else(|| x["path"].as_str()).map(String::from))
                        .collect()
                })
                .unwrap_or_default()
        };
        let editar = caminhos("edit");
        let duvidosos = caminhos("doubtful");
        let referencia = caminhos("reference");
        let testes = caminhos("tests");
        let acerta = |lista: &[String], k: usize| {
            lista.iter().take(k).filter(|c| verdade.contains(c)).count()
        };
        let a8 = acerta(&editar, 8);
        let a12 = acerta(&editar, 12);
        let mut junto = editar.clone();
        junto.extend(duvidosos.iter().cloned());
        let a12d = acerta(&junto, 12 + duvidosos.len());
        let n = verdade.len() as f64;
        m.casos += 1;
        m.r8 += a8 as f64 / n;
        m.r12 += a12 as f64 / n;
        m.r12_com_duvidosos += a12d as f64 / n;
        m.com_acerto += usize::from(a12 > 0);
        m.editar += editar.len();
        m.duvidosos += duvidosos.len();
        let tamanho = resposta.texto.chars().count();
        m.caracteres += tamanho;
        m.maior = m.maior.max(tamanho);
        m.truncadas += usize::from(resposta.estruturado["truncated"] == Value::Bool(true));
        m.micros += micros;

        // Grupo referência: quantos arquivos que o agente de fato precisou ler aparecem.
        // (a) os que a implementação real tocou e o editar da tool perdeu;
        // (b) os vizinhos de código dos arquivos tocados (o que se lê para implementar).
        let perdidos: Vec<&&String> = verdade.iter().filter(|v| !editar.contains(v)).collect();
        let tocados_na_ref = referencia.iter().filter(|r| verdade.contains(r)).count();
        let perdidos_na_ref = perdidos.iter().filter(|p| referencia.contains(p)).count();
        let mut vizinhos_na_ref = 0;
        let mut cobertura = 0.0;
        let mut n_vizinhos = 0;
        if let Some(g) = medido {
            let vizinhos = vizinhos_da_verdade(&g.grafo, &verdade, indice);
            n_vizinhos = vizinhos.len();
            vizinhos_na_ref = referencia.iter().filter(|r| vizinhos.contains(*r)).count();
            if !vizinhos.is_empty() {
                // Cobertura contra o que cabe na lista: no máximo 8 dos vizinhos.
                cobertura =
                    vizinhos_na_ref as f64 / vizinhos.len().min(busca_maximo_referencia()) as f64;
                m.ref_casos_com_vizinhos += 1;
            }
        }
        m.ref_total += referencia.len();
        m.ref_tocados += tocados_na_ref;
        m.ref_vizinhos += vizinhos_na_ref;
        m.ref_cobertura += cobertura;
        m.perdidos_total += perdidos.len();
        m.perdidos_na_referencia += perdidos_na_ref;

        // Testes: o que a tool devolve contra o que só o texto e só o grafo devolveriam.
        let mut so_texto_pedido = pedido.clone();
        so_texto_pedido.limite = None;
        let so_texto = busca::buscar(
            indice,
            "x",
            &so_texto_pedido,
            &EstadoGrafo::Ausente(None),
            busca::MAXIMO_CARACTERES,
        )
        .expect("code_search sem grafo");
        let testes_texto: Vec<String> = so_texto.estruturado["tests"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x["path"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let testes_grafo: Vec<String> = match medido {
            Some(g) => {
                let partidas: Vec<&str> = editar.iter().map(String::as_str).collect();
                let aceita = |c: &str| indice.contem(c);
                mais_ligados(&g.grafo, &partidas, &HashSet::new(), true, &aceita, 6)
                    .into_iter()
                    .map(|l| l.caminho)
                    .collect()
            }
            None => Vec::new(),
        };
        let mut recall_testes = (0.0, 0.0, 0.0);
        if !testes_verdade.is_empty() {
            let rec = |lista: &[String]| {
                testes_verdade.iter().filter(|t| lista.contains(t)).count() as f64
                    / testes_verdade.len() as f64
            };
            recall_testes = (rec(&testes_texto), rec(&testes_grafo), rec(&testes));
            m.casos_com_teste += 1;
            m.t_texto += recall_testes.0;
            m.t_grafo += recall_testes.1;
            m.t_juntos += recall_testes.2;
        }
        m.t_total_juntos += testes.len();
        println!(
            "{} verdade {:>2} | editar {:>2} ({} @8, {} @12) | ref {} (tocados {}, perdidos recuperados {}/{}, vizinhos {}/{}) | testes {} (verdade {}: texto {:.2} grafo {:.2} junto {:.2}) | {} car | {} us",
            caso.id,
            verdade.len(),
            editar.len(),
            a8,
            a12,
            referencia.len(),
            tocados_na_ref,
            perdidos_na_ref,
            perdidos.len(),
            vizinhos_na_ref,
            n_vizinhos,
            testes.len(),
            testes_verdade.len(),
            recall_testes.0,
            recall_testes.1,
            recall_testes.2,
            tamanho,
            micros
        );
    }
    let n = m.casos as f64;
    println!(
        "
Pela tool (código atual, limit 12): recall@8 {:.3} | recall@12 do editar {:.3} | recall com os duvidosos {:.3} | casos com acerto {}/{}",
        m.r8 / n,
        m.r12 / n,
        m.r12_com_duvidosos / n,
        m.com_acerto,
        m.casos
    );
    println!(
        "Editar médio {:.1} arquivos, duvidosos médio {:.1}; resposta média {} caracteres (maior {}); truncadas {}; consulta média {} us",
        m.editar as f64 / n,
        m.duvidosos as f64 / n,
        m.caracteres / m.casos,
        m.maior,
        m.truncadas,
        m.micros / m.casos as u128
    );
    println!(
        "Grupo referência: {:.1} arquivos por caso; {} de {} são arquivos que a implementação real tocou; {} de {} ({:.0}%) são vizinhos de código dos arquivos tocados; cobertura dos vizinhos (até 8) {:.3} nos {} casos com vizinhos; arquivos tocados que o editar perdeu e a referência trouxe: {} de {}",
        m.ref_total as f64 / n,
        m.ref_tocados,
        m.ref_total,
        m.ref_vizinhos,
        m.ref_total,
        100.0 * m.ref_vizinhos as f64 / m.ref_total.max(1) as f64,
        m.ref_cobertura / m.ref_casos_com_vizinhos.max(1) as f64,
        m.ref_casos_com_vizinhos,
        m.perdidos_na_referencia,
        m.perdidos_total
    );
    let c = m.casos_com_teste.max(1) as f64;
    println!(
        "Testes (recall dos testes reais que existem no código atual, {} casos): só texto {:.3} | só grafo {:.3} | juntos (a tool) {:.3}; testes por caso {:.1}",
        m.casos_com_teste,
        m.t_texto / c,
        m.t_grafo / c,
        m.t_juntos / c,
        m.t_total_juntos as f64 / n
    );
}

/// Tamanho do grupo referência da tool (para a cobertura).
fn busca_maximo_referencia() -> usize {
    8
}
