//! Conversa com o modelo: o trait [`Gerador`] (IA local, Claude Code ou Antigravity) e o cliente
//! do `llama-server` pela API compatível com OpenAI.

use std::io::{BufRead, BufReader};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};

use crate::raciocinio::{
    eh_ilimitado, estimar_tokens, separar_raciocinio, CotaPergunta, ResultadoTeste, MINIMO_CHAMADA,
};

/// Papel de uma mensagem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Papel {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Mensagem {
    pub role: Papel,
    pub content: String,
}

impl Mensagem {
    pub fn sistema(texto: impl Into<String>) -> Self {
        Self {
            role: Papel::System,
            content: texto.into(),
        }
    }
    pub fn usuario(texto: impl Into<String>) -> Self {
        Self {
            role: Papel::User,
            content: texto.into(),
        }
    }
    pub fn assistente(texto: impl Into<String>) -> Self {
        Self {
            role: Papel::Assistant,
            content: texto.into(),
        }
    }
}

/// Resposta de uma chamada ao modelo, com o raciocínio quando o motor o devolve (AIE-71).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Geracao {
    /// Texto da resposta, sem o raciocínio.
    pub texto: String,
    /// Raciocínio que o modelo expôs nesta chamada (sem máscara; quem grava mascara).
    pub raciocinio: Option<String>,
    /// Tokens de raciocínio gastos nesta chamada.
    pub tokens_raciocinio: u32,
    /// Limite de raciocínio concedido a esta chamada (zero: sem raciocínio).
    pub limite_chamada: u32,
    /// A cota da pergunta acabou durante ou antes desta chamada (a IA seguiu sem raciocinar).
    pub cota_esgotada: bool,
    /// Tempo gasto raciocinando, em milissegundos.
    pub duracao_raciocinio_ms: u64,
}

impl Geracao {
    /// Resposta de um motor que não raciocina.
    pub fn so_texto(texto: String) -> Self {
        Self {
            texto,
            ..Self::default()
        }
    }
}

/// Situação da cota de raciocínio da pergunta em andamento.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SituacaoCota {
    pub total: u32,
    pub usados: u32,
}

/// Quem gera texto a partir das mensagens.
pub trait Gerador: Send + Sync {
    /// Nome mostrado nos avisos.
    fn nome(&self) -> &str;
    /// Gera a resposta. `max_tokens` limita o tamanho; `json` pede saída em JSON quando o motor
    /// suporta (o chamador ainda valida).
    fn gerar(&self, mensagens: &[Mensagem], max_tokens: u32, json: bool) -> Result<String, String>;
    /// Limite aproximado de caracteres de contexto que vale mandar (prompt inteiro).
    fn limite_contexto(&self) -> usize;
    /// Começa uma pergunta nova: a cota de raciocínio recomeça.
    fn iniciar_pergunta(&self) {}
    /// Como [`Gerador::gerar`], devolvendo também o raciocínio quando o motor o expõe e a cota da
    /// pergunta deixa. Os motores sem raciocínio só devolvem o texto.
    fn gerar_detalhado(
        &self,
        mensagens: &[Mensagem],
        max_tokens: u32,
        json: bool,
    ) -> Result<Geracao, String> {
        self.gerar(mensagens, max_tokens, json)
            .map(Geracao::so_texto)
    }
    /// Cota de raciocínio da pergunta em andamento; `None` quando o motor não raciocina.
    fn situacao_cota(&self) -> Option<SituacaoCota> {
        None
    }
}

/// Junta as mensagens num prompt único em texto (para as CLIs, que recebem um só texto).
pub fn como_texto(mensagens: &[Mensagem]) -> String {
    let mut saida = String::new();
    for m in mensagens {
        let rotulo = match m.role {
            Papel::System => "INSTRUÇÕES DO APP",
            Papel::User => "PESSOA",
            Papel::Assistant => "RESPOSTA ANTERIOR",
        };
        saida.push_str(&format!("### {rotulo}\n{}\n\n", m.content.trim()));
    }
    saida
}

/// Remove um bloco de raciocínio `<think>...</think>` que alguns modelos devolvem.
pub fn sem_raciocinio(texto: &str) -> String {
    let mut t = texto.to_string();
    while let (Some(i), Some(f)) = (t.find("<think>"), t.find("</think>")) {
        if f < i {
            break;
        }
        t.replace_range(i..f + "</think>".len(), "");
    }
    if let Some(f) = t.find("</think>") {
        t = t[f + "</think>".len()..].to_string();
    }
    t.trim().to_string()
}

/// Cliente do `llama-server` local.
pub struct LlamaServidor {
    porta: u16,
    contexto_tokens: u32,
    cliente: reqwest::blocking::Client,
    /// Limite de raciocínio por pergunta (zero: desligado).
    raciocinio_total: u32,
    cota: Mutex<CotaPergunta>,
}

impl LlamaServidor {
    pub fn novo(porta: u16, contexto_tokens: u32) -> Result<Self, String> {
        let cliente = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            porta,
            contexto_tokens,
            cliente,
            raciocinio_total: 0,
            cota: Mutex::new(CotaPergunta::nova(0)),
        })
    }

    /// Liga o raciocínio com o limite (em tokens) de cada pergunta. O servidor precisa ter sido
    /// iniciado com o raciocínio liberado.
    pub fn com_raciocinio(mut self, tokens_por_pergunta: u32) -> Self {
        self.raciocinio_total = tokens_por_pergunta;
        self.cota = Mutex::new(CotaPergunta::nova(tokens_por_pergunta));
        self
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/v1/chat/completions", self.porta)
    }

    fn cota(&self) -> std::sync::MutexGuard<'_, CotaPergunta> {
        self.cota.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Chamada sem raciocínio e sem transmissão em partes (o caminho de sempre).
    fn gerar_sem_raciocinio(
        &self,
        mensagens: &[Mensagem],
        max_tokens: u32,
        json: bool,
    ) -> Result<String, String> {
        let mut corpo = json!({
            "messages": mensagens,
            "max_tokens": max_tokens,
            "temperature": 0.2,
            "stream": false,
            "chat_template_kwargs": {"enable_thinking": false}
        });
        if json {
            corpo["response_format"] = json!({"type": "json_object"});
        }
        let resposta = self
            .cliente
            .post(self.url())
            .timeout(Duration::from_secs(300))
            .json(&corpo)
            .send()
            .map_err(|e| format!("A IA local não respondeu: {e}"))?;
        let status = resposta.status();
        let valor: Value = resposta
            .json()
            .map_err(|e| format!("Resposta inválida da IA local: {e}"))?;
        if !status.is_success() {
            let msg = valor
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("erro desconhecido");
            return Err(format!("A IA local recusou o pedido ({status}): {msg}"));
        }
        let texto = valor
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .unwrap_or_default();
        Ok(sem_raciocinio(texto))
    }

    /// Chamada com raciocínio, transmitida em partes: conta os tokens de raciocínio e corta quando
    /// passam do limite da chamada. No modo completo (`eh_ilimitado(limite)`), não envia
    /// `max_tokens`, não aplica teto de tempo nem corta o fluxo. `Ok(None)` quer dizer que o
    /// raciocínio não rendeu resposta (pedido recusado) e o chamador refaz sem raciocinar.
    fn gerar_raciocinando(
        &self,
        mensagens: &[Mensagem],
        max_tokens: u32,
        json: bool,
        limite: u32,
    ) -> Result<Option<Geracao>, String> {
        let ilimitado = eh_ilimitado(limite);
        let mut corpo = json!({
            "messages": mensagens,
            "temperature": 0.2,
            "stream": true,
            "chat_template_kwargs": {"enable_thinking": true}
        });
        if !ilimitado {
            corpo["max_tokens"] = json!(limite.saturating_add(max_tokens));
        }
        if json {
            corpo["response_format"] = json!({"type": "json_object"});
        }
        let inicio = Instant::now();
        let mut req = self.cliente.post(self.url()).json(&corpo);
        if !ilimitado {
            req = req.timeout(Duration::from_secs(300));
        }
        let resposta = req
            .send()
            .map_err(|e| format!("A IA local não respondeu: {e}"))?;
        if !resposta.status().is_success() {
            return Ok(None);
        }
        let mut raciocinio = String::new();
        let mut conteudo = String::new();
        let mut tokens = 0u32;
        let mut esgotou = false;
        let mut fim_do_raciocinio: Option<Duration> = None;
        for linha in BufReader::new(resposta).lines() {
            let linha = linha.map_err(|e| format!("A IA local parou de responder: {e}"))?;
            let Some(dados) = linha.strip_prefix("data:") else {
                continue;
            };
            let dados = dados.trim();
            if dados == "[DONE]" {
                break;
            }
            let Ok(valor) = serde_json::from_str::<Value>(dados) else {
                continue;
            };
            if let Some(parte) = valor
                .pointer("/choices/0/delta/reasoning_content")
                .and_then(Value::as_str)
                .filter(|p| !p.is_empty())
            {
                raciocinio.push_str(parte);
                tokens = tokens.saturating_add(1);
            }
            if let Some(parte) = valor
                .pointer("/choices/0/delta/content")
                .and_then(Value::as_str)
                .filter(|p| !p.is_empty())
            {
                if conteudo.is_empty() && fim_do_raciocinio.is_none() {
                    fim_do_raciocinio = Some(inicio.elapsed());
                }
                conteudo.push_str(parte);
            }
            if !ilimitado && conteudo.is_empty() && tokens >= limite {
                esgotou = true;
                break;
            }
        }
        let duracao = fim_do_raciocinio.unwrap_or_else(|| inicio.elapsed());
        let duracao_raciocinio_ms = u64::try_from(duracao.as_millis()).unwrap_or(u64::MAX);
        // Alguns moldes devolvem o raciocínio dentro do texto, entre <think> e </think>.
        let (no_texto, texto) = separar_raciocinio(&conteudo);
        let raciocinio = if raciocinio.trim().is_empty() {
            if let Some(t) = &no_texto {
                tokens = tokens.max(estimar_tokens(t));
            }
            no_texto
        } else {
            Some(raciocinio.trim().to_string())
        };
        if esgotou || texto.is_empty() {
            return Ok(Some(Geracao {
                raciocinio,
                tokens_raciocinio: tokens,
                limite_chamada: limite,
                cota_esgotada: !ilimitado,
                duracao_raciocinio_ms,
                ..Geracao::default()
            }));
        }
        Ok(Some(Geracao {
            texto,
            raciocinio,
            tokens_raciocinio: tokens,
            limite_chamada: limite,
            cota_esgotada: false,
            duracao_raciocinio_ms,
        }))
    }

    /// Mede a velocidade (tokens por segundo) e se o modelo expõe o raciocínio. O servidor precisa
    /// estar com o raciocínio liberado. Leva alguns segundos.
    pub fn testar(&self) -> Result<ResultadoTeste, String> {
        let pergunta = vec![Mensagem::usuario(
            "Escreva um texto corrido de uns 150 palavras sobre como o mar muda ao longo do dia.",
        )];
        let corpo = json!({
            "messages": pergunta,
            "max_tokens": 160,
            "temperature": 0.2,
            "stream": false,
            "chat_template_kwargs": {"enable_thinking": false}
        });
        let inicio = Instant::now();
        let valor = self.pedir(&corpo)?;
        let segundos = inicio.elapsed().as_secs_f64();
        let gerados = valor
            .pointer("/usage/completion_tokens")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let medido = valor
            .pointer("/timings/predicted_per_second")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0);
        let tokens_por_segundo = medido
            .or_else(|| (gerados > 0.0 && segundos > 0.0).then(|| gerados / segundos))
            .ok_or("O teste não gerou texto para medir a velocidade.")?;

        let raciocinio = json!({
            "messages": [Mensagem::usuario("Quanto é 17 vezes 23? Pense antes de responder.")],
            "max_tokens": 120,
            "temperature": 0.2,
            "stream": false,
            "chat_template_kwargs": {"enable_thinking": true}
        });
        let valor = self.pedir(&raciocinio)?;
        let separado = valor
            .pointer("/choices/0/message/reasoning_content")
            .and_then(Value::as_str)
            .is_some_and(|t| !t.trim().is_empty());
        let no_texto = valor
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .is_some_and(|t| separar_raciocinio(t).0.is_some());
        Ok(ResultadoTeste {
            tokens_por_segundo,
            expoe_raciocinio: separado || no_texto,
        })
    }

    fn pedir(&self, corpo: &Value) -> Result<Value, String> {
        let resposta = self
            .cliente
            .post(self.url())
            .timeout(Duration::from_secs(300))
            .json(corpo)
            .send()
            .map_err(|e| format!("A IA local não respondeu: {e}"))?;
        let status = resposta.status();
        let valor: Value = resposta
            .json()
            .map_err(|e| format!("Resposta inválida da IA local: {e}"))?;
        if !status.is_success() {
            let msg = valor
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("erro desconhecido");
            return Err(format!("A IA local recusou o pedido ({status}): {msg}"));
        }
        Ok(valor)
    }
}

impl Gerador for LlamaServidor {
    fn nome(&self) -> &str {
        "IA local"
    }

    fn limite_contexto(&self) -> usize {
        // ~3 caracteres por token em português, deixando espaço para a resposta.
        (self.contexto_tokens as usize).saturating_sub(3000) * 3
    }

    fn gerar(&self, mensagens: &[Mensagem], max_tokens: u32, json: bool) -> Result<String, String> {
        self.gerar_sem_raciocinio(mensagens, max_tokens, json)
    }

    fn iniciar_pergunta(&self) {
        *self.cota() = CotaPergunta::nova(self.raciocinio_total);
    }

    fn gerar_detalhado(
        &self,
        mensagens: &[Mensagem],
        max_tokens: u32,
        json: bool,
    ) -> Result<Geracao, String> {
        if self.raciocinio_total == 0 {
            return self
                .gerar_sem_raciocinio(mensagens, max_tokens, json)
                .map(Geracao::so_texto);
        }
        let limite = self.cota().limite_chamada();
        if limite < MINIMO_CHAMADA {
            let texto = self.gerar_sem_raciocinio(mensagens, max_tokens, json)?;
            return Ok(Geracao {
                texto,
                cota_esgotada: true,
                ..Geracao::default()
            });
        }
        match self.gerar_raciocinando(mensagens, max_tokens, json, limite) {
            Ok(Some(mut g)) => {
                self.cota().registrar(g.tokens_raciocinio);
                if g.texto.is_empty() {
                    // O raciocínio gastou o limite sem chegar à resposta: refaz sem raciocinar.
                    g.texto = self.gerar_sem_raciocinio(mensagens, max_tokens, json)?;
                }
                Ok(g)
            }
            // Pedido recusado com raciocínio: segue pelo caminho de sempre.
            Ok(None) => self
                .gerar_sem_raciocinio(mensagens, max_tokens, json)
                .map(Geracao::so_texto),
            Err(e) => Err(e),
        }
    }

    fn situacao_cota(&self) -> Option<SituacaoCota> {
        (self.raciocinio_total > 0).then(|| {
            let c = self.cota();
            SituacaoCota {
                total: c.total(),
                usados: c.usados(),
            }
        })
    }
}

/// Extrai o primeiro objeto JSON de um texto (o modelo pode cercar com ``` ou comentário).
pub fn extrair_json(texto: &str) -> Option<Value> {
    let inicio = texto.find('{')?;
    let mut profundidade = 0i32;
    let mut em_texto = false;
    let mut escapado = false;
    for (i, c) in texto[inicio..].char_indices() {
        if em_texto {
            match (escapado, c) {
                (true, _) => escapado = false,
                (false, '\\') => escapado = true,
                (false, '"') => em_texto = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => em_texto = true,
            '{' => profundidade += 1,
            '}' => {
                profundidade -= 1;
                if profundidade == 0 {
                    return serde_json::from_str(&texto[inicio..inicio + i + 1]).ok();
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn tira_raciocinio() {
        assert_eq!(sem_raciocinio("<think>a\nb</think>\n\nOi"), "Oi");
        assert_eq!(sem_raciocinio("só texto"), "só texto");
        assert_eq!(sem_raciocinio("resto</think> fim"), "fim");
    }

    #[test]
    fn acha_json_no_meio() {
        let v = extrair_json("Claro! ```json\n{\"consultas\": [\"a {b}\"]}\n``` pronto").unwrap();
        assert_eq!(v["consultas"][0], "a {b}");
        assert!(extrair_json("nada").is_none());
    }

    /// Servidor HTTP mínimo: atende uma conexão por resposta, na ordem, e devolve a porta.
    fn servidor_falso(respostas: Vec<String>) -> u16 {
        use std::io::{Read, Write};
        let ouvinte = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let porta = ouvinte.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for corpo in respostas {
                let Ok((mut s, _)) = ouvinte.accept() else {
                    return;
                };
                let mut lido = Vec::new();
                let mut buf = [0u8; 4096];
                let mut esperado = None;
                while let Ok(n) = s.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    lido.extend_from_slice(&buf[..n]);
                    let texto = String::from_utf8_lossy(&lido).to_string();
                    if let Some(i) = texto.find("\r\n\r\n") {
                        let tam = texto[..i]
                            .to_lowercase()
                            .lines()
                            .find_map(|l| {
                                l.strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        esperado.get_or_insert(i + 4 + tam);
                    }
                    if esperado.is_some_and(|e| lido.len() >= e) {
                        break;
                    }
                }
                let cabecalho = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    corpo.len()
                );
                let _ = s.write_all(cabecalho.as_bytes());
                let _ = s.write_all(corpo.as_bytes());
                let _ = s.flush();
            }
        });
        porta
    }

    fn sse(raciocinio: usize, texto: &str) -> String {
        let mut s = String::new();
        for i in 0..raciocinio {
            s.push_str(&format!(
                "data: {{\"choices\":[{{\"delta\":{{\"reasoning_content\":\"p{i} \"}}}}]}}\n\n"
            ));
        }
        if !texto.is_empty() {
            let t = serde_json::to_string(texto).unwrap();
            s.push_str(&format!(
                "data: {{\"choices\":[{{\"delta\":{{\"content\":{t}}}}}]}}\n\n"
            ));
        }
        s.push_str("data: [DONE]\n\n");
        s
    }

    #[test]
    fn raciocinio_transmitido_vira_texto_e_conta_tokens() {
        let porta = servidor_falso(vec![sse(20, "{\"resposta\": \"ok\"}")]);
        let llm = LlamaServidor::novo(porta, 16384)
            .unwrap()
            .com_raciocinio(1500);
        llm.iniciar_pergunta();
        let g = llm
            .gerar_detalhado(&[Mensagem::usuario("oi")], 100, true)
            .unwrap();
        assert_eq!(g.texto, "{\"resposta\": \"ok\"}");
        assert_eq!(g.tokens_raciocinio, 20);
        assert!(g.raciocinio.as_deref().unwrap().starts_with("p0 p1"));
        assert!(!g.cota_esgotada);
        assert_eq!(g.limite_chamada, 562);
        let c = llm.situacao_cota().unwrap();
        assert_eq!((c.total, c.usados), (1500, 20));
        // Nova pergunta: a cota recomeça.
        llm.iniciar_pergunta();
        assert_eq!(llm.situacao_cota().unwrap().usados, 0);
    }

    #[test]
    fn passou_do_limite_corta_e_refaz_sem_raciocinar() {
        let resposta_normal = "{\"choices\":[{\"message\":{\"content\":\"{\\\"resposta\\\": \\\"sem pensar\\\"}\"}}]}";
        let porta = servidor_falso(vec![sse(400, ""), resposta_normal.to_string()]);
        let llm = LlamaServidor::novo(porta, 16384)
            .unwrap()
            .com_raciocinio(500);
        llm.iniciar_pergunta();
        let g = llm
            .gerar_detalhado(&[Mensagem::usuario("oi")], 100, true)
            .unwrap();
        // limite da 1ª chamada = (500 - 125) / 2 = 187
        assert!(g.cota_esgotada);
        assert_eq!(g.tokens_raciocinio, 187);
        assert_eq!(g.texto, "{\"resposta\": \"sem pensar\"}");
        assert_eq!(llm.situacao_cota().unwrap().usados, 187);
    }

    #[test]
    fn modo_ilimitado_nao_corta_raciocinio() {
        let porta = servidor_falso(vec![sse(500, "{\"resposta\": \"completo\"}")]);
        let llm = LlamaServidor::novo(porta, 16384)
            .unwrap()
            .com_raciocinio(crate::raciocinio::LIMITE_ILIMITADO);
        llm.iniciar_pergunta();
        let g = llm
            .gerar_detalhado(&[Mensagem::usuario("oi")], 100, true)
            .unwrap();
        assert_eq!(g.texto, "{\"resposta\": \"completo\"}");
        assert_eq!(g.tokens_raciocinio, 500);
        assert!(!g.cota_esgotada);
        assert_eq!(g.limite_chamada, crate::raciocinio::LIMITE_ILIMITADO);
        let c = llm.situacao_cota().unwrap();
        assert_eq!(
            (c.total, c.usados),
            (crate::raciocinio::LIMITE_ILIMITADO, 500)
        );
    }

    #[test]
    fn desligado_nao_pede_raciocinio_nem_guarda_cota() {
        let porta = servidor_falso(vec![
            "{\"choices\":[{\"message\":{\"content\":\"<think>x</think>oi\"}}]}".to_string(),
        ]);
        let llm = LlamaServidor::novo(porta, 16384).unwrap();
        let g = llm
            .gerar_detalhado(&[Mensagem::usuario("oi")], 100, false)
            .unwrap();
        assert_eq!(g.texto, "oi");
        assert!(g.raciocinio.is_none() && !g.cota_esgotada);
        assert!(llm.situacao_cota().is_none());
    }

    #[test]
    fn teste_mede_velocidade_e_detecta_exposicao() {
        let velocidade = "{\"choices\":[{\"message\":{\"content\":\"texto\"}}],\"usage\":{\"completion_tokens\":150},\"timings\":{\"predicted_per_second\":41.5}}";
        let expoe =
            "{\"choices\":[{\"message\":{\"content\":\"391\",\"reasoning_content\":\"17x23\"}}]}";
        let porta = servidor_falso(vec![velocidade.to_string(), expoe.to_string()]);
        let r = LlamaServidor::novo(porta, 16384).unwrap().testar().unwrap();
        assert_eq!(r.tokens_por_segundo, 41.5);
        assert!(r.expoe_raciocinio);

        let sem = "{\"choices\":[{\"message\":{\"content\":\"391\"}}]}";
        let porta = servidor_falso(vec![velocidade.to_string(), sem.to_string()]);
        let r = LlamaServidor::novo(porta, 16384).unwrap().testar().unwrap();
        assert!(!r.expoe_raciocinio);
    }

    #[test]
    fn prompt_em_texto() {
        let t = como_texto(&[Mensagem::sistema("s"), Mensagem::usuario("u")]);
        assert!(t.contains("INSTRUÇÕES DO APP") && t.contains("PESSOA"));
    }
}
