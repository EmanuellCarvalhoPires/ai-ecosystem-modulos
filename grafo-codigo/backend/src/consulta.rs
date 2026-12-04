//! `code_node` e `code_path` (AIE-221): as consultas do MCP `graphify` que a `code_search` não
//! cobre (`get_node` + `get_neighbors` e `shortest_path`), lidas do mesmo `graph.json` e com o
//! mesmo filtro de ruído do `code_impact` (`Grafo::eh_ruido`). Nada é extraído aqui: só leitura.
//!
//! A resolução de nomes segue as camadas do Graphify (id exato, `arquivo::símbolo`, caminho de
//! arquivo, rótulo exato, prefixo; substring é só "quase acerto"), com os mesmos textos de recusa
//! quando o nome vale para mais de um arquivo.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use crate::grafo::{normalizar_arquivo, Aresta, Evidencia, Grafo, No};
use crate::texto::dobrar;

/// Limite de saltos do `code_path`.
pub const MAXIMO_SALTOS: usize = 8;
/// Quantos caminhos de mesmo tamanho são comparados para escolher o desempate.
pub const MAXIMO_CAMINHOS: usize = 256;
/// Arestas listadas por sentido no `code_node` (padrão).
pub const LIMITE_ARESTAS_PADRAO: usize = 40;

// ------------------------------------------------------------------ normalização

fn sem_acento_minusculo(texto: &str) -> String {
    texto
        .chars()
        .map(dobrar)
        .flat_map(char::to_lowercase)
        .collect()
}

/// Palavras do texto (letras e dígitos; `_` separa como `-`), sem acento, em minúsculas e
/// unidas por espaço. É o `_search_tokens` do Graphify.
fn juntar_palavras(texto: &str) -> String {
    sem_acento_minusculo(texto)
        .split(|c: char| !c.is_alphanumeric() || c == '_')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// O que se compara de um nó com o texto pedido.
struct Campos {
    norm: String,
    nua: String,
    palavras: String,
    id_min: String,
    id_norm: String,
}

fn campos(no: &No) -> Campos {
    let norm = sem_acento_minusculo(&no.rotulo);
    let nua = norm.trim_end_matches(['(', ')']).to_string();
    Campos {
        nua,
        palavras: juntar_palavras(&no.rotulo),
        id_min: no.id.to_lowercase(),
        id_norm: sem_acento_minusculo(&no.id),
        norm,
    }
}

/// O texto pedido já normalizado.
struct Consulta {
    termo: String,
    norm: String,
}

impl Consulta {
    fn nova(texto: &str) -> Self {
        Self {
            termo: juntar_palavras(texto),
            norm: sem_acento_minusculo(texto).trim().to_string(),
        }
    }

    fn exato(&self, c: &Campos) -> bool {
        self.termo == c.norm
            || self.termo == c.nua
            || self.termo == c.palavras
            || self.termo == c.id_min
            || self.norm == c.norm
            || self.norm == c.nua
            || self.norm == c.id_norm
    }

    fn prefixo(&self, c: &Campos) -> bool {
        c.norm.starts_with(&self.termo)
            || c.nua.starts_with(&self.termo)
            || c.palavras.starts_with(&self.termo)
            || c.id_min.starts_with(&self.termo)
            || c.norm.starts_with(&self.norm)
            || c.nua.starts_with(&self.norm)
    }

    fn substring(&self, c: &Campos) -> bool {
        c.norm.contains(&self.termo)
            || c.palavras.contains(&self.termo)
            || c.norm.contains(&self.norm)
    }
}

// ------------------------------------------------------------------ camadas de correspondência

/// Candidatos por camada, na ordem de precedência: arquivo (ou `arquivo::símbolo`), exato,
/// prefixo e substring.
#[derive(Debug, Default)]
pub struct Camadas {
    pub arquivo: Vec<usize>,
    pub exato: Vec<usize>,
    pub prefixo: Vec<usize>,
    pub substring: Vec<usize>,
}

impl Camadas {
    fn vazia(&self) -> bool {
        self.arquivo.is_empty() && self.exato.is_empty() && self.prefixo.is_empty()
    }
}

fn existe_exato_literal(grafo: &Grafo, consulta: &Consulta) -> bool {
    grafo.nos.iter().any(|no| consulta.exato(&campos(no)))
}

/// Nós do arquivo `caminho` cujo rótulo é `simbolo` (a forma `arquivo::símbolo`).
fn do_arquivo_com_simbolo(
    grafo: &Grafo,
    caminho: &str,
    simbolo: &str,
    valido: &dyn Fn(usize) -> bool,
) -> Vec<usize> {
    let caminho = normalizar_arquivo(caminho);
    let palavras_caminho = juntar_palavras(&caminho);
    let norm_caminho = sem_acento_minusculo(&caminho).trim().to_string();
    let termo = juntar_palavras(simbolo);
    let norm_simbolo = sem_acento_minusculo(simbolo).trim().to_string();
    if (palavras_caminho.is_empty() && norm_caminho.is_empty())
        || (termo.is_empty() && norm_simbolo.is_empty())
    {
        return Vec::new();
    }
    let mut achados = Vec::new();
    for (indice, no) in grafo.nos.iter().enumerate() {
        let Some(arquivo) = no.arquivo.as_deref() else {
            continue;
        };
        if !valido(indice) {
            continue;
        }
        let norm_fonte = sem_acento_minusculo(arquivo);
        let palavras_fonte = juntar_palavras(arquivo);
        let arquivo_casa = palavras_fonte == palavras_caminho
            || norm_fonte == norm_caminho
            || (!norm_caminho.is_empty() && norm_fonte.ends_with(&format!("/{norm_caminho}")))
            || (!palavras_caminho.is_empty()
                && palavras_fonte.ends_with(&format!(" {palavras_caminho}")));
        if !arquivo_casa {
            continue;
        }
        let c = campos(no);
        if termo == c.norm
            || termo == c.nua
            || termo == c.palavras
            || termo == c.id_min
            || norm_simbolo == c.norm
            || norm_simbolo == c.nua
        {
            achados.push(indice);
        }
    }
    achados
}

/// Separa o texto em camadas de correspondência (`_find_node_tiers` do Graphify). Nós de ruído
/// ficam de fora, salvo com `incluir_ruido`.
pub fn camadas(grafo: &Grafo, texto: &str, incluir_ruido: bool) -> Camadas {
    let consulta = Consulta::nova(texto);
    let valido = |indice: usize| incluir_ruido || !grafo.eh_ruido(indice);
    if let Some((parte_arquivo, parte_simbolo)) = texto.split_once("::") {
        let (parte_arquivo, parte_simbolo) = (parte_arquivo.trim(), parte_simbolo.trim());
        if !parte_arquivo.is_empty()
            && !parte_simbolo.is_empty()
            && !existe_exato_literal(grafo, &consulta)
        {
            let achados = do_arquivo_com_simbolo(grafo, parte_arquivo, parte_simbolo, &valido);
            if !achados.is_empty() {
                return Camadas {
                    arquivo: achados,
                    ..Camadas::default()
                };
            }
        }
    }
    let mut saida = Camadas::default();
    if consulta.termo.is_empty() {
        return saida;
    }
    let palavras_dos_arquivos: HashMap<&str, String> = grafo
        .arquivos()
        .map(|a| (a.as_str(), juntar_palavras(a)))
        .collect();
    for (indice, no) in grafo.nos.iter().enumerate() {
        if !valido(indice) {
            continue;
        }
        let c = campos(no);
        let do_arquivo = no
            .arquivo
            .as_deref()
            .and_then(|a| palavras_dos_arquivos.get(a))
            .is_some_and(|p| *p == consulta.termo);
        if do_arquivo {
            saida.arquivo.push(indice);
        } else if consulta.exato(&c) {
            saida.exato.push(indice);
        } else if consulta.prefixo(&c) {
            saida.prefixo.push(indice);
        } else if consulta.substring(&c) {
            saida.substring.push(indice);
        }
    }
    // `Run` e `run` empatam na camada exata (a comparação dobra a caixa): se só um rótulo está
    // escrito como foi pedido, ele vence e os outros descem para o prefixo.
    if saida.exato.len() > 1 {
        let sem_enfeite = |texto: &str| {
            texto
                .trim()
                .trim_start_matches('.')
                .trim_end_matches("()")
                .to_string()
        };
        let querido = sem_enfeite(texto);
        let mesmo_caso: Vec<usize> = saida
            .exato
            .iter()
            .copied()
            .filter(|n| sem_enfeite(&grafo.nos[*n].rotulo) == querido)
            .collect();
        if mesmo_caso.len() == 1
            && saida.exato.iter().all(|n| {
                sem_enfeite(&grafo.nos[*n].rotulo).to_lowercase() == querido.to_lowercase()
            })
        {
            let demais: Vec<usize> = saida
                .exato
                .iter()
                .copied()
                .filter(|n| *n != mesmo_caso[0])
                .collect();
            saida.prefixo.splice(0..0, demais);
            saida.exato = mesmo_caso;
        }
    }
    // Pedido de arquivo: o nó do arquivo (rótulo igual ao nome, linha 1) vem antes dos símbolos.
    if saida.arquivo.len() > 1 {
        let nome = texto
            .trim()
            .rsplit(['/', '\\'])
            .next()
            .map(sem_acento_minusculo)
            .unwrap_or_default();
        let preferidos: Vec<usize> = saida
            .arquivo
            .iter()
            .copied()
            .filter(|n| {
                let no = &grafo.nos[*n];
                let rotulo = sem_acento_minusculo(&no.rotulo);
                no.local.as_deref() == Some("L1")
                    && (rotulo == nome || rotulo.ends_with(&format!("/{nome}")))
            })
            .collect();
        if preferidos.len() == 1 {
            let primeiro = preferidos[0];
            saida.arquivo.retain(|n| *n != primeiro);
            saida.arquivo.insert(0, primeiro);
        }
    }
    saida
}

// ------------------------------------------------------------------ apresentação

fn lugar(no: &No) -> String {
    match (&no.arquivo, no.linha, &no.local) {
        (Some(a), Some(l), _) => format!("{a}:{l}"),
        (Some(a), None, Some(local)) => format!("{a} ({local})"),
        (Some(a), None, None) => a.clone(),
        (None, ..) => "sem arquivo".to_string(),
    }
}

fn descrever(grafo: &Grafo, indice: usize) -> String {
    let no = &grafo.nos[indice];
    match &no.arquivo {
        Some(a) => format!("{a}::{} ({})", no.rotulo, lugar(no)),
        None => format!("{} (id {})", no.rotulo, no.id),
    }
}

fn etiqueta(evidencia: &Evidencia) -> String {
    match (&evidencia.confianca, evidencia.pontuacao) {
        (None, _) => String::new(),
        (Some(c), Some(p)) if c != "EXTRACTED" => format!("{c} {p:.2}"),
        (Some(c), _) => c.clone(),
    }
}

fn ruido_so_com_flag(grafo: &Grafo, texto: &str) -> bool {
    !camadas(grafo, texto, true).vazia()
}

/// Mensagem de "nenhum nó" (com o aviso de que ele só existe como ruído, quando for o caso).
fn sem_no(grafo: &Grafo, texto: &str, incluir_ruido: bool) -> String {
    let (arquivo, simbolo) = match texto.split_once("::") {
        Some((a, s)) if !a.trim().is_empty() && !s.trim().is_empty() => (Some(a.trim()), s.trim()),
        _ => (None, texto.trim()),
    };
    let mut mensagem = match arquivo {
        Some(a) => {
            let c = Consulta::nova(simbolo);
            let mut outros: BTreeSet<&str> = BTreeSet::new();
            for no in &grafo.nos {
                if let Some(arq) = no.arquivo.as_deref() {
                    let campos = campos(no);
                    if c.termo == campos.norm
                        || c.termo == campos.nua
                        || c.termo == campos.palavras
                        || c.norm == campos.norm
                        || c.norm == campos.nua
                    {
                        outros.insert(arq);
                    }
                }
            }
            let mut texto = format!(
                "nenhum nó \"{a}::{simbolo}\": o arquivo {a} não define \"{simbolo}\" (ou o arquivo é novo e o grafo está velho; veja code_graph_status)."
            );
            for arq in outros.iter().take(10) {
                texto.push_str(&format!("\n  definido em {arq}"));
            }
            texto
        }
        None => format!(
            "nenhum nó do grafo se chama \"{simbolo}\". Se o símbolo é novo, o grafo está velho (veja code_graph_status)."
        ),
    };
    if !incluir_ruido && ruido_so_com_flag(grafo, texto) {
        mensagem.push_str(
            "\nExiste um nó com esse nome só como ruído (biblioteca externa ou referência sem arquivo): repita com `include_noise: true`.",
        );
    }
    mensagem
}

/// Quase acerto: o texto pedido está dentro de outros nomes, mas nenhum se chama assim.
fn quase_acerto(grafo: &Grafo, texto: &str, achados: &[usize]) -> String {
    let lista: Vec<String> = achados
        .iter()
        .take(5)
        .map(|n| format!("  {}", descrever(grafo, *n)))
        .collect();
    let exemplo = &grafo.nos[achados[0]];
    let forma = match &exemplo.arquivo {
        Some(a) => format!("{a}::{}", exemplo.rotulo),
        None => exemplo.rotulo.clone(),
    };
    format!(
        "nenhum nó se chama \"{texto}\"; estes nomes contêm o texto:\n{}{}\nRepita com o nome exato, `arquivo::símbolo` (ex.: {forma}) ou o id do nó.",
        lista.join("\n"),
        if achados.len() > 5 {
            format!("\n  (+{} omitidos)", achados.len() - 5)
        } else {
            String::new()
        }
    )
}

/// Recusa quando a camada vencedora tem mais de um nó (mesmo nome em arquivos diferentes ou
/// vários no mesmo arquivo). Pedido de arquivo não conta: a camada é o arquivo e os símbolos dele.
fn recusa(grafo: &Grafo, texto: &str, camada: &[usize], pedido_de_arquivo: bool) -> Option<String> {
    let mut vistos: HashSet<&str> = HashSet::new();
    let mut rivais: Vec<usize> = Vec::new();
    for n in camada {
        let arquivo = grafo.nos[*n].arquivo.as_deref().unwrap_or("");
        if vistos.insert(arquivo) {
            rivais.push(*n);
        }
    }
    if rivais.len() > 1 {
        let lista: Vec<String> = rivais
            .iter()
            .take(15)
            .map(|n| format!("  - {}\n    id: {}", descrever(grafo, *n), grafo.nos[*n].id))
            .collect();
        let exemplo = &grafo.nos[rivais[0]].rotulo;
        return Some(format!(
            "ambíguo: \"{texto}\" corresponde a {} nós em arquivos diferentes:\n{}{}\nRepita com `arquivo::símbolo` (ex.: <arquivo>::{exemplo}) ou com o id do nó.",
            rivais.len(),
            lista.join("\n"),
            if rivais.len() > 15 {
                format!("\n  (+{} omitidos)", rivais.len() - 15)
            } else {
                String::new()
            }
        ));
    }
    if camada.len() > 1 && !pedido_de_arquivo {
        let onde = camada
            .first()
            .and_then(|n| grafo.nos[*n].arquivo.as_deref())
            .map_or("sem arquivo".to_string(), |a| format!("em {a}"));
        let lista: Vec<String> = camada
            .iter()
            .take(15)
            .map(|n| {
                let no = &grafo.nos[*n];
                format!(
                    "  - {} {}\n    id: {}",
                    no.local.as_deref().unwrap_or(""),
                    no.rotulo,
                    no.id
                )
            })
            .collect();
        return Some(format!(
            "ambíguo: \"{texto}\" corresponde a {} nós {onde}:\n{}\nRepita com o id do nó.",
            camada.len(),
            lista.join("\n")
        ));
    }
    None
}

/// Acha o único nó que o texto nomeia: id exato, `arquivo::símbolo`, caminho de arquivo, rótulo
/// exato ou prefixo (o prefixo vale quando só um nó, ou só um arquivo, o tem). Mais de um vira
/// recusa com a lista dos rivais.
pub fn resolver_no(grafo: &Grafo, texto: &str, incluir_ruido: bool) -> Result<usize, String> {
    let texto = texto.trim();
    if texto.is_empty() {
        return Err(
            "informe o nó: símbolo, `arquivo::símbolo`, id do nó ou caminho de arquivo".into(),
        );
    }
    // O id nomeia um nó só; mas um id de ruído (referência sem arquivo com o nome do símbolo,
    // como `executar`) não vale sem `include_noise`: o nome cai nas camadas.
    if let Some(indice) = grafo
        .indice(texto)
        .filter(|n| incluir_ruido || !grafo.eh_ruido(*n))
    {
        return Ok(indice);
    }
    let achados = camadas(grafo, texto, incluir_ruido);
    if achados.vazia() {
        if achados.substring.is_empty() {
            return Err(sem_no(grafo, texto, incluir_ruido));
        }
        return Err(quase_acerto(grafo, texto, &achados.substring));
    }
    let pedido_de_arquivo = !achados.arquivo.is_empty() && !texto.contains("::");
    let camada = if !achados.arquivo.is_empty() {
        &achados.arquivo
    } else if !achados.exato.is_empty() {
        &achados.exato
    } else {
        &achados.prefixo
    };
    if let Some(mensagem) = recusa(grafo, texto, camada, pedido_de_arquivo) {
        return Err(mensagem);
    }
    Ok(camada[0])
}

// ------------------------------------------------------------------ code_node

/// Opções do `code_node`.
#[derive(Debug, Clone)]
pub struct OpcoesNo {
    /// Só as arestas cuja relação contém este texto (sem diferenciar maiúsculas).
    pub relacao: Option<String>,
    /// Máximo de arestas listadas por sentido.
    pub limite: usize,
    pub incluir_ruido: bool,
}

impl Default for OpcoesNo {
    fn default() -> Self {
        Self {
            relacao: None,
            limite: LIMITE_ARESTAS_PADRAO,
            incluir_ruido: false,
        }
    }
}

/// Grau como o Graphify conta (grafo orientado sem arestas paralelas): vizinhos distintos que
/// chegam mais vizinhos distintos que saem.
pub fn grau(grafo: &Grafo, no: usize) -> (usize, usize) {
    let entrada: HashSet<usize> = grafo.entrada[no]
        .iter()
        .map(|e| grafo.arestas[*e].origem)
        .collect();
    let saida: HashSet<usize> = grafo.saida[no]
        .iter()
        .map(|e| grafo.arestas[*e].destino)
        .collect();
    (entrada.len(), saida.len())
}

fn linhas_das_arestas(
    grafo: &Grafo,
    indices: &[usize],
    entrando: bool,
    opcoes: &OpcoesNo,
    filtro: Option<&str>,
) -> (Vec<String>, usize, usize) {
    let mut linhas = Vec::new();
    let mut total = 0usize;
    let mut ruido = 0usize;
    let mut vistas: HashSet<(usize, &str)> = HashSet::new();
    for &indice in indices {
        let aresta = &grafo.arestas[indice];
        let vizinho = if entrando {
            aresta.origem
        } else {
            aresta.destino
        };
        if filtro.is_some_and(|f| !aresta.relacao.to_lowercase().contains(f)) {
            continue;
        }
        if !vistas.insert((vizinho, aresta.relacao.as_str())) {
            continue;
        }
        if !opcoes.incluir_ruido && grafo.eh_ruido(vizinho) {
            ruido += 1;
            continue;
        }
        total += 1;
        if linhas.len() >= opcoes.limite {
            continue;
        }
        let no = &grafo.nos[vizinho];
        let seta = if entrando { "<--" } else { "-->" };
        let tag = etiqueta(&aresta.evidencia);
        let tag = if tag.is_empty() {
            String::new()
        } else {
            format!(" [{tag}]")
        };
        let uso = match (&aresta.arquivo, &aresta.local) {
            (Some(a), Some(l)) => format!(" em {a}:{l}"),
            (Some(a), None) => format!(" em {a}"),
            _ => String::new(),
        };
        linhas.push(format!(
            "  {seta} {} ({}) [{}]{tag}{uso}",
            no.rotulo,
            lugar(no),
            aresta.relacao
        ));
    }
    (linhas, total, ruido)
}

/// Detalhes do nó e das arestas de entrada e saída. Devolve o índice do nó e o texto.
pub fn consultar_no(
    grafo: &Grafo,
    texto: &str,
    opcoes: &OpcoesNo,
) -> Result<(usize, String), String> {
    let indice = resolver_no(grafo, texto, opcoes.incluir_ruido)?;
    let no = &grafo.nos[indice];
    let (entradas, saidas) = grau(grafo, indice);
    let mut saida = format!("Nó: {}\n  ID: {}\n", no.rotulo, no.id);
    saida.push_str(&format!("  Arquivo: {}\n", lugar(no)));
    // O local só aparece quando diz mais que a linha (`L60-L178`, título de seção).
    if let Some(local) = no
        .local
        .as_ref()
        .filter(|l| no.linha.is_none_or(|n| **l != format!("L{n}")))
    {
        saida.push_str(&format!("  Local no arquivo: {local}\n"));
    }
    saida.push_str(&format!(
        "  Tipo: {}\n",
        if no.tipo.is_empty() { "?" } else { &no.tipo }
    ));
    saida.push_str(&format!(
        "  Comunidade: {}{}\n",
        no.comunidade.as_deref().unwrap_or("?"),
        no.comunidade_id
            .map(|c| format!(" (#{c})"))
            .unwrap_or_default()
    ));
    saida.push_str(&format!(
        "  Grau: {} ({entradas} de entrada, {saidas} de saída)\n",
        entradas + saidas
    ));
    if grafo.eh_ruido(indice) {
        saida.push_str("  Ruído: sim (biblioteca externa ou referência sem arquivo)\n");
    }
    let filtro = opcoes
        .relacao
        .as_deref()
        .map(|r| r.trim().to_lowercase())
        .filter(|r| !r.is_empty());
    let (linhas_saida, total_saida, ruido_saida) = linhas_das_arestas(
        grafo,
        &grafo.saida[indice],
        false,
        opcoes,
        filtro.as_deref(),
    );
    let (linhas_entrada, total_entrada, ruido_entrada) = linhas_das_arestas(
        grafo,
        &grafo.entrada[indice],
        true,
        opcoes,
        filtro.as_deref(),
    );
    if total_saida + total_entrada == 0 && filtro.is_some() {
        let mut relacoes: Vec<(String, usize)> = Vec::new();
        for e in grafo.saida[indice].iter().chain(&grafo.entrada[indice]) {
            let relacao = &grafo.arestas[*e].relacao;
            match relacoes.iter_mut().find(|(r, _)| r == relacao) {
                Some((_, n)) => *n += 1,
                None => relacoes.push((relacao.clone(), 1)),
            }
        }
        relacoes.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let lista: Vec<String> = relacoes.iter().map(|(r, n)| format!("{r} ({n})")).collect();
        saida.push_str(&format!(
            "\nNenhuma aresta com relação contendo \"{}\". Relações deste nó: {}.\n",
            filtro.as_deref().unwrap_or(""),
            if lista.is_empty() {
                "nenhuma".to_string()
            } else {
                lista.join(", ")
            }
        ));
        return Ok((indice, saida));
    }
    for (titulo, linhas, total) in [
        ("Saem deste nó", &linhas_saida, total_saida),
        ("Chegam neste nó", &linhas_entrada, total_entrada),
    ] {
        saida.push_str(&format!("\n{titulo} ({total}):\n"));
        if linhas.is_empty() {
            saida.push_str("  (nenhuma)\n");
        }
        for linha in linhas {
            saida.push_str(linha);
            saida.push('\n');
        }
        if total > linhas.len() {
            saida.push_str(&format!(
                "  (+{} omitidas; aumente `limit` ou filtre com `relation`)\n",
                total - linhas.len()
            ));
        }
    }
    let ruido = ruido_saida + ruido_entrada;
    if ruido > 0 {
        saida.push_str(&format!(
            "\n({ruido} aresta(s) para ruído fora da lista: bibliotecas externas e referências sem arquivo; `include_noise: true` as inclui)\n"
        ));
    }
    Ok((indice, saida))
}

// ------------------------------------------------------------------ code_path

/// Opções do `code_path`.
#[derive(Debug, Clone, Default)]
pub struct OpcoesCaminho {
    /// Ignora a direção das arestas (padrão: segue a direção em que o Graphify gravou).
    pub sem_direcao: bool,
    pub incluir_ruido: bool,
}

/// Resultado da busca: os nós do caminho, em ordem, e quantos caminhos de mesmo tamanho havia.
#[derive(Debug)]
pub struct Achado {
    pub nos: Vec<usize>,
    pub empatados: usize,
    pub cortado: bool,
}

/// Vizinhos na ordem em que o Graphify os percorre (grafo montado com nós e arestas ordenados
/// por id): isso decide qual caminho vem primeiro entre os de mesmo tamanho.
fn vizinhos(grafo: &Grafo, no: usize, sem_direcao: bool) -> Vec<usize> {
    let por_id = |lista: &mut Vec<usize>| {
        lista.sort_by(|a, b| grafo.nos[*a].id.cmp(&grafo.nos[*b].id));
        lista.dedup();
    };
    let mut a_favor: Vec<usize> = grafo.saida[no]
        .iter()
        .map(|e| grafo.arestas[*e].destino)
        .collect();
    if sem_direcao {
        a_favor.extend(grafo.entrada[no].iter().map(|e| grafo.arestas[*e].origem));
        por_id(&mut a_favor);
        return a_favor;
    }
    por_id(&mut a_favor);
    // `contains` só vai do arquivo ao símbolo: o salto de volta é implícito, para a rota poder
    // subir ao arquivo que define o símbolo (como no Graphify). Entra depois dos saltos reais.
    let mut volta: Vec<usize> = grafo.entrada[no]
        .iter()
        .map(|e| &grafo.arestas[*e])
        .filter(|a| a.relacao == "contains")
        .map(|a| a.origem)
        .filter(|origem| !a_favor.contains(origem))
        .collect();
    por_id(&mut volta);
    a_favor.extend(volta);
    a_favor
}

/// Caminhos mais curtos de `origem` a `destino` (até `MAXIMO_CAMINHOS`), ou `None` se não há.
/// O tamanho em saltos vem em `nos.len() - 1`.
fn caminhos_mais_curtos(
    grafo: &Grafo,
    origem: usize,
    destino: usize,
    opcoes: &OpcoesCaminho,
) -> Option<(Vec<Vec<usize>>, bool)> {
    let total = grafo.nos.len();
    let mut distancia = vec![usize::MAX; total];
    let mut anteriores: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut fila = VecDeque::new();
    distancia[origem] = 0;
    fila.push_back(origem);
    while let Some(atual) = fila.pop_front() {
        if distancia[destino] != usize::MAX && distancia[atual] >= distancia[destino] {
            break;
        }
        for proximo in vizinhos(grafo, atual, opcoes.sem_direcao) {
            if !opcoes.incluir_ruido && proximo != destino && grafo.eh_ruido(proximo) {
                continue;
            }
            if distancia[proximo] == usize::MAX {
                distancia[proximo] = distancia[atual] + 1;
                fila.push_back(proximo);
            }
            if distancia[proximo] == distancia[atual] + 1 {
                let lista = anteriores.entry(proximo).or_default();
                if lista.last() != Some(&atual) {
                    lista.push(atual);
                }
            }
        }
    }
    if distancia[destino] == usize::MAX {
        return None;
    }
    // Enumera de trás para frente, no máximo MAXIMO_CAMINHOS + 1 (o excedente marca o corte).
    let mut caminhos: Vec<Vec<usize>> = Vec::new();
    let mut corrente = vec![destino];
    enumerar(&anteriores, origem, &mut corrente, &mut caminhos);
    let cortado = caminhos.len() > MAXIMO_CAMINHOS;
    caminhos.truncate(MAXIMO_CAMINHOS);
    Some((caminhos, cortado))
}

fn enumerar(
    anteriores: &HashMap<usize, Vec<usize>>,
    origem: usize,
    corrente: &mut Vec<usize>,
    saida: &mut Vec<Vec<usize>>,
) {
    if saida.len() > MAXIMO_CAMINHOS {
        return;
    }
    let ultimo = *corrente.last().expect("caminho nunca vazio");
    if ultimo == origem {
        saida.push(corrente.iter().rev().copied().collect());
        return;
    }
    let Some(lista) = anteriores.get(&ultimo) else {
        return;
    };
    for anterior in lista {
        corrente.push(*anterior);
        enumerar(anteriores, origem, corrente, saida);
        corrente.pop();
    }
}

/// As arestas de um salto `u -> v`: as que vão de `u` a `v` (a favor) ou, se não há, as de `v`
/// a `u` (contra). O booleano diz se o salto foi a favor.
fn arestas_do_salto(grafo: &Grafo, u: usize, v: usize) -> (Vec<&Aresta>, bool) {
    let entre = |de: usize, para: usize| -> Vec<&Aresta> {
        grafo.saida[de]
            .iter()
            .map(|e| &grafo.arestas[*e])
            .filter(|a| a.destino == para)
            .collect()
    };
    let a_favor = entre(u, v);
    if a_favor.is_empty() {
        (entre(v, u), false)
    } else {
        (a_favor, true)
    }
}

/// O elo mais fraco de um caminho (a menor confiança entre todas as evidências dos saltos).
#[derive(Debug, Clone)]
struct MaisFraca {
    classe: i32,
    sem_pontuacao: bool,
    pontuacao: f64,
    salto: usize,
    relacao: String,
    confianca: Option<String>,
    pontuacao_exibida: Option<f64>,
}

impl MaisFraca {
    /// Ordem do Graphify: classe (EXTRACTED 3, INFERRED 2, AMBIGUOUS 1, sem etiqueta 0), depois
    /// "sem pontuação" depois a pontuação; o salto só desempata dentro do mesmo caminho.
    fn comparar(&self, outra: &MaisFraca) -> Ordering {
        self.classe
            .cmp(&outra.classe)
            .then(self.sem_pontuacao.cmp(&outra.sem_pontuacao))
            .then(
                self.pontuacao
                    .partial_cmp(&outra.pontuacao)
                    .unwrap_or(Ordering::Equal),
            )
    }
}

fn mais_fraca(saltos: &[(Vec<&Aresta>, bool)]) -> Option<MaisFraca> {
    let mut fraca: Option<MaisFraca> = None;
    for (posicao, (arestas, _)) in saltos.iter().enumerate() {
        for aresta in arestas {
            for evidencia in aresta.evidencias() {
                let conf = evidencia.confianca.as_deref();
                let pontuacao = if conf == Some("EXTRACTED") {
                    None
                } else {
                    evidencia.pontuacao
                };
                let classe = match conf {
                    Some("EXTRACTED") => 3,
                    Some("INFERRED") => 2,
                    Some("AMBIGUOUS") => 1,
                    _ => 0,
                };
                let candidata = MaisFraca {
                    classe,
                    sem_pontuacao: pontuacao.is_none(),
                    pontuacao: pontuacao.unwrap_or(0.0),
                    salto: posicao + 1,
                    relacao: if aresta.relacao.is_empty() {
                        "related".into()
                    } else {
                        aresta.relacao.clone()
                    },
                    confianca: if classe > 0 {
                        conf.map(String::from)
                    } else {
                        None
                    },
                    pontuacao_exibida: pontuacao,
                };
                let troca = match &fraca {
                    None => true,
                    Some(atual) => {
                        candidata
                            .comparar(atual)
                            .then(candidata.salto.cmp(&atual.salto))
                            == Ordering::Less
                    }
                };
                if troca {
                    fraca = Some(candidata);
                }
            }
        }
    }
    fraca
}

/// Nós sem arquivo no meio do caminho (quase sempre um import de biblioteca que centenas de
/// arquivos usam): um caminho por ele é curto por acaso, não diz nada sobre as pontas.
fn penalidade(grafo: &Grafo, nos: &[usize]) -> usize {
    nos.iter()
        .skip(1)
        .take(nos.len().saturating_sub(2))
        .filter(|n| grafo.nos[**n].arquivo.is_none())
        .count()
}

fn saltos_do_caminho<'g>(grafo: &'g Grafo, nos: &[usize]) -> Vec<(Vec<&'g Aresta>, bool)> {
    nos.windows(2)
        .map(|par| arestas_do_salto(grafo, par[0], par[1]))
        .collect()
}

/// Entre os caminhos de mesmo tamanho, o de menor penalidade de nó sem arquivo e, no empate, o de
/// maior confiança (a do salto mais fraco). Empate total: o primeiro, em ordem de id.
fn escolher(grafo: &Grafo, caminhos: &[Vec<usize>]) -> usize {
    let mut melhor = 0usize;
    let mut chave_melhor: Option<(usize, Option<MaisFraca>)> = None;
    for (posicao, caminho) in caminhos.iter().enumerate() {
        let saltos = saltos_do_caminho(grafo, caminho);
        let chave = (penalidade(grafo, caminho), mais_fraca(&saltos));
        let melhor_agora = match &chave_melhor {
            None => true,
            Some((pen, fraca)) => match chave.0.cmp(pen) {
                Ordering::Less => true,
                Ordering::Greater => false,
                Ordering::Equal => match (&chave.1, fraca) {
                    (Some(a), Some(b)) => a.comparar(b) == Ordering::Greater,
                    (Some(_), None) => true,
                    _ => false,
                },
            },
        };
        if melhor_agora {
            melhor = posicao;
            chave_melhor = Some(chave);
        }
    }
    melhor
}

/// Acha o caminho mais curto entre dois nós já resolvidos.
pub fn achar_caminho(
    grafo: &Grafo,
    origem: usize,
    destino: usize,
    opcoes: &OpcoesCaminho,
) -> Option<Achado> {
    let (caminhos, cortado) = caminhos_mais_curtos(grafo, origem, destino, opcoes)?;
    let escolhido = escolher(grafo, &caminhos);
    Some(Achado {
        empatados: caminhos.len(),
        cortado,
        nos: caminhos[escolhido].clone(),
    })
}

fn formatar_caminho(grafo: &Grafo, achado: &Achado, opcoes: &OpcoesCaminho) -> String {
    let saltos = saltos_do_caminho(grafo, &achado.nos);
    let quantidade = achado.nos.len() - 1;
    let mut segmentos = vec![grafo.nos[achado.nos[0]].rotulo.clone()];
    for (posicao, (arestas, a_favor)) in saltos.iter().enumerate() {
        let relacoes: BTreeSet<&str> = arestas
            .iter()
            .map(|a| a.relacao.as_str())
            .filter(|r| !r.is_empty())
            .collect();
        let relacao = if relacoes.is_empty() {
            "related".to_string()
        } else {
            relacoes.into_iter().collect::<Vec<_>>().join("/")
        };
        let confiancas: BTreeSet<String> = arestas
            .iter()
            .flat_map(|a| a.evidencias())
            .filter(|e| e.confianca.is_some())
            .map(etiqueta)
            .collect();
        let confianca = if confiancas.is_empty() {
            String::new()
        } else {
            format!(
                " [{}]",
                confiancas.into_iter().collect::<Vec<_>>().join("/")
            )
        };
        let destino = &grafo.nos[achado.nos[posicao + 1]].rotulo;
        segmentos.push(if *a_favor {
            format!("--{relacao}{confianca}--> {destino}")
        } else {
            format!("<--{relacao}{confianca}-- {destino}")
        });
    }
    let mut texto = format!(
        "Caminho mais curto ({quantidade} {}{}):\n  {}\n",
        if quantidade == 1 { "salto" } else { "saltos" },
        if opcoes.sem_direcao {
            ", ignorando a direção das arestas"
        } else {
            ", seguindo a direção das arestas"
        },
        segmentos.join(" ")
    );
    texto.push_str("\nNós do caminho:\n");
    for (posicao, no) in achado.nos.iter().enumerate() {
        let n = &grafo.nos[*no];
        texto.push_str(&format!("  {}. {} ({})\n", posicao + 1, n.rotulo, lugar(n)));
    }
    if let Some(fraca) = mais_fraca(&saltos) {
        let linha = match &fraca.confianca {
            None => format!(
                "Confiança do caminho: desconhecida (salto {}: {} sem etiqueta de confiança)",
                fraca.salto, fraca.relacao
            ),
            Some(c) => {
                let pontuacao = fraca
                    .pontuacao_exibida
                    .map(|p| format!(", pontuação {p}"))
                    .unwrap_or_default();
                format!(
                    "Confiança do caminho: {c} (salto mais fraco {}: {}{pontuacao})",
                    fraca.salto, fraca.relacao
                )
            }
        };
        texto.push('\n');
        texto.push_str(&linha);
        if achado.empatados > 1 {
            texto.push_str(&format!(
                " (a mais forte entre {} caminhos de mesmo tamanho)",
                if achado.cortado {
                    format!("{}+", MAXIMO_CAMINHOS)
                } else {
                    achado.empatados.to_string()
                }
            ));
        }
        texto.push('\n');
    }
    texto
}

/// Caminho mais curto entre dois pontos do grafo, em texto. Nome ambíguo ou inexistente é erro;
/// "não há caminho" é resposta normal (o texto diz o que tentar).
pub fn consultar_caminho(
    grafo: &Grafo,
    de: &str,
    para: &str,
    opcoes: &OpcoesCaminho,
) -> Result<(Vec<usize>, String), String> {
    let origem = resolver_no(grafo, de, opcoes.incluir_ruido)
        .map_err(|e| format!("origem (`from`): {e}"))?;
    let destino = resolver_no(grafo, para, opcoes.incluir_ruido)
        .map_err(|e| format!("destino (`to`): {e}"))?;
    if origem == destino {
        return Err(format!(
            "\"{de}\" e \"{para}\" resolveram para o mesmo nó ({}): use nomes diferentes, `arquivo::símbolo` ou o id do nó.",
            descrever(grafo, origem)
        ));
    }
    let Some(achado) = achar_caminho(grafo, origem, destino, opcoes) else {
        let rotulo_origem = &grafo.nos[origem].rotulo;
        let rotulo_destino = &grafo.nos[destino].rotulo;
        let mut texto = if opcoes.sem_direcao {
            format!("Nenhum caminho entre \"{rotulo_origem}\" e \"{rotulo_destino}\".")
        } else {
            format!(
                "Nenhum caminho direcionado entre \"{rotulo_origem}\" e \"{rotulo_destino}\". Repita com `undirected: true` para ignorar a direção das arestas."
            )
        };
        if !opcoes.incluir_ruido {
            let com_ruido = OpcoesCaminho {
                incluir_ruido: true,
                ..opcoes.clone()
            };
            if achar_caminho(grafo, origem, destino, &com_ruido).is_some() {
                texto.push_str(
                    "\nSó existe caminho passando por ruído (biblioteca externa ou referência sem arquivo): repita com `include_noise: true`.",
                );
            }
        }
        return Ok((Vec::new(), texto));
    };
    let saltos = achado.nos.len() - 1;
    if saltos > MAXIMO_SALTOS {
        return Ok((
            Vec::new(),
            format!(
                "O caminho mais curto tem {saltos} saltos, acima do limite de {MAXIMO_SALTOS}: as pontas não são próximas no grafo."
            ),
        ));
    }
    let texto = formatar_caminho(grafo, &achado, opcoes);
    Ok((achado.nos, texto))
}

#[cfg(test)]
mod testes {
    use super::*;

    /// Grafo pequeno: dois `estado_app()` em arquivos diferentes, um arquivo com um símbolo e um
    /// método de mesmo nome, uma biblioteca externa e um nó sem arquivo.
    fn grafo() -> Grafo {
        Grafo::de_json(
            r#"{
          "nodes": [
            {"id": "lib_estado", "label": "estado_app()", "source_file": "src-tauri/src/lib.rs", "source_location": "L10", "file_type": "code", "community": 3, "community_name": "estado"},
            {"id": "x_estado", "label": "estado_app()", "source_file": "crates/x/src/lib.rs", "source_location": "L2", "file_type": "code"},
            {"id": "arq_main", "label": "main.rs", "source_file": "src-tauri/src/main.rs", "source_location": "L1", "file_type": "code"},
            {"id": "main_iniciar", "label": "iniciar()", "source_file": "src-tauri/src/main.rs", "source_location": "L5", "file_type": "code"},
            {"id": "main_novo_a", "label": ".novo()", "source_file": "src-tauri/src/main.rs", "source_location": "L20", "file_type": "code"},
            {"id": "main_novo_b", "label": ".novo()", "source_file": "src-tauri/src/main.rs", "source_location": "L30", "file_type": "code"},
            {"id": "tela", "label": "carregar()", "source_file": "ui/src/App.tsx", "source_location": "L20", "file_type": "code"},
            {"id": "teste", "label": "testa_estado()", "source_file": "src-tauri/tests/estado.rs", "source_location": "L3", "file_type": "code"},
            {"id": "ref_react", "label": "react", "source_file": "package.json", "file_type": "concept"},
            {"id": "solto", "label": "Solto", "source_file": "crates/x/src/solto.rs", "source_location": "L1", "file_type": "code"},
            {"id": "ilha", "label": "ilha()", "source_file": "crates/ilha/src/lib.rs", "source_location": "L1", "file_type": "code"}
          ],
          "links": [
            {"source": "main_iniciar", "target": "lib_estado", "relation": "calls", "confidence": "EXTRACTED", "confidence_score": 1.0, "source_file": "src-tauri/src/main.rs", "source_location": "L7"},
            {"source": "tela", "target": "main_iniciar", "relation": "calls", "confidence": "INFERRED", "confidence_score": 0.75, "source_file": "ui/src/App.tsx", "source_location": "L22"},
            {"source": "teste", "target": "lib_estado", "relation": "calls", "confidence": "EXTRACTED"},
            {"source": "arq_main", "target": "main_iniciar", "relation": "contains", "confidence": "EXTRACTED"},
            {"source": "ref_react", "target": "lib_estado", "relation": "imports"},
            {"source": "lib_estado", "target": "ref_react", "relation": "imports_from", "confidence": "EXTRACTED"},
            {"source": "lib_estado", "target": "solto", "relation": "references", "confidence": "EXTRACTED"},
            {"source": "teste", "target": "ref_react", "relation": "imports_from", "confidence": "EXTRACTED"},
            {"source": "ref_react", "target": "ilha", "relation": "imports", "confidence": "EXTRACTED"}
          ]
        }"#,
        )
        .unwrap()
    }

    // ---- code_node

    #[test]
    fn nome_em_dois_arquivos_recusa_e_lista_os_rivais() {
        let erro = resolver_no(&grafo(), "estado_app", false).unwrap_err();
        assert!(erro.contains("ambíguo"), "{erro}");
        assert!(erro.contains("2 nós em arquivos diferentes"), "{erro}");
        assert!(
            erro.contains("src-tauri/src/lib.rs::estado_app()"),
            "{erro}"
        );
        assert!(erro.contains("crates/x/src/lib.rs::estado_app()"), "{erro}");
        assert!(erro.contains("id: x_estado"), "{erro}");
    }

    #[test]
    fn arquivo_dois_pontos_simbolo_desfaz_a_ambiguidade() {
        let g = grafo();
        let n = resolver_no(&g, "src-tauri/src/lib.rs::estado_app", false).unwrap();
        assert_eq!(g.nos[n].id, "lib_estado");
        // Só o nome do arquivo (sufixo) e barras do Windows também valem.
        let n = resolver_no(&g, "x\\src\\lib.rs::estado_app()", false).unwrap();
        assert_eq!(g.nos[n].id, "x_estado");
        // Id exato vence qualquer camada.
        assert_eq!(resolver_no(&g, "lib_estado", false).unwrap(), 0);
    }

    #[test]
    fn arquivo_que_nao_define_o_simbolo_diz_onde_ele_existe() {
        let erro = resolver_no(&grafo(), "ui/src/App.tsx::estado_app", false).unwrap_err();
        assert!(erro.contains("não define"), "{erro}");
        assert!(erro.contains("definido em crates/x/src/lib.rs"), "{erro}");
    }

    #[test]
    fn varios_no_mesmo_arquivo_pedem_o_id_e_caminho_de_arquivo_nao_recusa() {
        let g = grafo();
        let erro = resolver_no(&g, "src-tauri/src/main.rs::novo", false).unwrap_err();
        assert!(erro.contains("ambíguo"), "{erro}");
        assert!(erro.contains("2 nós em src-tauri/src/main.rs"), "{erro}");
        assert!(erro.contains("id: main_novo_a"), "{erro}");
        // Pedido de arquivo: o nó do arquivo (L1, rótulo igual ao nome) vem na frente.
        let n = resolver_no(&g, "src-tauri/src/main.rs", false).unwrap();
        assert_eq!(g.nos[n].id, "arq_main");
    }

    #[test]
    fn prefixo_resolve_e_substring_e_so_quase_acerto() {
        let g = grafo();
        let n = resolver_no(&g, "carreg", false).unwrap();
        assert_eq!(g.nos[n].id, "tela");
        let erro = resolver_no(&g, "arregar", false).unwrap_err();
        assert!(erro.contains("estes nomes contêm o texto"), "{erro}");
        assert!(erro.contains("ui/src/App.tsx::carregar()"), "{erro}");
        let erro = resolver_no(&g, "nada_disso", false).unwrap_err();
        assert!(erro.contains("nenhum nó do grafo se chama"), "{erro}");
        assert!(resolver_no(&g, "  ", false).is_err());
    }

    #[test]
    fn ruido_fica_fora_por_padrao_e_o_erro_manda_usar_include_noise() {
        let g = grafo();
        let erro = resolver_no(&g, "react", false).unwrap_err();
        assert!(erro.contains("include_noise"), "{erro}");
        assert!(resolver_no(&g, "react", true).is_ok());
    }

    #[test]
    fn detalhes_trazem_arquivo_linha_tipo_comunidade_e_grau() {
        let g = grafo();
        let (_, texto) =
            consultar_no(&g, "src-tauri/src/lib.rs::estado_app", &OpcoesNo::default()).unwrap();
        assert!(texto.contains("Nó: estado_app()"), "{texto}");
        assert!(texto.contains("ID: lib_estado"), "{texto}");
        assert!(
            texto.contains("Arquivo: src-tauri/src/lib.rs:10"),
            "{texto}"
        );
        assert!(texto.contains("Tipo: code"), "{texto}");
        assert!(texto.contains("Comunidade: estado (#3)"), "{texto}");
        // Entrada: iniciar, testa_estado, react; saída: react, Solto.
        assert!(
            texto.contains("Grau: 5 (3 de entrada, 2 de saída)"),
            "{texto}"
        );
        assert!(
            texto.contains("<-- iniciar() (src-tauri/src/main.rs:5) [calls] [EXTRACTED] em src-tauri/src/main.rs:L7"),
            "{texto}"
        );
        assert!(
            texto.contains("--> Solto (crates/x/src/solto.rs:1) [references]"),
            "{texto}"
        );
    }

    #[test]
    fn ruido_sai_das_arestas_e_vira_contagem() {
        let g = grafo();
        let alvo = "src-tauri/src/lib.rs::estado_app";
        let (_, sem) = consultar_no(&g, alvo, &OpcoesNo::default()).unwrap();
        assert!(!sem.contains("--> react"), "{sem}");
        assert!(!sem.contains("<-- react"), "{sem}");
        assert!(
            sem.contains("2 aresta(s) para ruído fora da lista"),
            "{sem}"
        );
        let com = OpcoesNo {
            incluir_ruido: true,
            ..OpcoesNo::default()
        };
        let (_, com) = consultar_no(&g, alvo, &com).unwrap();
        assert!(com.contains("--> react"), "{com}");
        assert!(com.contains("<-- react"), "{com}");
    }

    #[test]
    fn filtro_de_relacao_e_limite() {
        let g = grafo();
        let alvo = "src-tauri/src/lib.rs::estado_app";
        let so_calls = OpcoesNo {
            relacao: Some("CALLS".into()),
            ..OpcoesNo::default()
        };
        let (_, texto) = consultar_no(&g, alvo, &so_calls).unwrap();
        assert!(texto.contains("[calls]"), "{texto}");
        assert!(!texto.contains("[references]"), "{texto}");
        assert!(texto.contains("Saem deste nó (0)"), "{texto}");
        assert!(texto.contains("Chegam neste nó (2)"), "{texto}");
        // Relação que o nó não tem: mostra as que ele tem.
        let nenhuma = OpcoesNo {
            relacao: Some("inherits".into()),
            ..OpcoesNo::default()
        };
        let (_, texto) = consultar_no(&g, alvo, &nenhuma).unwrap();
        assert!(
            texto.contains("Nenhuma aresta com relação contendo \"inherits\""),
            "{texto}"
        );
        assert!(texto.contains("calls (2)"), "{texto}");
        // Limite por sentido.
        let uma = OpcoesNo {
            limite: 1,
            ..OpcoesNo::default()
        };
        let (_, texto) = consultar_no(&g, alvo, &uma).unwrap();
        assert!(texto.contains("(+1 omitidas"), "{texto}");
    }

    // ---- code_path

    fn caminho(g: &Grafo, de: &str, para: &str, opcoes: &OpcoesCaminho) -> String {
        match consultar_caminho(g, de, para, opcoes) {
            Ok((_, texto)) => texto,
            Err(erro) => format!("ERRO {erro}"),
        }
    }

    #[test]
    fn caminho_segue_a_direcao_e_mostra_relacao_e_confianca() {
        let g = grafo();
        let texto = caminho(
            &g,
            "carregar",
            "src-tauri/src/lib.rs::estado_app",
            &OpcoesCaminho::default(),
        );
        assert!(texto.contains("Caminho mais curto (2 saltos"), "{texto}");
        assert!(
            texto.contains("carregar() --calls [INFERRED 0.75]--> iniciar() --calls [EXTRACTED]--> estado_app()"),
            "{texto}"
        );
        assert!(
            texto.contains(
                "Confiança do caminho: INFERRED (salto mais fraco 1: calls, pontuação 0.75)"
            ),
            "{texto}"
        );
        assert!(
            texto.contains("1. carregar() (ui/src/App.tsx:20)"),
            "{texto}"
        );
    }

    #[test]
    fn caminho_inexistente_sugere_undirected_e_nao_e_erro() {
        let g = grafo();
        let texto = caminho(
            &g,
            "src-tauri/src/lib.rs::estado_app",
            "carregar",
            &OpcoesCaminho::default(),
        );
        assert!(texto.contains("Nenhum caminho direcionado"), "{texto}");
        assert!(texto.contains("undirected: true"), "{texto}");
        let ignorando = OpcoesCaminho {
            sem_direcao: true,
            ..OpcoesCaminho::default()
        };
        let texto = caminho(
            &g,
            "src-tauri/src/lib.rs::estado_app",
            "carregar",
            &ignorando,
        );
        assert!(texto.contains("ignorando a direção"), "{texto}");
        assert!(
            texto.contains("estado_app() <--calls [EXTRACTED]-- iniciar() <--calls [INFERRED 0.75]-- carregar()"),
            "{texto}"
        );
        // Ponta sem ligação nenhuma: nem sem direção há caminho.
        let texto = caminho(&g, "carregar", "ilha", &ignorando);
        assert!(texto.starts_with("Nenhum caminho entre"), "{texto}");
    }

    #[test]
    fn caminho_por_ruido_so_com_include_noise() {
        let g = grafo();
        // teste -> react -> ilha existe, mas react é ruído.
        let sem = OpcoesCaminho::default();
        let texto = caminho(&g, "testa_estado", "ilha", &sem);
        assert!(texto.contains("Nenhum caminho direcionado"), "{texto}");
        assert!(texto.contains("passando por ruído"), "{texto}");
        let com = OpcoesCaminho {
            incluir_ruido: true,
            ..OpcoesCaminho::default()
        };
        let texto = caminho(&g, "testa_estado", "ilha", &com);
        assert!(texto.contains("testa_estado() --imports_from"), "{texto}");
        assert!(texto.contains("react"), "{texto}");
    }

    #[test]
    fn contains_tem_salto_de_volta_implicito_so_no_modo_direcionado() {
        let g = grafo();
        // iniciar() -> (contains ao contrário) main.rs: sem aresta gravada nesse sentido.
        let texto = caminho(
            &g,
            "iniciar",
            "src-tauri/src/main.rs",
            &OpcoesCaminho::default(),
        );
        assert!(
            texto.contains("iniciar() <--contains [EXTRACTED]-- main.rs"),
            "{texto}"
        );
    }

    #[test]
    fn mesmo_no_nome_ambiguo_e_limite_de_saltos() {
        let g = grafo();
        let texto = caminho(&g, "carregar", "carregar", &OpcoesCaminho::default());
        assert!(texto.starts_with("ERRO"), "{texto}");
        assert!(texto.contains("mesmo nó"), "{texto}");
        let texto = caminho(&g, "estado_app", "carregar", &OpcoesCaminho::default());
        assert!(
            texto.starts_with("ERRO origem (`from`): ambíguo"),
            "{texto}"
        );
        // Cadeia de 10 saltos: acima do limite.
        let mut nos = Vec::new();
        let mut ligacoes = Vec::new();
        for i in 0..=10 {
            nos.push(format!(
                r#"{{"id": "n{i}", "label": "no{i}()", "source_file": "a.rs", "source_location": "L{}", "file_type": "code"}}"#,
                i + 1
            ));
            if i > 0 {
                ligacoes.push(format!(
                    r#"{{"source": "n{}", "target": "n{i}", "relation": "calls", "confidence": "EXTRACTED"}}"#,
                    i - 1
                ));
            }
        }
        let g = Grafo::de_json(&format!(
            r#"{{"nodes": [{}], "links": [{}]}}"#,
            nos.join(","),
            ligacoes.join(",")
        ))
        .unwrap();
        let texto = caminho(&g, "no0", "no10", &OpcoesCaminho::default());
        assert!(texto.contains("10 saltos, acima do limite de 8"), "{texto}");
        let texto = caminho(&g, "no0", "no8", &OpcoesCaminho::default());
        assert!(texto.contains("Caminho mais curto (8 saltos"), "{texto}");
    }

    #[test]
    fn empate_escolhe_o_caminho_de_maior_confianca_e_evita_no_sem_arquivo() {
        let g = Grafo::de_json(
            r#"{
          "nodes": [
            {"id": "a", "label": "a()", "source_file": "a.rs", "source_location": "L1", "file_type": "code"},
            {"id": "b", "label": "b()", "source_file": "b.rs", "source_location": "L1", "file_type": "code"},
            {"id": "c", "label": "c()", "source_file": "c.rs", "source_location": "L1", "file_type": "code"},
            {"id": "d", "label": "d()", "source_file": "d.rs", "source_location": "L1", "file_type": "code"},
            {"id": "hub", "label": "hub", "file_type": "code"}
          ],
          "links": [
            {"source": "a", "target": "b", "relation": "calls", "confidence": "INFERRED", "confidence_score": 0.5},
            {"source": "b", "target": "d", "relation": "calls", "confidence": "EXTRACTED"},
            {"source": "a", "target": "c", "relation": "calls", "confidence": "EXTRACTED"},
            {"source": "c", "target": "d", "relation": "calls", "confidence": "EXTRACTED"},
            {"source": "a", "target": "hub", "relation": "imports_from", "confidence": "EXTRACTED"},
            {"source": "hub", "target": "d", "relation": "imports_from", "confidence": "EXTRACTED"}
          ]
        }"#,
        )
        .unwrap();
        // `hub` é nó sem arquivo (ruído): com ruído o caminho por ele perde pela penalidade.
        let com = OpcoesCaminho {
            incluir_ruido: true,
            ..OpcoesCaminho::default()
        };
        let texto = caminho(&g, "a", "d", &com);
        assert!(
            texto.contains("a() --calls [EXTRACTED]--> c() --calls [EXTRACTED]--> d()"),
            "{texto}"
        );
        assert!(texto.contains("Confiança do caminho: EXTRACTED"), "{texto}");
        assert!(texto.contains("a mais forte entre 3 caminhos"), "{texto}");
    }

    #[test]
    fn caixa_e_acentos_nao_atrapalham_e_run_minusculo_vence_o_maiusculo() {
        let g = Grafo::de_json(
            r#"{"nodes": [
              {"id": "u", "label": "Run", "source_file": "a.rs", "source_location": "L1", "file_type": "code"},
              {"id": "v", "label": "run", "source_file": "a.rs", "source_location": "L9", "file_type": "code"},
              {"id": "w", "label": "Configuração", "source_file": "b.rs", "source_location": "L1", "file_type": "code"}
            ], "links": []}"#,
        )
        .unwrap();
        assert_eq!(g.nos[resolver_no(&g, "run", false).unwrap()].id, "v");
        assert_eq!(g.nos[resolver_no(&g, "Run", false).unwrap()].id, "u");
        assert_eq!(
            g.nos[resolver_no(&g, "configuracao", false).unwrap()].id,
            "w"
        );
    }
}
