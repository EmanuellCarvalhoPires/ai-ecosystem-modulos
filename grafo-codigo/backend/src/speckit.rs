//! O Speckit na `code_search` (AIE-220): liga o repositório ao Projeto do cofre e devolve, como
//! contexto, até 3 módulos da Documentação Speckit em ponteiros curtos (nota, seção, resumo de
//! uma linha, requisitos, "Estrutura" do Plano, tarefas abertas e itens NEEDS CLARIFICATION, com a
//! data "Estado em"). O Speckit nunca entra no ranking de arquivos: os arquivos que ele cita
//! aparecem à parte ("citado no Speckit"), depois de conferir que existem no repositório.
//!
//! Cada módulo é achado por dois caminhos juntos, e a resposta diz qual achou cada um:
//!
//! - **busca**: o pedido e os termos, só dentro de `Speckit/Módulos` do Projeto. Usa o mesmo motor
//!   de texto da `code_search` ([`IndiceTexto`], AIE-217) sobre as notas do Speckit: o crate de
//!   código não depende do índice do cofre, e o ranking por palavra, com acentos dobrados e peso
//!   IDF, é o mesmo que o do código;
//! - **mapa**: os arquivos candidatos do grupo editar, cruzados com a coluna de código do Mapa de
//!   Módulos (`09 Mapa de Módulos e Rastreabilidade`). A coluna é achada pelo cabeçalho da tabela
//!   (`Crates e áreas` ou `Código principal`), e as referências aceitam caminho, pasta, nome de
//!   crate, nome de arquivo e `*`, sem exigir mudar o formato do Speckit.
//!
//! O aviso `stale_speckit` diz quando algum arquivo candidato do módulo mudou depois do "Estado
//! em" da nota (git só para leitura, sem os segredos do Environment Keys).
//!
//! Termos (Vínculo do projeto, Módulo, Documentação Speckit): `GLOSSARY.md`. Contrato:
//! `Projetos/AI Ecosystem - App/Planos/contrato-code-search.md` do cofre.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::UNIX_EPOCH;

use regex::Regex;
use serde_json::{json, Value};

use crate::arquivos::git;
use crate::localizar::{projeto_do_repositorio, VinculoProjeto};
use crate::texto::{para_cada_token, tokens, Filtro, IndiceTexto};

/// Quantos módulos do Speckit a resposta traz, no máximo.
pub const MAXIMO_MODULOS: usize = 3;
/// Pasta do Speckit dentro da pasta do Projeto.
const PASTA_SPECKIT: &str = "Speckit";
/// Pasta dos módulos dentro do Speckit.
const PASTA_MODULOS: &str = "Módulos";
const MAXIMO_REQUISITOS: usize = 3;
const MAXIMO_TAREFAS_MOSTRADAS: usize = 3;
const MAXIMO_ESCLARECIMENTOS_MOSTRADOS: usize = 2;
const MAXIMO_CITADOS: usize = 5;
const MAXIMO_RESUMO: usize = 120;
const MAXIMO_ESCLARECIMENTO: usize = 110;
const MAXIMO_TITULO_TAREFA: usize = 80;
/// Quantos arquivos o aviso `stale_speckit` lista.
const MAXIMO_NO_AVISO: usize = 6;
/// Peso das notas além da melhor no ranking do módulo.
const PESO_DEMAIS_NOTAS: f64 = 0.2;
/// Um módulo achado só pela busca precisa ter ao menos este tanto da pontuação do melhor.
const CORTE_DA_BUSCA: f64 = 0.3;

// ------------------------------------------------------------------ datas

/// Data de calendário (sem horário), como no "Estado em" das notas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Data {
    pub ano: i64,
    pub mes: i64,
    pub dia: i64,
}

/// Dias entre 1970-01-01 e a data (algoritmo de dias civis).
fn dias_desde_1970(ano: i64, mes: i64, dia: i64) -> i64 {
    let ano = if mes <= 2 { ano - 1 } else { ano };
    let era = if ano >= 0 { ano } else { ano - 399 } / 400;
    let ano_da_era = ano - era * 400;
    let mes_deslocado = (mes + 9) % 12;
    let dia_do_ano = (153 * mes_deslocado + 2) / 5 + dia - 1;
    let dia_da_era = ano_da_era * 365 + ano_da_era / 4 - ano_da_era / 100 + dia_do_ano;
    era * 146_097 + dia_da_era - 719_468
}

impl Data {
    pub fn nova(ano: i64, mes: i64, dia: i64) -> Option<Data> {
        ((1..=12).contains(&mes) && (1..=31).contains(&dia) && (1900..=2200).contains(&ano))
            .then_some(Data { ano, mes, dia })
    }

    /// `30/11/2026`.
    pub fn br(&self) -> String {
        format!("{:02}/{:02}/{}", self.dia, self.mes, self.ano)
    }

    /// `2026-11-30`.
    pub fn iso(&self) -> String {
        format!("{}-{:02}-{:02}", self.ano, self.mes, self.dia)
    }

    /// Primeiro segundo (UTC) do dia seguinte: o que passa disso mudou depois do dia da data.
    fn depois_do_dia(&self) -> i64 {
        (dias_desde_1970(self.ano, self.mes, self.dia) + 1) * 86_400
    }
}

fn re_estado_em() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)estado em\W{0,6}(\d{2})/(\d{2})/(\d{4})").expect("regex do Estado em")
    })
}

/// Primeira data "Estado em dd/mm/aaaa" do texto.
fn estado_em(texto: &str) -> Option<Data> {
    let c = re_estado_em().captures(texto)?;
    Data::nova(c[3].parse().ok()?, c[2].parse().ok()?, c[1].parse().ok()?)
}

// ------------------------------------------------------------------ referências de código do Mapa

#[derive(Debug, Clone)]
enum Segmento {
    Exato(String),
    Glob(Regex),
}

impl Segmento {
    fn casa(&self, parte: &str) -> bool {
        match self {
            Segmento::Exato(texto) => texto == parte,
            Segmento::Glob(re) => re.is_match(parte),
        }
    }
}

/// Uma referência de código da coluna de código do Mapa de Módulos: caminho, pasta, nome de crate,
/// nome de arquivo, com ou sem `*`. Tudo em minúsculas.
#[derive(Debug, Clone)]
pub struct RefCodigo {
    segmentos: Vec<Segmento>,
    /// O último segmento é um arquivo (tem extensão): só casa com o último segmento do caminho.
    arquivo: bool,
}

impl RefCodigo {
    /// Lê uma referência; `None` quando o texto não parece caminho (espaços, símbolos) ou é curto
    /// demais para casar sem ruído.
    pub fn de(texto: &str) -> Option<RefCodigo> {
        let limpo = texto.trim().replace('\\', "/").to_lowercase();
        let limpo = limpo.trim_start_matches("./");
        if limpo.is_empty()
            || !limpo
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '*' | '@'))
        {
            return None;
        }
        let termina_em_barra = limpo.ends_with('/');
        let partes: Vec<&str> = limpo.split('/').filter(|p| !p.is_empty()).collect();
        let ultimo = *partes.last()?;
        if partes.len() == 1 && ultimo.trim_matches('*').len() < 3 {
            return None;
        }
        let arquivo = !termina_em_barra && ultimo.rfind('.').is_some_and(|p| p > 0);
        let segmentos = partes
            .iter()
            .map(|parte| {
                if parte.contains('*') {
                    let padrao = parte
                        .split('*')
                        .map(regex::escape)
                        .collect::<Vec<_>>()
                        .join("[^/]*");
                    Regex::new(&format!("^{padrao}$")).ok().map(Segmento::Glob)
                } else {
                    Some(Segmento::Exato((*parte).to_string()))
                }
            })
            .collect::<Option<Vec<_>>>()?;
        Some(RefCodigo { segmentos, arquivo })
    }

    /// Diz se o caminho (relativo ao repositório, com `/`) cai nesta referência: os segmentos da
    /// referência aparecem em ordem no caminho (com folgas, para `core/aparencia.rs` casar com
    /// `crates/core/src/aparencia.rs`); referência de arquivo termina no nome do arquivo e a de
    /// pasta vale para tudo dentro dela.
    pub fn casa(&self, caminho: &str) -> bool {
        let caminho = caminho.replace('\\', "/").to_lowercase();
        let partes: Vec<&str> = caminho.split('/').collect();
        let mut proximo = 0;
        let total = self.segmentos.len();
        for (indice, segmento) in self.segmentos.iter().enumerate() {
            let exige_ultimo = self.arquivo && indice + 1 == total;
            let achado = (proximo..partes.len())
                .find(|&j| segmento.casa(partes[j]) && (!exige_ultimo || j + 1 == partes.len()));
            match achado {
                Some(j) => proximo = j + 1,
                None => return false,
            }
        }
        true
    }
}

fn re_codigo_inline() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"`([^`\n]+)`").expect("regex de código inline"))
}

/// Divide a linha de uma tabela Markdown em células (respeita `\|`).
fn celulas(linha: &str) -> Vec<String> {
    let mut saida: Vec<String> = Vec::new();
    let mut atual = String::new();
    let mut anterior_barra = false;
    for c in linha.trim().chars() {
        if c == '|' && !anterior_barra {
            saida.push(std::mem::take(&mut atual));
        } else {
            if c == '|' {
                // `\|` escapado: guarda só a barra.
                atual.pop();
            }
            atual.push(c);
        }
        anterior_barra = c == '\\';
    }
    saida.push(atual);
    // A linha começa e termina com `|`: as pontas vazias não são células.
    if saida.first().is_some_and(|c| c.trim().is_empty()) {
        saida.remove(0);
    }
    if saida.last().is_some_and(|c| c.trim().is_empty()) {
        saida.pop();
    }
    saida.into_iter().map(|c| c.trim().to_string()).collect()
}

fn eh_separador_de_tabela(linha: &str) -> bool {
    let cs = celulas(linha);
    !cs.is_empty()
        && cs.iter().all(|c| {
            let c = c.trim();
            !c.is_empty() && c.chars().all(|x| matches!(x, '-' | ':' | ' '))
        })
}

fn re_numero_do_modulo() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b(\d{3})\b").expect("regex do número do módulo"))
}

/// Lê a coluna de código do Mapa de Módulos: número do módulo → referências de código. A coluna é
/// a da tabela cujo cabeçalho tem `Crates e áreas` ou `Código principal`.
fn ler_mapa(texto: &str) -> HashMap<String, Vec<RefCodigo>> {
    let mut mapa: HashMap<String, Vec<RefCodigo>> = HashMap::new();
    let mut coluna: Option<usize> = None;
    let mut anterior_era_tabela = false;
    for linha in texto.lines() {
        let linha_de_tabela = linha.trim_start().starts_with('|');
        if !linha_de_tabela {
            coluna = None;
            anterior_era_tabela = false;
            continue;
        }
        let comeco_da_tabela = !anterior_era_tabela;
        anterior_era_tabela = true;
        if eh_separador_de_tabela(linha) {
            continue;
        }
        let cs = celulas(linha);
        if comeco_da_tabela {
            coluna = cs.iter().position(|c| {
                tokens(c)
                    .iter()
                    .any(|t| matches!(t.as_str(), "crates" | "crate" | "codigo"))
            });
            continue;
        }
        let Some(coluna) = coluna else {
            continue;
        };
        let Some(celula_de_codigo) = cs.get(coluna) else {
            continue;
        };
        let numero = cs.iter().take(2).find_map(|c| {
            re_numero_do_modulo()
                .captures(&c.replace('*', ""))
                .map(|m| m[1].to_string())
        });
        let Some(numero) = numero else {
            continue;
        };
        let refs = re_codigo_inline()
            .captures_iter(celula_de_codigo)
            .filter_map(|c| RefCodigo::de(&c[1]));
        mapa.entry(numero).or_default().extend(refs);
    }
    mapa
}

// ------------------------------------------------------------------ notas do módulo

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TipoNota {
    Especificacao,
    Plano,
    Dados,
    Tarefas,
    Outra,
}

impl TipoNota {
    fn do_nome(nome_do_arquivo: &str) -> TipoNota {
        let stem = nome_do_arquivo.trim_end_matches(".md");
        let sufixo = stem.rsplit(" - ").next().unwrap_or(stem);
        let t = tokens(sufixo);
        match t.first().map(String::as_str) {
            Some("especificacao") => TipoNota::Especificacao,
            Some("plano") => TipoNota::Plano,
            Some("dados") => TipoNota::Dados,
            Some("tarefas") => TipoNota::Tarefas,
            _ => TipoNota::Outra,
        }
    }

    fn rotulo(self) -> &'static str {
        match self {
            TipoNota::Especificacao => "Especificação",
            TipoNota::Plano => "Plano",
            TipoNota::Dados => "Dados e Contratos",
            TipoNota::Tarefas => "Tarefas",
            TipoNota::Outra => "Nota",
        }
    }
}

#[derive(Debug, Clone)]
struct Secao {
    /// Título sem os `#` e sem a numeração (`4. Estrutura real` vira `Estrutura real`).
    titulo: String,
    nivel: usize,
    corpo: String,
}

#[derive(Debug, Clone)]
struct NotaModulo {
    tipo: TipoNota,
    /// Caminho relativo ao cofre, com `/`.
    caminho: String,
    texto: String,
    secoes: Vec<Secao>,
}

#[derive(Debug, Clone)]
struct Modulo {
    numero: String,
    nome: String,
    notas: Vec<NotaModulo>,
}

fn re_titulo() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(#{1,6})\s+(.*?)\s*#*\s*$").expect("regex de título"))
}

fn re_numeracao() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\d+(?:\.\d+)*\.?\s+").expect("regex de numeração"))
}

fn titulo_limpo(bruto: &str) -> String {
    static MARCA: OnceLock<Regex> = OnceLock::new();
    // Marcas de estado no fim do título (`[Implementado]`) não ajudam a achar a seção.
    let marca = MARCA.get_or_init(|| Regex::new(r"`\[[^`\]]*\]`").expect("regex de marca"));
    let sem_enfase = bruto.replace("**", "");
    let sem_marca = marca.replace_all(&sem_enfase, "");
    re_numeracao()
        .replace(sem_marca.trim(), "")
        .trim()
        .to_string()
}

/// Divide a nota em seções pelos títulos Markdown (`#` dentro de blocos de código não conta). A
/// primeira seção (nível 0) é o que vem antes do primeiro título.
fn dividir_em_secoes(texto: &str) -> Vec<Secao> {
    let mut secoes = vec![Secao {
        titulo: String::new(),
        nivel: 0,
        corpo: String::new(),
    }];
    let mut em_bloco = false;
    for linha in texto.lines() {
        if linha.trim_start().starts_with("```") {
            em_bloco = !em_bloco;
        } else if !em_bloco {
            if let Some(c) = re_titulo().captures(linha) {
                secoes.push(Secao {
                    titulo: titulo_limpo(&c[2]),
                    nivel: c[1].len(),
                    corpo: String::new(),
                });
                continue;
            }
        }
        let corpo = &mut secoes.last_mut().expect("seção").corpo;
        corpo.push_str(linha);
        corpo.push('\n');
    }
    secoes
}

/// Tira o markdown que atrapalha uma linha de resumo: links, ênfase e quebras.
fn limpar_markdown(texto: &str) -> String {
    static LINK_WIKI: OnceLock<Regex> = OnceLock::new();
    static LINK: OnceLock<Regex> = OnceLock::new();
    let wiki = LINK_WIKI.get_or_init(|| Regex::new(r"\[\[([^\]|]*)(?:\|([^\]]*))?\]\]").unwrap());
    let link = LINK.get_or_init(|| Regex::new(r"\[([^\]]*)\]\([^)]*\)").unwrap());
    let sem_wiki = wiki.replace_all(texto, |c: &regex::Captures| {
        c.get(2)
            .or_else(|| c.get(1))
            .map_or("", |m| m.as_str())
            .to_string()
    });
    let sem_link = link.replace_all(&sem_wiki, "$1");
    sem_link
        .replace("**", "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Corta no limite de caracteres, em fim de palavra, com reticências.
fn encurtar(texto: &str, maximo: usize) -> String {
    if texto.chars().count() <= maximo {
        return texto.to_string();
    }
    let corte: String = texto.chars().take(maximo).collect();
    let corte = match corte.rfind(' ') {
        Some(p) if p > maximo / 2 => corte[..p].to_string(),
        _ => corte,
    };
    format!("{}…", corte.trim_end_matches([',', ';', ':', '.', ' ']))
}

/// Primeira linha de texto corrido do corpo (sem título, tabela, citação nem bloco de código).
fn primeira_linha_de_texto(corpo: &str) -> Option<String> {
    let mut em_bloco = false;
    for linha in corpo.lines() {
        let t = linha.trim();
        if t.starts_with("```") {
            em_bloco = !em_bloco;
            continue;
        }
        if em_bloco
            || t.is_empty()
            || t.starts_with(['#', '|', '>', '<', '!'])
            || t.starts_with("---")
        {
            continue;
        }
        let t = t
            .strip_prefix("- ")
            .or_else(|| t.strip_prefix("* "))
            .unwrap_or(t);
        let limpo = limpar_markdown(t);
        if limpo.chars().count() >= 25 {
            return Some(limpo);
        }
    }
    None
}

/// Resumo de uma linha: a primeira frase (ou os primeiros caracteres) do texto corrido.
fn resumo_de_uma_linha(linha: &str) -> String {
    let fim_da_frase = linha
        .char_indices()
        .filter(|(_, c)| *c == '.')
        .map(|(i, _)| i)
        .find(|&i| {
            linha[..i].chars().count() >= 40
                && linha[i + 1..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace)
        });
    match fim_da_frase {
        Some(i) if linha[..=i].chars().count() <= MAXIMO_RESUMO => linha[..=i].to_string(),
        _ => encurtar(linha, MAXIMO_RESUMO),
    }
}

fn normalizado(texto: &str) -> String {
    tokens(texto).join(" ")
}

// ------------------------------------------------------------------ o Speckit carregado

/// A Documentação Speckit de um Projeto, lida do cofre.
pub struct Speckit {
    projeto: String,
    modulos: Vec<Modulo>,
    /// Número do módulo → referências de código do Mapa de Módulos.
    mapa: HashMap<String, Vec<RefCodigo>>,
    /// "Estado em" do Mapa de Módulos (vale para os módulos sem data própria).
    estado_do_mapa: Option<Data>,
    /// Índice de texto das notas dos módulos (a busca do pedido e dos termos).
    indice: IndiceTexto,
    /// Chave do índice → (posição do módulo, posição da nota).
    posicao_da_chave: HashMap<String, (usize, usize)>,
}

fn rel_cofre(cofre: &Path, caminho: &Path) -> String {
    caminho
        .strip_prefix(cofre)
        .unwrap_or(caminho)
        .to_string_lossy()
        .replace('\\', "/")
}

fn ler_texto(caminho: &Path) -> Option<String> {
    let bytes = fs::read(caminho).ok()?;
    Some(
        String::from_utf8_lossy(&bytes)
            .trim_start_matches('\u{feff}')
            .to_string(),
    )
}

fn arquivos_md(pasta: &Path) -> Vec<PathBuf> {
    let Ok(itens) = fs::read_dir(pasta) else {
        return Vec::new();
    };
    let mut arquivos: Vec<PathBuf> = itens
        .flatten()
        .map(|i| i.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("md"))
        })
        .collect();
    arquivos.sort();
    arquivos
}

impl Speckit {
    /// Lê o Speckit da pasta do Projeto (`<projeto>/Speckit/Módulos/<NNN Nome>/*.md` e o Mapa de
    /// Módulos em `<projeto>/Speckit/`). Erro (com o motivo) quando o Projeto não tem módulos.
    pub fn carregar(pasta_projeto: &Path, cofre: &Path) -> Result<Speckit, String> {
        let projeto = pasta_projeto
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let pasta_speckit = pasta_projeto.join(PASTA_SPECKIT);
        if !pasta_speckit.is_dir() {
            return Err(format!(
                "o projeto \"{projeto}\" não tem a pasta `{PASTA_SPECKIT}/` (Documentação Speckit)"
            ));
        }
        let pasta_modulos = pasta_speckit.join(PASTA_MODULOS);
        let mut pastas: Vec<PathBuf> = fs::read_dir(&pasta_modulos)
            .map(|itens| itens.flatten().map(|i| i.path()).collect())
            .unwrap_or_default();
        pastas.retain(|p| p.is_dir());
        pastas.sort();

        let mut modulos: Vec<Modulo> = Vec::new();
        let mut para_indexar: Vec<(String, String)> = Vec::new();
        let mut posicao_da_chave: HashMap<String, (usize, usize)> = HashMap::new();
        for pasta in pastas {
            let nome_da_pasta = pasta
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let Some((numero, nome)) = nome_da_pasta.split_once(' ') else {
                continue;
            };
            if numero.len() != 3 || !numero.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let mut notas: Vec<NotaModulo> = Vec::new();
            for arquivo in arquivos_md(&pasta) {
                let Some(texto) = ler_texto(&arquivo) else {
                    continue;
                };
                let nome_do_arquivo = arquivo
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let chave = format!("{nome_da_pasta}/{nome_do_arquivo}");
                posicao_da_chave.insert(chave.clone(), (modulos.len(), notas.len()));
                para_indexar.push((chave.clone(), texto.clone()));
                notas.push(NotaModulo {
                    tipo: TipoNota::do_nome(&nome_do_arquivo),
                    caminho: rel_cofre(cofre, &arquivo),
                    secoes: dividir_em_secoes(&texto),
                    texto,
                });
            }
            if !notas.is_empty() {
                modulos.push(Modulo {
                    numero: numero.to_string(),
                    nome: nome.trim().to_string(),
                    notas,
                });
            }
        }
        if modulos.is_empty() {
            return Err(format!(
                "o Speckit do projeto \"{projeto}\" não tem módulos em `{PASTA_SPECKIT}/{PASTA_MODULOS}/<NNN Nome>/`"
            ));
        }

        // O Mapa de Módulos: a nota do Speckit cujo nome tem "mapa" e "modulos".
        let mut mapa = HashMap::new();
        let mut estado_do_mapa = None;
        for arquivo in arquivos_md(&pasta_speckit) {
            let nome = arquivo
                .file_name()
                .map(|n| normalizado(&n.to_string_lossy()))
                .unwrap_or_default();
            if nome.contains("mapa") && nome.contains("modulos") {
                if let Some(texto) = ler_texto(&arquivo) {
                    mapa = ler_mapa(&texto);
                    estado_do_mapa = estado_em(&texto);
                }
                break;
            }
        }

        let indice = IndiceTexto::de_arquivos(
            &pasta_modulos,
            para_indexar
                .iter()
                .map(|(chave, texto)| (chave.as_str(), texto.as_str())),
        );
        Ok(Speckit {
            projeto,
            modulos,
            mapa,
            estado_do_mapa,
            indice,
            posicao_da_chave,
        })
    }

    /// Nome da pasta do Projeto.
    pub fn projeto(&self) -> &str {
        &self.projeto
    }

    /// Quantos módulos o Speckit tem.
    pub fn total_modulos(&self) -> usize {
        self.modulos.len()
    }
}

// ------------------------------------------------------------------ abertura (vínculo + leitura)

/// O Speckit que a `code_search` usa numa chamada.
pub enum Abertura {
    Aberta {
        speckit: Box<Speckit>,
        /// Como o Projeto foi achado: `graphify` (o `.graphify`) ou `name` (nome da pasta).
        vinculo: &'static str,
    },
    /// Sem Documentação Speckit utilizável: aviso `no_speckit`.
    Sem {
        motivo: String,
        /// Pastas candidatas (vínculo ambíguo); vazio nos demais casos.
        arquivos: Vec<String>,
    },
}

/// Liga o repositório ao Projeto do cofre e lê o Speckit dele.
pub fn abrir(raiz: &Path, cofre: &Path) -> Abertura {
    let (pasta, vinculo) = match projeto_do_repositorio(raiz, cofre) {
        VinculoProjeto::Graphify { pasta } => (pasta, "graphify"),
        VinculoProjeto::Nome { pasta } => (pasta, "name"),
        VinculoProjeto::Ambiguo { pastas, por } => {
            let nomes: Vec<String> = pastas.iter().map(|p| rel_cofre(cofre, p)).collect();
            let motivo = if por == "graphify" {
                "mais de um `.graphify` aponta para este repositório"
            } else {
                "o nome da pasta do repositório casa com mais de uma pasta de `Projetos/` e não há `.graphify` que diga qual vale"
            };
            return Abertura::Sem {
                motivo: format!(
                    "{motivo} ({}); a resposta vem só do código e do grafo. Deixe um só `.graphify` em `Projetos/<Projeto>/` com o caminho do repositório.",
                    nomes.join(", ")
                ),
                arquivos: nomes,
            };
        }
        VinculoProjeto::Nenhum => {
            return Abertura::Sem {
                motivo: "o repositório não tem Projeto no cofre (nenhum `.graphify` em `Projetos/<Projeto>/` aponta para ele e nenhuma pasta de `Projetos/` tem o nome dele); a resposta vem só do código e do grafo.".into(),
                arquivos: Vec::new(),
            };
        }
    };
    match Speckit::carregar(&pasta, cofre) {
        Ok(speckit) => Abertura::Aberta {
            speckit: Box::new(speckit),
            vinculo,
        },
        Err(motivo) => Abertura::Sem {
            motivo: format!("{motivo}; a resposta vem só do código e do grafo."),
            arquivos: Vec::new(),
        },
    }
}

// ------------------------------------------------------------------ a consulta

/// O que a consulta sabe da busca de código.
pub struct EntradaConsulta<'a> {
    /// Termos da busca (pedido e `terms`, já normalizados por `termos_da_consulta`).
    pub consulta: &'a [String],
    /// Caminhos do grupo editar, do mais ao menos provável.
    pub editar: &'a [String],
    /// Índice de texto do repositório (existência dos arquivos citados e raiz para o git).
    pub codigo: &'a IndiceTexto,
}

/// Um módulo do Speckit achado para o pedido: só ponteiros.
#[derive(Debug, Clone)]
pub struct ModuloSpeckit {
    pub numero: String,
    pub nome: String,
    /// Caminhos que acharam o módulo: `busca` e/ou `mapa`.
    pub achado_por: Vec<&'static str>,
    /// Nota apontada (caminho relativo ao cofre) e o tipo dela.
    pub nota: String,
    pub tipo_da_nota: &'static str,
    pub secao: Option<String>,
    pub resumo: String,
    pub requisitos: Vec<String>,
    /// "Estrutura" do Plano: caminho da nota e título da seção.
    pub estrutura: Option<(String, String)>,
    pub tarefas_abertas: usize,
    /// (id, título) das tarefas mais ligadas ao pedido.
    pub tarefas: Vec<(String, String)>,
    pub esclarecimentos: usize,
    pub esclarecimentos_mostrados: Vec<String>,
    pub estado_em: Option<Data>,
    /// Arquivos do editar que o Mapa liga a este módulo.
    pub arquivos_do_editar: Vec<String>,
    /// Arquivos que o Speckit cita e existem no repositório ("citado no Speckit").
    pub citados: Vec<String>,
    /// Arquivos candidatos (do editar pelo Mapa e citados) que mudaram depois do "Estado em".
    pub mudaram_depois: Vec<String>,
}

fn re_requisito() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^\s*(?:[-*+]|\|)\s*\**\s*((?:FR|RF|NFR)-\d{2,4}(?:-\d{2,4})?)\b")
            .expect("regex de requisito")
    })
}

fn re_titulo_de_tarefa() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^([A-Z]{1,5}-\d{2,4}(?:-\d{1,4})?)\s*[-–—:]\s*(.+)$").expect("regex de tarefa")
    })
}

fn re_caixa_aberta() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*[-*+]\s+\[ \]\s+(.+)$").expect("regex de caixa aberta"))
}

fn re_esclarecimento() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\[NEEDS CLARIFICATION(?::\s*([^\]]*))?\]").expect("regex de esclarecimento")
    })
}

/// Quantos termos distintos da consulta aparecem no texto, e a soma dos pesos deles.
fn termos_do_texto(texto: &str, consulta: &HashSet<&str>, indice: &IndiceTexto) -> (usize, f64) {
    let mut vistos: HashSet<String> = HashSet::new();
    para_cada_token(texto, |t| {
        if consulta.contains(t) {
            vistos.insert(t.to_string());
        }
    });
    let peso = vistos.iter().map(|t| indice.idf(t)).sum();
    (vistos.len(), peso)
}

struct PontuacaoDoModulo {
    pontos: f64,
    /// Posição da melhor nota (a de maior pontuação, qualificada ou não).
    melhor_nota: usize,
    qualificado: bool,
}

impl Speckit {
    /// A busca do pedido e dos termos só dentro do Speckit: pontuação por módulo.
    fn pontuar_busca(&self, consulta: &[String]) -> Vec<Option<PontuacaoDoModulo>> {
        let mut saida: Vec<Option<PontuacaoDoModulo>> =
            (0..self.modulos.len()).map(|_| None).collect();
        if consulta.is_empty() {
            return saida;
        }
        let minimo = consulta.len().min(2);
        let ranking =
            self.indice
                .ranquear(consulta, &Filtro::default(), self.posicao_da_chave.len());
        for candidato in &ranking {
            let Some(&(modulo, nota)) = self.posicao_da_chave.get(&candidato.caminho) else {
                continue;
            };
            let distintos: HashSet<&String> = candidato
                .termos_no_conteudo
                .iter()
                .chain(&candidato.termos_no_caminho)
                .collect();
            let qualificada = distintos.len() >= minimo;
            match &mut saida[modulo] {
                None => {
                    saida[modulo] = Some(PontuacaoDoModulo {
                        pontos: if qualificada {
                            candidato.pontuacao
                        } else {
                            0.0
                        },
                        melhor_nota: nota,
                        qualificado: qualificada,
                    });
                }
                Some(atual) => {
                    // O ranking vem do maior para o menor: a primeira nota é a melhor.
                    if qualificada {
                        atual.pontos += if atual.qualificado {
                            PESO_DEMAIS_NOTAS * candidato.pontuacao
                        } else {
                            candidato.pontuacao
                        };
                        if !atual.qualificado {
                            atual.melhor_nota = nota;
                            atual.qualificado = true;
                        }
                    }
                }
            }
        }
        saida
    }

    /// Consulta o Speckit: até 3 módulos, achados pela busca no Speckit e pelo cruzamento dos
    /// arquivos do editar com o Mapa de Módulos.
    pub fn consultar(&self, entrada: &EntradaConsulta) -> Vec<ModuloSpeckit> {
        let busca = self.pontuar_busca(entrada.consulta);
        let maior_da_busca = busca
            .iter()
            .flatten()
            .filter(|p| p.qualificado)
            .map(|p| p.pontos)
            .fold(0.0_f64, f64::max);

        // Mapa: os arquivos do editar que a coluna de código liga a cada módulo.
        let mut do_mapa: Vec<Vec<usize>> = vec![Vec::new(); self.modulos.len()];
        let mut pontos_do_mapa: Vec<f64> = vec![0.0; self.modulos.len()];
        for (i, modulo) in self.modulos.iter().enumerate() {
            let Some(refs) = self.mapa.get(&modulo.numero) else {
                continue;
            };
            for (posicao, caminho) in entrada.editar.iter().enumerate() {
                if refs.iter().any(|r| r.casa(caminho)) {
                    do_mapa[i].push(posicao);
                    pontos_do_mapa[i] += 1.0 / ((posicao + 1) as f64).sqrt();
                }
            }
        }
        let maior_do_mapa = pontos_do_mapa.iter().copied().fold(0.0_f64, f64::max);

        let mut candidatos: Vec<(usize, f64, Vec<&'static str>)> = Vec::new();
        for i in 0..self.modulos.len() {
            let da_busca = busca[i]
                .as_ref()
                .filter(|p| p.qualificado && maior_da_busca > 0.0)
                .map(|p| p.pontos / maior_da_busca)
                .filter(|n| *n >= CORTE_DA_BUSCA || !do_mapa[i].is_empty());
            let do_mapa_norm = (!do_mapa[i].is_empty() && maior_do_mapa > 0.0)
                .then(|| pontos_do_mapa[i] / maior_do_mapa);
            if da_busca.is_none() && do_mapa_norm.is_none() {
                continue;
            }
            let mut por = Vec::new();
            if da_busca.is_some() {
                por.push("busca");
            }
            if do_mapa_norm.is_some() {
                por.push("mapa");
            }
            let total = da_busca.unwrap_or(0.0) + do_mapa_norm.unwrap_or(0.0);
            candidatos.push((i, total, por));
        }
        candidatos.sort_by(|a, b| {
            b.1.total_cmp(&a.1)
                .then_with(|| self.modulos[a.0].numero.cmp(&self.modulos[b.0].numero))
        });
        candidatos.truncate(MAXIMO_MODULOS);

        let nomes_no_codigo = nomes_dos_arquivos(entrada.codigo);
        candidatos
            .into_iter()
            .map(|(i, _, por)| {
                let casados: Vec<String> = do_mapa[i]
                    .iter()
                    .map(|&p| entrada.editar[p].clone())
                    .collect();
                self.montar_modulo(
                    i,
                    por,
                    busca[i].as_ref(),
                    casados,
                    entrada,
                    &nomes_no_codigo,
                )
            })
            .collect()
    }

    fn montar_modulo(
        &self,
        indice_do_modulo: usize,
        achado_por: Vec<&'static str>,
        busca: Option<&PontuacaoDoModulo>,
        arquivos_do_editar: Vec<String>,
        entrada: &EntradaConsulta,
        nomes_no_codigo: &HashMap<String, Vec<&str>>,
    ) -> ModuloSpeckit {
        let modulo = &self.modulos[indice_do_modulo];
        let consulta: HashSet<&str> = entrada.consulta.iter().map(String::as_str).collect();
        let minimo = entrada.consulta.len().min(2);

        // A nota apontada: a mais bem colocada na busca; sem busca, o Plano (tem a Estrutura).
        let posicao_da_nota = busca
            .filter(|p| p.qualificado)
            .map(|p| p.melhor_nota)
            .or_else(|| modulo.notas.iter().position(|n| n.tipo == TipoNota::Plano))
            .unwrap_or(0);
        let nota = &modulo.notas[posicao_da_nota];
        let secao = self
            .melhor_secao(nota, &consulta)
            .or_else(|| {
                (nota.tipo == TipoNota::Plano)
                    .then(|| secao_de_estrutura(nota))
                    .flatten()
            })
            .map(|s| s.titulo.clone())
            .filter(|t| !t.is_empty());

        let estrutura = modulo
            .notas
            .iter()
            .find(|n| n.tipo == TipoNota::Plano)
            .and_then(|plano| {
                secao_de_estrutura(plano).map(|s| (plano.caminho.clone(), s.titulo.clone()))
            });

        let estado = nota_com_estado(modulo, posicao_da_nota).or(self.estado_do_mapa);

        let (tarefas_abertas, tarefas) = self.tarefas_abertas(modulo, &consulta);
        let (esclarecimentos, esclarecimentos_mostrados) = self.esclarecimentos(modulo, &consulta);

        let citados = self.arquivos_citados(
            modulo,
            &consulta,
            entrada.editar,
            entrada.codigo,
            nomes_no_codigo,
        );

        let mut a_conferir: Vec<String> = arquivos_do_editar.clone();
        a_conferir.extend(citados.iter().cloned());
        let mudaram_depois = estado
            .map(|data| arquivos_mudados_depois(entrada.codigo.raiz(), &a_conferir, data))
            .unwrap_or_default();

        ModuloSpeckit {
            numero: modulo.numero.clone(),
            nome: modulo.nome.clone(),
            achado_por,
            nota: nota.caminho.clone(),
            tipo_da_nota: nota.tipo.rotulo(),
            secao,
            resumo: self.resumo_do_modulo(modulo),
            requisitos: self.requisitos(modulo, &consulta, minimo),
            estrutura,
            tarefas_abertas,
            tarefas,
            esclarecimentos,
            esclarecimentos_mostrados,
            estado_em: estado,
            arquivos_do_editar,
            citados,
            mudaram_depois,
        }
    }

    /// Pontuação de uma seção para a consulta: IDF dos termos, com o título valendo o triplo.
    fn pontuar_secao(&self, secao: &Secao, consulta: &HashSet<&str>) -> f64 {
        let mut contagem: HashMap<String, u32> = HashMap::new();
        para_cada_token(&secao.titulo, |t| {
            if consulta.contains(t) {
                *contagem.entry(t.to_string()).or_default() += 3;
            }
        });
        para_cada_token(&secao.corpo, |t| {
            if consulta.contains(t) {
                *contagem.entry(t.to_string()).or_default() += 1;
            }
        });
        contagem
            .iter()
            .map(|(t, n)| self.indice.idf(t) * (1.0 + f64::from(*n).ln()))
            .sum()
    }

    /// A seção da nota que mais combina com a consulta (títulos de nível 2 a 4).
    fn melhor_secao<'a>(
        &self,
        nota: &'a NotaModulo,
        consulta: &HashSet<&str>,
    ) -> Option<&'a Secao> {
        let mut melhor: Option<(&Secao, f64)> = None;
        for secao in nota
            .secoes
            .iter()
            .filter(|s| (2..=4).contains(&s.nivel) && !s.titulo.is_empty())
        {
            let pontos = self.pontuar_secao(secao, consulta);
            if pontos > 0.0 && melhor.is_none_or(|(_, m)| pontos > m) {
                melhor = Some((secao, pontos));
            }
        }
        melhor.map(|(s, _)| s)
    }

    /// Resumo de uma linha do módulo: a "Visão" da Especificação ou o "Resumo" do Plano.
    fn resumo_do_modulo(&self, modulo: &Modulo) -> String {
        let candidatas = [
            (TipoNota::Especificacao, "visao"),
            (TipoNota::Plano, "resumo"),
            (TipoNota::Especificacao, ""),
            (TipoNota::Plano, ""),
        ];
        for (tipo, palavra) in candidatas {
            for nota in modulo.notas.iter().filter(|n| n.tipo == tipo) {
                for secao in nota.secoes.iter().filter(|s| (2..=3).contains(&s.nivel)) {
                    if !palavra.is_empty() && !normalizado(&secao.titulo).contains(palavra) {
                        continue;
                    }
                    if let Some(linha) = primeira_linha_de_texto(&secao.corpo) {
                        return resumo_de_uma_linha(&linha);
                    }
                }
            }
        }
        String::new()
    }

    /// Requisitos funcionais (`FR-...`) cuja linha combina com a consulta.
    fn requisitos(&self, modulo: &Modulo, consulta: &HashSet<&str>, minimo: usize) -> Vec<String> {
        let mut achados: Vec<(f64, String)> = Vec::new();
        for nota in &modulo.notas {
            for linha in nota.texto.lines() {
                let Some(c) = re_requisito().captures(linha) else {
                    continue;
                };
                let (distintos, peso) = termos_do_texto(linha, consulta, &self.indice);
                if distintos >= minimo && distintos > 0 {
                    achados.push((peso, c[1].to_string()));
                }
            }
        }
        achados.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut vistos = HashSet::new();
        achados
            .into_iter()
            .filter(|(_, id)| vistos.insert(id.clone()))
            .map(|(_, id)| id)
            .take(MAXIMO_REQUISITOS)
            .collect()
    }

    /// Tarefas abertas da nota Tarefas (títulos `NT-...` e caixas `- [ ]`): total e as mais
    /// ligadas à consulta.
    fn tarefas_abertas(
        &self,
        modulo: &Modulo,
        consulta: &HashSet<&str>,
    ) -> (usize, Vec<(String, String)>) {
        let mut tarefas: Vec<(usize, f64, String, String)> = Vec::new();
        for nota in modulo.notas.iter().filter(|n| n.tipo == TipoNota::Tarefas) {
            for secao in nota.secoes.iter().filter(|s| s.nivel >= 3) {
                if let Some(c) = re_titulo_de_tarefa().captures(&secao.titulo) {
                    let texto = format!("{} {}", secao.titulo, secao.corpo);
                    let (_, peso) = termos_do_texto(&texto, consulta, &self.indice);
                    tarefas.push((
                        tarefas.len(),
                        peso,
                        c[1].to_string(),
                        encurtar(&limpar_markdown(&c[2]), MAXIMO_TITULO_TAREFA),
                    ));
                }
            }
            for linha in nota.texto.lines() {
                if let Some(c) = re_caixa_aberta().captures(linha) {
                    let titulo = limpar_markdown(&c[1]);
                    let (_, peso) = termos_do_texto(&titulo, consulta, &self.indice);
                    tarefas.push((
                        tarefas.len(),
                        peso,
                        String::new(),
                        encurtar(&titulo, MAXIMO_TITULO_TAREFA),
                    ));
                }
            }
        }
        let total = tarefas.len();
        tarefas.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mostradas = tarefas
            .into_iter()
            .take(MAXIMO_TAREFAS_MOSTRADAS)
            .map(|(_, _, id, titulo)| (id, titulo))
            .collect();
        (total, mostradas)
    }

    /// Itens `[NEEDS CLARIFICATION]` das notas do módulo: total e os mais ligados à consulta.
    fn esclarecimentos(&self, modulo: &Modulo, consulta: &HashSet<&str>) -> (usize, Vec<String>) {
        let mut itens: Vec<(usize, f64, String)> = Vec::new();
        for nota in &modulo.notas {
            for linha in nota.texto.lines() {
                for c in re_esclarecimento().captures_iter(linha) {
                    let texto = c
                        .get(1)
                        .map(|m| limpar_markdown(m.as_str()))
                        .filter(|t| !t.is_empty())
                        .unwrap_or_else(|| {
                            let sem_marca = re_esclarecimento().replace_all(linha, "");
                            limpar_markdown(sem_marca.trim().trim_start_matches(['-', '*', ' ']))
                        });
                    let (_, peso) = termos_do_texto(&texto, consulta, &self.indice);
                    itens.push((itens.len(), peso, encurtar(&texto, MAXIMO_ESCLARECIMENTO)));
                }
            }
        }
        let total = itens.len();
        itens.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mostrados = itens
            .into_iter()
            .take(MAXIMO_ESCLARECIMENTOS_MOSTRADOS)
            .map(|(_, _, texto)| texto)
            .collect();
        (total, mostrados)
    }

    /// Arquivos que as notas do módulo citam (código em linha com extensão), que existem no
    /// repositório, ligados à consulta (o caminho ou a linha que os cita tem termos dela) e fora
    /// do editar.
    fn arquivos_citados(
        &self,
        modulo: &Modulo,
        consulta: &HashSet<&str>,
        editar: &[String],
        codigo: &IndiceTexto,
        nomes_no_codigo: &HashMap<String, Vec<&str>>,
    ) -> Vec<String> {
        let no_editar: HashSet<&str> = editar.iter().map(String::as_str).collect();
        // caminho → (termos distintos da consulta no caminho e nas linhas que o citam, citações)
        let mut achados: HashMap<String, (HashSet<String>, usize)> = HashMap::new();
        for nota in &modulo.notas {
            for linha in nota.texto.lines() {
                for c in re_codigo_inline().captures_iter(linha) {
                    for caminho in resolver_citado(&c[1], codigo, nomes_no_codigo) {
                        if no_editar.contains(caminho.as_str()) {
                            continue;
                        }
                        let entrada = achados.entry(caminho.clone()).or_default();
                        entrada.1 += 1;
                        for texto in [caminho.as_str(), linha] {
                            para_cada_token(texto, |t| {
                                if consulta.contains(t) {
                                    entrada.0.insert(t.to_string());
                                }
                            });
                        }
                    }
                }
            }
        }
        let mut lista: Vec<(String, usize, usize)> = achados
            .into_iter()
            .filter(|(_, (termos, _))| !termos.is_empty())
            .map(|(caminho, (termos, citacoes))| (caminho, termos.len(), citacoes))
            .collect();
        lista.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.0.cmp(&b.0))
        });
        lista
            .into_iter()
            .take(MAXIMO_CITADOS)
            .map(|(c, _, _)| c)
            .collect()
    }
}

/// A seção "Estrutura..." do Plano.
fn secao_de_estrutura(plano: &NotaModulo) -> Option<&Secao> {
    plano
        .secoes
        .iter()
        .find(|s| s.nivel >= 2 && normalizado(&s.titulo).starts_with("estrutura"))
}

/// "Estado em" da nota apontada; sem ele, o de qualquer nota do módulo.
fn nota_com_estado(modulo: &Modulo, preferida: usize) -> Option<Data> {
    estado_em(&modulo.notas[preferida].texto)
        .or_else(|| modulo.notas.iter().find_map(|n| estado_em(&n.texto)))
}

/// Nome do arquivo (minúsculas) → caminhos do repositório com esse nome.
fn nomes_dos_arquivos(codigo: &IndiceTexto) -> HashMap<String, Vec<&str>> {
    let mut mapa: HashMap<String, Vec<&str>> = HashMap::new();
    for caminho in codigo.caminhos() {
        if let Some(nome) = caminho.rsplit('/').next() {
            mapa.entry(nome.to_lowercase()).or_default().push(caminho);
        }
    }
    mapa
}

/// Resolve um código em linha do Speckit para arquivos do repositório que existem: caminho
/// completo, final de caminho ou só o nome do arquivo (quando um só arquivo tem esse nome).
fn resolver_citado(
    texto: &str,
    codigo: &IndiceTexto,
    nomes_no_codigo: &HashMap<String, Vec<&str>>,
) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^[\w.\-/@]+\.[A-Za-z0-9]{1,5}$").unwrap());
    let limpo = texto.trim().replace('\\', "/");
    let limpo = limpo.trim_start_matches("./");
    // `arquivo.ts:12`, `arquivo.ts#L12` e afins ficam sem o sufixo.
    let limpo = limpo
        .split([':', '#', '(', ' '])
        .next()
        .unwrap_or(limpo)
        .to_string();
    if !re.is_match(&limpo) {
        return Vec::new();
    }
    if limpo.contains('/') {
        if codigo.contem(&limpo) || codigo.raiz().join(&limpo).is_file() {
            return vec![limpo];
        }
        let final_do_caminho = format!("/{}", limpo.to_lowercase());
        let achados: Vec<String> = codigo
            .caminhos()
            .filter(|c| c.to_lowercase().ends_with(&final_do_caminho))
            .take(3)
            .map(str::to_string)
            .collect();
        return if achados.len() <= 2 {
            achados
        } else {
            Vec::new()
        };
    }
    match nomes_no_codigo
        .get(&limpo.to_lowercase())
        .map(Vec::as_slice)
    {
        // Nome solto só vale quando um único arquivo do repositório tem esse nome.
        Some([unico]) => vec![(*unico).to_string()],
        _ => Vec::new(),
    }
}

// ------------------------------------------------------------------ o que mudou depois (git de leitura)

/// Arquivos (da lista) que mudaram depois do dia da data: commits depois dela e, para o que está
/// modificado ou novo na árvore de trabalho, a data de modificação do arquivo. Só lê o git (sem
/// os segredos do Environment Keys); sem git ou fora de um repositório, devolve vazio.
pub fn arquivos_mudados_depois(raiz: &Path, arquivos: &[String], data: Data) -> Vec<String> {
    if arquivos.is_empty() || git(raiz, &["rev-parse", "--git-dir"]).is_none() {
        return Vec::new();
    }
    let limite = data.depois_do_dia();
    let desde = format!("--since={limite}");
    let mut mudados: BTreeSet<String> = BTreeSet::new();

    // Commits depois do "Estado em".
    let mut args: Vec<&str> = vec![
        "-c",
        "core.quotepath=false",
        "log",
        &desde,
        "--relative",
        "--name-only",
        "--pretty=format:",
        "--",
    ];
    args.extend(arquivos.iter().map(String::as_str));
    if let Some(saida) = git(raiz, &args) {
        mudados.extend(
            saida
                .lines()
                .map(|l| l.trim().replace('\\', "/"))
                .filter(|l| !l.is_empty()),
        );
    }

    // Não commitados (modificados ou novos): vale a data de modificação do arquivo.
    let mut sujos: BTreeSet<String> = BTreeSet::new();
    let mut diferencas: Vec<&str> = vec![
        "-c",
        "core.quotepath=false",
        "diff",
        "--name-only",
        "--relative",
        "HEAD",
        "--",
    ];
    diferencas.extend(arquivos.iter().map(String::as_str));
    let mut novos: Vec<&str> = vec![
        "-c",
        "core.quotepath=false",
        "ls-files",
        "--others",
        "--exclude-standard",
        "--",
    ];
    novos.extend(arquivos.iter().map(String::as_str));
    for saida in [git(raiz, &diferencas), git(raiz, &novos)]
        .into_iter()
        .flatten()
    {
        sujos.extend(
            saida
                .lines()
                .map(|l| l.trim().replace('\\', "/"))
                .filter(|l| !l.is_empty()),
        );
    }
    for caminho in sujos {
        let modificado = fs::metadata(raiz.join(&caminho))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64);
        if modificado.is_some_and(|m| m >= limite) {
            mudados.insert(caminho);
        }
    }
    // Na ordem em que vieram.
    arquivos
        .iter()
        .filter(|a| mudados.contains(a.as_str()))
        .cloned()
        .collect()
}

// ------------------------------------------------------------------ resposta

fn por_extenso(achado_por: &[&str]) -> String {
    match achado_por {
        ["busca", "mapa"] | ["mapa", "busca"] => "achado pela busca e pelo mapa".into(),
        ["busca"] => "achado só pela busca no Speckit".into(),
        ["mapa"] => "achado só pelo Mapa de Módulos".into(),
        outros => format!("achado por {}", outros.join(" e ")),
    }
}

/// Quanto do módulo vai no texto; o corte por tamanho reduz o detalhe antes de tirar módulos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetalheSpeckit {
    /// Tudo: ponteiros, pendências e os arquivos "citado no Speckit".
    Completo,
    /// Sem os arquivos "citado no Speckit".
    SemCitados,
    /// Só o módulo e o caminho da nota.
    Minimo,
}

impl ModuloSpeckit {
    /// Linhas do texto compacto: a primeira é o módulo; as seguintes, indentadas, são os ponteiros.
    pub fn linhas(&self, detalhe: DetalheSpeckit) -> Vec<String> {
        let secao = self
            .secao
            .as_deref()
            .map(|s| format!(" · {s}"))
            .unwrap_or_default();
        let resumo = if self.resumo.is_empty() {
            String::new()
        } else {
            format!(" — {}", self.resumo)
        };
        let estado = self
            .estado_em
            .map(|d| format!(" Estado em {}.", d.br()))
            .unwrap_or_default();
        let mut linhas = vec![format!(
            "- {} {} · {}{secao}{resumo}{estado}",
            self.numero, self.nome, self.tipo_da_nota
        )];
        let liga = if self.arquivos_do_editar.is_empty() {
            String::new()
        } else {
            format!("; liga {} do editar", self.arquivos_do_editar.len())
        };
        linhas.push(format!(
            "  nota: {} ({}{liga})",
            self.nota,
            por_extenso(&self.achado_por)
        ));
        if detalhe == DetalheSpeckit::Minimo {
            return linhas;
        }
        let mut detalhes: Vec<String> = Vec::new();
        if !self.requisitos.is_empty() {
            detalhes.push(format!("requisitos: {}", self.requisitos.join(", ")));
        }
        if let Some((_, titulo)) = &self.estrutura {
            if self.tipo_da_nota != "Plano" || self.secao.as_deref() != Some(titulo.as_str()) {
                detalhes.push(format!("estrutura: Plano · {titulo}"));
            }
        }
        let mut abertos: Vec<String> = Vec::new();
        if self.tarefas_abertas > 0 {
            let ids: Vec<String> = self
                .tarefas
                .iter()
                .map(|(id, titulo)| {
                    if id.is_empty() {
                        titulo.clone()
                    } else {
                        id.clone()
                    }
                })
                .collect();
            let mais = self.tarefas_abertas.saturating_sub(ids.len());
            let mais = if mais > 0 {
                format!(", +{mais}")
            } else {
                String::new()
            };
            abertos.push(format!(
                "{} tarefa(s) aberta(s) ({}{mais})",
                self.tarefas_abertas,
                ids.join(", ")
            ));
        }
        if self.esclarecimentos > 0 {
            abertos.push(format!("{} NEEDS CLARIFICATION", self.esclarecimentos));
        }
        if !abertos.is_empty() {
            detalhes.push(format!("abertos: {}", abertos.join("; ")));
        }
        if !detalhes.is_empty() {
            linhas.push(format!("  {}", detalhes.join(" | ")));
        }
        if detalhe == DetalheSpeckit::Completo && !self.citados.is_empty() {
            linhas.push(format!("  citado no Speckit: {}", self.citados.join(", ")));
        }
        linhas
    }

    pub fn estruturado(&self) -> Value {
        json!({
            "module": self.numero,
            "name": self.nome,
            "found_by": self.achado_por.iter().map(|p| if *p == "busca" { "search" } else { "map" }).collect::<Vec<_>>(),
            "note": self.nota,
            "note_type": self.tipo_da_nota,
            "section": self.secao,
            "summary": self.resumo,
            "requirements": self.requisitos,
            "structure": self.estrutura.as_ref().map(|(nota, secao)| json!({"note": nota, "section": secao})),
            "open_tasks": {
                "count": self.tarefas_abertas,
                "items": self.tarefas.iter().map(|(id, titulo)| json!({"id": id, "title": titulo})).collect::<Vec<_>>(),
            },
            "clarifications": {
                "count": self.esclarecimentos,
                "items": self.esclarecimentos_mostrados,
            },
            "state_on": self.estado_em.map(|d| d.iso()),
            "edit_files": self.arquivos_do_editar,
            "cited_in_speckit": self.citados,
            "changed_after_state": self.mudaram_depois,
        })
    }
}

/// O aviso `stale_speckit`: texto e arquivos (até 10) de todos os módulos com arquivo candidato
/// mudado depois do "Estado em". `None` quando nenhum mudou.
pub fn aviso_de_speckit_velho(modulos: &[ModuloSpeckit]) -> Option<(String, Vec<String>)> {
    let velhos: Vec<&ModuloSpeckit> = modulos
        .iter()
        .filter(|m| !m.mudaram_depois.is_empty())
        .collect();
    if velhos.is_empty() {
        return None;
    }
    let mut arquivos: Vec<String> = Vec::new();
    let mut partes: Vec<String> = Vec::new();
    for modulo in &velhos {
        let data = modulo.estado_em.map(|d| d.br()).unwrap_or_default();
        partes.push(format!(
            "módulo {} (Estado em {data}): {}",
            modulo.numero,
            modulo.mudaram_depois.len()
        ));
        for arquivo in &modulo.mudaram_depois {
            if !arquivos.contains(arquivo) {
                arquivos.push(arquivo.clone());
            }
        }
    }
    let total = arquivos.len();
    let mostrados: Vec<String> = arquivos.into_iter().take(MAXIMO_NO_AVISO).collect();
    let resto = total - mostrados.len();
    let mais = if resto > 0 {
        format!(", +{resto}")
    } else {
        String::new()
    };
    Some((
        format!(
            "arquivos candidatos mudaram depois do \"Estado em\" da nota do módulo ({}): {}{mais}. O Speckit vale como contexto e pode estar velho nesses pontos; confira o código.",
            partes.join("; "),
            mostrados.join(", ")
        ),
        mostrados,
    ))
}

#[cfg(test)]
mod testes;
