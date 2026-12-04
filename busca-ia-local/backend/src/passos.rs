//! Passos do agente (AIE-61): cada tool que o modelo chamou, com os argumentos, o estado, a
//! duração e o resultado, para a interface mostrar num dropdown ("Usou 3 tools").
//!
//! Tudo o que sai daqui para a interface (e fica guardado na conversa) passa antes por
//! [`mascarar`]: o redator dos logs (`ai_ecosystem_logs::redator`, que conhece tokens, Bearer,
//! Basic, chaves, campos JSON sensíveis e os valores do cofre de segredos) mais os pares
//! `NOME=valor` e `nome: valor` de nome sensível. O resultado é cortado em [`LIMITE_RESULTADO`]
//! caracteres, com o tamanho total e o aviso de corte. O que volta ao modelo não muda: este
//! módulo só prepara a cópia que a pessoa vê.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde::Serialize;
use serde_json::Value;

use ai_ecosystem_logs::redator::{self, MASCARA_REDIGIDA};

/// Caracteres do resultado de uma tool que a interface recebe (o resto é cortado).
pub const LIMITE_RESULTADO: usize = 4000;
/// Caracteres dos argumentos que a interface recebe.
pub const LIMITE_ARGUMENTOS: usize = 2000;
/// Caracteres de cada bloco da consulta (o JSON da IA e o que o app executou).
pub const LIMITE_CONSULTA: usize = 4000;
/// Caracteres do resumo de uma linha.
const LIMITE_RESUMO: usize = 80;

/// Situação de um passo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EstadoPasso {
    Executando,
    Ok,
    Erro,
}

/// Uma chamada de tool do agente, já mascarada. Vai para a interface a cada mudança (começou,
/// terminou) pelo evento `busca-passo` e de novo, completa, na resposta final.
#[derive(Debug, Clone, Serialize)]
pub struct PassoAgente {
    /// "p1", "p2"... dentro da pergunta.
    pub id: String,
    /// Nome da tool (`buscar_cofre`, `ler`...).
    pub tool: String,
    /// Uma linha: o que a tool fez ("verbo: objeto"), sem segredos.
    pub resumo: String,
    /// Argumentos em JSON identado, mascarados.
    pub argumentos: String,
    /// AIE-88: o JSON bruto que a IA emitiu para chamar a tool (`{"tool", "args"}`, com o
    /// `motivo` quando veio), identado e mascarado.
    pub consulta_ia: String,
    /// AIE-88: o que o app de fato executou depois de preencher os padrões (escopo, filtros,
    /// caminho completo...), identado e mascarado; nulo enquanto executa ou se nada foi executado.
    pub consulta_app: Option<String>,
    pub estado: EstadoPasso,
    pub duracao_ms: Option<u64>,
    /// Resultado mascarado e cortado em [`LIMITE_RESULTADO`] caracteres; nulo enquanto executa.
    pub resultado: Option<String>,
    /// O resultado passou do limite e foi cortado.
    pub resultado_cortado: bool,
    /// Tamanho do resultado inteiro (depois de mascarar), em caracteres.
    pub resultado_total: usize,
    /// O passo mandou algo para fora do computador (internet, Atlassian).
    pub externo: bool,
}

const TERMOS_SENSIVEIS: &str = r"senha|password|passwd|passphrase|pwd|secret|segredo|token|api[_.-]?key|access[_.-]?key|private[_.-]?key|credential|credencial|authorization|cookie";

/// `NOME=valor` e `nome: valor` em que o nome tem um termo sensível (o valor pode vir entre aspas).
/// Marcadores `{{secret:NOME}}` ficam de fora porque o valor não aceita chaves.
static RE_PAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"(?i)(?P<chave>[A-Za-z0-9_.\-]*(?:{TERMOS_SENSIVEIS})[A-Za-z0-9_.\-]*)(?P<sep>["']?\s*[=:]\s*)(?P<valor>"[^"\r\n]*"|'[^'\r\n]*'|[^\s,;&"'<>()\[\]{{}}]+)"#
    ))
    .expect("regex valida")
});

/// Nomes que são contagem de tokens, não credencial (`max_tokens`, `input_tokens`).
static RE_CONTAGEM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)tokens(?:$|[_.\-])|max[_.\-]?tokens?|tokens?[_.\-]?(?:count|limit|usage|total)",
    )
    .expect("regex valida")
});

/// Esconde segredos de um texto que a pessoa vai ver (e que fica guardado na conversa).
pub fn mascarar(texto: &str) -> String {
    let base = redator::redigir(texto);
    RE_PAR
        .replace_all(&base, |c: &Captures| {
            let valor = &c["valor"];
            let inicio = c.get(0).map_or(0, |m| m.start());
            // Marcador do cofre de segredos (`{{secret:NOME}}`): é o nome, não o valor.
            if base[..inicio].trim_end().ends_with("{{") {
                return c[0].to_string();
            }
            let sem_aspas = valor.trim_matches(|x| x == '"' || x == '\'');
            if RE_CONTAGEM.is_match(&c["chave"])
                || sem_aspas == MASCARA_REDIGIDA
                || sem_aspas.is_empty()
                || sem_aspas.eq_ignore_ascii_case("bearer")
                || sem_aspas.eq_ignore_ascii_case("basic")
            {
                c[0].to_string()
            } else if valor.starts_with('"') {
                format!("{}{}\"{MASCARA_REDIGIDA}\"", &c["chave"], &c["sep"])
            } else {
                format!("{}{}{MASCARA_REDIGIDA}", &c["chave"], &c["sep"])
            }
        })
        .into_owned()
}

/// Argumentos em JSON identado, mascarados e cortados.
pub fn argumentos_em_texto(args: &Value) -> String {
    let texto = serde_json::to_string_pretty(args).unwrap_or_default();
    crate::cortar(&mascarar(&texto), LIMITE_ARGUMENTOS)
}

/// Texto da consulta (JSON da IA ou execução do app), mascarado e cortado.
pub fn consulta_em_texto(texto: &str) -> String {
    crate::cortar(&mascarar(texto), LIMITE_CONSULTA)
}

/// O JSON bruto de uma chamada na forma padrão `{"tool", "args"}`, identado.
pub fn consulta_padrao(tool: &str, args: &Value) -> String {
    let objeto = serde_json::json!({"tool": tool, "args": args});
    serde_json::to_string_pretty(&objeto).unwrap_or_default()
}

/// Resultado de tool que é erro (as mensagens de erro do agente começam com "Erro").
pub fn resultado_eh_erro(resultado: &str) -> bool {
    resultado.trim_start().starts_with("Erro")
}

impl PassoAgente {
    /// Passo que acabou de começar.
    pub fn iniciar(id: String, tool: &str, resumo: &str, args: &Value) -> Self {
        Self {
            id,
            tool: crate::cortar(tool, 40),
            resumo: crate::cortar(&mascarar(resumo), LIMITE_RESUMO),
            argumentos: argumentos_em_texto(args),
            consulta_ia: consulta_em_texto(&consulta_padrao(tool, args)),
            consulta_app: None,
            estado: EstadoPasso::Executando,
            duracao_ms: None,
            resultado: None,
            resultado_cortado: false,
            resultado_total: 0,
            externo: false,
        }
    }

    /// Troca a consulta da IA pelo JSON exato que o modelo emitiu (com o `motivo`, se veio).
    pub fn com_consulta_ia(mut self, json_emitido: &str) -> Self {
        if !json_emitido.trim().is_empty() {
            self.consulta_ia = consulta_em_texto(json_emitido);
        }
        self
    }

    /// Guarda o que o app de fato executou (vazio vira nulo: nada foi executado).
    pub fn com_consulta_app(mut self, executado: &str) -> Self {
        self.consulta_app = if executado.trim().is_empty() {
            None
        } else {
            Some(consulta_em_texto(executado))
        };
        self
    }

    /// Fecha o passo com o resultado (mascarado e cortado), o tempo gasto e se saiu para fora.
    pub fn concluir(mut self, resultado: &str, duracao_ms: u64, externo: bool) -> Self {
        let limpo = mascarar(resultado);
        let total = limpo.chars().count();
        self.estado = if resultado_eh_erro(resultado) {
            EstadoPasso::Erro
        } else {
            EstadoPasso::Ok
        };
        self.duracao_ms = Some(duracao_ms);
        self.resultado_cortado = total > LIMITE_RESULTADO;
        self.resultado_total = total;
        self.resultado = Some(if self.resultado_cortado {
            limpo.chars().take(LIMITE_RESULTADO).collect()
        } else {
            limpo
        });
        self.externo = externo;
        self
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use serde_json::json;

    #[test]
    fn mascara_bearer_pares_e_json() {
        let t = mascarar("Authorization: Bearer abcdef1234567890 e SENHA=hunter2 e api_key: \"xyz123\" e \"password\": \"p4ss\"");
        assert!(!t.contains("abcdef1234567890"), "{t}");
        assert!(!t.contains("hunter2"), "{t}");
        assert!(!t.contains("xyz123"), "{t}");
        assert!(!t.contains("p4ss"), "{t}");
        assert!(t.contains("SENHA=[REDACTED]"), "{t}");
    }

    #[test]
    fn mascara_parametro_de_url_e_token_conhecido() {
        let t = mascarar(
            "https://x.dev/a?token=abc123def456&q=ok e ghp_0123456789abcdef0123456789abcdef",
        );
        assert!(!t.contains("abc123def456"), "{t}");
        assert!(!t.contains("ghp_0123"), "{t}");
        assert!(t.contains("q=ok"), "{t}");
    }

    #[test]
    fn preserva_marcador_do_cofre_e_contagem_de_tokens() {
        let t = mascarar("token: {{secret:MEU_TOKEN}} e max_tokens: 1500 e input_tokens=40");
        assert!(t.contains("{{secret:MEU_TOKEN}}"), "{t}");
        assert!(
            t.contains("max_tokens: 1500") && t.contains("input_tokens=40"),
            "{t}"
        );
    }

    #[test]
    fn texto_comum_nao_muda() {
        let t = "Nota sobre o contrato: vence em março [1] — https://exemplo.com/pagina";
        assert_eq!(mascarar(t), t);
    }

    #[test]
    fn resultado_longo_e_cortado_com_total() {
        let longo = "linha comum de texto\n".repeat(400);
        let p = PassoAgente::iniciar(
            "p1".into(),
            "buscar_cofre",
            "Buscando no cofre: x",
            &json!({"consulta": "x"}),
        )
        .concluir(&longo, 12, false);
        assert_eq!(p.estado, EstadoPasso::Ok);
        assert!(p.resultado_cortado);
        assert_eq!(
            p.resultado.as_deref().map(|r| r.chars().count()),
            Some(LIMITE_RESULTADO)
        );
        assert_eq!(p.resultado_total, longo.chars().count());
        assert_eq!(p.duracao_ms, Some(12));
    }

    #[test]
    fn resultado_curto_nao_corta_e_erro_vira_estado_erro() {
        let ok = PassoAgente::iniciar("p1".into(), "ler", "[1]", &json!({"n": 1})).concluir(
            "Conteúdo de [1]",
            3,
            false,
        );
        assert!(!ok.resultado_cortado && ok.resultado_total == 15);
        let erro = PassoAgente::iniciar("p2".into(), "ler", "[9]", &json!({"n": 9})).concluir(
            "Erro: não existe o resultado [9].",
            1,
            false,
        );
        assert_eq!(erro.estado, EstadoPasso::Erro);
    }

    #[test]
    fn consulta_traz_o_json_da_ia_e_o_que_o_app_executou() {
        let args = json!({"terms": ["contrato"]});
        let p = PassoAgente::iniciar("p1".into(), "search", "contrato", &args);
        // Sem o JSON bruto do modelo, a consulta da IA é a forma padrão `{tool, args}`.
        assert!(
            p.consulta_ia.contains("\"tool\": \"search\""),
            "{}",
            p.consulta_ia
        );
        assert!(p.consulta_ia.contains("contrato"), "{}", p.consulta_ia);
        assert_eq!(p.consulta_app, None);
        let p = p
            .com_consulta_ia(
                "{\"tool\": \"search\", \"args\": {}, \"motivo\": \"achar o contrato\"}",
            )
            .com_consulta_app("{\"tool\": \"search\", \"args\": {\"scope\": \"vault\"}}")
            .concluir("1 resultados", 3, false);
        assert!(
            p.consulta_ia.contains("achar o contrato"),
            "{}",
            p.consulta_ia
        );
        assert!(
            p.consulta_app
                .as_deref()
                .unwrap()
                .contains("\"scope\": \"vault\""),
            "{:?}",
            p.consulta_app
        );
    }

    #[test]
    fn consulta_sai_mascarada_e_sem_execucao_fica_nula() {
        let p = PassoAgente::iniciar(
            "p1".into(),
            "tools_run",
            "x",
            &json!({"id": "http_request", "args": {"headers": {"Authorization": "Bearer zzzzzzzzzzzz1"}}}),
        )
        .com_consulta_app("{\"tool\": \"tools_run\", \"args\": {\"senha\": \"abc123\", \"token\": \"ghp_0123456789abcdef0123456789abcdef\"}}");
        assert!(
            !p.consulta_ia.contains("zzzzzzzzzzzz1"),
            "{}",
            p.consulta_ia
        );
        let app = p.consulta_app.clone().unwrap();
        assert!(
            !app.contains("abc123") && !app.contains("ghp_0123"),
            "{app}"
        );
        assert!(app.contains("[REDACTED]"), "{app}");
        let vazio = PassoAgente::iniciar("p2".into(), "x", "", &json!({})).com_consulta_app("  ");
        assert_eq!(vazio.consulta_app, None);
    }

    #[test]
    fn argumentos_saem_mascarados() {
        let p = PassoAgente::iniciar(
            "p1".into(),
            "propor_acao",
            "Executar comando: curl --token=segredo99",
            &json!({"comando": "curl -H 'Authorization: Bearer zzzzzzzzzzzz1'", "senha": "abc"}),
        );
        assert!(!p.argumentos.contains("zzzzzzzzzzzz1"), "{}", p.argumentos);
        assert!(!p.resumo.contains("segredo99"), "{}", p.resumo);
    }
}
