//! Títulos, nomes de arquivo e rótulos de janela das notas adesivas.

use std::path::Path;

use unicode_normalization::UnicodeNormalization;

/// Título mostrado quando a nota está vazia.
pub const TITULO_VAZIO: &str = "Nota sem título";

/// Rótulo da janela do widget de Foco.
pub const ROTULO_FOCO: &str = "foco";

/// Prefixo do rótulo das janelas de nota.
pub const PREFIXO_ROTULO_NOTA: &str = "sticky-";

/// Tamanho máximo, em caracteres, do nome de arquivo (sem a extensão).
const MAXIMO_NOME: usize = 80;

/// Primeira linha não vazia do corpo, sem os `#` do início; nota vazia: "Nota sem título".
pub fn titulo_do_corpo(corpo: &str) -> String {
    corpo
        .lines()
        .map(|linha| linha.trim().trim_start_matches('#').trim())
        .find(|linha| !linha.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| TITULO_VAZIO.to_string())
}

/// Nome de arquivo seguro no Windows a partir do título: troca os caracteres proibidos, apara
/// espaços e pontos e limita o tamanho. Título sem nada aproveitável vira "Nota sem título".
pub fn nome_de_arquivo(titulo: &str) -> String {
    let trocado: String = titulo
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let compactado = trocado.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut nome: String = compactado.chars().take(MAXIMO_NOME).collect();
    nome = nome
        .trim_matches(|c: char| c == ' ' || c == '.')
        .to_string();
    if nome.is_empty() {
        return TITULO_VAZIO.to_string();
    }
    if reservado_do_windows(&nome) {
        nome.insert(0, '_');
    }
    nome
}

/// Nome reservado do Windows (CON, PRN, AUX, NUL, COM1 a COM9, LPT1 a LPT9).
fn reservado_do_windows(nome: &str) -> bool {
    let base = nome.split('.').next().unwrap_or("").to_ascii_uppercase();
    matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || matches!(
            base.strip_prefix("COM").or_else(|| base.strip_prefix("LPT")),
            Some(numero) if matches!(numero.as_bytes(), [b'1'..=b'9'])
        )
}

/// Primeiro nome livre na pasta: o próprio, depois com sufixo " 2", " 3"... (sem `.md`).
pub fn nome_unico(pasta: &Path, base: &str) -> String {
    let mut candidato = base.to_string();
    let mut numero = 1u32;
    while pasta.join(format!("{candidato}.md")).exists() {
        numero += 1;
        candidato = format!("{base} {numero}");
    }
    candidato
}

/// Confere que o id (nome de arquivo sem `.md`) não escapa da pasta das notas.
pub fn id_valido(id: &str) -> bool {
    !id.trim().is_empty()
        && id == id.trim()
        && !id.starts_with('.')
        && !id.ends_with('.')
        && !id.chars().any(|c| {
            c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
}

/// Rótulo da janela de uma nota: `sticky-<slug>`. O slug é ASCII minúsculo; quando o id tem
/// acentos ou símbolos que o slug perde, um sufixo curto do id mantém o rótulo único.
pub fn rotulo_da_nota(id: &str) -> String {
    let sem_acentos: String = id
        .nfd()
        .filter(|c| c.is_ascii() || !unicode_normalization::char::is_combining_mark(*c))
        .collect();
    let mut slug = String::new();
    for c in sem_acentos.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-').to_string();
    let exato = !slug.is_empty() && id.to_lowercase().replace(' ', "-") == slug;
    if exato {
        format!("{PREFIXO_ROTULO_NOTA}{slug}")
    } else if slug.is_empty() {
        format!("{PREFIXO_ROTULO_NOTA}{:08x}", hash(id))
    } else {
        format!("{PREFIXO_ROTULO_NOTA}{slug}-{:08x}", hash(id))
    }
}

/// FNV-1a de 32 bits: estável entre execuções (o `DefaultHasher` não garante isso).
fn hash(texto: &str) -> u32 {
    let mut valor: u32 = 0x811c_9dc5;
    for byte in texto.as_bytes() {
        valor ^= u32::from(*byte);
        valor = valor.wrapping_mul(0x0100_0193);
    }
    valor
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn titulo_e_a_primeira_linha_sem_cerquilhas() {
        assert_eq!(
            titulo_do_corpo("\n\n## Checklist da release\n- [ ] a"),
            "Checklist da release"
        );
        assert_eq!(titulo_do_corpo("   \n"), TITULO_VAZIO);
        assert_eq!(titulo_do_corpo(""), TITULO_VAZIO);
    }

    #[test]
    fn nome_de_arquivo_troca_proibidos_e_limita() {
        assert_eq!(nome_de_arquivo("Release: 2026/11?"), "Release 2026 11");
        assert_eq!(nome_de_arquivo("..."), TITULO_VAZIO);
        assert_eq!(nome_de_arquivo("CON"), "_CON");
        assert_eq!(
            nome_de_arquivo(&"a".repeat(200)).chars().count(),
            MAXIMO_NOME
        );
    }

    #[test]
    fn nome_unico_acrescenta_sufixo() {
        let pasta = tempfile::tempdir().unwrap();
        assert_eq!(nome_unico(pasta.path(), "Nota"), "Nota");
        std::fs::write(pasta.path().join("Nota.md"), "").unwrap();
        assert_eq!(nome_unico(pasta.path(), "Nota"), "Nota 2");
        std::fs::write(pasta.path().join("Nota 2.md"), "").unwrap();
        assert_eq!(nome_unico(pasta.path(), "Nota"), "Nota 3");
    }

    #[test]
    fn id_com_separador_ou_ponto_inicial_e_recusado() {
        assert!(id_valido("Checklist da release rel-2026.11.3"));
        assert!(!id_valido("../fora"));
        assert!(!id_valido("a/b"));
        assert!(!id_valido(".oculta"));
        assert!(!id_valido(""));
    }

    #[test]
    fn rotulo_e_estavel_e_distingue_ids_parecidos() {
        assert_eq!(rotulo_da_nota("Lista simples"), "sticky-lista-simples");
        let a = rotulo_da_nota("Revisão: PR 52");
        let b = rotulo_da_nota("Revisao PR 52");
        assert_ne!(a, b);
        assert!(a.starts_with("sticky-revisao-pr-52-"));
        assert_eq!(a, rotulo_da_nota("Revisão: PR 52"));
        assert!(rotulo_da_nota("???").starts_with("sticky-"));
    }
}
