//! Jira e Confluence pelo `tools_run` (AIE-61): completa os argumentos que a API precisa para
//! devolver conteúdo e transforma a resposta crua (cabeçalhos, avatares, ADF) em texto curto, com
//! cada ticket ou página virando uma fonte numerada com link.

use serde_json::{json, Map, Value};

use crate::fontes::{texto_de_html, Achado, Link, Origem, TipoLink};

const BUSCA_JIRA: &str = "jira_search_for_issues_using_jql_enhanced_search_get";
const LER_TICKET: &str = "jira_get_issue";
const LER_PAGINA: &str = "confluence_get_page_by_id";

/// Sem `fields`, a busca do Jira devolve só os ids; sem `body_format`, a página vem sem texto.
pub fn completar_argumentos(id: &str, args: &mut Value) {
    let padroes: &[(&str, &str)] = match id {
        BUSCA_JIRA => &[
            ("fields", "summary,status,issuetype,assignee,priority,updated"),
            ("maxResults", "20"),
        ],
        LER_TICKET => &[(
            "fields",
            "summary,status,issuetype,assignee,reporter,priority,resolution,parent,created,updated,description,comment",
        )],
        LER_PAGINA => &[("body_format", "storage")],
        _ => return,
    };
    if let Some(mapa) = args.as_object_mut() {
        for (chave, valor) in padroes {
            mapa.entry(*chave).or_insert_with(|| json!(valor));
        }
    }
}

/// Os nomes de instância aceitos, lidos do erro de instância inválida da API.
pub fn instancias_aceitas(erro: &str) -> Option<Vec<String>> {
    let (antes, depois) = erro.split_once("must be one of: ")?;
    if !antes.contains("instance") {
        return None;
    }
    let fim = [". Missing", ".\"", ".\n"]
        .iter()
        .filter_map(|m| depois.find(m))
        .min()
        .unwrap_or(depois.len());
    let nomes: Vec<String> = depois[..fim]
        .trim_end_matches('.')
        .split(", ")
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect();
    (!nomes.is_empty()).then_some(nomes)
}

/// Os nomes que contêm, como palavras inteiras e em sequência, o que foi pedido.
pub fn instancias_que_combinam<'a>(pedida: &str, nomes: &'a [String]) -> Vec<&'a String> {
    let palavras = |t: &str| -> Vec<String> {
        t.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect()
    };
    let alvo = palavras(pedida);
    if alvo.iter().map(String::len).sum::<usize>() < 2 {
        return Vec::new();
    }
    nomes
        .iter()
        .filter(|n| {
            palavras(n)
                .windows(alvo.len())
                .any(|j| j == alvo.as_slice())
        })
        .collect()
}

/// Um item da resposta: o texto para o modelo e, quando há link, a fonte.
pub struct Item {
    pub fonte: Option<Achado>,
    pub texto: String,
}

/// A resposta de uma API já legível.
pub struct Legivel {
    pub itens: Vec<Item>,
    /// O que não é item: paginação ou o corpo limpo de outra API.
    pub resto: String,
}

/// Lê o envelope `{"status","ok","headers","json"}` das tools de API; `None` quando o texto não
/// é esse envelope (aí ele segue como veio).
pub fn legivel(texto: &str) -> Option<Legivel> {
    let envelope: Value = serde_json::from_str(texto.trim()).ok()?;
    let status = envelope.get("status")?.as_u64()?;
    let corpo = envelope.get("json").or_else(|| envelope.get("body"))?;
    let cortado = envelope.get("truncated").and_then(Value::as_bool) == Some(true);
    let sucesso = (200..300).contains(&status);
    let mut itens = Vec::new();
    let mut resto = Vec::new();
    if !sucesso {
        resto.push(format!("A API respondeu {status}: {}", limpar(corpo)));
    } else if let Some(lista) = corpo.get("issues").and_then(Value::as_array) {
        itens = lista.iter().filter_map(ticket).collect();
        if let Some(token) = corpo.get("nextPageToken").and_then(Value::as_str) {
            resto.push(format!(
                "Há mais tickets: repita com \"nextPageToken\": \"{token}\"."
            ));
        }
        if lista.is_empty() {
            resto.push("Nenhum ticket para esse JQL.".to_string());
        }
    } else if corpo.get("key").is_some() && corpo.get("fields").is_some() {
        itens.extend(ticket(corpo));
    } else if let Some(lista) = corpo
        .get("results")
        .and_then(Value::as_array)
        .filter(|l| l.iter().all(|r| r.get("title").is_some()))
    {
        let base = corpo.pointer("/_links/base").and_then(Value::as_str);
        itens = lista.iter().filter_map(|r| pagina(r, base)).collect();
        if let Some(proxima) = corpo.pointer("/_links/next").and_then(Value::as_str) {
            resto.push(format!("Há mais resultados. Próxima página: {proxima}"));
        }
        if lista.is_empty() {
            resto.push("Nenhum resultado.".to_string());
        }
    } else if corpo.get("title").is_some() && corpo.get("body").is_some() {
        let base = corpo.pointer("/_links/base").and_then(Value::as_str);
        itens.extend(pagina(corpo, base));
    }
    if itens.is_empty() && resto.is_empty() {
        resto.push(limpar(corpo).to_string());
    }
    if cortado {
        resto.push("A resposta veio cortada: peça menos itens ou menos campos.".to_string());
    }
    Some(Legivel {
        itens,
        resto: resto.join("\n"),
    })
}

fn texto_de<'a>(v: &'a Value, ponteiro: &str) -> Option<&'a str> {
    v.pointer(ponteiro)
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty())
}

fn fonte(titulo: String, trecho: &str, url: String) -> Option<Achado> {
    url.starts_with("https://").then(|| Achado {
        origem: Origem::Atlassian,
        titulo,
        trecho: crate::cortar(&trecho.replace('\n', " "), 300),
        link: Link {
            tipo: TipoLink::Url,
            alvo: url,
        },
        linha: None,
    })
}

fn ticket(t: &Value) -> Option<Item> {
    let chave = t.get("key")?.as_str()?;
    let campos = t.get("fields").cloned().unwrap_or_else(|| json!({}));
    let resumo = texto_de(&campos, "/summary").unwrap_or_default();
    let mut linhas = vec![format!("{chave}: {resumo}")];
    let mut dados = Vec::new();
    for (rotulo, ponteiro) in [
        ("tipo", "/issuetype/name"),
        ("status", "/status/name"),
        ("responsável", "/assignee/displayName"),
        ("relator", "/reporter/displayName"),
        ("prioridade", "/priority/name"),
        ("resolução", "/resolution/name"),
        ("pai", "/parent/key"),
        ("criado", "/created"),
        ("atualizado", "/updated"),
    ] {
        if let Some(valor) = texto_de(&campos, ponteiro) {
            dados.push(format!("{rotulo}: {valor}"));
        }
    }
    if !dados.is_empty() {
        linhas.push(dados.join(" | "));
    }
    if let Some(descricao) = campos.get("description").filter(|d| !d.is_null()) {
        linhas.push(format!("Descrição:\n{}", texto_corrido(descricao)));
    }
    for c in campos
        .pointer("/comment/comments")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        linhas.push(format!(
            "Comentário de {} em {}:\n{}",
            texto_de(c, "/author/displayName").unwrap_or("?"),
            texto_de(c, "/created").unwrap_or("?"),
            c.get("body").map(texto_corrido).unwrap_or_default()
        ));
    }
    // Campos pedidos além dos conhecidos (customizados, etiquetas...).
    const CONHECIDOS: [&str; 12] = [
        "summary",
        "issuetype",
        "status",
        "assignee",
        "reporter",
        "priority",
        "resolution",
        "parent",
        "created",
        "updated",
        "description",
        "comment",
    ];
    for (nome, valor) in campos.as_object().into_iter().flatten() {
        let vazio = valor.is_null() || valor.as_array().is_some_and(Vec::is_empty);
        if !CONHECIDOS.contains(&nome.as_str()) && !vazio {
            linhas.push(format!("{nome}: {}", limpar(valor)));
        }
    }
    let texto = linhas.join("\n");
    // `self` aponta para a API; no endereço do próprio site, o ticket abre em /browse.
    let url = t
        .get("self")
        .and_then(Value::as_str)
        .and_then(|s| s.split_once("/rest/"))
        .filter(|(site, _)| !site.contains("api.atlassian.com"))
        .map(|(site, _)| format!("{site}/browse/{chave}"))
        .unwrap_or_default();
    Some(Item {
        fonte: fonte(format!("{chave}: {resumo} (Jira)"), &texto, url),
        texto,
    })
}

fn pagina(p: &Value, base: Option<&str>) -> Option<Item> {
    let titulo = p.get("title")?.as_str()?;
    let id = p.get("id").map(|i| match i {
        Value::String(s) => s.clone(),
        outro => outro.to_string(),
    });
    let mut texto = titulo.to_string();
    if let Some(id) = &id {
        texto.push_str(&format!(" (id da página: {id})"));
    }
    if let Some(html) =
        texto_de(p, "/body/storage/value").or_else(|| texto_de(p, "/body/view/value"))
    {
        texto.push('\n');
        texto.push_str(&texto_de_html(html));
    } else if let Some(trecho) = texto_de(p, "/excerpt") {
        texto.push_str(&format!(" — {}", texto_de_html(trecho)));
    }
    let url = match (base, texto_de(p, "/_links/webui")) {
        (Some(base), Some(caminho)) => format!("{base}{caminho}"),
        _ => String::new(),
    };
    Some(Item {
        fonte: fonte(format!("{titulo} (Confluence)"), &texto, url),
        texto,
    })
}

/// Texto de um documento ADF do Atlassian (descrições e comentários); texto simples passa igual.
fn texto_corrido(v: &Value) -> String {
    fn juntar(v: &Value, saida: &mut String) {
        if let Some(t) = v.get("text").and_then(Value::as_str) {
            saida.push_str(t);
        }
        let tipo = v.get("type").and_then(Value::as_str).unwrap_or_default();
        match tipo {
            "hardBreak" => saida.push('\n'),
            "mention" | "emoji" | "status" => {
                if let Some(t) = v.pointer("/attrs/text").and_then(Value::as_str) {
                    saida.push_str(t);
                }
            }
            "inlineCard" | "blockCard" => {
                if let Some(u) = v.pointer("/attrs/url").and_then(Value::as_str) {
                    saida.push_str(u);
                }
            }
            "listItem" => saida.push_str("- "),
            "tableCell" | "tableHeader" => saida.push_str("| "),
            _ => {}
        }
        for filho in v
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            juntar(filho, saida);
        }
        if matches!(tipo, "paragraph" | "heading" | "codeBlock" | "tableRow")
            && !saida.ends_with('\n')
        {
            saida.push('\n');
        }
    }
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    let mut saida = String::new();
    juntar(v, &mut saida);
    saida.trim().to_string()
}

/// Tira o que só ocupa contexto: endereços internos da API, avatares, campos vazios.
fn limpar(v: &Value) -> Value {
    const RUIDO: [&str; 6] = [
        "self",
        "avatarUrls",
        "iconUrl",
        "avatarId",
        "_expandable",
        "expand",
    ];
    match v {
        Value::Object(mapa) if mapa.get("type").and_then(Value::as_str) == Some("doc") => {
            Value::String(texto_corrido(v))
        }
        Value::Object(mapa) => Value::Object(
            mapa.iter()
                .filter(|(k, x)| !RUIDO.contains(&k.as_str()) && !x.is_null())
                .map(|(k, x)| (k.clone(), limpar(x)))
                .collect::<Map<_, _>>(),
        ),
        Value::Array(itens) => Value::Array(itens.iter().map(limpar).collect()),
        outro => outro.clone(),
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn envelope(corpo: Value) -> String {
        json!({"status": 200, "ok": true, "headers": {"x-ratelimit-limit": "350"}, "json": corpo, "truncated": false})
            .to_string()
    }

    #[test]
    fn completa_o_que_a_api_precisa_sem_trocar_o_pedido() {
        let mut a = json!({"instance": "X", "jql": "text ~ \"a\"", "maxResults": "5"});
        completar_argumentos(BUSCA_JIRA, &mut a);
        assert_eq!(a["maxResults"], "5");
        assert!(a["fields"].as_str().unwrap().contains("summary"));
        let mut p = json!({"instance": "X", "id": "1"});
        completar_argumentos(LER_PAGINA, &mut p);
        assert_eq!(p["body_format"], "storage");
        let mut outra = json!({});
        completar_argumentos("git_log", &mut outra);
        assert_eq!(outra, json!({}));
    }

    #[test]
    fn instancia_incompleta_so_se_completa_quando_ha_uma() {
        let erro = r#"{"ok":false,"error":{"code":"invalid_argument","message":"\"instance\" must be one of: Atlassian - Alfa, Jira Access - Alfa Tech, Jira Access - Beta. Missing required argument \"instance\"."}}"#;
        let nomes = instancias_aceitas(erro).unwrap();
        assert_eq!(nomes.len(), 3);
        assert_eq!(nomes[2], "Jira Access - Beta");
        assert_eq!(
            instancias_que_combinam("beta", &nomes),
            ["Jira Access - Beta"]
        );
        assert_eq!(instancias_que_combinam("Alfa", &nomes).len(), 2);
        for nada in ["?", "<INSTÂNCIA>", "Bet", ""] {
            assert!(instancias_que_combinam(nada, &nomes).is_empty(), "{nada}");
        }
        assert!(instancias_aceitas("\"state\" must be one of: a, b.").is_none());
    }

    #[test]
    fn busca_do_jira_vira_fontes_com_link() {
        let r = legivel(&envelope(json!({
            "issues": [{"key": "ABC-1", "self": "https://x.atlassian.net/rest/api/3/issue/1",
                "fields": {"summary": "Falha no login", "status": {"name": "Em Andamento", "iconUrl": "u"},
                    "labels": [], "customfield_1": {"value": "Alta", "self": "https://x"}}}],
            "nextPageToken": "t2"
        })))
        .unwrap();
        let item = &r.itens[0];
        assert!(item
            .texto
            .starts_with("ABC-1: Falha no login\nstatus: Em Andamento"));
        assert!(item.texto.contains("customfield_1: {\"value\":\"Alta\"}"));
        assert!(!item.texto.contains("labels"));
        let f = item.fonte.as_ref().unwrap();
        assert_eq!(f.link.alvo, "https://x.atlassian.net/browse/ABC-1");
        assert_eq!(f.origem, Origem::Atlassian);
        assert!(r.resto.contains("\"nextPageToken\": \"t2\""));
    }

    #[test]
    fn ticket_le_descricao_e_comentarios_em_adf() {
        let doc = |t: &str| json!({"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": t}]}]});
        let r = legivel(&envelope(json!({
            "key": "ABC-2", "self": "https://api.atlassian.com/ex/jira/1/rest/api/3/issue/2",
            "fields": {"summary": "S", "description": doc("passo um"),
                "comment": {"comments": [{"author": {"displayName": "Ana"}, "created": "2026-11-01", "body": doc("ok")}]}}
        })))
        .unwrap();
        let item = &r.itens[0];
        assert!(item.texto.contains("Descrição:\npasso um"));
        assert!(item.texto.contains("Comentário de Ana em 2026-11-01:\nok"));
        // O endereço do gateway não abre no navegador: sem link inventado.
        assert!(item.fonte.is_none());
    }

    #[test]
    fn confluence_busca_e_pagina() {
        let busca = legivel(&envelope(json!({
            "results": [{"id": "9", "title": "Guia", "_links": {"webui": "/spaces/A/pages/9"}}],
            "_links": {"base": "https://x.atlassian.net/wiki"}
        })))
        .unwrap();
        assert_eq!(
            busca.itens[0].fonte.as_ref().unwrap().link.alvo,
            "https://x.atlassian.net/wiki/spaces/A/pages/9"
        );
        assert!(busca.itens[0].texto.contains("id da página: 9"));
        let pagina = legivel(&envelope(json!({
            "id": "9", "title": "Guia", "body": {"storage": {"value": "<h1>Passo</h1><p>Rodar &amp; testar</p>"}},
            "_links": {"base": "https://x.atlassian.net/wiki", "webui": "/spaces/A/pages/9"}
        })))
        .unwrap();
        assert!(pagina.itens[0].texto.contains("Passo Rodar & testar"));
    }

    #[test]
    fn erro_e_outras_apis_vem_limpos_e_o_resto_passa_igual() {
        let erro = legivel(
            &json!({"status": 400, "ok": false, "headers": {}, "json": {"errorMessages": ["JQL sem filtro"]}})
                .to_string(),
        )
        .unwrap();
        assert!(erro.resto.contains("400") && erro.resto.contains("JQL sem filtro"));
        let outra = legivel(&envelope(
            json!({"values": [{"name": "repo", "self": "https://x"}]}),
        ))
        .unwrap();
        assert_eq!(outra.resto, r#"{"values":[{"name":"repo"}]}"#);
        assert!(legivel("feito").is_none());
        assert!(legivel(r#"{"resultados": []}"#).is_none());
    }
}
