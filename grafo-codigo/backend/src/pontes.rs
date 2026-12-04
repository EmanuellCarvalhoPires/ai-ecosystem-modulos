//! Pontes entre a interface e o backend Tauri, que o Graphify não liga: cada `invoke("x")` do
//! TypeScript com o `#[tauri::command] fn x` do Rust. Lê o código-fonte direto (não depende do
//! grafo), então vale mesmo com o grafo desatualizado.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;

use crate::arquivos::{arquivos_de_codigo, relativo};

/// Ponto do código: nome do comando, arquivo relativo e linha (1-based).
#[derive(Debug, Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ponto {
    pub nome: String,
    pub arquivo: String,
    pub linha: u32,
}

/// Comandos declarados no Rust e chamadas `invoke` da interface.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Pontes {
    pub comandos: Vec<Ponto>,
    pub chamadas: Vec<Ponto>,
}

fn regex_atributo() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    // Só no começo da linha: ignora o atributo citado em comentários e literais de texto.
    R.get_or_init(|| {
        Regex::new(r"(?m)^[ \t]*#\[\s*tauri::command\b[^\]]*\]").expect("regex válida")
    })
}

fn regex_fn() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)").expect("regex válida"))
}

fn regex_invoke() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r#"\binvoke\s*(?:<[^;]*?>)?\s*\(\s*["'`]([A-Za-z_][A-Za-z0-9_]*)["'`]"#)
            .expect("regex válida")
    })
}

fn linha_do_byte(texto: &str, byte: usize) -> u32 {
    let linhas = texto[..byte.min(texto.len())]
        .bytes()
        .filter(|b| *b == b'\n')
        .count();
    u32::try_from(linhas + 1).unwrap_or(u32::MAX)
}

/// Comandos `#[tauri::command]` de um arquivo Rust.
pub fn comandos_do_rust(texto: &str, arquivo: &str) -> Vec<Ponto> {
    let mut saida = Vec::new();
    for atributo in regex_atributo().find_iter(texto) {
        let resto = &texto[atributo.end()..];
        let proximo = regex_atributo()
            .find(resto)
            .map_or(resto.len(), |m| m.start());
        let Some(funcao) = regex_fn().captures(&resto[..proximo]) else {
            continue;
        };
        let nome = funcao.get(1).expect("grupo 1");
        saida.push(Ponto {
            nome: nome.as_str().to_string(),
            arquivo: arquivo.to_string(),
            linha: linha_do_byte(texto, atributo.end() + nome.start()),
        });
    }
    saida
}

/// Chamadas `invoke("x")` de um arquivo TypeScript ou JavaScript.
pub fn chamadas_do_ts(texto: &str, arquivo: &str) -> Vec<Ponto> {
    regex_invoke()
        .captures_iter(texto)
        .map(|c| {
            let nome = c.get(1).expect("grupo 1");
            Ponto {
                nome: nome.as_str().to_string(),
                arquivo: arquivo.to_string(),
                linha: linha_do_byte(texto, nome.start()),
            }
        })
        .collect()
}

/// Varre o repositório e junta os dois lados.
pub fn varrer(raiz: &Path) -> Pontes {
    let mut pontes = Pontes::default();
    for caminho in arquivos_de_codigo(raiz) {
        let Ok(texto) = fs::read_to_string(&caminho) else {
            continue;
        };
        let arquivo = relativo(raiz, &caminho);
        if arquivo.ends_with(".rs") {
            if texto.contains("tauri::command") {
                pontes.comandos.extend(comandos_do_rust(&texto, &arquivo));
            }
        } else if texto.contains("invoke") && !arquivo.ends_with(".py") {
            pontes.chamadas.extend(chamadas_do_ts(&texto, &arquivo));
        }
    }
    pontes.comandos.sort();
    pontes.chamadas.sort();
    pontes
}

impl Pontes {
    /// Chamadas da interface para este comando.
    pub fn chamadas_de(&self, nome: &str) -> Vec<&Ponto> {
        self.chamadas.iter().filter(|c| c.nome == nome).collect()
    }

    /// Declaração Rust do comando, se houver.
    pub fn comando(&self, nome: &str) -> Option<&Ponto> {
        self.comandos.iter().find(|c| c.nome == nome)
    }

    /// Texto compacto: pares ligados, `invoke` sem comando e comandos sem `invoke`.
    pub fn relatorio(&self, filtro: Option<&str>, so_soltos: bool, limite: usize) -> String {
        let declarados: BTreeSet<&str> = self.comandos.iter().map(|c| c.nome.as_str()).collect();
        let mut chamados: BTreeMap<&str, Vec<&Ponto>> = BTreeMap::new();
        for chamada in &self.chamadas {
            chamados
                .entry(chamada.nome.as_str())
                .or_default()
                .push(chamada);
        }
        let passa = |nome: &str| filtro.is_none_or(|f| nome.contains(f));
        let mut linhas = Vec::new();
        let mut ligados = 0usize;
        if !so_soltos {
            for comando in self.comandos.iter().filter(|c| passa(&c.nome)) {
                let Some(locais) = chamados.get(comando.nome.as_str()) else {
                    continue;
                };
                ligados += 1;
                if linhas.len() >= limite {
                    continue;
                }
                let usos: Vec<String> = locais
                    .iter()
                    .map(|p| format!("{}:{}", p.arquivo, p.linha))
                    .collect();
                linhas.push(format!(
                    "{} ({}:{}) <- {}",
                    comando.nome,
                    comando.arquivo,
                    comando.linha,
                    usos.join(", ")
                ));
            }
        }
        let sem_comando: Vec<String> = chamados
            .iter()
            .filter(|(nome, _)| passa(nome) && !declarados.contains(*nome))
            .map(|(nome, locais)| format!("{nome} ({}:{})", locais[0].arquivo, locais[0].linha))
            .collect();
        let sem_invoke: Vec<String> = self
            .comandos
            .iter()
            .filter(|c| passa(&c.nome) && !chamados.contains_key(c.nome.as_str()))
            .map(|c| format!("{} ({}:{})", c.nome, c.arquivo, c.linha))
            .collect();
        let mut texto = format!(
            "Comandos Tauri: {} declarados, {} chamados pela interface, {} ligados.\n",
            declarados.len(),
            chamados.len(),
            self.comandos
                .iter()
                .filter(|c| chamados.contains_key(c.nome.as_str()))
                .count()
        );
        if !so_soltos {
            texto.push_str(&format!("\nLigados (comando <- invoke), {ligados}:\n"));
            texto.push_str(&linhas.join("\n"));
            if ligados > linhas.len() {
                texto.push_str(&format!(
                    "\n(+{} omitidos; filtre com `command` ou aumente `limit`)",
                    ligados - linhas.len()
                ));
            }
            texto.push('\n');
        }
        let lista = |titulo: &str, itens: &[String]| {
            let mut t = format!("\n{titulo}, {}:\n", itens.len());
            t.push_str(
                &itens
                    .iter()
                    .take(limite)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            if itens.len() > limite {
                t.push_str(&format!("\n(+{} omitidos)", itens.len() - limite));
            }
            t.push('\n');
            t
        };
        texto.push_str(&lista(
            "invoke sem #[tauri::command] correspondente (comando removido, renomeado ou de plugin)",
            &sem_comando,
        ));
        texto.push_str(&lista(
            "#[tauri::command] sem invoke na interface (pode ser chamado por evento, janela ou estar morto)",
            &sem_invoke,
        ));
        texto
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn acha_comandos_com_atributos_e_async() {
        let texto = "use x;\n\n#[tauri::command]\npub async fn abrir_nota(a: u8) {}\n\n#[tauri::command(rename_all = \"snake_case\")]\n#[allow(dead_code)]\nfn fechar() {}\nfn nao_e() {}\n";
        let comandos = comandos_do_rust(texto, "src/a.rs");
        let nomes: Vec<(&str, u32)> = comandos
            .iter()
            .map(|c| (c.nome.as_str(), c.linha))
            .collect();
        assert_eq!(nomes, vec![("abrir_nota", 4), ("fechar", 8)]);
    }

    #[test]
    fn acha_invoke_com_generico_e_quebra_de_linha() {
        let texto = "const a = await invoke<Estado>(\"estado_app\");\nawait invoke<Array<{ x: string }>>(\n  'listar_notas',\n  { pasta },\n);\ninvoke(`sem_tipo`);\nnaoinvoke(\"x\");\n";
        let chamadas = chamadas_do_ts(texto, "ui/a.ts");
        let nomes: Vec<(&str, u32)> = chamadas
            .iter()
            .map(|c| (c.nome.as_str(), c.linha))
            .collect();
        assert_eq!(
            nomes,
            vec![("estado_app", 1), ("listar_notas", 3), ("sem_tipo", 6)]
        );
    }

    #[test]
    fn relatorio_separa_ligados_e_soltos() {
        let pontes = Pontes {
            comandos: vec![
                Ponto {
                    nome: "a".into(),
                    arquivo: "src/a.rs".into(),
                    linha: 1,
                },
                Ponto {
                    nome: "morto".into(),
                    arquivo: "src/a.rs".into(),
                    linha: 9,
                },
            ],
            chamadas: vec![
                Ponto {
                    nome: "a".into(),
                    arquivo: "ui/a.ts".into(),
                    linha: 3,
                },
                Ponto {
                    nome: "sumiu".into(),
                    arquivo: "ui/b.ts".into(),
                    linha: 7,
                },
            ],
        };
        let texto = pontes.relatorio(None, false, 50);
        assert!(texto.contains("a (src/a.rs:1) <- ui/a.ts:3"), "{texto}");
        assert!(texto.contains("sumiu (ui/b.ts:7)"), "{texto}");
        assert!(texto.contains("morto (src/a.rs:9)"), "{texto}");
    }
}
