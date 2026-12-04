//! A `code_search` (AIE-218): arquivos candidatos para um pedido de implementação, sobre o índice
//! de texto do AIE-217 (`texto`). Contrato: `Projetos/AI Ecosystem - App/Planos/contrato-code-search.md`
//! do cofre e `docs/adr/0027-code-search-texto-como-motor-e-porta-unica-do-grafo.md`.
//!
//! Este módulo é puro: recebe o índice já montado e devolve o texto compacto e o
//! `structuredContent`. A localização do repositório e o cache ficam em [`crate::ferramentas`].
//! AIE-219: o grupo "ler como referência" (os arquivos mais ligados no grafo aos primeiros do
//! editar, sem testes) e os testes ligados no grafo aos arquivos do editar vêm do grafo do
//! Graphify, passado em [`EstadoGrafo`]; sem grafo a resposta vem só do texto (`no_graph`) e com
//! grafo velho avisa (`stale_graph`). AIE-220: o grupo Speckit (até 3 módulos da Documentação
//! Speckit do Projeto, só ponteiros, ver [`crate::speckit`]) entra na mesma resposta, com os
//! avisos `no_speckit` e `stale_speckit`; o Speckit é contexto, nunca ranking de arquivos.
//!
//! O grupo editar lê o código atual (índice de texto), não depende do grafo; a lista é de
//! candidatos, nunca completa.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Value};

use crate::grafo::Grafo;
use crate::referencia::{mais_ligados, Ligado};
use crate::speckit::{self, Abertura, DetalheSpeckit, EntradaConsulta, ModuloSpeckit};
use crate::texto::{
    para_cada_token, termos_da_consulta, Candidato, Filtro, Grupo, IndiceTexto, EXTENSOES_TEXTO,
};

/// Tamanho do grupo editar quando `limit` não vem.
pub const LIMITE_PADRAO: usize = 12;
/// Maior `limit` aceito; acima disso a resposta usa este valor e avisa (`limit_capped`).
pub const LIMITE_MAXIMO: usize = 30;
/// Quantos `terms` valem (os demais são descartados).
pub const MAXIMO_TERMOS: usize = 12;
/// Tamanho máximo da resposta em caracteres; passou disso, corta pelo fim e avisa (`truncated`).
pub const MAXIMO_CARACTERES: usize = 6_000;

/// Quantos do grupo editar são marcados como os mais prováveis.
const MAIS_PROVAVEIS: usize = 8;
/// Máximo de arquivos na lista de duvidosos.
const MAXIMO_DUVIDOSOS: usize = 10;
/// Máximo de arquivos no grupo teste.
const MAXIMO_TESTES: usize = 6;
/// Máximo de arquivos no grupo "ler como referência".
const MAXIMO_REFERENCIA: usize = 8;
/// Quantos do editar (os mais bem colocados) servem de partida para o grupo referência.
const PARTIDAS_DA_REFERENCIA: usize = 5;
/// Testes lidos de cada fonte (texto e grafo) antes de juntar e cortar em `MAXIMO_TESTES`.
const TESTES_POR_FONTE: usize = 60;
/// Arquivos listados no aviso `stale_graph`.
const MAXIMO_ALTERADOS_NO_AVISO: usize = 10;
/// Máximo de trechos de linhas por arquivo do editar.
const MAXIMO_TRECHOS: usize = 3;
/// Máximo de termos mostrados por arquivo.
const MAXIMO_TERMOS_POR_ARQUIVO: usize = 6;
/// Candidatos lidos do ranking para separar editar de duvidosos.
const CANDIDATOS_DO_RANKING: usize = 200;
/// Linhas sem termo que ainda mantêm o mesmo trecho.
const FOLGA_DO_TRECHO: usize = 3;
/// Tamanho máximo de um trecho, em linhas.
const LINHAS_DO_TRECHO: usize = 30;

/// Pedido da tool, já separado dos argumentos JSON.
#[derive(Debug, Clone, Default)]
pub struct Pedido {
    /// O pedido em linguagem natural (obrigatório).
    pub pedido: String,
    /// Termos e nomes prováveis enviados pela IA (até 12).
    pub termos: Vec<String>,
    /// Subpasta do repositório.
    pub pasta: Option<String>,
    /// Subprojeto do monorepo a que o `path` pertence (AIE-224): vira a pasta da busca quando
    /// `pasta` não vem, com o aviso `subproject_scope`. Não é parâmetro da tool.
    pub subprojeto: Option<String>,
    /// Extensões aceitas (ex.: `.tsx`).
    pub extensoes: Vec<String>,
    /// Tamanho do grupo editar pedido (sem tratar: o padrão e o teto são aplicados aqui).
    pub limite: Option<u64>,
}

/// O que a busca sabe do grafo do repositório.
#[derive(Debug, Clone, Copy)]
pub enum EstadoGrafo<'a> {
    /// Sem grafo (não existe ou não pôde ser lido): só texto, com o aviso `no_graph`. O motivo,
    /// quando há, entra no aviso.
    Ausente(Option<&'a str>),
    /// Grafo lido. `alterados` são os arquivos de código mudados depois dele (vazio: em dia).
    Presente {
        grafo: &'a Grafo,
        alterados: &'a [String],
    },
}

/// O que a busca sabe do Speckit do repositório (AIE-220).
#[derive(Clone, Copy)]
pub enum FonteSpeckit<'a> {
    /// Speckit não consultado (medições e testes de texto): sem grupo e sem aviso.
    NaoConsultado,
    /// Speckit lido do Projeto do cofre (ou o motivo de não haver, com o aviso `no_speckit`).
    Consultado(&'a Abertura),
}

/// Resposta da tool: o texto compacto e o mesmo conteúdo estruturado.
#[derive(Debug, Clone)]
pub struct Resposta {
    pub texto: String,
    pub estruturado: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confianca {
    Alta,
    Media,
    Baixa,
}

impl Confianca {
    pub fn nome(self) -> &'static str {
        match self {
            Confianca::Alta => "alta",
            Confianca::Media => "média",
            Confianca::Baixa => "baixa",
        }
    }

    fn codigo(self) -> &'static str {
        match self {
            Confianca::Alta => "high",
            Confianca::Media => "medium",
            Confianca::Baixa => "low",
        }
    }
}

struct Aviso {
    codigo: &'static str,
    texto: String,
    /// Arquivos que o aviso lista (hoje só o `stale_graph`).
    arquivos: Vec<String>,
}

impl Aviso {
    fn novo(codigo: &'static str, texto: String) -> Self {
        Aviso {
            codigo,
            texto,
            arquivos: Vec::new(),
        }
    }
}

/// Como um arquivo do grupo referência ou teste se liga, no grafo, ao editar.
#[derive(Debug, Clone)]
struct Ligacao {
    /// Posição (1-based) no grupo editar do arquivo a que mais se liga.
    posicao: usize,
    /// Total de ligações com os arquivos de partida.
    total: usize,
    /// Relações com esse arquivo do editar, da mais frequente para a menos.
    relacoes: Vec<(String, usize)>,
    /// Em quantos outros arquivos do editar ele também aparece ligado.
    outras: usize,
    /// O arquivo mudou depois do grafo (as ligações dele podem estar erradas).
    mudou: bool,
}

impl Ligacao {
    fn de(ligado: &Ligado, alterados: &HashSet<&str>) -> Self {
        Ligacao {
            posicao: ligado.partida + 1,
            total: ligado.ligacoes,
            relacoes: ligado.relacoes.clone(),
            outras: ligado.outras_partidas,
            mudou: alterados.contains(ligado.caminho.as_str()),
        }
    }

    fn texto(&self) -> String {
        let relacoes = self
            .relacoes
            .iter()
            .take(2)
            .map(|(r, n)| format!("{r} {n}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut texto = format!("liga ao {}º do editar ({relacoes})", self.posicao);
        if self.outras > 0 {
            texto.push_str(&format!(" e a mais {}", self.outras));
        }
        if self.mudou {
            texto.push_str("; mudou depois do grafo");
        }
        texto
    }

    fn estruturado(&self) -> Value {
        json!({
            "linked_to": self.posicao,
            "links": self.total,
            "relations": self.relacoes.iter().map(|(r, n)| json!({"relation": r, "count": n})).collect::<Vec<_>>(),
            "changed_after_graph": self.mudou,
        })
    }
}

/// Um arquivo do grupo referência: caminho e a ligação com o editar.
struct Referenciado {
    caminho: String,
    ligacao: Ligacao,
}

/// Um arquivo do grupo editar ou teste.
struct Item {
    caminho: String,
    confianca: Confianca,
    /// Ligação no grafo com o editar (só no grupo teste, quando o grafo liga o teste ao código).
    ligacao: Option<Ligacao>,
    /// Trechos de linhas (1-based, inclusive) onde os termos aparecem.
    trechos: Vec<(usize, usize)>,
    /// Termos que casaram, na ordem de exibição; o `bool` diz se casou no nome do arquivo.
    termos: Vec<(String, bool)>,
    /// Termos que casaram além dos mostrados.
    termos_omitidos: usize,
    /// Nomes de símbolos declarados no arquivo que casam com um termo.
    simbolos: Vec<String>,
}

/// Nível de detalhe da lista editar, reduzido quando a resposta passa do limite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Detalhe {
    Completo,
    /// Sem motivo: caminho, confiança e o primeiro trecho.
    Compacto,
    /// Só o caminho.
    Minimo,
}

// ------------------------------------------------------------------ leitura das linhas

fn declaracao() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^\s*(?:(?:pub(?:\([^)]*\))?|export|default|async|unsafe|abstract|declare)\s+)*(?:fn|struct|enum|trait|impl|mod|const|static|type|function|class|interface|def)\s+([A-Za-z_][A-Za-z0-9_]*)",
        )
        .expect("regex de declaração")
    })
}

/// Resultado da leitura de um arquivo: trechos onde os termos aparecem e símbolos que casam.
struct Leitura {
    trechos: Vec<(usize, usize)>,
    simbolos: Vec<String>,
}

fn ler_arquivo(
    raiz: &Path,
    caminho: &str,
    consulta: &HashSet<&str>,
    pesos: &HashMap<&str, f64>,
) -> Leitura {
    let Ok(bytes) = fs::read(raiz.join(caminho)) else {
        return Leitura {
            trechos: Vec::new(),
            simbolos: Vec::new(),
        };
    };
    let conteudo = String::from_utf8_lossy(&bytes);
    // (linha, termos distintos da linha)
    let mut achadas: Vec<(usize, Vec<&str>)> = Vec::new();
    let mut simbolos: Vec<String> = Vec::new();
    for (indice, linha) in conteudo.lines().enumerate() {
        let mut da_linha: Vec<&str> = Vec::new();
        para_cada_token(linha, |t| {
            if let Some(&termo) = consulta.get(t) {
                if !da_linha.contains(&termo) {
                    da_linha.push(termo);
                }
            }
        });
        if da_linha.is_empty() {
            continue;
        }
        if let Some(c) = declaracao().captures(linha) {
            let nome = &c[1];
            let mut casa = false;
            para_cada_token(nome, |t| casa |= consulta.contains(t));
            if casa && !simbolos.iter().any(|s| s == nome) {
                simbolos.push(nome.to_string());
            }
        }
        achadas.push((indice + 1, da_linha));
    }
    Leitura {
        trechos: melhores_trechos(&achadas, pesos),
        simbolos,
    }
}

/// Junta as linhas com termo em blocos (até `FOLGA_DO_TRECHO` linhas sem termo no meio, no máximo
/// `LINHAS_DO_TRECHO` linhas) e fica com os `MAXIMO_TRECHOS` de maior peso (soma do IDF dos termos
/// distintos do bloco), em ordem de linha.
fn melhores_trechos(
    achadas: &[(usize, Vec<&str>)],
    pesos: &HashMap<&str, f64>,
) -> Vec<(usize, usize)> {
    struct Bloco<'a> {
        inicio: usize,
        fim: usize,
        termos: HashSet<&'a str>,
        linhas: usize,
    }
    let mut blocos: Vec<Bloco> = Vec::new();
    for (linha, termos) in achadas {
        let cabe = blocos.last().is_some_and(|b| {
            *linha - b.fim <= FOLGA_DO_TRECHO + 1 && *linha - b.inicio < LINHAS_DO_TRECHO
        });
        if cabe {
            let b = blocos.last_mut().expect("bloco");
            b.fim = *linha;
            b.linhas += 1;
            b.termos.extend(termos.iter().copied());
        } else {
            blocos.push(Bloco {
                inicio: *linha,
                fim: *linha,
                termos: termos.iter().copied().collect(),
                linhas: 1,
            });
        }
    }
    let peso = |b: &Bloco| -> f64 {
        b.termos
            .iter()
            .map(|t| pesos.get(t).copied().unwrap_or(0.0))
            .sum::<f64>()
            + b.linhas as f64 * 0.01
    };
    let mut ordem: Vec<usize> = (0..blocos.len()).collect();
    ordem.sort_by(|a, b| {
        peso(&blocos[*b])
            .total_cmp(&peso(&blocos[*a]))
            .then_with(|| a.cmp(b))
    });
    ordem.truncate(MAXIMO_TRECHOS);
    ordem.sort_unstable();
    ordem
        .into_iter()
        .map(|i| (blocos[i].inicio, blocos[i].fim))
        .collect()
}

fn trecho_texto((inicio, fim): (usize, usize)) -> String {
    if inicio == fim {
        format!("L{inicio}")
    } else {
        format!("L{inicio}-{fim}")
    }
}

// ------------------------------------------------------------------ montagem dos itens

/// Termos distintos do candidato (nome e conteúdo).
fn termos_distintos(c: &Candidato) -> usize {
    let mut todos: HashSet<&str> = c.termos_no_conteudo.iter().map(String::as_str).collect();
    todos.extend(c.termos_no_caminho.iter().map(String::as_str));
    todos.len()
}

/// Termos do candidato na ordem de exibição: os do nome primeiro, depois os do conteúdo do mais
/// raro (maior IDF) para o mais comum.
fn termos_para_mostrar(c: &Candidato, pesos: &HashMap<&str, f64>) -> (Vec<(String, bool)>, usize) {
    let mut saida: Vec<(String, bool)> = c
        .termos_no_caminho
        .iter()
        .map(|t| (t.clone(), true))
        .collect();
    let mut resto: Vec<&String> = c
        .termos_no_conteudo
        .iter()
        .filter(|t| !c.termos_no_caminho.contains(t))
        .collect();
    resto.sort_by(|a, b| {
        let pa = pesos.get(a.as_str()).copied().unwrap_or(0.0);
        let pb = pesos.get(b.as_str()).copied().unwrap_or(0.0);
        pb.total_cmp(&pa).then_with(|| a.cmp(b))
    });
    saida.extend(resto.into_iter().map(|t| (t.clone(), false)));
    let omitidos = saida.len().saturating_sub(MAXIMO_TERMOS_POR_ARQUIVO);
    saida.truncate(MAXIMO_TERMOS_POR_ARQUIVO);
    (saida, omitidos)
}

fn confianca_de(candidato: &Candidato, simbolo_casa: bool) -> Confianca {
    let distintos = termos_distintos(candidato);
    if distintos < 2 {
        Confianca::Baixa
    } else if simbolo_casa || !candidato.termos_no_caminho.is_empty() {
        Confianca::Alta
    } else {
        Confianca::Media
    }
}

fn item_de(
    c: &Candidato,
    raiz: &Path,
    consulta: &HashSet<&str>,
    pesos: &HashMap<&str, f64>,
    com_trechos: bool,
) -> Item {
    let leitura = if com_trechos {
        ler_arquivo(raiz, &c.caminho, consulta, pesos)
    } else {
        Leitura {
            trechos: Vec::new(),
            simbolos: Vec::new(),
        }
    };
    let (termos, omitidos) = termos_para_mostrar(c, pesos);
    Item {
        caminho: c.caminho.clone(),
        confianca: confianca_de(c, !leitura.simbolos.is_empty()),
        ligacao: None,
        trechos: leitura.trechos,
        termos,
        termos_omitidos: omitidos,
        simbolos: leitura.simbolos.into_iter().take(2).collect(),
    }
}

// ------------------------------------------------------------------ renderização

fn motivo(item: &Item) -> String {
    let mut partes: Vec<String> = item
        .termos
        .iter()
        .map(|(t, no_nome)| {
            if *no_nome {
                format!("{t} (no nome)")
            } else {
                t.clone()
            }
        })
        .collect();
    if item.termos_omitidos > 0 {
        partes.push(format!("+{}", item.termos_omitidos));
    }
    let mut blocos: Vec<String> = Vec::new();
    if !partes.is_empty() {
        blocos.push(format!("termos: {}", partes.join(", ")));
    }
    if !item.simbolos.is_empty() {
        blocos.push(format!("símbolo: {}", item.simbolos.join(", ")));
    }
    if let Some(ligacao) = &item.ligacao {
        blocos.push(ligacao.texto());
    }
    blocos.join("; ")
}

fn linha_do_editar(posicao: usize, item: &Item, detalhe: Detalhe) -> String {
    match detalhe {
        Detalhe::Minimo => format!("{posicao}. {}", item.caminho),
        Detalhe::Compacto => {
            let linhas = item
                .trechos
                .first()
                .map(|t| format!(" {}", trecho_texto(*t)))
                .unwrap_or_default();
            format!(
                "{posicao}. [{}] {}{linhas}",
                item.confianca.nome(),
                item.caminho
            )
        }
        Detalhe::Completo => {
            let linhas = if item.trechos.is_empty() {
                String::new()
            } else {
                format!(
                    " {}",
                    item.trechos
                        .iter()
                        .map(|t| trecho_texto(*t))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            format!(
                "{posicao}. [{}] {}{linhas} — {}",
                item.confianca.nome(),
                item.caminho,
                motivo(item)
            )
        }
    }
}

/// Tudo o que a resposta tem, para renderizar de novo a cada corte.
struct Conteudo {
    cabecalho: String,
    avisos: Vec<Aviso>,
    editar: Vec<Item>,
    duvidosos: Vec<String>,
    testes: Vec<Item>,
    /// Arquivos para ler como referência (só com grafo).
    referencia: Vec<Referenciado>,
    /// Projeto do cofre e como foi achado (só quando o Speckit foi consultado e existe).
    projeto: Option<(String, &'static str)>,
    /// Módulos do Speckit (só ponteiros).
    speckit: Vec<ModuloSpeckit>,
    /// Mostra os arquivos "citado no Speckit"; o corte tira primeiro.
    speckit_detalhe: DetalheSpeckit,
    /// Grupos cortados do fim por causa do tamanho, na ordem em que foram cortados.
    cortados: Vec<&'static str>,
    detalhe: Detalhe,
}

impl Conteudo {
    fn texto(&self) -> String {
        let mut saida = format!("{}\n", self.cabecalho);
        if let Some((nome, vinculo)) = &self.projeto {
            let como = if *vinculo == "graphify" {
                "vínculo .graphify"
            } else {
                "nome da pasta"
            };
            saida.push_str(&format!("Projeto: {nome} ({como})\n"));
        }
        if !self.avisos.is_empty() {
            saida.push_str("Avisos:\n");
            for aviso in &self.avisos {
                saida.push_str(&format!("- {}: {}\n", aviso.codigo, aviso.texto));
            }
        }
        if !self.editar.is_empty() {
            let cabeca = if self.editar.len() > MAIS_PROVAVEIS {
                format!(
                    "Editar ({}; os {MAIS_PROVAVEIS} primeiros são os mais prováveis):",
                    self.editar.len()
                )
            } else {
                format!("Editar ({}):", self.editar.len())
            };
            saida.push_str(&cabeca);
            saida.push('\n');
            for (i, item) in self.editar.iter().enumerate() {
                saida.push_str(&linha_do_editar(i + 1, item, self.detalhe));
                saida.push('\n');
            }
        }
        if !self.duvidosos.is_empty() {
            saida.push_str(&format!(
                "Duvidosos ({}): {}\n",
                self.duvidosos.len(),
                self.duvidosos.join(", ")
            ));
        }
        if !self.testes.is_empty() {
            saida.push_str(&format!("Teste ({}):\n", self.testes.len()));
            for item in &self.testes {
                saida.push_str(&format!(
                    "- [{}] {} — {}\n",
                    item.confianca.nome(),
                    item.caminho,
                    motivo(item)
                ));
            }
        }
        if !self.referencia.is_empty() {
            saida.push_str(&format!(
                "Ler como referência ({}):
",
                self.referencia.len()
            ));
            for item in &self.referencia {
                saida.push_str(&format!(
                    "- {} — {}
",
                    item.caminho,
                    item.ligacao.texto()
                ));
            }
        }
        if !self.speckit.is_empty() {
            saida.push_str(&format!(
                "Speckit ({}; contexto, não é lista de arquivos):\n",
                self.speckit.len()
            ));
            for modulo in &self.speckit {
                for linha in modulo.linhas(self.speckit_detalhe) {
                    saida.push_str(&linha);
                    saida.push('\n');
                }
            }
        }
        saida.trim_end().to_string()
    }

    fn estruturado(&self, terms_usados: &[String]) -> Value {
        let editar: Vec<Value> = self
            .editar
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let mut v = json!({
                    "path": item.caminho,
                    "most_probable": i < MAIS_PROVAVEIS,
                });
                if self.detalhe != Detalhe::Minimo {
                    v["confidence"] = json!(item.confianca.codigo());
                }
                let trechos: Vec<Value> = item
                    .trechos
                    .iter()
                    .take(if self.detalhe == Detalhe::Completo {
                        MAXIMO_TRECHOS
                    } else {
                        1
                    })
                    .map(|(a, b)| json!({"start": a, "end": b}))
                    .collect();
                if self.detalhe != Detalhe::Minimo {
                    v["lines"] = json!(trechos);
                }
                if self.detalhe == Detalhe::Completo {
                    v["reason"] = json!(motivo(item));
                    v["terms"] = json!(item.termos.iter().map(|(t, _)| t).collect::<Vec<_>>());
                    v["symbols"] = json!(item.simbolos);
                }
                v
            })
            .collect();
        let testes: Vec<Value> = self
            .testes
            .iter()
            .map(|item| {
                let mut v = json!({
                    "path": item.caminho,
                    "confidence": item.confianca.codigo(),
                    "terms": item.termos.iter().map(|(t, _)| t).collect::<Vec<_>>(),
                });
                if let Some(ligacao) = &item.ligacao {
                    v["graph"] = ligacao.estruturado();
                }
                v
            })
            .collect();
        let referencia: Vec<Value> = self
            .referencia
            .iter()
            .map(|item| {
                let mut v = item.ligacao.estruturado();
                v["path"] = json!(item.caminho);
                v["reason"] = json!(item.ligacao.texto());
                v
            })
            .collect();
        let avisos: Vec<Value> = self
            .avisos
            .iter()
            .map(|a| {
                let mut v = json!({"code": a.codigo, "message": a.texto});
                if !a.arquivos.is_empty() {
                    v["files"] = json!(a.arquivos);
                }
                v
            })
            .collect();
        json!({
            "repository": self.cabecalho,
            "warnings": avisos,
            "terms_used": terms_usados,
            "edit": editar,
            "doubtful": self.duvidosos,
            "tests": testes,
            "reference": referencia,
            "project": self.projeto.as_ref().map(|(nome, vinculo)| json!({"name": nome, "linked_by": vinculo})),
            "speckit": self.speckit.iter().map(ModuloSpeckit::estruturado).collect::<Vec<_>>(),
            "truncated": !self.cortados.is_empty() || self.detalhe != Detalhe::Completo,
        })
    }

    fn aviso_de_corte(&self, maximo: usize) -> String {
        let mut partes: Vec<String> = Vec::new();
        if !self.cortados.is_empty() {
            partes.push(format!("cortados do fim: {}", self.cortados.join(", ")));
        }
        match self.detalhe {
            Detalhe::Completo => {}
            Detalhe::Compacto => {
                partes.push("editar sem o motivo e só com o primeiro trecho".into())
            }
            Detalhe::Minimo => partes.push("editar só com os caminhos".into()),
        }
        format!(
            "a resposta passou de {maximo} caracteres e foi cortada pelo fim ({}); o grupo editar nunca perde arquivos. Refine com `folder`, `extensions` ou menos `limit`.",
            partes.join("; ")
        )
    }

    /// Dá o próximo passo de corte: tira o último item do grupo mais ao fim que ainda tem algo
    /// (Speckit, ler como referência, depois teste e duvidosos); só quando eles acabam reduz o detalhe do
    /// editar. Devolve falso
    /// quando não há mais o que cortar.
    fn cortar_um_passo(&mut self) -> bool {
        let registrar = |cortados: &mut Vec<&'static str>, grupo: &'static str| {
            if !cortados.contains(&grupo) {
                cortados.push(grupo);
            }
        };
        // O Speckit é o primeiro a sair (contrato): primeiro os arquivos "citado no Speckit", depois
        // as pendências e os ponteiros de cada módulo (fica só o módulo e a nota) e por fim os
        // módulos, do último para o primeiro.
        if !self.speckit.is_empty() {
            match self.speckit_detalhe {
                DetalheSpeckit::Completo => {
                    self.speckit_detalhe = DetalheSpeckit::SemCitados;
                    if self.speckit.iter().any(|m| !m.citados.is_empty()) {
                        registrar(&mut self.cortados, "citado no Speckit");
                        return true;
                    }
                }
                DetalheSpeckit::SemCitados => {}
                DetalheSpeckit::Minimo => {}
            }
            if self.speckit_detalhe == DetalheSpeckit::SemCitados {
                self.speckit_detalhe = DetalheSpeckit::Minimo;
                registrar(&mut self.cortados, "detalhes do Speckit");
                return true;
            }
        }
        if self.speckit.pop().is_some() {
            registrar(&mut self.cortados, "Speckit");
            return true;
        }
        if self.referencia.pop().is_some() {
            registrar(&mut self.cortados, "ler como referência");
            return true;
        }
        if self.testes.pop().is_some() {
            registrar(&mut self.cortados, "teste");
            return true;
        }
        if self.duvidosos.pop().is_some() {
            registrar(&mut self.cortados, "duvidosos");
            return true;
        }
        match self.detalhe {
            Detalhe::Completo => {
                self.detalhe = Detalhe::Compacto;
                true
            }
            Detalhe::Compacto => {
                self.detalhe = Detalhe::Minimo;
                true
            }
            Detalhe::Minimo => false,
        }
    }
}

fn tamanho(texto: &str) -> usize {
    texto.chars().count()
}

// ------------------------------------------------------------------ a busca

fn lista_de(valores: &[String]) -> Vec<String> {
    valores
        .iter()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect()
}

/// Aviso do grafo: `no_graph` (sem grafo) ou `stale_graph` (grafo velho); em dia, nenhum.
fn aviso_do_grafo(estado: &EstadoGrafo) -> Option<Aviso> {
    match estado {
        EstadoGrafo::Ausente(motivo) => {
            let detalhe = motivo.map(|m| format!(" ({m})")).unwrap_or_default();
            Some(Aviso::novo(
                "no_graph",
                format!(
                    "o repositório não tem grafo{detalhe}: a resposta traz editar, duvidosos e teste só por texto, sem o grupo \"ler como referência\" e sem os testes ligados no grafo. Rode o Graphify (`graphify update .` na raiz do repositório) e chame a `code_search` de novo."
                ),
            ))
        }
        EstadoGrafo::Presente { alterados, .. } if !alterados.is_empty() => {
            let mostrados: Vec<String> = alterados
                .iter()
                .take(MAXIMO_ALTERADOS_NO_AVISO)
                .cloned()
                .collect();
            let resto = alterados.len() - mostrados.len();
            let quantos = if alterados.len() == 1 {
                "1 arquivo de código mudou".to_string()
            } else {
                format!("{} arquivos de código mudaram", alterados.len())
            };
            let mais = if resto > 0 {
                format!(", +{resto}")
            } else {
                String::new()
            };
            Some(Aviso {
                codigo: "stale_graph",
                texto: format!(
                    "grafo velho: {quantos} depois dele ({}{mais}); vale só para o grupo \"ler como referência\" e para os testes ligados no grafo (o grupo editar lê o código atual). `code_graph_update` atualiza o grafo.",
                    mostrados.join(", ")
                ),
                arquivos: mostrados,
            })
        }
        EstadoGrafo::Presente { .. } => None,
    }
}

/// Item de teste achado só pelo grafo (os termos não casaram no texto dele).
fn item_so_do_grafo(ligado: &Ligado, alterados: &HashSet<&str>) -> Item {
    Item {
        caminho: ligado.caminho.clone(),
        confianca: Confianca::Media,
        ligacao: Some(Ligacao::de(ligado, alterados)),
        trechos: Vec::new(),
        termos: Vec::new(),
        termos_omitidos: 0,
        simbolos: Vec::new(),
    }
}

/// Junta os testes achados pelo texto (mesmos termos) com os ligados no grafo aos arquivos do
/// editar, até `MAXIMO_TESTES`: primeiro os que as duas fontes apontam (a confiança sobe de baixa
/// para média), depois os só do grafo (mais ligações primeiro) e por último os só do texto, na
/// ordem do ranking.
fn juntar_testes(texto: Vec<Item>, grafo: &[Ligado], alterados: &HashSet<&str>) -> Vec<Item> {
    let ligado_de: HashMap<&str, &Ligado> = grafo.iter().map(|l| (l.caminho.as_str(), l)).collect();
    let mut ambos: Vec<Item> = Vec::new();
    let mut so_texto: Vec<Item> = Vec::new();
    for mut item in texto {
        match ligado_de.get(item.caminho.as_str()) {
            Some(ligado) => {
                item.ligacao = Some(Ligacao::de(ligado, alterados));
                // Texto e grafo apontam o mesmo teste: sobe a confiança de baixa para média.
                if item.confianca == Confianca::Baixa {
                    item.confianca = Confianca::Media;
                }
                ambos.push(item);
            }
            None => so_texto.push(item),
        }
    }
    let nos_dois: HashSet<String> = ambos.iter().map(|i| i.caminho.clone()).collect();
    let so_grafo = grafo
        .iter()
        .filter(|l| !nos_dois.contains(&l.caminho))
        .map(|l| item_so_do_grafo(l, alterados));
    ambos
        .into_iter()
        .chain(so_grafo)
        .chain(so_texto)
        .take(MAXIMO_TESTES)
        .collect()
}

/// A `code_search` sem o Speckit (medições e testes do texto e do grafo): ver
/// [`buscar_com_speckit`].
pub fn buscar(
    indice: &IndiceTexto,
    cabecalho: &str,
    pedido: &Pedido,
    estado: &EstadoGrafo,
    maximo: usize,
) -> Result<Resposta, String> {
    buscar_com_speckit(
        indice,
        cabecalho,
        pedido,
        estado,
        FonteSpeckit::NaoConsultado,
        maximo,
    )
}

/// Roda a `code_search` sobre o índice. `cabecalho` é a primeira linha da resposta (o repositório
/// e como foi achado); `estado` diz o que se sabe do grafo (sem ele, só texto, com o aviso
/// `no_graph`); `fonte` diz o que se sabe do Speckit do Projeto (sem Projeto ou sem Speckit, só
/// código e grafo, com o aviso `no_speckit`); `maximo` é o tamanho máximo da resposta em
/// caracteres (padrão [`MAXIMO_CARACTERES`]).
///
/// Erro só para pedido vazio. Resultado vazio e avisos nunca são erro.
pub fn buscar_com_speckit(
    indice: &IndiceTexto,
    cabecalho: &str,
    pedido: &Pedido,
    estado: &EstadoGrafo,
    fonte: FonteSpeckit,
    maximo: usize,
) -> Result<Resposta, String> {
    let texto_pedido = pedido.pedido.trim();
    if texto_pedido.is_empty() {
        return Err(
            "informe `request`: o pedido em linguagem natural (o texto do ticket ou da demanda)"
                .into(),
        );
    }
    let mut avisos: Vec<Aviso> = Vec::new();
    avisos.extend(aviso_do_grafo(estado));

    let termos_da_ia: Vec<String> = lista_de(&pedido.termos)
        .into_iter()
        .take(MAXIMO_TERMOS)
        .collect();
    if termos_da_ia.is_empty() {
        avisos.push(Aviso::novo(
            "no_terms",
            "sem `terms`, a busca usou só o pedido (acerta menos). Envie termos e nomes prováveis em português e em inglês, e identificadores (ex.: `capacity`, `groupBy`).".into(),
        ));
    }

    let limite = match pedido.limite {
        None => LIMITE_PADRAO,
        Some(n) if n as usize > LIMITE_MAXIMO => {
            avisos.push(Aviso::novo(
                "limit_capped",
                format!("`limit` {n} reduzido para {LIMITE_MAXIMO} (máximo)."),
            ));
            LIMITE_MAXIMO
        }
        Some(n) => (n as usize).max(1),
    };

    // Monorepo (AIE-224): sem `folder`, um `path` dentro de um subprojeto limita a busca a ele.
    let mut pasta_efetiva = pedido.pasta.clone().filter(|p| !p.trim().is_empty());
    if pasta_efetiva.is_none() {
        if let Some(sub) = pedido
            .subprojeto
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            avisos.push(Aviso::novo(
                "subproject_scope",
                format!(
                    "busca limitada ao subprojeto `{sub}` (o `path` aponta para dentro dele). Para outra pasta use `folder`; para o repositório inteiro passe a raiz dele em `path`."
                ),
            ));
            pasta_efetiva = Some(sub.to_string());
        }
    }

    let consulta = termos_da_consulta(texto_pedido, &termos_da_ia);
    let consulta_conjunto: HashSet<&str> = consulta.iter().map(String::as_str).collect();
    let pesos: HashMap<&str, f64> = consulta
        .iter()
        .map(|t| (t.as_str(), indice.idf(t)))
        .collect();

    let filtro = |grupo: Grupo| Filtro {
        pasta: pasta_efetiva.clone(),
        extensoes: lista_de(&pedido.extensoes),
        grupo,
    };
    let raiz = indice.raiz();

    // Editar: o ranking do código (sem testes); os de um termo só vão para duvidosos.
    let ranking = indice.ranquear(&consulta, &filtro(Grupo::Codigo), CANDIDATOS_DO_RANKING);
    let mut editar: Vec<Item> = Vec::new();
    let mut duvidosos: Vec<String> = Vec::new();
    for candidato in &ranking {
        if termos_distintos(candidato) < 2 {
            if duvidosos.len() < MAXIMO_DUVIDOSOS {
                duvidosos.push(candidato.caminho.clone());
            }
        } else if editar.len() < limite {
            editar.push(item_de(candidato, raiz, &consulta_conjunto, &pesos, true));
        }
        if editar.len() >= limite && duvidosos.len() >= MAXIMO_DUVIDOSOS {
            break;
        }
    }

    // Teste: os mesmos termos, só arquivos de teste; com grafo, mais os testes ligados a ele aos
    // arquivos do editar. Ler como referência: os mais ligados aos primeiros do editar (só
    // código, fora do editar). Os dois só existem com grafo.
    let mut referencia: Vec<Referenciado> = Vec::new();
    let testes: Vec<Item> = match estado {
        EstadoGrafo::Ausente(_) => indice
            .ranquear(&consulta, &filtro(Grupo::Testes), MAXIMO_TESTES)
            .iter()
            .map(|c| item_de(c, raiz, &consulta_conjunto, &pesos, false))
            .collect(),
        EstadoGrafo::Presente { grafo, alterados } => {
            let do_texto: Vec<Item> = indice
                .ranquear(&consulta, &filtro(Grupo::Testes), TESTES_POR_FONTE)
                .iter()
                .map(|c| item_de(c, raiz, &consulta_conjunto, &pesos, false))
                .collect();
            let alterados: HashSet<&str> = alterados.iter().map(String::as_str).collect();
            let filtro_geral = filtro(Grupo::Todos);
            let aceita =
                |caminho: &str| indice.contem(caminho) && filtro_geral.aceita_caminho(caminho);
            let do_editar: Vec<&str> = editar.iter().map(|i| i.caminho.as_str()).collect();
            let excluir: HashSet<&str> = do_editar.iter().copied().collect();
            let partidas = &do_editar[..do_editar.len().min(PARTIDAS_DA_REFERENCIA)];
            referencia = mais_ligados(grafo, partidas, &excluir, false, &aceita, MAXIMO_REFERENCIA)
                .into_iter()
                .map(|ligado| Referenciado {
                    ligacao: Ligacao::de(&ligado, &alterados),
                    caminho: ligado.caminho,
                })
                .collect();
            let ligados = mais_ligados(
                grafo,
                &do_editar,
                &HashSet::new(),
                true,
                &aceita,
                TESTES_POR_FONTE,
            );
            juntar_testes(do_texto, &ligados, &alterados)
        }
    };

    if editar.is_empty() && duvidosos.is_empty() && testes.is_empty() {
        avisos.push(Aviso::novo(
            "no_match",
            dicas_sem_resultado(raiz, pedido, pasta_efetiva.as_deref(), &consulta),
        ));
    }

    // Speckit: o Projeto do cofre e até 3 módulos como contexto (nunca ranking de arquivos).
    let mut projeto = None;
    let mut modulos_speckit: Vec<ModuloSpeckit> = Vec::new();
    match fonte {
        FonteSpeckit::NaoConsultado => {}
        FonteSpeckit::Consultado(Abertura::Sem { motivo, arquivos }) => {
            avisos.push(Aviso {
                codigo: "no_speckit",
                texto: motivo.clone(),
                arquivos: arquivos.clone(),
            });
        }
        FonteSpeckit::Consultado(Abertura::Aberta { speckit, vinculo }) => {
            projeto = Some((speckit.projeto().to_string(), *vinculo));
            let caminhos: Vec<String> = editar.iter().map(|i| i.caminho.clone()).collect();
            modulos_speckit = speckit.consultar(&EntradaConsulta {
                consulta: &consulta,
                editar: &caminhos,
                codigo: indice,
            });
            if let Some((texto, arquivos)) = speckit::aviso_de_speckit_velho(&modulos_speckit) {
                avisos.push(Aviso {
                    codigo: "stale_speckit",
                    texto,
                    arquivos,
                });
            }
        }
    }

    let mut conteudo = Conteudo {
        cabecalho: cabecalho.to_string(),
        avisos,
        editar,
        duvidosos,
        testes,
        referencia,
        projeto,
        speckit: modulos_speckit,
        speckit_detalhe: DetalheSpeckit::Completo,
        cortados: Vec::new(),
        detalhe: Detalhe::Completo,
    };
    let mut texto = conteudo.texto();
    if tamanho(&texto) > maximo {
        conteudo
            .avisos
            .push(Aviso::novo("truncated", String::new()));
        let posicao = conteudo.avisos.len() - 1;
        loop {
            conteudo.avisos[posicao].texto = conteudo.aviso_de_corte(maximo);
            texto = conteudo.texto();
            if tamanho(&texto) <= maximo || !conteudo.cortar_um_passo() {
                break;
            }
        }
    }
    let estruturado = conteudo.estruturado(&consulta);
    Ok(Resposta { texto, estruturado })
}

fn dicas_sem_resultado(
    raiz: &Path,
    pedido: &Pedido,
    pasta: Option<&str>,
    consulta: &[String],
) -> String {
    let mut dicas: Vec<String> = Vec::new();
    if consulta.is_empty() {
        dicas.push("o pedido só tem palavras sem valor de busca: envie `terms` com nomes e termos do código".into());
    } else {
        dicas.push(
            "nada casou: envie mais `terms` (português e inglês, nomes de função ou de componente)"
                .into(),
        );
    }
    if let Some(pasta) = pasta.map(str::trim).filter(|p| !p.is_empty()) {
        if !raiz.join(pasta).is_dir() {
            dicas.push(format!("a pasta `{pasta}` não existe no repositório"));
        } else if pedido.pasta.as_deref().is_none_or(|p| p.trim().is_empty()) {
            dicas.push(format!(
                "a busca ficou no subprojeto `{pasta}`: passe a raiz do repositório em `path` para buscar fora dele"
            ));
        } else {
            dicas.push(format!("tente sem `folder` (`{pasta}`)"));
        }
    }
    let extensoes = lista_de(&pedido.extensoes);
    if !extensoes.is_empty() {
        let fora: Vec<&String> = extensoes
            .iter()
            .filter(|e| {
                let e = e.trim_start_matches('.').to_ascii_lowercase();
                !EXTENSOES_TEXTO.contains(&e.as_str())
            })
            .collect();
        if fora.is_empty() {
            dicas.push("tente sem `extensions`".into());
        } else {
            dicas.push(format!(
                "só são indexados arquivos {}",
                EXTENSOES_TEXTO
                    .iter()
                    .map(|e| format!(".{e}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
        }
    }
    dicas.join("; ") + "."
}

#[cfg(test)]
mod testes {
    use super::*;
    use tempfile::TempDir;

    fn escrever(raiz: &Path, rel: &str, texto: &str) {
        let caminho = raiz.join(rel);
        fs::create_dir_all(caminho.parent().unwrap()).unwrap();
        fs::write(caminho, texto).unwrap();
    }

    fn pedido(texto: &str, termos: &[&str]) -> Pedido {
        Pedido {
            pedido: texto.into(),
            termos: termos.iter().map(|t| t.to_string()).collect(),
            ..Pedido::default()
        }
    }

    fn montar(arquivos: &[(&str, &str)]) -> (TempDir, IndiceTexto) {
        let dir = TempDir::new().unwrap();
        for (rel, texto) in arquivos {
            escrever(dir.path(), rel, texto);
        }
        let (indice, _) = IndiceTexto::construir(dir.path());
        (dir, indice)
    }

    fn base() -> (TempDir, IndiceTexto) {
        montar(&[
            (
                "ui/src/casca/BarraModulos.tsx",
                "import x from 'y';\n\nexport function BarraModulos() {\n  const ordem = ordemModulos();\n  return icones;\n}\n\nconst z = 1;\n\nfunction outra() {}\n\n// ordem dos icones\nconst a = ordem;\n",
            ),
            (
                "ui/src/casca/ordemModulos.ts",
                "export function ordemModulos(lista) {\n  return ordenar(lista);\n}\n",
            ),
            (
                "ui/src/casca/ordemModulos.test.ts",
                "test('ordemModulos', () => ordemModulos([]));\n",
            ),
            (
                "crates/core/src/config.rs",
                "pub struct Config {\n    pub ordem_modulos: Vec<String>,\n    porta: u16,\n}\n",
            ),
            (
                "ui/src/telas/Kanban.tsx",
                "function Kanban() { return coluna; }\n",
            ),
            ("ui/src/estilos/casca.css", ".barra { color: red }\n"),
        ])
    }

    fn rodar(indice: &IndiceTexto, p: &Pedido) -> Resposta {
        buscar(
            indice,
            "Repositório: teste",
            p,
            &EstadoGrafo::Ausente(None),
            MAXIMO_CARACTERES,
        )
        .unwrap()
    }

    /// Códigos dos avisos, sem o `no_graph` (os testes de texto rodam sem grafo de propósito).
    fn avisos(r: &Resposta) -> Vec<String> {
        avisos_todos(r)
            .into_iter()
            .filter(|a| a != "no_graph")
            .collect()
    }

    fn avisos_todos(r: &Resposta) -> Vec<String> {
        r.estruturado["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["code"].as_str().unwrap().to_string())
            .collect()
    }

    fn caminhos(r: &Resposta, grupo: &str) -> Vec<String> {
        r.estruturado[grupo]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| {
                a.as_str()
                    .or_else(|| a["path"].as_str())
                    .unwrap()
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn pedido_vazio_e_erro() {
        let (_d, indice) = base();
        for vazio in ["", "   ", "\n"] {
            let erro = buscar(
                &indice,
                "x",
                &pedido(vazio, &["ordem"]),
                &EstadoGrafo::Ausente(None),
                MAXIMO_CARACTERES,
            )
            .unwrap_err();
            assert!(erro.contains("request"), "{erro}");
        }
    }

    #[test]
    fn sem_terms_responde_com_a_dica_e_com_terms_nao() {
        let (_d, indice) = base();
        let sem = rodar(&indice, &pedido("ordem dos modulos da barra", &[]));
        assert!(avisos(&sem).contains(&"no_terms".to_string()));
        assert!(sem.texto.contains("no_terms"), "{}", sem.texto);
        assert!(sem.texto.contains("português e em inglês"), "{}", sem.texto);
        assert!(!caminhos(&sem, "edit").is_empty());
        let com = rodar(
            &indice,
            &pedido("ordem dos modulos da barra", &["ordemModulos"]),
        );
        assert!(!avisos(&com).contains(&"no_terms".to_string()));
    }

    #[test]
    fn terms_em_branco_contam_como_sem_terms_e_so_os_12_primeiros_valem() {
        let (_d, indice) = base();
        let r = rodar(&indice, &pedido("ordem modulos", &["", "  "]));
        assert!(avisos(&r).contains(&"no_terms".to_string()));
        let muitos: Vec<String> = (0..20).map(|i| format!("termo{i}")).collect();
        let p = Pedido {
            pedido: "ordem".into(),
            termos: muitos,
            ..Pedido::default()
        };
        let r = rodar(&indice, &p);
        let usados = r.estruturado["terms_used"].as_array().unwrap().len();
        assert_eq!(usados, 1 + MAXIMO_TERMOS);
    }

    #[test]
    fn limit_padrao_12_e_acima_de_30_vira_30_com_aviso() {
        let arquivos: Vec<(String, String)> = (0..40)
            .map(|i| {
                (
                    format!("src/modulo{i}.ts"),
                    format!("export const alfa{i} = ordem + modulos;\n"),
                )
            })
            .collect();
        let refs: Vec<(&str, &str)> = arquivos
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let (_d, indice) = montar(&refs);
        let mut p = pedido("ordem modulos", &["ordem", "modulos"]);
        let padrao = rodar(&indice, &p);
        assert_eq!(caminhos(&padrao, "edit").len(), LIMITE_PADRAO);
        assert!(!avisos(&padrao).contains(&"limit_capped".to_string()));
        p.limite = Some(100);
        let alto = rodar(&indice, &p);
        assert_eq!(caminhos(&alto, "edit").len(), LIMITE_MAXIMO);
        assert!(avisos(&alto).contains(&"limit_capped".to_string()));
        assert!(alto.texto.contains("reduzido para 30"), "{}", alto.texto);
        p.limite = Some(30);
        assert!(!avisos(&rodar(&indice, &p)).contains(&"limit_capped".to_string()));
        p.limite = Some(3);
        assert_eq!(caminhos(&rodar(&indice, &p), "edit").len(), 3);
        p.limite = Some(0);
        assert_eq!(caminhos(&rodar(&indice, &p), "edit").len(), 1);
    }

    #[test]
    fn os_oito_primeiros_sao_os_mais_provaveis() {
        let arquivos: Vec<(String, String)> = (0..12)
            .map(|i| {
                (
                    format!("src/modulo{i}.ts"),
                    "export const a = ordem + modulos;\n".to_string(),
                )
            })
            .collect();
        let refs: Vec<(&str, &str)> = arquivos
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let (_d, indice) = montar(&refs);
        let r = rodar(&indice, &pedido("ordem modulos", &["ordem"]));
        assert!(
            r.texto
                .contains("Editar (12; os 8 primeiros são os mais prováveis):"),
            "{}",
            r.texto
        );
        let edit = r.estruturado["edit"].as_array().unwrap();
        let provaveis = edit
            .iter()
            .filter(|e| e["most_probable"] == json!(true))
            .count();
        assert_eq!(provaveis, 8);
    }

    #[test]
    fn confianca_alta_media_e_baixa_vai_para_duvidosos() {
        let (_d, indice) = base();
        let r = rodar(&indice, &pedido("ordem modulos barra", &[]));
        let edit = r.estruturado["edit"].as_array().unwrap();
        let de = |caminho: &str| -> &str {
            edit.iter()
                .find(|e| e["path"] == json!(caminho))
                .map(|e| e["confidence"].as_str().unwrap())
                .unwrap_or("fora")
        };
        // Nome do arquivo e símbolo casam, com vários termos.
        assert_eq!(de("ui/src/casca/BarraModulos.tsx"), "high");
        // Vários termos só no conteúdo (nem o nome nem o símbolo casam).
        assert_eq!(de("crates/core/src/config.rs"), "medium");
        // Um termo só (`barra`, no css): duvidoso, fora do editar.
        assert_eq!(de("ui/src/estilos/casca.css"), "fora");
        assert!(caminhos(&r, "doubtful").contains(&"ui/src/estilos/casca.css".to_string()));
        assert!(r.texto.contains("Duvidosos ("), "{}", r.texto);
        assert!(r.texto.contains("ui/src/estilos/casca.css"), "{}", r.texto);
        // Testes ficam fora do editar e entram no grupo teste.
        assert!(!caminhos(&r, "edit").iter().any(|c| c.contains(".test.")));
        assert_eq!(caminhos(&r, "tests"), ["ui/src/casca/ordemModulos.test.ts"]);
        assert!(r.texto.contains("Teste (1):"), "{}", r.texto);
    }

    #[test]
    fn duvidosos_ficam_em_ate_dez() {
        let arquivos: Vec<(String, String)> = (0..15)
            .map(|i| (format!("src/u{i}.ts"), "const raro = 1;\n".to_string()))
            .collect();
        let refs: Vec<(&str, &str)> = arquivos
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let (_d, indice) = montar(&refs);
        let r = rodar(&indice, &pedido("raro", &["raro"]));
        assert!(caminhos(&r, "edit").is_empty());
        assert_eq!(caminhos(&r, "doubtful").len(), MAXIMO_DUVIDOSOS);
        assert!(r.texto.contains("Duvidosos (10):"), "{}", r.texto);
        assert!(!avisos(&r).contains(&"no_match".to_string()));
    }

    #[test]
    fn trechos_de_linhas_ate_tres_com_os_numeros_certos() {
        let mut texto = String::new();
        // Quatro blocos separados por mais de 3 linhas vazias; o primeiro só tem um termo.
        for bloco in 0..4 {
            for _ in 0..10 {
                texto.push_str("// nada\n");
            }
            if bloco == 0 {
                texto.push_str("let ordem = 1;\n");
            } else {
                texto.push_str("let ordem = modulos;\n");
                texto.push_str("let icones = ordem;\n");
            }
        }
        let (_d, indice) = montar(&[("src/lista.ts", &texto)]);
        let r = rodar(&indice, &pedido("ordem modulos icones", &[]));
        let edit = r.estruturado["edit"].as_array().unwrap();
        assert_eq!(edit.len(), 1);
        let linhas = edit[0]["lines"].as_array().unwrap();
        assert_eq!(linhas.len(), 3, "{}", r.texto);
        // O bloco com um termo só (linha 11) perde para os de dois termos.
        let inicios: Vec<u64> = linhas
            .iter()
            .map(|l| l["start"].as_u64().unwrap())
            .collect();
        assert!(!inicios.contains(&11), "{inicios:?}");
        assert!(inicios.windows(2).all(|p| p[0] < p[1]), "{inicios:?}");
        assert!(r.texto.contains("L22-23"), "{}", r.texto);
    }

    #[test]
    fn filtros_de_pasta_e_extensao_valem_para_todos_os_grupos() {
        let (_d, indice) = base();
        let mut p = pedido("ordem modulos", &["ordemModulos"]);
        p.pasta = Some("ui/src/casca".into());
        let r = rodar(&indice, &p);
        assert!(caminhos(&r, "edit")
            .iter()
            .all(|c| c.starts_with("ui/src/casca/")));
        assert!(!caminhos(&r, "edit").iter().any(|c| c.contains("config.rs")));
        p.pasta = None;
        p.extensoes = vec![".rs".into()];
        let r = rodar(&indice, &p);
        assert_eq!(caminhos(&r, "edit"), ["crates/core/src/config.rs"]);
        assert!(caminhos(&r, "tests").is_empty());
        p.extensoes = vec![".ts".into()];
        p.pasta = Some("./ui/src/casca/".into());
        let r = rodar(&indice, &p);
        assert_eq!(caminhos(&r, "tests"), ["ui/src/casca/ordemModulos.test.ts"]);
    }

    #[test]
    fn nada_casou_nao_e_erro_e_traz_dicas() {
        let (_d, indice) = base();
        let r = rodar(&indice, &pedido("zzxxyy qqwwee", &["nadaaqui"]));
        assert_eq!(avisos(&r), ["no_match"]);
        assert!(caminhos(&r, "edit").is_empty());
        assert!(r.texto.contains("no_match"), "{}", r.texto);
        assert!(r.texto.contains("mais `terms`"), "{}", r.texto);
        let mut p = pedido("ordem", &["ordem"]);
        p.pasta = Some("pasta/que/nao/existe".into());
        let r = rodar(&indice, &p);
        assert_eq!(avisos(&r), ["no_match"]);
        assert!(r.texto.contains("não existe no repositório"), "{}", r.texto);
        p.pasta = None;
        p.extensoes = vec![".md".into()];
        let r = rodar(&indice, &p);
        assert!(r.texto.contains("só são indexados"), "{}", r.texto);
        // Pedido só com palavras vazias.
        let r = rodar(&indice, &pedido("de a o", &[]));
        assert!(avisos(&r).contains(&"no_match".to_string()));
        assert!(r.texto.contains("palavras sem valor"), "{}", r.texto);
    }

    fn muitos_arquivos(quantos: usize) -> (TempDir, IndiceTexto) {
        muitos_arquivos_mais(quantos, &[])
    }

    /// Como `muitos_arquivos`, com arquivos extras (sem relação com a consulta).
    fn muitos_arquivos_mais(quantos: usize, extras: &[String]) -> (TempDir, IndiceTexto) {
        let mut arquivos: Vec<(String, String)> = Vec::new();
        for extra in extras {
            arquivos.push((
                extra.clone(),
                "export const nada = 1;
"
                .to_string(),
            ));
        }
        for i in 0..quantos {
            let mut conteudo = String::new();
            // Três blocos distantes, cada um com vários termos, para gerar 3 trechos.
            for _ in 0..3 {
                for _ in 0..8 {
                    conteudo.push_str("// enchimento\n");
                }
                conteudo.push_str("export const ordem = modulos + icones + barra;\n");
            }
            arquivos.push((
                format!("src/pasta_com_nome_bem_comprido_numero_{i}/ordem_modulos_barra_{i}.ts"),
                conteudo,
            ));
        }
        for i in 0..8 {
            arquivos.push((
                format!("src/testes_de_ordem/ordem_modulos_{i}.test.ts"),
                "test('ordem modulos icones barra', () => {});\n".into(),
            ));
        }
        for i in 0..14 {
            arquivos.push((
                format!("src/solto_{i}.ts"),
                "const barra = 1;\n".to_string(),
            ));
        }
        let refs: Vec<(&str, &str)> = arquivos
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        montar(&refs)
    }

    #[test]
    fn corta_em_6000_caracteres_pelo_fim_sem_perder_arquivos_do_editar() {
        let (_d, indice) = muitos_arquivos(40);
        let mut p = pedido(
            "ordem modulos icones barra",
            &["ordem", "modulos", "icones", "barra"],
        );
        p.limite = Some(30);
        let r = rodar(&indice, &p);
        assert!(
            tamanho(&r.texto) <= MAXIMO_CARACTERES,
            "{}",
            tamanho(&r.texto)
        );
        assert!(avisos(&r).contains(&"truncated".to_string()), "{}", r.texto);
        assert_eq!(
            caminhos(&r, "edit").len(),
            30,
            "o editar nunca perde arquivos"
        );
        assert!(
            r.texto.contains("Editar (30; os 8 primeiros"),
            "{}",
            r.texto
        );
        assert_eq!(r.estruturado["truncated"], json!(true));
        // O corte vai do fim para o começo: teste primeiro, duvidosos só depois.
        let testes = caminhos(&r, "tests").len();
        let duvidosos = caminhos(&r, "doubtful").len();
        assert!(testes < MAXIMO_TESTES, "teste cortado: {testes}");
        if duvidosos < MAXIMO_DUVIDOSOS {
            assert_eq!(testes, 0);
        }
        // O que foi cortado do texto também saiu do estruturado.
        assert_eq!(r.texto.contains("Teste ("), testes > 0, "{}", r.texto);
        let aviso = r.estruturado["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["code"] == json!("truncated"))
            .unwrap()["message"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(aviso.contains("teste"), "{aviso}");
        assert!(aviso.contains("6000"), "{aviso}");
    }

    #[test]
    fn a_ordem_do_corte_e_teste_depois_duvidosos_e_so_por_ultimo_o_detalhe_do_editar() {
        let (_d, indice) = muitos_arquivos(12);
        let p = pedido("ordem modulos icones barra", &["ordem", "modulos"]);
        let completo = rodar(&indice, &p);
        assert!(!avisos(&completo).contains(&"truncated".to_string()));
        assert!(completo.texto.contains("Teste (6):"), "{}", completo.texto);
        assert!(
            completo.texto.contains("Duvidosos (10):"),
            "{}",
            completo.texto
        );
        let inicial = tamanho(&completo.texto);
        let mut vistos = Vec::new();
        let mut maximo = inicial;
        while maximo > 600 {
            maximo -= 40;
            let r = buscar(
                &indice,
                "Repositório: teste",
                &p,
                &EstadoGrafo::Ausente(None),
                maximo,
            )
            .unwrap();
            let testes = caminhos(&r, "tests").len();
            let duvidosos = caminhos(&r, "doubtful").len();
            let sem_motivo = !r.texto.contains("termos:");
            assert_eq!(caminhos(&r, "edit").len(), 12, "máximo {maximo}");
            // Duvidosos só perdem itens depois de o teste acabar; o editar só perde detalhe
            // depois de os dois acabarem.
            if duvidosos < MAXIMO_DUVIDOSOS {
                assert_eq!(testes, 0, "máximo {maximo}");
            }
            if sem_motivo {
                assert_eq!((testes, duvidosos), (0, 0), "máximo {maximo}");
            }
            vistos.push((testes > 0, duvidosos > 0, !sem_motivo));
        }
        // Os três estágios aparecem na ordem esperada: com teste, sem teste e com duvidosos,
        // sem os dois e com o motivo, e por fim o editar sem o motivo.
        assert!(vistos.contains(&(true, true, true)));
        assert!(vistos.contains(&(false, true, true)));
        assert!(vistos.contains(&(false, false, true)));
        assert!(vistos.contains(&(false, false, false)));
    }

    #[test]
    fn estruturado_traz_o_mesmo_conteudo_do_texto() {
        let (_d, indice) = base();
        let r = rodar(&indice, &pedido("ordem modulos barra", &["ordemModulos"]));
        let e = &r.estruturado;
        assert_eq!(e["repository"], json!("Repositório: teste"));
        for chave in [
            "warnings",
            "terms_used",
            "edit",
            "doubtful",
            "tests",
            "reference",
            "speckit",
        ] {
            assert!(e[chave].is_array(), "{chave}");
        }
        let primeiro = &e["edit"][0];
        assert!(primeiro["path"].is_string());
        assert!(primeiro["reason"].as_str().unwrap().starts_with("termos:"));
        assert!(primeiro["lines"].as_array().is_some_and(|l| !l.is_empty()));
        assert_eq!(e["truncated"], json!(false));
        for caminho in caminhos(&r, "edit") {
            assert!(r.texto.contains(&caminho), "{caminho}");
        }
        assert!(r.texto.starts_with("Repositório: teste\n"));
    }

    #[test]
    fn motivo_mostra_o_nome_do_arquivo_e_o_simbolo() {
        let (_d, indice) = base();
        let r = rodar(&indice, &pedido("ordem modulos", &[]));
        let linha = r
            .texto
            .lines()
            .find(|l| l.contains("ui/src/casca/ordemModulos.ts"))
            .unwrap();
        assert!(linha.contains("ordem (no nome)"), "{linha}");
        assert!(linha.contains("símbolo: ordemModulos"), "{linha}");
    }

    // ---------------------------------------------------------------- grafo (AIE-219)

    /// Grafo de arquivos: um nó por caminho (id = caminho) e as arestas `(origem, destino,
    /// relação)`.
    fn grafo_de(arquivos: &[&str], arestas: &[(&str, &str, &str)]) -> Grafo {
        let nos: Vec<Value> = arquivos
            .iter()
            .map(|a| json!({"id": a, "label": format!("{a}()"), "source_file": a, "file_type": "code"}))
            .chain([
                json!({"id": "ref_react", "label": "react", "source_file": "package.json", "file_type": "concept"}),
                json!({"id": "esp", "label": "x()", "source_file": ".specify/x.rs", "file_type": "code"}),
            ])
            .collect();
        let links: Vec<Value> = arestas
            .iter()
            .map(|(o, d, r)| json!({"source": o, "target": d, "relation": r}))
            .collect();
        Grafo::de_json(&json!({"nodes": nos, "links": links}).to_string()).unwrap()
    }

    fn arquivos_com_grafo() -> (TempDir, IndiceTexto) {
        let (dir, _) = base();
        for (rel, texto) in [
            (
                "ui/src/casca/Casca.tsx",
                "export function Casca() { return <Layout />; }\n",
            ),
            ("ui/src/api.ts", "export const api = {};\n"),
            (
                "crates/core/src/servico.rs",
                "pub fn servico() { /* usa config */ }\n",
            ),
            (
                "ui/src/casca/Casca.test.tsx",
                "test('casca', () => { expect(1).toBe(1); });\n",
            ),
            (
                "ui/src/casca/semTermo.test.ts",
                "test('sem relacao com o pedido', () => {});\n",
            ),
        ] {
            escrever(dir.path(), rel, texto);
        }
        let (indice, _) = IndiceTexto::construir(dir.path());
        (dir, indice)
    }

    const ARQUIVOS_DO_GRAFO: &[&str] = &[
        "ui/src/casca/BarraModulos.tsx",
        "ui/src/casca/ordemModulos.ts",
        "ui/src/casca/ordemModulos.test.ts",
        "ui/src/casca/Casca.tsx",
        "ui/src/casca/Casca.test.tsx",
        "ui/src/casca/semTermo.test.ts",
        "ui/src/api.ts",
        "crates/core/src/config.rs",
        "crates/core/src/servico.rs",
        "ui/src/estilos/casca.css",
        "ui/src/telas/Kanban.tsx",
        "ui/src/apagado.ts",
    ];

    fn arestas_do_grafo() -> Vec<(&'static str, &'static str, &'static str)> {
        vec![
            // Casca.tsx: 3 ligações com a barra; api.ts: 1; servico.rs: 2 com config.rs.
            (
                "ui/src/casca/Casca.tsx",
                "ui/src/casca/BarraModulos.tsx",
                "calls",
            ),
            (
                "ui/src/casca/Casca.tsx",
                "ui/src/casca/BarraModulos.tsx",
                "calls",
            ),
            (
                "ui/src/casca/BarraModulos.tsx",
                "ui/src/casca/Casca.tsx",
                "references",
            ),
            (
                "ui/src/api.ts",
                "ui/src/casca/BarraModulos.tsx",
                "imports_from",
            ),
            (
                "crates/core/src/servico.rs",
                "crates/core/src/config.rs",
                "calls",
            ),
            (
                "crates/core/src/servico.rs",
                "crates/core/src/config.rs",
                "references",
            ),
            // Estrutural, ruído e arquivo que não existe mais: não contam.
            (
                "ui/src/casca/BarraModulos.tsx",
                "ui/src/telas/Kanban.tsx",
                "contains",
            ),
            ("ui/src/casca/BarraModulos.tsx", "ref_react", "imports"),
            ("ui/src/casca/BarraModulos.tsx", "esp", "calls"),
            (
                "ui/src/apagado.ts",
                "ui/src/casca/BarraModulos.tsx",
                "calls",
            ),
            // Testes ligados ao código do editar.
            (
                "ui/src/casca/ordemModulos.test.ts",
                "ui/src/casca/ordemModulos.ts",
                "calls",
            ),
            (
                "ui/src/casca/Casca.test.tsx",
                "ui/src/casca/BarraModulos.tsx",
                "calls",
            ),
            (
                "ui/src/casca/semTermo.test.ts",
                "crates/core/src/config.rs",
                "calls",
            ),
        ]
    }

    fn grafo_pronto() -> Grafo {
        grafo_de(ARQUIVOS_DO_GRAFO, &arestas_do_grafo())
    }

    fn rodar_com(indice: &IndiceTexto, p: &Pedido, estado: &EstadoGrafo) -> Resposta {
        buscar(indice, "Repositório: teste", p, estado, MAXIMO_CARACTERES).unwrap()
    }

    fn pedido_da_barra() -> Pedido {
        pedido("ordem modulos barra", &["ordemModulos", "config"])
    }

    fn posicao_no_editar(r: &Resposta, caminho: &str) -> usize {
        caminhos(r, "edit")
            .iter()
            .position(|c| c == caminho)
            .unwrap_or_else(|| panic!("{caminho} fora do editar: {}", r.texto))
            + 1
    }

    #[test]
    fn com_grafo_em_dia_o_grupo_referencia_vem_ordenado_pelas_ligacoes() {
        let (_d, indice) = arquivos_com_grafo();
        let grafo = grafo_pronto();
        let estado = EstadoGrafo::Presente {
            grafo: &grafo,
            alterados: &[],
        };
        let r = rodar_com(&indice, &pedido_da_barra(), &estado);
        assert!(avisos_todos(&r).is_empty(), "{:?}", avisos_todos(&r));
        let referencia = caminhos(&r, "reference");
        // Casca.tsx (3 ligações com a barra) vem antes de servico.rs (2 com config.rs) e de
        // api.ts (1); `Kanban.tsx` (contains), `react`, `.specify/` e o arquivo que não existe no
        // índice ficam de fora, e nada do editar nem teste repete na referência.
        assert_eq!(
            referencia,
            [
                "ui/src/casca/Casca.tsx",
                "crates/core/src/servico.rs",
                "ui/src/api.ts"
            ],
            "{}",
            r.texto
        );
        assert!(r.texto.contains("Ler como referência (3):"), "{}", r.texto);
        let barra = posicao_no_editar(&r, "ui/src/casca/BarraModulos.tsx");
        let linha = r
            .texto
            .lines()
            .find(|l| l.starts_with("- ui/src/casca/Casca.tsx"))
            .unwrap();
        assert!(
            linha.contains(&format!(
                "liga ao {barra}º do editar (calls 2, references 1)"
            )),
            "{linha}"
        );
        let primeiro = &r.estruturado["reference"][0];
        assert_eq!(primeiro["links"], json!(3));
        assert_eq!(primeiro["linked_to"], json!(barra));
        assert_eq!(primeiro["relations"][0]["relation"], json!("calls"));
        assert_eq!(primeiro["changed_after_graph"], json!(false));
        // Ordem das seções: editar, duvidosos, teste, ler como referência.
        let pos = |t: &str| {
            r.texto
                .find(t)
                .unwrap_or_else(|| panic!("{t}: {}", r.texto))
        };
        assert!(pos("Editar (") < pos("Teste ("));
        assert!(pos("Teste (") < pos("Ler como referência ("));
        for c in &referencia {
            assert!(!caminhos(&r, "edit").contains(c));
            assert!(!c.contains(".test."), "{c}");
        }
    }

    #[test]
    fn referencia_parte_so_dos_cinco_primeiros_do_editar_e_respeita_o_limite_de_oito() {
        // 12 arquivos no editar; só os 5 primeiros servem de partida. Cada um dos 12 tem 10
        // vizinhos próprios no grafo; só os 8 mais ligados aos 5 primeiros entram.
        let mut arquivos: Vec<(String, String)> = Vec::new();
        for i in 0..12 {
            arquivos.push((
                format!("src/modulo{i:02}.ts"),
                format!("export const a{i} = ordem + modulos + icones;\n"),
            ));
        }
        for i in 0..12 {
            arquivos.push((
                format!("src/viz{i:02}.ts"),
                format!("export const v{i} = 1;\n"),
            ));
        }
        let refs: Vec<(&str, &str)> = arquivos
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let (_d, indice) = montar(&refs);
        let p = pedido("ordem modulos icones", &["ordem", "modulos", "icones"]);
        let sem_grafo = rodar(&indice, &p);
        let editar = caminhos(&sem_grafo, "edit");
        assert_eq!(editar.len(), 12);
        let nomes: Vec<String> = arquivos.iter().map(|(a, _)| a.clone()).collect();
        let nomes: Vec<&str> = nomes.iter().map(String::as_str).collect();
        let mut arestas: Vec<(&str, &str, &str)> = Vec::new();
        // Os 12 vizinhos ligam ao 1º do editar (i + 1 ligações para o viz i); um vizinho extra
        // liga só ao 6º do editar (fora das partidas) com muitas ligações.
        for i in 0..12 {
            for _ in 0..=i {
                arestas.push((nomes[12 + i], editar[0].as_str(), "calls"));
            }
        }
        for _ in 0..50 {
            arestas.push((nomes[12], editar[5].as_str(), "calls"));
        }
        let grafo = grafo_de(&nomes, &arestas);
        let estado = EstadoGrafo::Presente {
            grafo: &grafo,
            alterados: &[],
        };
        let r = rodar_com(&indice, &p, &estado);
        let referencia = caminhos(&r, "reference");
        assert_eq!(referencia.len(), MAXIMO_REFERENCIA);
        // Os de mais ligações com o 1º do editar primeiro; o viz00 só tem 1 ligação com o 1º
        // (as 50 do 6º do editar não contam) e fica fora dos 8.
        assert_eq!(referencia[0], "src/viz11.ts");
        assert!(
            !referencia.contains(&"src/viz00.ts".to_string()),
            "{referencia:?}"
        );
    }

    #[test]
    fn filtros_de_pasta_e_extensao_valem_para_o_grupo_referencia() {
        let (_d, indice) = arquivos_com_grafo();
        let grafo = grafo_pronto();
        let estado = EstadoGrafo::Presente {
            grafo: &grafo,
            alterados: &[],
        };
        let mut p = pedido_da_barra();
        p.extensoes = vec![".tsx".into()];
        let r = rodar_com(&indice, &p, &estado);
        // `.ts` e `.rs` saem de todos os grupos; sobra `Casca.tsx`.
        assert_eq!(caminhos(&r, "reference"), ["ui/src/casca/Casca.tsx"]);
        p.extensoes = Vec::new();
        p.pasta = Some("crates".into());
        let r = rodar_com(&indice, &p, &estado);
        assert!(caminhos(&r, "reference")
            .iter()
            .all(|c| c.starts_with("crates/")));
        assert!(caminhos(&r, "tests")
            .iter()
            .all(|c| c.starts_with("crates/")));
    }

    #[test]
    fn grafo_velho_avisa_lista_os_arquivos_e_o_editar_continua_igual() {
        let (_d, indice) = arquivos_com_grafo();
        let grafo = grafo_pronto();
        let alterados: Vec<String> = (0..13)
            .map(|i| format!("src/mudou{i:02}.rs"))
            .chain(["ui/src/api.ts".to_string()])
            .collect();
        let velho = EstadoGrafo::Presente {
            grafo: &grafo,
            alterados: &alterados,
        };
        let em_dia = EstadoGrafo::Presente {
            grafo: &grafo,
            alterados: &[],
        };
        let r = rodar_com(&indice, &pedido_da_barra(), &velho);
        let aviso = r.estruturado["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["code"] == json!("stale_graph"))
            .unwrap_or_else(|| panic!("{}", r.texto))
            .clone();
        assert!(
            aviso["message"].as_str().unwrap().contains("14 arquivos"),
            "{aviso}"
        );
        assert_eq!(
            aviso["files"].as_array().unwrap().len(),
            MAXIMO_ALTERADOS_NO_AVISO
        );
        assert!(r.texto.contains("src/mudou00.rs"), "{}", r.texto);
        assert!(r.texto.contains(", +4)"), "{}", r.texto);
        assert!(r
            .texto
            .contains("vale só para o grupo \"ler como referência\""));
        // O grupo referência continua, e o arquivo mudado é marcado.
        let linha = r
            .texto
            .lines()
            .find(|l| l.starts_with("- ui/src/api.ts"))
            .unwrap_or_else(|| panic!("{}", r.texto));
        assert!(linha.contains("mudou depois do grafo"), "{linha}");
        // O editar lê o código atual: é o mesmo com o grafo velho ou em dia.
        let r2 = rodar_com(&indice, &pedido_da_barra(), &em_dia);
        assert_eq!(caminhos(&r, "edit"), caminhos(&r2, "edit"));
        assert!(avisos_todos(&r2).is_empty());
        // Um arquivo só: texto no singular.
        let um = ["src/a.rs".to_string()];
        let r3 = rodar_com(
            &indice,
            &pedido_da_barra(),
            &EstadoGrafo::Presente {
                grafo: &grafo,
                alterados: &um,
            },
        );
        assert!(
            r3.texto.contains("1 arquivo de código mudou"),
            "{}",
            r3.texto
        );
    }

    #[test]
    fn sem_grafo_avisa_orienta_e_traz_editar_duvidosos_e_teste_por_texto() {
        let (_d, indice) = arquivos_com_grafo();
        let r = rodar_com(&indice, &pedido_da_barra(), &EstadoGrafo::Ausente(None));
        assert_eq!(avisos_todos(&r), ["no_graph"]);
        assert!(r.texto.contains("no_graph"), "{}", r.texto);
        assert!(r.texto.contains("graphify update ."), "{}", r.texto);
        assert!(!r.texto.contains("Ler como referência"), "{}", r.texto);
        assert!(caminhos(&r, "reference").is_empty());
        assert!(!caminhos(&r, "edit").is_empty());
        assert!(!caminhos(&r, "tests").is_empty());
        // Sem grafo o editar é o mesmo que com grafo (vem do texto).
        let grafo = grafo_pronto();
        let com = rodar_com(
            &indice,
            &pedido_da_barra(),
            &EstadoGrafo::Presente {
                grafo: &grafo,
                alterados: &[],
            },
        );
        assert_eq!(caminhos(&r, "edit"), caminhos(&com, "edit"));
        assert_eq!(caminhos(&r, "doubtful"), caminhos(&com, "doubtful"));
        // O motivo da falta de grafo, quando há, entra no aviso.
        let r = rodar_com(
            &indice,
            &pedido_da_barra(),
            &EstadoGrafo::Ausente(Some("não consegui ler o graph.json: quebrado")),
        );
        assert!(r.texto.contains("quebrado"), "{}", r.texto);
        // `no_graph` vem antes dos demais avisos.
        let r = rodar_com(
            &indice,
            &pedido("ordem modulos", &[]),
            &EstadoGrafo::Ausente(None),
        );
        assert_eq!(avisos_todos(&r), ["no_graph", "no_terms"]);
    }

    #[test]
    fn testes_ligados_no_grafo_entram_com_os_do_texto_ate_seis() {
        let (_d, indice) = arquivos_com_grafo();
        let grafo = grafo_pronto();
        let estado = EstadoGrafo::Presente {
            grafo: &grafo,
            alterados: &[],
        };
        let r = rodar_com(&indice, &pedido_da_barra(), &estado);
        let testes = caminhos(&r, "tests");
        // Casca.test.tsx e semTermo.test.ts não casam nos termos, mas o grafo liga cada um a um
        // arquivo do editar; ordemModulos.test.ts é achado pelo texto e pelo grafo.
        assert!(
            testes.contains(&"ui/src/casca/Casca.test.tsx".to_string()),
            "{testes:?}"
        );
        assert!(
            testes.contains(&"ui/src/casca/semTermo.test.ts".to_string()),
            "{testes:?}"
        );
        assert_eq!(testes[0], "ui/src/casca/ordemModulos.test.ts", "{testes:?}");
        let teste = &r.estruturado["tests"][0];
        assert_eq!(teste["confidence"], json!("high"));
        assert_eq!(teste["graph"]["links"], json!(1));
        let linha = r
            .texto
            .lines()
            .find(|l| l.contains("semTermo.test.ts"))
            .unwrap();
        assert!(linha.contains("[média]"), "{linha}");
        assert!(linha.contains("liga ao"), "{linha}");
        assert!(!linha.contains("termos:"), "{linha}");
        // Sem grafo, só os do texto.
        let sem = rodar_com(&indice, &pedido_da_barra(), &EstadoGrafo::Ausente(None));
        assert!(!caminhos(&sem, "tests").contains(&"ui/src/casca/semTermo.test.ts".to_string()));
    }

    #[test]
    fn nunca_passa_de_seis_testes_mesmo_com_muitos_ligados() {
        let mut arquivos: Vec<(String, String)> = vec![(
            "src/alvo.ts".into(),
            "export const ordem = modulos;\n".into(),
        )];
        for i in 0..10 {
            arquivos.push((
                format!("src/alvo{i}.test.ts"),
                "test('x', () => {});\n".into(),
            ));
        }
        let refs: Vec<(&str, &str)> = arquivos
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let (_d, indice) = montar(&refs);
        let nomes: Vec<&str> = arquivos.iter().map(|(a, _)| a.as_str()).collect();
        let arestas: Vec<(&str, &str, &str)> = nomes[1..]
            .iter()
            .map(|t| (*t, "src/alvo.ts", "calls"))
            .collect();
        let grafo = grafo_de(&nomes, &arestas);
        let estado = EstadoGrafo::Presente {
            grafo: &grafo,
            alterados: &[],
        };
        let r = rodar_com(
            &indice,
            &pedido("ordem modulos", &["ordem", "modulos"]),
            &estado,
        );
        assert_eq!(caminhos(&r, "tests").len(), MAXIMO_TESTES);
    }

    #[test]
    fn o_corte_tira_a_referencia_antes_do_teste_e_o_editar_nunca_perde_arquivos() {
        let vizinhos: Vec<String> = (0..8).map(|i| format!("src/vizinho_{i}.ts")).collect();
        let (_d, indice) = muitos_arquivos_mais(12, &vizinhos);
        let p = pedido("ordem modulos icones barra", &["ordem", "modulos"]);
        let editar = caminhos(&rodar(&indice, &p), "edit");
        assert_eq!(editar.len(), 12);
        let mut nos: Vec<&str> = editar.iter().map(String::as_str).collect();
        nos.extend(vizinhos.iter().map(String::as_str));
        let arestas: Vec<(&str, &str, &str)> = vizinhos
            .iter()
            .map(|v| (v.as_str(), editar[0].as_str(), "calls"))
            .collect();
        let grafo = grafo_de(&nos, &arestas);
        let estado = EstadoGrafo::Presente {
            grafo: &grafo,
            alterados: &[],
        };
        let completo = rodar_com(&indice, &p, &estado);
        assert_eq!(caminhos(&completo, "reference").len(), MAXIMO_REFERENCIA);
        assert!(!avisos_todos(&completo).contains(&"truncated".to_string()));
        let mut visto_referencia_cortada_com_teste = false;
        let mut maximo = tamanho(&completo.texto);
        while maximo > 700 {
            maximo -= 40;
            let r = buscar(&indice, "Repositório: teste", &p, &estado, maximo).unwrap();
            let referencia = caminhos(&r, "reference").len();
            let testes = caminhos(&r, "tests").len();
            assert_eq!(caminhos(&r, "edit").len(), 12, "máximo {maximo}");
            // O teste só perde itens depois de a referência acabar.
            if testes < MAXIMO_TESTES {
                assert_eq!(referencia, 0, "máximo {maximo}");
            }
            if referencia < MAXIMO_REFERENCIA && testes == MAXIMO_TESTES {
                visto_referencia_cortada_com_teste = true;
                assert!(r.texto.contains("ler como referência"), "{}", r.texto);
            }
        }
        assert!(visto_referencia_cortada_com_teste);
    }

    #[test]
    fn referencia_e_aviso_de_grafo_nao_aparecem_no_resultado_vazio() {
        let (_d, indice) = arquivos_com_grafo();
        let grafo = grafo_pronto();
        let estado = EstadoGrafo::Presente {
            grafo: &grafo,
            alterados: &[],
        };
        let r = rodar_com(&indice, &pedido("zzxxyy qqwwee", &["nadaaqui"]), &estado);
        assert_eq!(avisos_todos(&r), ["no_match"]);
        assert!(caminhos(&r, "reference").is_empty());
    }

    // ------------------------------------------------------------ Speckit (AIE-220)

    /// Projeto `Meu Projeto` com o Speckit de um módulo (mapa por `ui/src/casca`).
    fn abertura_do_speckit() -> (TempDir, Abertura) {
        let dir = TempDir::new().unwrap();
        let projeto = dir.path().join("Projetos/Meu Projeto");
        escrever(
            &projeto,
            "Speckit/09 Mapa de Módulos e Rastreabilidade.md",
            "| Nº | Módulo | Crates e áreas |\n|---|---|---|\n| 002 | Casca | `ui/src/casca` |\n",
        );
        let pasta = "002 Casca e Barra";
        escrever(
            &projeto,
            &format!("Speckit/Módulos/{pasta}/{pasta} - Especificação.md"),
            "> Estado em 30/11/2026.\n\n## 1. Visão do módulo\n\nA barra de módulos da casca mostra os ícones na ordem que o usuário escolheu.\n\n## 4. Requisitos funcionais\n- **FR-002-003** A ordem dos módulos da barra é reordenável. `[NEEDS CLARIFICATION: arraste no WebView2.]`\n",
        );
        escrever(
            &projeto,
            &format!("Speckit/Módulos/{pasta}/{pasta} - Plano.md"),
            "## Estrutura\nTela `ui/src/casca/BarraModulos.tsx`, regra `ui/src/casca/ordemModulos.ts` e o estilo `ui/src/estilos/casca.css` da barra.\n",
        );
        let speckit = crate::speckit::Speckit::carregar(&projeto, dir.path()).unwrap();
        (
            dir,
            Abertura::Aberta {
                speckit: Box::new(speckit),
                vinculo: "graphify",
            },
        )
    }

    fn rodar_com_speckit(
        indice: &IndiceTexto,
        p: &Pedido,
        fonte: FonteSpeckit,
        maximo: usize,
    ) -> Resposta {
        buscar_com_speckit(
            indice,
            "Repositório: teste",
            p,
            &EstadoGrafo::Ausente(None),
            fonte,
            maximo,
        )
        .unwrap()
    }

    #[test]
    fn speckit_entra_como_contexto_depois_dos_grupos_de_codigo() {
        let (_d, indice) = base();
        let (_s, abertura) = abertura_do_speckit();
        let p = pedido("ordem dos modulos da barra", &["ordemModulos"]);
        let r = rodar_com_speckit(
            &indice,
            &p,
            FonteSpeckit::Consultado(&abertura),
            MAXIMO_CARACTERES,
        );
        assert!(
            r.texto.contains("Projeto: Meu Projeto (vínculo .graphify)"),
            "{}",
            r.texto
        );
        assert!(r.texto.contains("Speckit (1; contexto"), "{}", r.texto);
        assert!(r.texto.contains("- 002 Casca e Barra · "), "{}", r.texto);
        assert!(r.texto.contains("Estado em 30/11/2026"), "{}", r.texto);
        assert!(
            r.texto.contains("achado pela busca e pelo mapa"),
            "{}",
            r.texto
        );
        // O Speckit vem por último, depois do teste.
        let teste = r.texto.find("Teste (").unwrap();
        assert!(r.texto.find("Speckit (1;").unwrap() > teste, "{}", r.texto);
        let modulo = &r.estruturado["speckit"][0];
        assert_eq!(modulo["module"], json!("002"));
        assert_eq!(modulo["found_by"], json!(["search", "map"]));
        assert_eq!(modulo["requirements"], json!(["FR-002-003"]));
        // O estilo citado no Speckit existe no repositório e fica fora do ranking do editar.
        assert_eq!(
            modulo["cited_in_speckit"],
            json!(["ui/src/estilos/casca.css"])
        );
        assert!(!caminhos(&r, "edit").contains(&"ui/src/estilos/casca.css".to_string()));
        assert_eq!(
            r.estruturado["project"],
            json!({"name": "Meu Projeto", "linked_by": "graphify"})
        );
        assert!(!avisos_todos(&r).contains(&"no_speckit".to_string()));
        // Sem consultar o Speckit, a resposta é a de antes: sem grupo, sem projeto e sem aviso.
        let sem = rodar_com_speckit(&indice, &p, FonteSpeckit::NaoConsultado, MAXIMO_CARACTERES);
        assert!(!sem.texto.contains("Speckit"), "{}", sem.texto);
        assert_eq!(sem.estruturado["speckit"], json!([]));
        assert_eq!(sem.estruturado["project"], Value::Null);
        assert_eq!(caminhos(&sem, "edit"), caminhos(&r, "edit"));
    }

    #[test]
    fn sem_projeto_ou_sem_speckit_vira_aviso_no_speckit_com_a_lista() {
        let (_d, indice) = base();
        let p = pedido("ordem dos modulos da barra", &["ordemModulos"]);
        let sem = Abertura::Sem {
            motivo: "o repositório não tem Projeto no cofre".into(),
            arquivos: vec!["Projetos/A".into(), "Projetos/B".into()],
        };
        let r = rodar_com_speckit(
            &indice,
            &p,
            FonteSpeckit::Consultado(&sem),
            MAXIMO_CARACTERES,
        );
        assert!(avisos_todos(&r).contains(&"no_speckit".to_string()));
        assert!(
            r.texto
                .contains("no_speckit: o repositório não tem Projeto no cofre"),
            "{}",
            r.texto
        );
        let aviso = r.estruturado["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["code"] == json!("no_speckit"))
            .unwrap();
        assert_eq!(aviso["files"], json!(["Projetos/A", "Projetos/B"]));
        assert_eq!(r.estruturado["speckit"], json!([]));
        assert!(!r.texto.contains("Speckit ("), "{}", r.texto);
        // O código continua igual.
        assert!(!caminhos(&r, "edit").is_empty());
    }

    #[test]
    fn o_corte_por_tamanho_tira_o_speckit_primeiro_e_nunca_o_editar() {
        let (_d, indice) = base();
        let (_s, abertura) = abertura_do_speckit();
        let p = pedido("ordem dos modulos da barra", &["ordemModulos"]);
        let completo = rodar_com_speckit(
            &indice,
            &p,
            FonteSpeckit::Consultado(&abertura),
            MAXIMO_CARACTERES,
        );
        let sem_speckit =
            rodar_com_speckit(&indice, &p, FonteSpeckit::NaoConsultado, MAXIMO_CARACTERES);
        let edit = caminhos(&completo, "edit");
        let testes = caminhos(&completo, "tests");
        assert!(!caminhos(&completo, "doubtful").is_empty());
        // Um limite que cabe sem o Speckit (com o aviso de corte) mas não com ele.
        let maximo = tamanho(&sem_speckit.texto) + 380;
        assert!(
            tamanho(&completo.texto) > maximo,
            "o teste precisa de um Speckit maior"
        );
        let cortada = rodar_com_speckit(&indice, &p, FonteSpeckit::Consultado(&abertura), maximo);
        assert!(tamanho(&cortada.texto) <= maximo, "{}", cortada.texto);
        assert!(avisos_todos(&cortada).contains(&"truncated".to_string()));
        assert!(
            cortada
                .texto
                .contains("cortados do fim: citado no Speckit, detalhes do Speckit, Speckit"),
            "{}",
            cortada.texto
        );
        assert_eq!(cortada.estruturado["speckit"], json!([]));
        // Nada de código foi cortado: o Speckit saiu antes de tudo.
        assert_eq!(caminhos(&cortada, "edit"), edit);
        assert_eq!(caminhos(&cortada, "tests"), testes);
        assert_eq!(
            caminhos(&cortada, "doubtful"),
            caminhos(&completo, "doubtful")
        );
    }
}
