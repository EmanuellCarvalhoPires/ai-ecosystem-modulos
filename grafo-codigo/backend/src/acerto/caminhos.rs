//! Caminhos do relatório de acerto: normalização para comparar o que a `code_search` sugeriu
//! (caminhos relativos ao repositório, com `/`) com o que o agente leu e editou (caminhos
//! absolutos do Windows, com `\` ou `/`, às vezes em minúsculas ou no estilo do Git Bash).

use std::sync::LazyLock;

use regex::Regex;

use crate::texto::EXTENSOES_TEXTO;

static RE_GIT_BASH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/([a-zA-Z])/").expect("regex valida"));

/// Forma de comparação de um caminho: `/` como separador, sem `.` nem `..`, sem barra no fim,
/// sem prefixo `\\?\` ou `file:///`, estilo Git Bash (`/c/x`) como `c:/x` e tudo em minúsculas
/// (o sistema de arquivos do Windows não diferencia).
pub fn normalizar(caminho: &str) -> String {
    let mut texto = caminho.trim().trim_matches(['"', '\'']).to_string();
    if let Some(resto) = texto.strip_prefix("file:///") {
        texto = resto.replace("%20", " ");
    }
    texto = texto.replace('\\', "/");
    if let Some(resto) = texto.strip_prefix("//?/") {
        texto = resto.to_string();
    }
    if let Some(captura) = RE_GIT_BASH.captures(&texto) {
        let unidade = captura[1].to_ascii_lowercase();
        texto = format!("{unidade}:/{}", &texto[captura[0].len()..]);
    }
    let comeca_na_raiz = texto.starts_with('/');
    let mut partes: Vec<&str> = Vec::new();
    for parte in texto.split('/') {
        match parte {
            "" | "." => {}
            ".." => {
                // Não sobe acima da unidade (`c:`) nem da raiz.
                if partes.last().is_some_and(|p| !p.ends_with(':')) {
                    partes.pop();
                }
            }
            outra => partes.push(outra),
        }
    }
    let juntas = partes.join("/");
    let normal = if comeca_na_raiz && !tem_unidade(&juntas) {
        format!("/{juntas}")
    } else {
        juntas
    };
    normal.to_lowercase()
}

fn tem_unidade(texto: &str) -> bool {
    let mut letras = texto.chars();
    matches!(
        (letras.next(), letras.next()),
        (Some(a), Some(':')) if a.is_ascii_alphabetic()
    )
}

/// Caminho já normalizado que começa na raiz do disco ou numa unidade.
pub fn eh_absoluto(normalizado: &str) -> bool {
    normalizado.starts_with('/') || tem_unidade(normalizado)
}

/// Parte de `caminho` (normalizado) que fica dentro de `raiz` (normalizada), sem a barra inicial.
pub fn relativo_a(caminho: &str, raiz: &str) -> Option<String> {
    let resto = caminho.strip_prefix(raiz)?.strip_prefix('/')?;
    (!resto.is_empty()).then(|| resto.to_string())
}

/// Caminho relativo à raiz do repositório de um caminho como o agente o escreveu: absoluto vale
/// se estiver dentro da raiz; relativo é resolvido pela pasta de trabalho da sessão e, se isso
/// não cair na raiz, pela própria raiz.
pub fn resolver(caminho: &str, cwd: Option<&str>, raiz: &str) -> Option<String> {
    let normal = normalizar(caminho);
    if normal.is_empty() {
        return None;
    }
    if eh_absoluto(&normal) {
        return relativo_a(&normal, raiz);
    }
    if let Some(cwd) = cwd {
        let junto = normalizar(&format!("{cwd}/{normal}"));
        if let Some(relativo) = relativo_a(&junto, raiz) {
            return Some(relativo);
        }
    }
    Some(normal)
}

/// O arquivo é de um tipo que o índice de texto da `code_search` cobre (`texto::EXTENSOES_TEXTO`).
pub fn eh_codigo(caminho: &str) -> bool {
    caminho
        .rsplit_once('.')
        .is_some_and(|(_, ext)| EXTENSOES_TEXTO.contains(&ext))
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn normaliza_separadores_caixa_prefixos_e_pontos() {
        assert_eq!(
            normalizar(r"C:\Users\Pessoa\App\src\..\lib.rs"),
            "c:/users/pessoa/app/lib.rs"
        );
        assert_eq!(normalizar(r"\\?\C:\x\y\"), "c:/x/y");
        assert_eq!(normalizar("/c/Users/T/app"), "c:/users/t/app");
        assert_eq!(normalizar("file:///C:/Meu%20App/a.ts"), "c:/meu app/a.ts");
        assert_eq!(normalizar("./ui/src//a.tsx"), "ui/src/a.tsx");
        assert_eq!(normalizar("/home/u/x"), "/home/u/x");
        assert_eq!(normalizar("C:/../a"), "c:/a");
    }

    #[test]
    fn relativo_so_dentro_da_raiz() {
        let raiz = normalizar(r"C:\Users\T\app");
        assert_eq!(
            relativo_a(&normalizar(r"c:\users\t\APP\ui\Src\A.tsx"), &raiz).as_deref(),
            Some("ui/src/a.tsx")
        );
        assert_eq!(
            relativo_a(&normalizar(r"C:\Users\T\app2\a.rs"), &raiz),
            None
        );
        assert_eq!(relativo_a(&raiz, &raiz), None);
    }

    #[test]
    fn resolve_relativo_pela_pasta_de_trabalho_ou_pela_raiz() {
        let raiz = normalizar(r"C:\Users\T\app");
        assert_eq!(
            resolver("src/a.rs", Some(r"C:\Users\T\app\crates\x"), &raiz).as_deref(),
            Some("crates/x/src/a.rs")
        );
        assert_eq!(
            resolver("ui/a.ts", Some(r"C:\Users\T\Cofre"), &raiz).as_deref(),
            Some("ui/a.ts")
        );
        assert_eq!(resolver(r"D:\outro\a.rs", None, &raiz), None);
    }

    #[test]
    fn codigo_segue_as_extensoes_do_indice_de_texto() {
        assert!(eh_codigo("ui/src/a.tsx"));
        assert!(!eh_codigo("docs/leia-me.md"));
        assert!(!eh_codigo("sem_extensao"));
    }
}
