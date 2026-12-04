//! Datas e horas locais, sempre recebidas como parâmetro nas regras puras para os testes.

use std::path::Path;
use std::time::SystemTime;

use chrono::{DateTime, FixedOffset, Local, SecondsFormat};

/// Agora, na hora local, com o deslocamento do fuso.
pub fn agora_local() -> DateTime<FixedOffset> {
    Local::now().fixed_offset()
}

/// Agora em milissegundos desde 1970 (UTC).
pub fn agora_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// RFC 3339 com milissegundos, para `atualizada_em` (o milissegundo reduz falsos negativos do
/// controle de concorrência quando duas janelas gravam no mesmo segundo).
pub fn iso_ms(momento: DateTime<FixedOffset>) -> String {
    momento.to_rfc3339_opts(SecondsFormat::Millis, false)
}

/// RFC 3339 em segundos, para `criada_em` e `concluida_em`.
pub fn iso_seg(momento: DateTime<FixedOffset>) -> String {
    momento.to_rfc3339_opts(SecondsFormat::Secs, false)
}

/// Data e hora de um arquivo (modificação), na hora local; vazio se o sistema não informar.
pub fn iso_do_arquivo(caminho: &Path) -> String {
    let Ok(modificado) = std::fs::metadata(caminho).and_then(|m| m.modified()) else {
        return String::new();
    };
    iso_de_sistema(modificado)
}

fn iso_de_sistema(momento: SystemTime) -> String {
    let local: DateTime<Local> = momento.into();
    iso_seg(local.fixed_offset())
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn iso_ms_e_iso_seg_formatam_com_o_fuso() {
        let momento = DateTime::parse_from_rfc3339("2026-11-26T10:42:13.456-03:00").unwrap();
        assert_eq!(iso_ms(momento), "2026-11-26T10:42:13.456-03:00");
        assert_eq!(iso_seg(momento), "2026-11-26T10:42:13-03:00");
    }
}
