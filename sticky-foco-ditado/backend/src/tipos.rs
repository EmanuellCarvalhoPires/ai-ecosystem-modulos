//! Tipos serializados do módulo. Os nomes dos campos (snake_case) casam com
//! `ui/src/telas/sticky-notes/apiSticky.ts`.

use serde::{Deserialize, Serialize};

/// Maior índice de cor de uma nota (0 é a cor padrão; 1 a 6 são `canvas-1` a `canvas-6`).
pub const COR_MAXIMA: u8 = 6;

/// Nota adesiva: um arquivo `.md` na pasta configurada do cofre.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotaAdesiva {
    /// Nome do arquivo sem `.md`.
    pub id: String,
    /// Primeira linha não vazia do corpo, sem `#`.
    pub titulo: String,
    /// Caminho relativo ao cofre.
    pub caminho: String,
    pub cor: u8,
    pub arquivada: bool,
    pub criada_em: String,
    pub atualizada_em: String,
    /// Markdown sem o frontmatter (fim de linha sempre `\n`).
    pub corpo: String,
}

/// Tarefa pendente da Fila de Foco (a primeira é a atual).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TarefaFoco {
    pub titulo: String,
    pub duracao_min: Option<u32>,
    /// Horário opcional do dia (relógio local, `HH:MM` de 24 h) em que o app avisa.
    #[serde(default)]
    pub horario: Option<String>,
}

/// Tarefa concluída, com data/hora e tempo gasto.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TarefaConcluida {
    pub titulo: String,
    pub concluida_em: String,
    pub gasto_min: u32,
    pub duracao_min: Option<u32>,
}

/// Conteúdo do `Fila de Foco.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilaFoco {
    pub pendentes: Vec<TarefaFoco>,
    pub concluidas: Vec<TarefaConcluida>,
}

fn falso() -> bool {
    false
}

/// Timer da tarefa atual. `iniciado_em_ms` nulo = pausado.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EstadoTimer {
    pub titulo: String,
    pub duracao_seg: u64,
    #[serde(default)]
    pub acumulado_seg: u64,
    #[serde(default)]
    pub iniciado_em_ms: Option<i64>,
    #[serde(default = "falso")]
    pub esgotado_avisado: bool,
}

/// Fila e timer, com a hora do backend para a interface calcular o restante.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EstadoFoco {
    pub fila: FilaFoco,
    pub timer: Option<EstadoTimer>,
    pub agora_ms: i64,
}

/// Ação do comando `foco_timer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AcaoTimer {
    Iniciar,
    Pausar,
    Reiniciar,
    Estender,
    Definir,
}

/// Tipo da janela flutuante.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TipoJanela {
    Nota,
    Foco,
}

fn verdadeiro() -> bool {
    true
}

/// Estado de uma janela flutuante. Posição (`x`, `y`) em pixels físicos; `largura` e `altura`
/// em pixels lógicos (CSS), o mesmo que a interface usa para pedir um tamanho.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EstadoJanela {
    pub rotulo: String,
    pub tipo: TipoJanela,
    #[serde(default)]
    pub nota_id: Option<String>,
    pub x: i32,
    pub y: i32,
    pub largura: f64,
    pub altura: f64,
    /// Tamanho a recuperar quando a janela sai do modo bolinha (nulo: o padrão do tipo).
    #[serde(default)]
    pub largura_normal: Option<f64>,
    #[serde(default)]
    pub altura_normal: Option<f64>,
    #[serde(default)]
    pub monitor: Option<String>,
    #[serde(default)]
    pub aberta: bool,
    #[serde(default = "verdadeiro")]
    pub fixada: bool,
    #[serde(default = "verdadeiro")]
    pub protegida: bool,
    /// Falso quando o Windows não deixa esconder a janela da captura. Calculado ao devolver.
    #[serde(default)]
    pub protecao_suportada: bool,
    #[serde(default)]
    pub bolinha: bool,
}

/// Versão do formato do `sticky-notes.json`.
pub const VERSAO_ESTADO_LOCAL: u32 = 1;

fn versao_estado() -> u32 {
    VERSAO_ESTADO_LOCAL
}

/// Horários de tarefa já avisados hoje (para não repetir, nem depois de reiniciar o app).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvisosHorario {
    /// Dia (`AAAA-MM-DD`, hora local) a que as chaves se referem.
    #[serde(default)]
    pub data: String,
    /// Uma chave `HH:MM|título` por tarefa já avisada.
    #[serde(default)]
    pub chaves: Vec<String>,
}

/// Conteúdo do `sticky-notes.json` (fora do cofre).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EstadoLocal {
    #[serde(default = "versao_estado")]
    pub versao: u32,
    #[serde(default)]
    pub janelas: Vec<EstadoJanela>,
    #[serde(default)]
    pub timer: Option<EstadoTimer>,
    #[serde(default)]
    pub horarios_avisados: AvisosHorario,
}

impl Default for EstadoLocal {
    fn default() -> Self {
        Self {
            versao: VERSAO_ESTADO_LOCAL,
            janelas: Vec::new(),
            timer: None,
            horarios_avisados: AvisosHorario::default(),
        }
    }
}

/// Mudança de nota enviada no evento `sticky-mudou`: `{ "nota": ... }` ou `{ "excluida": "id" }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MudancaSticky {
    Nota(NotaAdesiva),
    Excluida(String),
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn mudanca_serializa_no_formato_do_adr() {
        let json = serde_json::to_value(MudancaSticky::Excluida("x".to_string())).unwrap();
        assert_eq!(json, serde_json::json!({ "excluida": "x" }));
    }

    #[test]
    fn estado_local_do_adr_carrega_sem_protecao_suportada() {
        let json = r#"{
          "versao": 1,
          "janelas": [
            { "rotulo": "sticky-a", "tipo": "nota", "nota_id": "A", "x": 1520, "y": 80,
              "largura": 300, "altura": 320, "monitor": "\\\\.\\DISPLAY1",
              "aberta": true, "fixada": true, "protegida": true, "bolinha": false }
          ],
          "timer": { "titulo": "T", "duracao_seg": 3600, "acumulado_seg": 1308,
                     "iniciado_em_ms": 1795697000000, "esgotado_avisado": false }
        }"#;
        let estado: EstadoLocal = serde_json::from_str(json).unwrap();
        assert_eq!(estado.janelas[0].tipo, TipoJanela::Nota);
        assert!(!estado.janelas[0].protecao_suportada);
        assert_eq!(estado.timer.unwrap().iniciado_em_ms, Some(1795697000000));
        // Arquivo antigo, sem `horarios_avisados`: começa vazio.
        assert_eq!(estado.horarios_avisados, AvisosHorario::default());
    }

    #[test]
    fn tarefa_serializa_horario_nulo_quando_ausente() {
        let tarefa = TarefaFoco {
            titulo: "T".to_string(),
            duracao_min: None,
            horario: None,
        };
        let json = serde_json::to_value(&tarefa).unwrap();
        assert_eq!(json["horario"], serde_json::Value::Null);
        let com: TarefaFoco =
            serde_json::from_str(r#"{"titulo":"T","duracao_min":5,"horario":"15:30"}"#).unwrap();
        assert_eq!(com.horario.as_deref(), Some("15:30"));
        let antiga: TarefaFoco = serde_json::from_str(r#"{"titulo":"T","duracao_min":5}"#).unwrap();
        assert_eq!(antiga.horario, None);
    }
}
