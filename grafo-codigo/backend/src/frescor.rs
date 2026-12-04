//! Diz se o grafo está em dia com o código. Candidatos a mudança vêm do git (diferença desde o
//! commit do build, mudanças não commitadas e arquivos novos); cada candidato é conferido no
//! `graphify-out/manifest.json`, que guarda a data de cada arquivo na última extração: um arquivo
//! já reextraído (por `code_graph_update`, por exemplo) não conta como mudado, mesmo que o commit
//! do grafo continue o mesmo. Também lê o aviso `.needs_update` (extração semântica pendente).

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde::Serialize;
use serde_json::Value;

use crate::arquivos::{eh_codigo, git};
use crate::grafo::Grafo;
use crate::localizar::{Repositorio, PASTA_SAIDA};

/// Arquivo que o Graphify cria quando a extração semântica (documentos) ficou pendente.
pub const ARQUIVO_PRECISA_ATUALIZAR: &str = ".needs_update";
/// Manifesto do Graphify com a data de cada arquivo na última extração.
pub const ARQUIVO_MANIFESTO: &str = "manifest.json";
/// Folga na comparação de datas (sistemas de arquivos arredondam).
const FOLGA_SEGUNDOS: f64 = 1.0;

/// Situação do grafo em relação ao código.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Frescor {
    pub commit_grafo: Option<String>,
    pub head: Option<String>,
    /// Commits entre o do grafo e o HEAD (quando os dois existem).
    pub commits_depois: Option<u64>,
    /// Arquivos de código que mudaram depois da última extração deles (inclui não commitados,
    /// novos e apagados que o grafo ainda tem).
    pub alterados: Vec<String>,
    pub semantica_pendente: bool,
    /// O repositório não é git (ou o git não está no PATH): não há como comparar.
    pub sem_git: bool,
}

impl Frescor {
    /// True quando o grafo não reflete o código atual.
    pub fn desatualizado(&self) -> bool {
        !self.alterados.is_empty() || self.semantica_pendente
    }

    /// Resumo de uma linha para o topo das respostas.
    pub fn resumo(&self) -> String {
        let curto = |c: &Option<String>| {
            c.as_deref()
                .map(|t| t.chars().take(7).collect::<String>())
                .unwrap_or_else(|| "?".into())
        };
        if self.sem_git {
            return format!(
                "grafo do commit {}; sem git para comparar",
                curto(&self.commit_grafo)
            );
        }
        let mut partes = vec![format!(
            "grafo do commit {}, HEAD {}",
            curto(&self.commit_grafo),
            curto(&self.head)
        )];
        if let Some(n) = self.commits_depois.filter(|n| *n > 0) {
            partes.push(format!("{n} commit(s) depois do build"));
        }
        if !self.alterados.is_empty() {
            partes.push(format!(
                "{} arquivo(s) de código mudaram depois da última extração",
                self.alterados.len()
            ));
        }
        if self.semantica_pendente {
            partes.push("extração semântica pendente (.needs_update)".into());
        }
        let estado = if self.desatualizado() {
            "DESATUALIZADO"
        } else {
            "em dia"
        };
        format!("{estado}: {}", partes.join("; "))
    }
}

fn linhas(texto: Option<String>) -> Vec<String> {
    texto
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().replace('\\', "/"))
        .filter(|l| !l.is_empty())
        .collect()
}

/// Data de cada arquivo na última extração, lida do `manifest.json` (segundos desde 1970).
pub fn datas_do_manifesto(raiz: &Path) -> HashMap<String, f64> {
    let caminho = raiz.join(PASTA_SAIDA).join(ARQUIVO_MANIFESTO);
    let Ok(texto) = fs::read_to_string(caminho) else {
        return HashMap::new();
    };
    let Ok(Value::Object(mapa)) = serde_json::from_str::<Value>(&texto) else {
        return HashMap::new();
    };
    mapa.into_iter()
        .filter_map(|(arquivo, dados)| {
            let data = dados.get("mtime")?.as_f64()?;
            Some((arquivo.replace('\\', "/"), data))
        })
        .collect()
}

fn data_atual(caminho: &Path) -> Option<f64> {
    let data = fs::metadata(caminho).ok()?.modified().ok()?;
    Some(data.duration_since(UNIX_EPOCH).ok()?.as_secs_f64())
}

/// Mantém só os candidatos que de fato não estão no grafo como estão no disco.
pub fn filtrar_ja_extraidos(
    raiz: &Path,
    candidatos: Vec<String>,
    manifesto: &HashMap<String, f64>,
    grafo: &Grafo,
) -> Vec<String> {
    candidatos
        .into_iter()
        .filter(|arquivo| match data_atual(&raiz.join(arquivo)) {
            // Apagado: só conta se o grafo ainda tem nós dele.
            None => !grafo.nos_do_arquivo(arquivo).is_empty(),
            Some(agora) => manifesto
                .get(arquivo)
                .is_none_or(|extraido| agora > extraido + FOLGA_SEGUNDOS),
        })
        .collect()
}

/// Avalia o frescor do grafo do repositório.
pub fn avaliar(repo: &Repositorio, grafo: &Grafo) -> Frescor {
    let commit_grafo = grafo.commit.as_deref();
    let semantica_pendente = repo
        .raiz
        .join(PASTA_SAIDA)
        .join(ARQUIVO_PRECISA_ATUALIZAR)
        .exists();
    let mut frescor = Frescor {
        commit_grafo: commit_grafo.map(str::to_string),
        semantica_pendente,
        ..Frescor::default()
    };
    let raiz: &Path = &repo.raiz;
    let Some(head) = git(raiz, &["rev-parse", "HEAD"]).map(|t| t.trim().to_string()) else {
        frescor.sem_git = true;
        return frescor;
    };
    frescor.head = Some(head);
    let mut candidatos = match commit_grafo {
        Some(commit) => {
            frescor.commits_depois =
                git(raiz, &["rev-list", "--count", &format!("{commit}..HEAD")])
                    .and_then(|t| t.trim().parse().ok());
            linhas(git(raiz, &["diff", "--name-only", commit]))
        }
        None => linhas(git(raiz, &["diff", "--name-only", "HEAD"])),
    };
    candidatos.extend(linhas(git(
        raiz,
        &["ls-files", "--others", "--exclude-standard"],
    )));
    candidatos.retain(|a| {
        eh_codigo(a) && !a.starts_with(&format!("{PASTA_SAIDA}/")) && !a.starts_with(".specify/")
    });
    candidatos.sort();
    candidatos.dedup();
    let manifesto = datas_do_manifesto(raiz);
    frescor.alterados = filtrar_ja_extraidos(raiz, candidatos, &manifesto, grafo);
    frescor
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn desatualizado_por_arquivo_ou_semantica() {
        let base = Frescor {
            commit_grafo: Some("abc".into()),
            head: Some("def".into()),
            commits_depois: Some(2),
            ..Frescor::default()
        };
        assert!(
            !base.desatualizado(),
            "commits novos sem arquivo pendente não desatualizam"
        );
        assert!(base.resumo().starts_with("em dia"));
        let com_arquivo = Frescor {
            alterados: vec!["src/a.rs".into()],
            ..base.clone()
        };
        assert!(com_arquivo.desatualizado());
        assert!(com_arquivo.resumo().contains("1 arquivo(s)"));
        let semantica = Frescor {
            semantica_pendente: true,
            ..base
        };
        assert!(semantica.desatualizado());
    }

    #[test]
    fn arquivo_ja_reextraido_nao_conta() {
        let dir = tempfile::TempDir::new().unwrap();
        let raiz = dir.path();
        fs::write(raiz.join("velho.rs"), "").unwrap();
        fs::write(raiz.join("novo.rs"), "").unwrap();
        let agora = data_atual(&raiz.join("velho.rs")).unwrap();
        let manifesto: HashMap<String, f64> = [
            ("velho.rs".to_string(), agora),
            ("novo.rs".to_string(), agora - 100.0),
        ]
        .into();
        let grafo = Grafo::de_json(
            r#"{"nodes": [{"id": "x", "label": "x()", "source_file": "apagado.rs"}], "links": []}"#,
        )
        .unwrap();
        let candidatos = vec![
            "velho.rs".to_string(),
            "novo.rs".to_string(),
            "apagado.rs".to_string(),
            "apagado_sem_nos.rs".to_string(),
        ];
        let restantes = filtrar_ja_extraidos(raiz, candidatos, &manifesto, &grafo);
        assert_eq!(
            restantes,
            vec!["novo.rs".to_string(), "apagado.rs".to_string()]
        );
    }
}
