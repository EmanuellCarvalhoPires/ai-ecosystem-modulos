//! Ajustes da `search` e do `get_section` para a IA chegar ao código (AIE-61).
//!
//! A `search` do app, sem `scope`, olha só o cofre; e, numa pasta, para quando junta o limite de
//! resultados, na ordem dos arquivos: `docs` e traduções podem ocupar todas as vagas antes do
//! código. Aqui ficam as regras que fazem a busca da IA cobrir o que o chat liberou e buscar o
//! código à parte.

use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;

use crate::fontes::Achado;

/// Extensões da passada só de código.
pub const EXTENSOES_DE_CODIGO: &[&str] = &[
    "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "rs", "go", "java", "cs", "kt", "swift", "php",
    "rb", "c", "cpp", "h", "sql", "ps1", "sh",
];

/// Resultados pedidos na passada de código, para ordenar antes de cortar.
pub const LIMITE_DA_PASSADA_DE_CODIGO: usize = 50;

const PALAVRAS_DE_CODIGO: &[&str] = &[
    "código",
    "codigo",
    "code",
    "função",
    "funcao",
    "funções",
    "funcoes",
    "function",
    "backend",
    "frontend",
    "resolver",
    "resolvers",
    "classe",
    "método",
    "metodo",
    "componente",
    "endpoint",
    "repositório",
    "repositorio",
];

/// A pergunta da pessoa é sobre código?
pub fn pergunta_de_codigo(pergunta: &str) -> bool {
    pergunta
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|p| PALAVRAS_DE_CODIGO.contains(&p))
}

/// Algum termo parece um nome do código (`camelCase`, `snake_case`, `chamada()`)?
pub fn tem_nome_de_codigo(termos: &str) -> bool {
    termos.split_whitespace().any(|t| {
        let t = t.trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != ')');
        let letras: Vec<char> = t.chars().collect();
        let camel = letras
            .windows(2)
            .any(|par| par[0].is_lowercase() && par[1].is_uppercase());
        let cobra = t.contains('_') && t.chars().any(char::is_alphabetic);
        camel || cobra || t.ends_with("()")
    })
}

/// Texto dos termos de uma chamada (`terms` ou `termos`, texto ou lista).
pub fn termos_de(args: &Value) -> String {
    match args.get("terms").or_else(|| args.get("termos")) {
        Some(Value::String(t)) => t.clone(),
        Some(Value::Array(itens)) => itens
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

fn eh_teste(caminho: &str) -> bool {
    let c = caminho.replace('\\', "/").to_lowercase();
    [
        "/__tests__/",
        "/__mocks__/",
        "/test/",
        "/tests/",
        ".test.",
        ".spec.",
        "testfixtures",
        "_test.",
    ]
    .iter()
    .any(|m| c.contains(m))
}

fn parece_definicao(trecho: &str) -> bool {
    [
        "export ",
        "function ",
        "class ",
        "interface ",
        "const ",
        "fn ",
        "def ",
        "func ",
    ]
    .iter()
    .any(|m| trecho.contains(m))
}

/// Código do app antes dos testes e, dentro de cada grupo, declarações antes de usos.
pub fn ordenar_codigo(achados: &mut [Achado]) {
    achados.sort_by_key(|a| (eh_teste(&a.link.alvo), !parece_definicao(&a.trecho)));
}

/// Caminho comparável: absoluto (o relativo é do cofre), com `/` e minúsculo.
fn chave(caminho: &str, cofre: Option<&Path>) -> String {
    let normal = caminho.replace('\\', "/").to_lowercase();
    let absoluto = normal.chars().nth(1) == Some(':') || normal.starts_with('/');
    match cofre {
        Some(c) if !absoluto => format!(
            "{}/{normal}",
            c.display()
                .to_string()
                .replace('\\', "/")
                .to_lowercase()
                .trim_end_matches('/')
        ),
        _ => normal,
    }
}

/// Junta as listas em até `limite` resultados, sem repetir arquivo. O código (já ordenado) leva
/// até 2/3 das vagas; as outras listas se revezam no resto; sobrando vaga, volta o código.
pub fn juntar(
    codigo: Vec<Achado>,
    outras: Vec<Vec<Achado>>,
    limite: usize,
    cofre: Option<&Path>,
) -> Vec<Achado> {
    let mut vistos = HashSet::new();
    let mut saida = Vec::new();
    let vagas_do_codigo = (limite * 2 / 3).max(1);
    let mut codigo = codigo.into_iter();
    let mut por = |a: Achado, saida: &mut Vec<Achado>| {
        if saida.len() < limite && vistos.insert(chave(&a.link.alvo, cofre)) {
            saida.push(a);
        }
    };
    while saida.len() < vagas_do_codigo {
        let Some(a) = codigo.next() else { break };
        por(a, &mut saida);
    }
    let mut filas: Vec<_> = outras.into_iter().map(Vec::into_iter).collect();
    let mut andou = true;
    while andou && saida.len() < limite {
        andou = false;
        for fila in &mut filas {
            if let Some(a) = fila.next() {
                andou = true;
                por(a, &mut saida);
            }
        }
    }
    for a in codigo {
        por(a, &mut saida);
    }
    saida
}

/// Entre os caminhos achados pelo nome, os que terminam no caminho incompleto pedido.
pub fn que_terminam_em<'a>(caminhos: impl Iterator<Item = &'a str>, pedido: &str) -> Vec<String> {
    let pedido = pedido.replace('\\', "/").to_lowercase();
    let pedido = pedido.trim_start_matches("./").trim_start_matches('/');
    let mut vistos = HashSet::new();
    caminhos
        .filter(|c| {
            let c = c.replace('\\', "/").to_lowercase();
            c == pedido || c.ends_with(&format!("/{pedido}"))
        })
        .filter(|c| vistos.insert(c.replace('\\', "/").to_lowercase()))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::fontes::{Link, Origem, TipoLink};

    fn achado(caminho: &str, trecho: &str) -> Achado {
        Achado {
            origem: Origem::Computador,
            titulo: caminho.to_string(),
            trecho: trecho.to_string(),
            link: Link {
                tipo: TipoLink::Arquivo,
                alvo: caminho.to_string(),
            },
            linha: None,
        }
    }

    #[test]
    fn reconhece_pergunta_e_nome_de_codigo() {
        assert!(pergunta_de_codigo("qual a função do backend?"));
        assert!(!pergunta_de_codigo("quando vence o contrato?"));
        assert!(tem_nome_de_codigo("onde usa fazerPedido"));
        assert!(tem_nome_de_codigo("motor_local"));
        assert!(tem_nome_de_codigo("salvar()"));
        assert!(!tem_nome_de_codigo("contrato Initech AIE-61 PDF"));
    }

    #[test]
    fn codigo_nao_some_atras_dos_documentos() {
        let docs: Vec<Achado> = (0..10)
            .map(|i| achado(&format!("C:/r/docs/{i}.md"), "texto"))
            .collect();
        let mut codigo = vec![
            achado("C:/r/src/__tests__/a.test.ts", "const fazer = () => 1"),
            achado("C:/r/src/uso.ts", "fazer()"),
            achado("C:/r/src/def.ts", "export const fazer = ("),
        ];
        ordenar_codigo(&mut codigo);
        let notas = vec![achado("Notas/a.md", "x")];
        // A mesma nota, achada pelo caminho absoluto, não repete.
        let mut indexadas = vec![achado("C:/cofre/Notas/a.md", "x")];
        indexadas.extend(docs);
        let juntos = juntar(
            codigo,
            vec![notas, indexadas],
            6,
            Some(Path::new("C:\\cofre")),
        );
        let caminhos: Vec<&str> = juntos.iter().map(|a| a.link.alvo.as_str()).collect();
        assert_eq!(
            &caminhos[..3],
            [
                "C:/r/src/def.ts",
                "C:/r/src/uso.ts",
                "C:/r/src/__tests__/a.test.ts"
            ]
        );
        assert_eq!(caminhos.len(), 6);
        assert!(caminhos.contains(&"Notas/a.md"));
        assert!(!caminhos.contains(&"C:/cofre/Notas/a.md"));
    }

    #[test]
    fn caminho_incompleto_acha_pelo_fim() {
        let achados = [
            "C:/a/src/resolvers/x.ts",
            "C:/b/src/resolvers/x.ts",
            "C:/c/src/outros/x.ts",
            "C:/d/meusrc/resolvers/x.ts",
        ];
        assert_eq!(
            que_terminam_em(achados.into_iter(), "src\\resolvers\\x.ts"),
            ["C:/a/src/resolvers/x.ts", "C:/b/src/resolvers/x.ts"]
        );
    }
}
