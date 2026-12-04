//! Tools MCP do módulo Sticky Notes e Foco (AIE-47): `sticky_create`, `sticky_list`,
//! `focus_task_create`, `focus_task_list` e `focus_task_update`. Regras puras sobre [`Notas`] e
//! [`Foco`] (as mesmas dos comandos da interface), com o "agora" como parâmetro para os testes.
//! As respostas são JSON enxuto: só os campos úteis, nulos omitidos, listas paginadas.
//! Contrato: `docs/adr/0017-tools-mcp-sticky-e-foco.md`.

use std::path::PathBuf;

use ai_ecosystem_core::config::ConfigSticky;
use chrono::{DateTime, Days, FixedOffset, NaiveDate};
use serde_json::{json, Map, Value};

use crate::alca::AvisoSticky;
use crate::foco::Foco;
use crate::horario;
use crate::notas::Notas;
use crate::timer;
use crate::tipos::{EstadoFoco, NotaAdesiva, TarefaFoco, COR_MAXIMA};

pub const TOOL_STICKY_CREATE: &str = "sticky_create";
pub const TOOL_STICKY_LIST: &str = "sticky_list";
pub const TOOL_FOCUS_CREATE: &str = "focus_task_create";
pub const TOOL_FOCUS_LIST: &str = "focus_task_list";
pub const TOOL_FOCUS_UPDATE: &str = "focus_task_update";

/// Ids das tools do módulo, na ordem do `tools.json`.
pub const TOOLS: &[&str] = &[
    TOOL_STICKY_CREATE,
    TOOL_STICKY_LIST,
    TOOL_FOCUS_CREATE,
    TOOL_FOCUS_LIST,
    TOOL_FOCUS_UPDATE,
];

/// Itens por página quando `limit` não vem.
pub const LIMITE_PADRAO: usize = 20;
/// Maior `limit` aceito.
pub const LIMITE_MAXIMO: usize = 100;
/// Tamanho padrão do corpo em `sticky_list` com `include_body`.
pub const CORPO_PADRAO: usize = 400;
/// Maior `body_max_chars` aceito.
const CORPO_MAXIMO: usize = 5000;

/// Onde as tools trabalham: cofre, pasta de dados (timer) e configuração do módulo.
#[derive(Debug, Clone)]
pub struct ContextoSticky {
    pub cofre: PathBuf,
    pub pasta_dados: PathBuf,
    pub config: ConfigSticky,
}

/// Resultado de uma tool: o JSON devolvido à IA e, se algo mudou, o aviso para o app.
#[derive(Debug, Clone)]
pub struct Resposta {
    pub json: Value,
    pub aviso: Option<AvisoSticky>,
}

impl Resposta {
    fn leitura(json: Value) -> Self {
        Self { json, aviso: None }
    }
}

/// Executa a tool. O erro é a mensagem para a IA (sem o prefixo `Error:`).
pub fn executar(
    ctx: &ContextoSticky,
    tool: &str,
    args: &Value,
    agora: DateTime<FixedOffset>,
) -> Result<Resposta, String> {
    if !args.is_object() && !args.is_null() {
        return Err("os argumentos precisam ser um objeto JSON.".to_string());
    }
    match tool {
        TOOL_STICKY_CREATE => sticky_create(ctx, args, agora),
        TOOL_STICKY_LIST => sticky_list(ctx, args),
        TOOL_FOCUS_CREATE => focus_task_create(ctx, args, agora),
        TOOL_FOCUS_LIST => focus_task_list(ctx, args, agora),
        TOOL_FOCUS_UPDATE => focus_task_update(ctx, args, agora),
        outra => Err(format!(
            "tool desconhecida no módulo Sticky Notes e Foco: {outra}"
        )),
    }
}

// ---- Argumentos ----

fn valor<'a>(args: &'a Value, nome: &str) -> Option<&'a Value> {
    args.get(nome).filter(|v| !v.is_null())
}

fn texto_opcional(args: &Value, nome: &str) -> Result<Option<String>, String> {
    match valor(args, nome) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("o argumento `{nome}` precisa ser texto.")),
    }
}

fn texto_obrigatorio(args: &Value, nome: &str, exemplo: &str) -> Result<String, String> {
    match texto_opcional(args, nome)? {
        Some(s) if !s.trim().is_empty() => Ok(s),
        Some(_) => Err(format!("o argumento `{nome}` não pode ficar vazio.")),
        None => Err(format!(
            "falta o argumento `{nome}`. Exemplo de chamada: {exemplo}"
        )),
    }
}

fn inteiro_opcional(args: &Value, nome: &str) -> Result<Option<u64>, String> {
    match valor(args, nome) {
        None => Ok(None),
        Some(v) => v.as_u64().map(Some).ok_or_else(|| {
            format!("o argumento `{nome}` precisa ser um número inteiro maior ou igual a 0.")
        }),
    }
}

fn indice_opcional(args: &Value, nome: &str) -> Result<Option<usize>, String> {
    Ok(inteiro_opcional(args, nome)?.map(|n| usize::try_from(n).unwrap_or(usize::MAX)))
}

fn duracao_opcional(args: &Value, nome: &str) -> Result<Option<u32>, String> {
    match inteiro_opcional(args, nome)? {
        None => Ok(None),
        Some(n) => u32::try_from(n)
            .ok()
            .filter(|m| *m >= 1)
            .map(Some)
            .ok_or_else(|| format!("o argumento `{nome}` precisa estar entre 1 e 1440.")),
    }
}

fn cor_opcional(args: &Value) -> Result<Option<u8>, String> {
    match inteiro_opcional(args, "color")? {
        None => Ok(None),
        Some(n) if n <= u64::from(COR_MAXIMA) => Ok(Some(n as u8)),
        Some(_) => Err(format!(
            "o argumento `color` precisa estar entre 0 e {COR_MAXIMA}."
        )),
    }
}

fn booleano(args: &Value, nome: &str) -> Result<bool, String> {
    match valor(args, nome) {
        None => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("o argumento `{nome}` precisa ser true ou false.")),
    }
}

/// `limit` e `offset` com os padrões e o teto.
fn paginacao(args: &Value) -> Result<(usize, usize), String> {
    let limite = match indice_opcional(args, "limit")? {
        None => LIMITE_PADRAO,
        Some(0) => return Err("o argumento `limit` precisa ser pelo menos 1.".to_string()),
        Some(n) => n.min(LIMITE_MAXIMO),
    };
    let inicio = indice_opcional(args, "offset")?.unwrap_or(0);
    Ok((limite, inicio))
}

/// Uma página da lista: `{total, items, next_offset?}`.
fn pagina(itens: Vec<Value>, limite: usize, inicio: usize) -> Value {
    let total = itens.len();
    let pedaco: Vec<Value> = itens.into_iter().skip(inicio).take(limite).collect();
    let mut saida = Map::new();
    saida.insert("total".into(), json!(total));
    saida.insert("items".into(), Value::Array(pedaco));
    if inicio.saturating_add(limite) < total {
        saida.insert("next_offset".into(), json!(inicio + limite));
    }
    Value::Object(saida)
}

/// `2026-11-26T10:42:13.456-03:00` vira `2026-11-26 10:42` (data e hora locais, sem fuso).
fn data_hora_curta(iso: &str) -> String {
    iso.chars()
        .take(16)
        .collect::<String>()
        .replacen('T', " ", 1)
}

fn cortar(texto: &str, maximo: usize) -> String {
    if texto.chars().count() <= maximo {
        return texto.to_string();
    }
    let mut cortado: String = texto.chars().take(maximo).collect();
    cortado.push('…');
    cortado
}

fn erro<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

fn notas(ctx: &ContextoSticky) -> Result<Notas, String> {
    Notas::novo(&ctx.cofre, &ctx.config.pasta).map_err(erro)
}

fn foco(ctx: &ContextoSticky) -> Result<Foco, String> {
    Foco::novo(
        &ctx.cofre,
        &ctx.config.pasta,
        &ctx.pasta_dados,
        ctx.config.duracao_padrao_min,
    )
    .map_err(erro)
}

// ---- Sticky notes ----

const EXEMPLO_STICKY: &str =
    r#"{"text": "Ligar para o fornecedor\n\n- [ ] pedir prazo", "color": 2}"#;

fn sticky_create(
    ctx: &ContextoSticky,
    args: &Value,
    agora: DateTime<FixedOffset>,
) -> Result<Resposta, String> {
    let texto = texto_obrigatorio(args, "text", EXEMPLO_STICKY)?;
    let cor = cor_opcional(args)?;
    let nota = notas(ctx)?
        .criar_com_corpo(&texto, cor, agora)
        .map_err(erro)?;
    let json = json!({
        "id": nota.id,
        "path": nota.caminho,
        "title": nota.titulo,
        "color": nota.cor,
    });
    Ok(Resposta {
        json,
        aviso: Some(AvisoSticky::Nota(nota)),
    })
}

fn sticky_list(ctx: &ContextoSticky, args: &Value) -> Result<Resposta, String> {
    let arquivadas = texto_opcional(args, "archived")?.unwrap_or_else(|| "exclude".to_string());
    if !matches!(arquivadas.as_str(), "exclude" | "only" | "include") {
        return Err(
            "o argumento `archived` precisa ser 'exclude', 'only' ou 'include'.".to_string(),
        );
    }
    let consulta = texto_opcional(args, "query")?
        .map(|q| q.trim().to_lowercase())
        .filter(|q| !q.is_empty());
    let cor = cor_opcional(args)?;
    let com_corpo = booleano(args, "include_body")?;
    let corpo_max = match indice_opcional(args, "body_max_chars")? {
        None => CORPO_PADRAO,
        Some(0) => return Err("o argumento `body_max_chars` precisa ser pelo menos 1.".to_string()),
        Some(n) => n.min(CORPO_MAXIMO),
    };
    let (limite, inicio) = paginacao(args)?;

    let itens: Vec<Value> = notas(ctx)?
        .listar()
        .map_err(erro)?
        .into_iter()
        .filter(|n| match arquivadas.as_str() {
            "only" => n.arquivada,
            "include" => true,
            _ => !n.arquivada,
        })
        .filter(|n| cor.is_none_or(|c| n.cor == c))
        .filter(|n| {
            consulta.as_ref().is_none_or(|q| {
                n.titulo.to_lowercase().contains(q) || n.corpo.to_lowercase().contains(q)
            })
        })
        .map(|n| item_nota(&n, com_corpo.then_some(corpo_max)))
        .collect();
    Ok(Resposta::leitura(pagina(itens, limite, inicio)))
}

fn item_nota(nota: &NotaAdesiva, corpo_max: Option<usize>) -> Value {
    let mut item = Map::new();
    item.insert("id".into(), json!(nota.id));
    item.insert("title".into(), json!(nota.titulo));
    item.insert("color".into(), json!(nota.cor));
    item.insert(
        "updated".into(),
        json!(data_hora_curta(&nota.atualizada_em)),
    );
    if nota.arquivada {
        item.insert("archived".into(), json!(true));
    }
    if let Some(maximo) = corpo_max {
        item.insert("body".into(), json!(cortar(nota.corpo.trim(), maximo)));
    }
    Value::Object(item)
}

// ---- Fila de Foco ----

const EXEMPLO_FOCO: &str =
    r#"{"title": "Revisar o PR do Clonador", "duration_min": 30, "time": "15:30"}"#;

/// `time` aceita texto `HH:MM`; vazio ou nulo é sem horário.
fn horario_opcional(args: &Value) -> Result<Option<String>, String> {
    let texto = texto_opcional(args, "time")?;
    horario::validar(texto.as_deref()).map_err(erro)
}

fn focus_task_create(
    ctx: &ContextoSticky,
    args: &Value,
    agora: DateTime<FixedOffset>,
) -> Result<Resposta, String> {
    let titulo = texto_obrigatorio(args, "title", EXEMPLO_FOCO)?;
    let duracao = duracao_opcional(args, "duration_min")?;
    let hora = horario_opcional(args)?;
    let posicao = indice_opcional(args, "position")?;

    let foco = foco(ctx)?;
    let mut estado = foco
        .adicionar(&titulo, duracao, hora.as_deref(), agora)
        .map_err(erro)?;
    let ultimo = estado.fila.pendentes.len().saturating_sub(1);
    let gravado = estado.fila.pendentes[ultimo].titulo.clone();
    let mut indice = ultimo;
    if let Some(destino) = posicao.filter(|p| *p < ultimo) {
        estado = foco.mover(ultimo, destino, &gravado, agora).map_err(erro)?;
        indice = destino;
    }
    let json = json!({
        "index": indice,
        "title": gravado,
        "pending": estado.fila.pendentes.len(),
    });
    Ok(Resposta {
        json,
        aviso: Some(AvisoSticky::Foco(estado)),
    })
}

/// Dia pedido em `date`: `today`, `yesterday` ou `AAAA-MM-DD`.
fn dia_do_filtro(texto: &str, agora: DateTime<FixedOffset>) -> Result<NaiveDate, String> {
    let hoje = agora.date_naive();
    match texto.trim().to_lowercase().as_str() {
        "today" | "hoje" => Ok(hoje),
        "yesterday" | "ontem" => hoje
            .checked_sub_days(Days::new(1))
            .ok_or_else(|| "data fora do intervalo.".to_string()),
        outro => NaiveDate::parse_from_str(outro, "%Y-%m-%d").map_err(|_| {
            "o argumento `date` precisa ser 'today', 'yesterday' ou AAAA-MM-DD.".to_string()
        }),
    }
}

fn item_pendente(indice: usize, tarefa: &TarefaFoco, agora: DateTime<FixedOffset>) -> Value {
    let mut item = Map::new();
    item.insert("index".into(), json!(indice));
    item.insert("title".into(), json!(tarefa.titulo));
    if let Some(minutos) = tarefa.duracao_min {
        item.insert("duration_min".into(), json!(minutos));
    }
    if let Some(hora) = &tarefa.horario {
        item.insert("time".into(), json!(hora));
        if horario::chegou(hora, agora) {
            item.insert("late".into(), json!(true));
        }
    }
    Value::Object(item)
}

/// Timer da tarefa atual, se houver: estado e minutos restantes (negativo: esgotou).
fn atual(estado: &EstadoFoco) -> Option<Value> {
    let timer = estado.timer.as_ref()?;
    let restante = timer::restante_seg(timer, estado.agora_ms);
    let minutos = if restante >= 0 {
        (restante + 59) / 60
    } else {
        restante / 60
    };
    Some(json!({
        "title": timer.titulo,
        "timer": if timer::rodando(timer) { "running" } else { "paused" },
        "remaining_min": minutos,
    }))
}

fn focus_task_list(
    ctx: &ContextoSticky,
    args: &Value,
    agora: DateTime<FixedOffset>,
) -> Result<Resposta, String> {
    let situacao = texto_opcional(args, "status")?.unwrap_or_else(|| "pending".to_string());
    if !matches!(situacao.as_str(), "pending" | "done" | "all") {
        return Err("o argumento `status` precisa ser 'pending', 'done' ou 'all'.".to_string());
    }
    let dia = texto_opcional(args, "date")?
        .filter(|d| !d.trim().is_empty())
        .map(|d| dia_do_filtro(&d, agora))
        .transpose()?;
    let (limite, inicio) = paginacao(args)?;
    let estado = foco(ctx)?.estado(agora).map_err(erro)?;

    let mut saida = Map::new();
    if situacao != "done" {
        let itens = estado
            .fila
            .pendentes
            .iter()
            .enumerate()
            .map(|(i, t)| item_pendente(i, t, agora))
            .collect();
        saida.insert("pending".into(), pagina(itens, limite, inicio));
        if let Some(corrente) = atual(&estado) {
            saida.insert("current".into(), corrente);
        }
    }
    if situacao != "pending" {
        let prefixo = dia.map(|d| d.format("%Y-%m-%d").to_string());
        let itens = estado
            .fila
            .concluidas
            .iter()
            .filter(|c| {
                prefixo
                    .as_ref()
                    .is_none_or(|p| c.concluida_em.starts_with(p.as_str()))
            })
            .map(|c| {
                let mut item = Map::new();
                item.insert("title".into(), json!(c.titulo));
                item.insert("done_at".into(), json!(data_hora_curta(&c.concluida_em)));
                item.insert("spent_min".into(), json!(c.gasto_min));
                if let Some(minutos) = c.duracao_min {
                    item.insert("duration_min".into(), json!(minutos));
                }
                Value::Object(item)
            })
            .collect();
        saida.insert("done".into(), pagina(itens, limite, inicio));
    }
    Ok(Resposta::leitura(Value::Object(saida)))
}

const EXEMPLO_UPDATE: &str =
    r#"{"index": 0, "action": "complete", "expected_title": "Revisar o PR do Clonador"}"#;

fn focus_task_update(
    ctx: &ContextoSticky,
    args: &Value,
    agora: DateTime<FixedOffset>,
) -> Result<Resposta, String> {
    let indice = indice_opcional(args, "index")?.ok_or_else(|| {
        format!("falta o argumento `index`. Exemplo de chamada: {EXEMPLO_UPDATE}")
    })?;
    let acao = texto_obrigatorio(args, "action", EXEMPLO_UPDATE)?;
    let foco = foco(ctx)?;
    let antes = foco.estado(agora).map_err(erro)?;
    let pendentes = &antes.fila.pendentes;
    let tarefa = pendentes.get(indice).ok_or_else(|| {
        format!(
            "não há tarefa pendente no índice {indice} (a fila tem {} pendente(s)). Consulte focus_task_list.",
            pendentes.len()
        )
    })?;
    let esperado = texto_opcional(args, "expected_title")?.unwrap_or_else(|| tarefa.titulo.clone());

    let (estado, indice_final, titulo) = match acao.as_str() {
        "complete" => {
            let estado = foco
                .concluir_indice(indice, &esperado, agora)
                .map_err(erro)?;
            (estado, indice, esperado)
        }
        "move" => {
            let destino = indice_opcional(args, "to")?.ok_or_else(|| {
                "a ação 'move' precisa do argumento `to` (nova posição, 0 = topo).".to_string()
            })?;
            let estado = foco
                .mover(indice, destino, &esperado, agora)
                .map_err(erro)?;
            let final_ = destino.min(estado.fila.pendentes.len().saturating_sub(1));
            (estado, final_, esperado)
        }
        "edit" => {
            let tem = |nome: &str| args.get(nome).is_some();
            if !tem("title") && !tem("duration_min") && !tem("time") {
                return Err(
                    "a ação 'edit' precisa de pelo menos um entre `title`, `duration_min` e `time`."
                        .to_string(),
                );
            }
            let titulo = match texto_opcional(args, "title")? {
                Some(t) => t,
                None => tarefa.titulo.clone(),
            };
            let duracao = if tem("duration_min") {
                duracao_opcional(args, "duration_min")?
            } else {
                tarefa.duracao_min
            };
            let hora = if tem("time") {
                horario_opcional(args)?
            } else {
                tarefa.horario.clone()
            };
            let estado = foco
                .editar(indice, &esperado, &titulo, duracao, hora.as_deref(), agora)
                .map_err(erro)?;
            let gravado = estado
                .fila
                .pendentes
                .get(indice)
                .map(|t| t.titulo.clone())
                .unwrap_or(titulo);
            (estado, indice, gravado)
        }
        outra => {
            return Err(format!(
                "ação desconhecida: '{outra}'. Use 'complete', 'move' ou 'edit'."
            ))
        }
    };
    let json = json!({
        "action": acao,
        "index": indice_final,
        "title": titulo,
        "pending": estado.fila.pendentes.len(),
    });
    Ok(Resposta {
        json,
        aviso: Some(AvisoSticky::Foco(estado)),
    })
}
