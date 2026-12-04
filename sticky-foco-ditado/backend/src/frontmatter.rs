//! Frontmatter das notas adesivas: leitura e troca de chaves conhecidas sem perder as demais.
//!
//! O bloco é tratado como linhas de texto: só as linhas das chaves que o módulo conhece são
//! trocadas; chaves desconhecidas (inclusive com valor em várias linhas) voltam exatamente como
//! estavam.

/// Nota separada em linhas de frontmatter e corpo. Fim de linha sempre `\n`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Documento {
    /// Linhas entre os dois `---` (sem eles); `None` se o arquivo não tem frontmatter.
    pub linhas: Option<Vec<String>>,
    /// Texto depois do frontmatter.
    pub corpo: String,
}

/// Separa o frontmatter do corpo. Aceita BOM e `\r\n`.
pub fn dividir(texto: &str) -> Documento {
    let texto = texto.strip_prefix('\u{feff}').unwrap_or(texto);
    let texto = texto.replace("\r\n", "\n");
    let Some(resto) = texto.strip_prefix("---\n") else {
        return Documento {
            linhas: None,
            corpo: texto,
        };
    };

    let mut linhas = Vec::new();
    let mut inicio = 0usize;
    for linha in resto.split_inclusive('\n') {
        let fim = inicio + linha.len();
        if linha.trim_end_matches('\n').trim_end() == "---" {
            return Documento {
                linhas: Some(linhas),
                corpo: resto[fim..].to_string(),
            };
        }
        linhas.push(linha.trim_end_matches('\n').to_string());
        inicio = fim;
    }
    // Sem o `---` de fechamento: não é frontmatter, é texto.
    Documento {
        linhas: None,
        corpo: texto,
    }
}

impl Documento {
    /// Valor de uma chave de primeiro nível (sem aspas); `None` se não existir.
    pub fn valor(&self, chave: &str) -> Option<String> {
        let linhas = self.linhas.as_ref()?;
        linhas.iter().find_map(|linha| valor_da_linha(linha, chave))
    }

    /// Define o valor de uma chave: troca a linha existente ou acrescenta no fim do bloco.
    pub fn definir(&mut self, chave: &str, valor: &str) {
        let linhas = self.linhas.get_or_insert_with(Vec::new);
        let nova = format!("{chave}: {valor}");
        match linhas
            .iter()
            .position(|linha| valor_da_linha(linha, chave).is_some())
        {
            Some(indice) => linhas[indice] = nova,
            None => linhas.push(nova),
        }
    }

    /// Texto completo da nota: frontmatter (se houver) e corpo.
    pub fn montar(&self) -> String {
        let mut saida = String::new();
        if let Some(linhas) = &self.linhas {
            saida.push_str("---\n");
            for linha in linhas {
                saida.push_str(linha);
                saida.push('\n');
            }
            saida.push_str("---\n");
        }
        saida.push_str(&self.corpo);
        saida
    }
}

/// Valor da linha `chave: valor` (a chave precisa começar na coluna 0).
fn valor_da_linha(linha: &str, chave: &str) -> Option<String> {
    let resto = linha.strip_prefix(chave)?.strip_prefix(':')?;
    let valor = resto.trim();
    let sem_aspas = valor
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| valor.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .unwrap_or(valor);
    Some(sem_aspas.to_string())
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn divide_frontmatter_e_corpo() {
        let doc = dividir("---\ntipo: sticky-note\ncor: 4\n---\nTítulo\n\n- [ ] a\n");
        assert_eq!(doc.valor("cor").as_deref(), Some("4"));
        assert_eq!(doc.corpo, "Título\n\n- [ ] a\n");
    }

    #[test]
    fn sem_frontmatter_tudo_e_corpo() {
        let doc = dividir("Só texto\n---\noutro\n");
        assert!(doc.linhas.is_none());
        assert_eq!(doc.corpo, "Só texto\n---\noutro\n");
    }

    #[test]
    fn frontmatter_sem_fechamento_vira_texto() {
        let doc = dividir("---\ncor: 1\nsem fim\n");
        assert!(doc.linhas.is_none());
        assert_eq!(doc.corpo, "---\ncor: 1\nsem fim\n");
    }

    #[test]
    fn normaliza_crlf_e_bom() {
        let doc = dividir("\u{feff}---\r\ncor: 2\r\n---\r\nlinha\r\n");
        assert_eq!(doc.valor("cor").as_deref(), Some("2"));
        assert_eq!(doc.corpo, "linha\n");
    }

    #[test]
    fn definir_troca_e_acrescenta_preservando_chaves_desconhecidas() {
        let mut doc = dividir("---\ntipo: sticky-note\ntags:\n  - a\n  - b\ncor: 1\n---\ncorpo");
        doc.definir("cor", "5");
        doc.definir("atualizada_em", "2026-11-26T10:00:00.000-03:00");
        assert_eq!(
            doc.montar(),
            "---\ntipo: sticky-note\ntags:\n  - a\n  - b\ncor: 5\natualizada_em: 2026-11-26T10:00:00.000-03:00\n---\ncorpo"
        );
    }

    #[test]
    fn valor_tira_aspas_e_nao_confunde_prefixos() {
        let doc = dividir("---\ncor_extra: 9\ncor: \"3\"\n---\n");
        assert_eq!(doc.valor("cor").as_deref(), Some("3"));
        assert_eq!(doc.valor("cor_extra").as_deref(), Some("9"));
    }
}
