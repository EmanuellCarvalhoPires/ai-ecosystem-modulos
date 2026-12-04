//! Agrega as chamadas avaliadas (por agente, repositório e período) e escreve o relatório, em
//! texto e em JSON (`structuredContent`).

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use super::avaliar::{ChamadaAvaliada, Desfecho};
use super::inspector::ResumoInspector;

/// Como o relatório divide o período.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agrupamento {
    Dia,
    Semana,
    Mes,
}

impl Agrupamento {
    pub fn do_texto(texto: &str) -> Option<Self> {
        match texto.trim().to_lowercase().as_str() {
            "day" | "dia" => Some(Self::Dia),
            "week" | "semana" => Some(Self::Semana),
            "month" | "mes" | "mês" => Some(Self::Mes),
            _ => None,
        }
    }

    pub fn nome(self) -> &'static str {
        match self {
            Self::Dia => "day",
            Self::Semana => "week",
            Self::Mes => "month",
        }
    }

    fn chave(self, momento: Option<DateTime<Utc>>) -> String {
        let Some(momento) = momento else {
            return "(sem data)".to_string();
        };
        match self {
            Self::Dia => momento.format("%Y-%m-%d").to_string(),
            Self::Semana => momento.format("%G-W%V").to_string(),
            Self::Mes => momento.format("%Y-%m").to_string(),
        }
    }
}

/// Totais de um grupo de chamadas (todas, de um agente, de um repositório ou de um período).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Contagens {
    /// Chamadas da `code_search` achadas nas sessões.
    pub chamadas: usize,
    /// A tool devolveu erro.
    pub com_erro: usize,
    /// A sessão não guarda o resultado, ou o texto não é uma resposta da tool.
    pub ilegiveis: usize,
    /// Chamadas com resposta lida.
    pub validas: usize,
    /// Com edição de código no repositório depois da chamada (dá para medir recall).
    pub avaliaveis: usize,
    /// O agente editou ao menos um arquivo do editar.
    pub acertos: usize,
    /// Não editou candidato, mas leu ao menos um.
    pub so_leitura: usize,
    /// Não leu nem editou nenhum candidato do editar.
    pub sem_acerto: usize,
    /// Arquivos de código editados, candidatos editados e candidatos do editar (só avaliáveis).
    pub editados: usize,
    pub candidatos_editados: usize,
    pub candidatos: usize,
    /// Soma do recall de cada chamada avaliável, para a média.
    pub soma_recall: f64,
    pub soma_ms: u64,
    pub com_tempo: usize,
}

fn razao(parte: usize, todo: usize) -> Option<f64> {
    (todo > 0).then(|| parte as f64 / todo as f64)
}

impl Contagens {
    fn somar(&mut self, c: &ChamadaAvaliada) {
        self.chamadas += 1;
        match c.desfecho {
            Desfecho::ComErro => {
                self.com_erro += 1;
                return;
            }
            Desfecho::Ilegivel => {
                self.ilegiveis += 1;
                return;
            }
            Desfecho::Acerto => self.acertos += 1,
            Desfecho::SoLeitura => self.so_leitura += 1,
            Desfecho::SemAcerto => self.sem_acerto += 1,
        }
        self.validas += 1;
        if let Some(ms) = c.duracao_ms {
            self.soma_ms += ms;
            self.com_tempo += 1;
        }
        if c.avaliavel() {
            self.avaliaveis += 1;
            self.editados += c.editados_codigo.len();
            self.candidatos_editados += c.acertos.len();
            self.candidatos += c.editar.len();
            self.soma_recall += c.acertos.len() as f64 / c.editados_codigo.len() as f64;
        }
    }

    /// Chamadas com edição que acertaram ao menos um arquivo do editar.
    pub fn taxa_de_acerto(&self) -> Option<f64> {
        razao(self.acertos, self.avaliaveis)
    }

    /// Chamadas seguidas de leitura ou edição de um candidato do editar, entre as de resposta lida.
    pub fn taxa_de_seguimento(&self) -> Option<f64> {
        razao(self.acertos + self.so_leitura, self.validas)
    }

    /// Dos arquivos de código editados, quantos estavam no editar (soma de todas as chamadas).
    pub fn recall(&self) -> Option<f64> {
        razao(self.candidatos_editados, self.editados)
    }

    /// Dos arquivos do editar, quantos foram editados (soma de todas as chamadas avaliáveis).
    pub fn precisao(&self) -> Option<f64> {
        razao(self.candidatos_editados, self.candidatos)
    }

    /// Média do recall de cada chamada avaliável.
    pub fn recall_medio(&self) -> Option<f64> {
        (self.avaliaveis > 0).then(|| self.soma_recall / self.avaliaveis as f64)
    }

    pub fn tempo_medio_ms(&self) -> Option<f64> {
        (self.com_tempo > 0).then(|| self.soma_ms as f64 / self.com_tempo as f64)
    }

    fn json(&self) -> Value {
        json!({
            "calls": self.chamadas,
            "errors": self.com_erro,
            "unreadable": self.ilegiveis,
            "valid": self.validas,
            "evaluable": self.avaliaveis,
            "hits": self.acertos,
            "read_only": self.so_leitura,
            "misses": self.sem_acerto,
            "edited_files": self.editados,
            "edited_candidates": self.candidatos_editados,
            "candidates": self.candidatos,
            "hit_rate": self.taxa_de_acerto(),
            "followed_rate": self.taxa_de_seguimento(),
            "recall": self.recall(),
            "precision": self.precisao(),
            "mean_recall": self.recall_medio(),
            "mean_ms": self.tempo_medio_ms(),
        })
    }
}

/// Fontes lidas para montar o relatório.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FontesLidas {
    pub sessoes: usize,
    pub claude: usize,
    pub antigravity: usize,
    /// Sessões com ao menos uma chamada da `code_search` (depois do filtro de período).
    pub com_busca: usize,
    /// Transcripts grandes demais, pulados.
    pub grandes_demais: usize,
}

/// O relatório inteiro.
#[derive(Debug, Clone, PartialEq)]
pub struct Relatorio {
    pub desde: Option<DateTime<Utc>>,
    pub ate: Option<DateTime<Utc>>,
    pub agrupar: Agrupamento,
    pub filtro_repositorio: Option<String>,
    pub filtro_agente: Option<String>,
    pub fontes: FontesLidas,
    pub total: Contagens,
    pub por_agente: Vec<(String, Contagens)>,
    pub por_repositorio: Vec<(String, Contagens)>,
    pub por_periodo: Vec<(String, Contagens)>,
    /// Chamadas sem acerto, das mais novas para as mais antigas.
    pub sem_acerto: Vec<ChamadaAvaliada>,
    pub inspector: ResumoInspector,
    /// Quantas chamadas sem acerto o texto lista.
    pub limite_lista: usize,
}

fn agregar<F: Fn(&ChamadaAvaliada) -> String>(
    chamadas: &[ChamadaAvaliada],
    chave: F,
) -> Vec<(String, Contagens)> {
    let mut mapa: BTreeMap<String, Contagens> = BTreeMap::new();
    for c in chamadas {
        mapa.entry(chave(c)).or_default().somar(c);
    }
    mapa.into_iter().collect()
}

impl Relatorio {
    /// Monta o relatório de chamadas já avaliadas e já filtradas por período, repositório e agente.
    #[allow(clippy::too_many_arguments)]
    pub fn montar(
        chamadas: &[ChamadaAvaliada],
        desde: Option<DateTime<Utc>>,
        ate: Option<DateTime<Utc>>,
        agrupar: Agrupamento,
        filtro_repositorio: Option<String>,
        filtro_agente: Option<String>,
        fontes: FontesLidas,
        inspector: ResumoInspector,
        limite_lista: usize,
    ) -> Self {
        let mut total = Contagens::default();
        for c in chamadas {
            total.somar(c);
        }
        let mut por_repositorio = agregar(chamadas, |c| c.repositorio.clone());
        por_repositorio.sort_by(|a, b| b.1.chamadas.cmp(&a.1.chamadas).then_with(|| a.0.cmp(&b.0)));
        let mut sem_acerto: Vec<ChamadaAvaliada> = chamadas
            .iter()
            .filter(|c| c.desfecho == Desfecho::SemAcerto)
            .cloned()
            .collect();
        sem_acerto.sort_by_key(|c| std::cmp::Reverse(c.momento));
        Self {
            desde,
            ate,
            agrupar,
            filtro_repositorio,
            filtro_agente,
            fontes,
            total,
            por_agente: agregar(chamadas, |c| c.agente.to_string()),
            por_repositorio,
            por_periodo: agregar(chamadas, |c| agrupar.chave(c.momento)),
            sem_acerto,
            inspector,
            limite_lista,
        }
    }

    pub fn texto(&self) -> String {
        let mut s = String::new();
        s.push_str(&format!(
            "Relatório de acerto da code_search — {} (datas em UTC)\n",
            descrever_periodo(self.desde, self.ate)
        ));
        let mut filtros: Vec<String> = Vec::new();
        if let Some(repo) = &self.filtro_repositorio {
            filtros.push(format!("repositório contém \"{repo}\""));
        }
        if let Some(agente) = &self.filtro_agente {
            filtros.push(format!("agente {agente}"));
        }
        if !filtros.is_empty() {
            s.push_str(&format!("Filtros: {}.\n", filtros.join("; ")));
        }
        s.push_str(&format!(
            "Sessões lidas: {} (Claude Code {}, Antigravity {}); {} com chamadas da code_search{}.\n",
            self.fontes.sessoes,
            self.fontes.claude,
            self.fontes.antigravity,
            self.fontes.com_busca,
            if self.fontes.grandes_demais > 0 {
                format!("; {} grande(s) demais, puladas", self.fontes.grandes_demais)
            } else {
                String::new()
            }
        ));
        let t = &self.total;
        if t.chamadas == 0 {
            s.push_str(
                "Nenhuma chamada da code_search achada nas sessões do período.
",
            );
            s.push_str(self.texto_do_inspector().trim_end());
            return s;
        }
        s.push_str(&format!(
            "\nResumo: {} chamadas; {} com resposta lida (erro da tool {}, resultado ilegível {}).\n",
            t.chamadas, t.validas, t.com_erro, t.ilegiveis
        ));
        s.push_str(&format!(
            "- Acerto do editar: {} das {} chamadas com edição de código depois dela ({}); sem edição de código: {}.\n",
            t.acertos,
            t.avaliaveis,
            pct(t.taxa_de_acerto()),
            t.validas - t.avaliaveis
        ));
        s.push_str(&format!(
            "- Recall do editar: {} (arquivos de código editados que estavam no editar: {} de {}; média por chamada {}).\n",
            pct(t.recall()),
            t.candidatos_editados,
            t.editados,
            pct(t.recall_medio())
        ));
        s.push_str(&format!(
            "- Precisão do editar: {} ({} editados de {} candidatos do editar nas chamadas com edição).\n",
            pct(t.precisao()),
            t.candidatos_editados,
            t.candidatos
        ));
        s.push_str(&format!(
            "- Seguidas de leitura ou edição de um candidato: {} de {} ({}); editaram {}, só leram {}, ignoradas {}.\n",
            t.acertos + t.so_leitura,
            t.validas,
            pct(t.taxa_de_seguimento()),
            t.acertos,
            t.so_leitura,
            t.sem_acerto
        ));
        s.push_str(&self.texto_do_inspector());

        s.push_str("\nPor repositório:\n");
        s.push_str(&tabela("Repositório", &self.por_repositorio));
        s.push_str(&format!("\nPor período ({}):\n", self.agrupar.nome()));
        s.push_str(&tabela("Período", &self.por_periodo));
        if self.por_agente.len() > 1 {
            s.push_str("\nPor agente:\n");
            s.push_str(&tabela("Agente", &self.por_agente));
        }

        s.push_str(&format!(
            "\nChamadas sem acerto ({}; nenhum candidato do editar foi lido nem editado depois):\n",
            self.sem_acerto.len()
        ));
        if self.sem_acerto.is_empty() {
            s.push_str("- nenhuma.\n");
        }
        for c in self.sem_acerto.iter().take(self.limite_lista) {
            s.push_str(&linha_sem_acerto(c));
        }
        if self.sem_acerto.len() > self.limite_lista {
            s.push_str(&format!(
                "- (+{} omitidas; passe `limit` maior para ver mais)\n",
                self.sem_acerto.len() - self.limite_lista
            ));
        }
        s.push_str("\nLeitura: acerto = o agente editou ao menos um arquivo que o grupo editar trouxe; recall e precisão contam só arquivos de código que o índice de texto cobre; edição e leitura valem depois da chamada e até a próxima code_search do mesmo autor no mesmo repositório; o que um subagente faz conta para a busca dele, ou para a do agente principal se o subagente não chamou a code_search.");
        s
    }

    fn texto_do_inspector(&self) -> String {
        let i = &self.inspector;
        if !i.lido {
            return "Inspector: banco de uso não lido (sem tempo das chamadas).\n".to_string();
        }
        let tempo = if i.com_tempo > 0 {
            format!(
                "; tempo médio {} ms",
                (i.soma_ms as f64 / i.com_tempo as f64).round()
            )
        } else {
            String::new()
        };
        format!(
            "Inspector: {} chamadas registradas no período, {} ligadas às sessões lidas{}; {} sem sessão correspondente (log de sessão ausente ou id de sessão diferente).\n",
            i.registradas, i.casadas, tempo, i.sem_sessao
        )
    }

    pub fn estruturado(&self) -> Value {
        let lista = |grupo: &[(String, Contagens)], chave: &str| -> Vec<Value> {
            grupo
                .iter()
                .map(|(nome, c)| {
                    let mut v = c.json();
                    v[chave] = json!(nome);
                    v
                })
                .collect()
        };
        json!({
            "period": {
                "since": self.desde.map(|d| d.to_rfc3339()),
                "until": self.ate.map(|d| d.to_rfc3339()),
                "group_by": self.agrupar.nome(),
            },
            "filters": {"repository": self.filtro_repositorio, "agent": self.filtro_agente},
            "sources": {
                "sessions": self.fontes.sessoes,
                "claude": self.fontes.claude,
                "antigravity": self.fontes.antigravity,
                "with_search": self.fontes.com_busca,
                "too_large": self.fontes.grandes_demais,
            },
            "total": self.total.json(),
            "by_agent": lista(&self.por_agente, "agent"),
            "by_repository": lista(&self.por_repositorio, "repository"),
            "by_period": lista(&self.por_periodo, "period"),
            "misses": self.sem_acerto.iter().take(self.limite_lista).map(|c| json!({
                "when": c.momento.map(|m| m.to_rfc3339()),
                "agent": c.agente,
                "session": c.sessao,
                "subagent": c.subagente,
                "repository": c.repositorio,
                "request": c.pedido,
                "terms": c.termos,
                "edit": c.editar,
                "edited": c.editados_codigo,
                "edited_in_other_group": c.editados_em_outro_grupo,
                "missing": c.faltaram,
                "warnings": c.avisos,
                "duration_ms": c.duracao_ms,
            })).collect::<Vec<_>>(),
            "misses_total": self.sem_acerto.len(),
            "inspector": {
                "read": self.inspector.lido,
                "registered": self.inspector.registradas,
                "matched": self.inspector.casadas,
                "without_session": self.inspector.sem_sessao,
                "mean_ms": (self.inspector.com_tempo > 0)
                    .then(|| self.inspector.soma_ms as f64 / self.inspector.com_tempo as f64),
            },
        })
    }
}

fn pct(taxa: Option<f64>) -> String {
    match taxa {
        Some(t) => format!("{:.1}%", t * 100.0).replace('.', ","),
        None => "—".to_string(),
    }
}

fn descrever_periodo(desde: Option<DateTime<Utc>>, ate: Option<DateTime<Utc>>) -> String {
    let data = |d: DateTime<Utc>| d.format("%Y-%m-%d %H:%M").to_string();
    match (desde, ate) {
        (Some(d), Some(a)) => format!("de {} a {}", data(d), data(a)),
        (Some(d), None) => format!("desde {}", data(d)),
        (None, Some(a)) => format!("até {}", data(a)),
        (None, None) => "todo o histórico".to_string(),
    }
}

fn tabela(titulo: &str, linhas: &[(String, Contagens)]) -> String {
    let mut s = format!(
        "| {titulo} | Chamadas | Com edição | Acertos | Taxa de acerto | Recall | Precisão | Seguidas de leitura/edição |\n|---|---|---|---|---|---|---|---|\n"
    );
    for (nome, c) in linhas {
        s.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} |\n",
            nome.replace('|', "/"),
            c.chamadas,
            c.avaliaveis,
            c.acertos,
            pct(c.taxa_de_acerto()),
            pct(c.recall()),
            pct(c.precisao()),
            pct(c.taxa_de_seguimento())
        ));
    }
    s
}

fn lista_curta(itens: &[String], limite: usize) -> String {
    let mut mostrados: Vec<&str> = itens.iter().take(limite).map(String::as_str).collect();
    let resto = itens.len().saturating_sub(limite);
    let mais = format!("+{resto}");
    if resto > 0 {
        mostrados.push(&mais);
    }
    mostrados.join(", ")
}

fn linha_sem_acerto(c: &ChamadaAvaliada) -> String {
    let quando = c.momento.map_or("(sem data)".to_string(), |m| {
        m.format("%Y-%m-%d %H:%M").to_string()
    });
    let sessao: String = c.sessao.chars().take(8).collect();
    let autor = c
        .subagente
        .as_deref()
        .map(|s| format!(" subagente {s}"))
        .unwrap_or_default();
    let resultado = if c.editados_codigo.is_empty() {
        "o agente não editou código depois e não leu nenhum candidato".to_string()
    } else {
        format!(
            "editou {} sem nenhum no editar{}",
            lista_curta(&c.editados_codigo, 4),
            if c.editados_em_outro_grupo.is_empty() {
                String::new()
            } else {
                format!(
                    " (já vinham em outro grupo: {})",
                    lista_curta(&c.editados_em_outro_grupo, 3)
                )
            }
        )
    };
    format!(
        "- {quando} {} {sessao}{autor} em {} — \"{}\" ({} termos, editar {}): {resultado}\n",
        c.agente,
        c.repositorio,
        c.pedido,
        c.termos,
        c.editar.len()
    )
}

#[cfg(test)]
mod testes {
    use super::*;

    fn chamada(
        desfecho: Desfecho,
        editar: &[&str],
        acertos: &[&str],
        editados: &[&str],
    ) -> ChamadaAvaliada {
        ChamadaAvaliada {
            agente: "claude",
            sessao: "abcdef123456".into(),
            subagente: None,
            momento: Some("2026-12-01T10:00:00Z".parse().unwrap()),
            repositorio: "C:\\app".into(),
            pedido: "pedido".into(),
            termos: 3,
            desfecho,
            editar: editar.iter().map(|s| s.to_string()).collect(),
            duvidosos: 0,
            testes: 0,
            referencia: 0,
            avisos: Vec::new(),
            editados: editados.iter().map(|s| s.to_string()).collect(),
            editados_codigo: editados.iter().map(|s| s.to_string()).collect(),
            acertos: acertos.iter().map(|s| s.to_string()).collect(),
            lidos_ou_editados: acertos.iter().map(|s| s.to_string()).collect(),
            editados_em_outro_grupo: Vec::new(),
            faltaram: Vec::new(),
            duracao_ms: Some(10),
            erro_inspector: None,
        }
    }

    #[test]
    fn contagens_e_taxas() {
        let chamadas = vec![
            // editou 2, 1 estava no editar (de 4)
            chamada(Desfecho::Acerto, &["a", "b", "c", "d"], &["a"], &["a", "z"]),
            // editou 1, nenhum no editar
            chamada(Desfecho::SemAcerto, &["a", "b"], &[], &["z"]),
            // só leu
            chamada(Desfecho::SoLeitura, &["a"], &[], &[]),
            chamada(Desfecho::ComErro, &[], &[], &[]),
            chamada(Desfecho::Ilegivel, &[], &[], &[]),
        ];
        let r = Relatorio::montar(
            &chamadas,
            None,
            None,
            Agrupamento::Mes,
            None,
            None,
            FontesLidas::default(),
            ResumoInspector::default(),
            10,
        );
        let t = &r.total;
        assert_eq!((t.chamadas, t.validas, t.avaliaveis), (5, 3, 2));
        assert_eq!(t.taxa_de_acerto(), Some(0.5));
        assert_eq!(t.recall(), Some(1.0 / 3.0));
        assert_eq!(t.precisao(), Some(1.0 / 6.0));
        assert_eq!(t.recall_medio(), Some((0.5 + 0.0) / 2.0));
        assert_eq!(t.taxa_de_seguimento(), Some(2.0 / 3.0));
        assert_eq!(r.sem_acerto.len(), 1);
        assert_eq!(r.por_periodo[0].0, "2026-12");
        let texto = r.texto();
        assert!(texto.contains("Acerto do editar: 1 das 2"), "{texto}");
        assert!(texto.contains("50,0%"), "{texto}");
        assert!(texto.contains("Chamadas sem acerto (1;"), "{texto}");
        assert!(texto.contains("editou z sem nenhum no editar"), "{texto}");
        let json = r.estruturado();
        assert_eq!(json["total"]["hits"], 1);
        assert_eq!(json["by_repository"][0]["repository"], "C:\\app");
        assert_eq!(json["misses"][0]["edited"][0], "z");
    }

    #[test]
    fn sem_chamadas_o_relatorio_diz_isso_e_agrupamentos_tem_chave() {
        let r = Relatorio::montar(
            &[],
            None,
            None,
            Agrupamento::Semana,
            None,
            None,
            FontesLidas::default(),
            ResumoInspector::default(),
            10,
        );
        assert!(r.texto().contains("Nenhuma chamada da code_search"));
        let m = Some("2026-12-02T10:00:00Z".parse().unwrap());
        assert_eq!(Agrupamento::Dia.chave(m), "2026-12-02");
        assert_eq!(Agrupamento::Semana.chave(m), "2026-W49");
        assert_eq!(Agrupamento::Mes.chave(m), "2026-12");
        assert_eq!(Agrupamento::do_texto("Semana"), Some(Agrupamento::Semana));
        assert_eq!(Agrupamento::do_texto("x"), None);
    }
}
