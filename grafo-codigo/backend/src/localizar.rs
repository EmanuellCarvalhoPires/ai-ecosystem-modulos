//! Acha o repositório e o `graphify-out/graph.json` sem o agente informar `project_path`: pelo
//! arquivo-ponte `.graphify` do cofre (AIE-210), pelas Pastas de Projeto ou por qualquer caminho
//! dentro do repositório.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Pasta que o Graphify gera na raiz da base de código.
pub const PASTA_SAIDA: &str = "graphify-out";
/// Arquivo do grafo dentro de `graphify-out/`.
pub const ARQUIVO_GRAFO: &str = "graph.json";
/// Pasta do cofre onde ficam os projetos (e os arquivos `.graphify`).
const PASTA_PROJETOS: &str = "Projetos";

/// Repositório com grafo, já resolvido.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repositorio {
    /// Raiz da base de código.
    pub raiz: PathBuf,
    /// Caminho do `graph.json`.
    pub grafo: PathBuf,
    /// Como foi achado (para o agente entender a escolha).
    pub origem: String,
}

#[derive(Deserialize)]
struct ArquivoPonte {
    projeto_caminho: String,
    #[serde(default)]
    graphify_out: Option<String>,
}

fn repositorio_da_raiz(raiz: &Path, origem: String) -> Option<Repositorio> {
    let grafo = raiz.join(PASTA_SAIDA).join(ARQUIVO_GRAFO);
    grafo.is_file().then(|| Repositorio {
        raiz: raiz.to_path_buf(),
        grafo,
        origem,
    })
}

fn ler_ponte(arquivo: &Path) -> Result<Repositorio, String> {
    let texto = fs::read_to_string(arquivo)
        .map_err(|e| format!("não consegui ler {}: {e}", arquivo.display()))?;
    let ponte: ArquivoPonte = serde_json::from_str(&texto)
        .map_err(|e| format!("{} não é um .graphify válido: {e}", arquivo.display()))?;
    let raiz = PathBuf::from(&ponte.projeto_caminho);
    // O app grava `graphify_out` relativo à raiz do repositório; `join` mantém um caminho absoluto.
    let saida = raiz.join(ponte.graphify_out.as_deref().unwrap_or(PASTA_SAIDA));
    let grafo = saida.join(ARQUIVO_GRAFO);
    if !grafo.is_file() {
        return Err(format!(
            "o .graphify {} aponta para {}, que não tem graph.json (repositório desconectado ou grafo ainda não gerado)",
            arquivo.display(),
            saida.display()
        ));
    }
    Ok(Repositorio {
        raiz,
        grafo,
        origem: format!("arquivo .graphify {}", arquivo.display()),
    })
}

/// Sobe a partir do caminho até achar uma pasta com `graphify-out/graph.json`.
fn subir_ate_o_grafo(caminho: &Path) -> Option<Repositorio> {
    let inicio = if caminho.is_file() {
        caminho.parent()?
    } else {
        caminho
    };
    inicio
        .ancestors()
        .find_map(|pasta| repositorio_da_raiz(pasta, format!("caminho {}", caminho.display())))
}

/// Arquivos `.graphify` em `Projetos/` do cofre (até 3 níveis).
fn arquivos_ponte(cofre: &Path) -> Vec<PathBuf> {
    fn varrer(pasta: &Path, nivel: usize, saida: &mut Vec<PathBuf>) {
        let Ok(itens) = fs::read_dir(pasta) else {
            return;
        };
        for item in itens.flatten() {
            let caminho = item.path();
            if caminho.is_dir() {
                if nivel < 3 {
                    varrer(&caminho, nivel + 1, saida);
                }
            } else if caminho.extension().and_then(|e| e.to_str()) == Some("graphify") {
                saida.push(caminho);
            }
        }
    }
    let mut saida = Vec::new();
    varrer(&cofre.join(PASTA_PROJETOS), 1, &mut saida);
    saida.sort();
    saida
}

fn normalizar_nome(texto: &str) -> String {
    texto
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn chave(caminho: &Path) -> String {
    let texto = fs::canonicalize(caminho)
        .unwrap_or_else(|_| caminho.to_path_buf())
        .to_string_lossy()
        .replace('\\', "/");
    texto.trim_end_matches('/').to_lowercase()
}

/// Todos os repositórios com grafo que o app conhece: `.graphify` do cofre e Pastas de Projeto.
/// Cada um vem com os nomes pelos quais pode ser pedido (nome do `.graphify`, da pasta do projeto
/// no cofre e da pasta do repositório).
pub fn conhecidos(cofre: &Path, pastas_projeto: &[PathBuf]) -> Vec<(Repositorio, Vec<String>)> {
    let mut mapa: BTreeMap<String, (Repositorio, Vec<String>)> = BTreeMap::new();
    for ponte in arquivos_ponte(cofre) {
        let Ok(repo) = ler_ponte(&ponte) else {
            continue;
        };
        let mut nomes = Vec::new();
        if let Some(stem) = ponte.file_stem() {
            nomes.push(stem.to_string_lossy().to_string());
        }
        if let Some(pai) = ponte.parent().and_then(|p| p.file_name()) {
            nomes.push(pai.to_string_lossy().to_string());
        }
        if let Some(nome) = repo.raiz.file_name() {
            nomes.push(nome.to_string_lossy().to_string());
        }
        let entrada = mapa
            .entry(chave(&repo.raiz))
            .or_insert_with(|| (repo, Vec::new()));
        entrada.1.extend(nomes);
    }
    for pasta in pastas_projeto {
        let Some(repo) =
            repositorio_da_raiz(pasta, format!("pasta de projeto {}", pasta.display()))
        else {
            continue;
        };
        let nome = pasta
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let entrada = mapa
            .entry(chave(&repo.raiz))
            .or_insert_with(|| (repo, Vec::new()));
        entrada.1.push(nome);
    }
    mapa.into_values().collect()
}

fn lista_de_conhecidos(conhecidos: &[(Repositorio, Vec<String>)]) -> String {
    if conhecidos.is_empty() {
        return "nenhum repositório com graphify-out/graph.json nas Pastas de Projeto nem arquivo .graphify no cofre".into();
    }
    conhecidos
        .iter()
        .map(|(repo, nomes)| {
            let nome = nomes.first().cloned().unwrap_or_default();
            format!("- {nome}: {}", repo.raiz.display())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Resultado de procurar um repositório pelo nome (AIE-224).
enum PorNome {
    Um(Repositorio),
    Nenhum,
    /// Mais de um serve: o agente passa o caminho. Cada item traz os nomes do repositório, para a
    /// mensagem dizer por que casou.
    Varios(Vec<(Repositorio, Vec<String>)>),
}

/// Escolhe o repositório pelo nome pedido (nome do `.graphify`, da pasta do Projeto no cofre ou da
/// pasta do repositório). **Nome igual vence nome parecido**: se algum repositório tem um nome
/// igual ao pedido (comparando sem acentos, maiúsculas e pontuação), só os iguais contam; sem
/// nenhum igual, valem os que têm o pedido como trecho do nome. Com mais de um candidato no grupo
/// que vale, nunca adivinha: devolve a lista. Um repositório com vários nomes que casam (ou ligado
/// por vários `.graphify`) conta uma vez só, porque `todos` já vem sem repetição por raiz.
fn achar_por_nome(texto: &str, todos: &[(Repositorio, Vec<String>)]) -> PorNome {
    let procurado = normalizar_nome(texto);
    if procurado.is_empty() {
        return PorNome::Nenhum;
    }
    let casam = |igual: bool| -> Vec<(Repositorio, Vec<String>)> {
        todos
            .iter()
            .filter(|(_, nomes)| {
                nomes.iter().any(|n| {
                    let n = normalizar_nome(n);
                    if igual {
                        n == procurado
                    } else {
                        n.contains(&procurado)
                    }
                })
            })
            .cloned()
            .collect()
    };
    let mut escolhidos = casam(true);
    if escolhidos.is_empty() {
        escolhidos = casam(false);
    }
    match escolhidos.len() {
        0 => PorNome::Nenhum,
        1 => PorNome::Um(escolhidos.remove(0).0),
        _ => PorNome::Varios(escolhidos),
    }
}

fn erro_de_varios(texto: &str, varios: &[(Repositorio, Vec<String>)]) -> String {
    format!(
        "\"{texto}\" corresponde a {} repositórios (um Projeto pode ter mais de um, e a `code_search` não junta repositórios nem adivinha); passe `path` com o caminho do repositório (ou de um arquivo dentro dele):\n{}",
        varios.len(),
        varios
            .iter()
            .map(|(r, nomes)| {
                let mut unicos: Vec<&str> = Vec::new();
                for nome in nomes {
                    if !unicos.contains(&nome.as_str()) {
                        unicos.push(nome);
                    }
                }
                format!("- {} (nomes: {})", r.raiz.display(), unicos.join(", "))
            })
            .collect::<Vec<_>>()
            .join("\n")
    )
}

/// Resolve o repositório pedido. `entrada` aceita: caminho de um `.graphify` (absoluto ou
/// relativo ao cofre), qualquer caminho dentro do repositório, ou o nome do projeto. Sem
/// `entrada`, usa o único repositório com grafo que o app conhece.
///
/// Regra de escolha (AIE-224, ADR 0027): `.graphify` indicado vale; caminho que existe vale o
/// grafo **mais interno** acima dele (um subprojeto com `graphify-out/` próprio é o repositório
/// dele); nome: igual vence parecido e, com mais de um, erro com a lista; sem `entrada`, só vale
/// quando o app conhece um repositório com grafo.
pub fn resolver(
    entrada: Option<&str>,
    cofre: &Path,
    pastas_projeto: &[PathBuf],
) -> Result<Repositorio, String> {
    let entrada = entrada.map(str::trim).filter(|t| !t.is_empty());
    if let Some(texto) = entrada {
        let direto = PathBuf::from(texto);
        let candidatos = if direto.is_absolute() {
            vec![direto]
        } else {
            vec![cofre.join(texto), direto]
        };
        for caminho in candidatos {
            if !caminho.exists() {
                continue;
            }
            if caminho.extension().and_then(|e| e.to_str()) == Some("graphify") {
                return ler_ponte(&caminho);
            }
            if let Some(repo) = subir_ate_o_grafo(&caminho) {
                return Ok(repo);
            }
            return Err(format!(
                "{} existe, mas nem ele nem as pastas acima têm graphify-out/graph.json. Gere o grafo com `graphify update` na raiz do repositório.",
                caminho.display()
            ));
        }
        let conhecidos = conhecidos(cofre, pastas_projeto);
        return match achar_por_nome(texto, &conhecidos) {
            PorNome::Um(repo) => Ok(Repositorio {
                origem: format!("nome \"{texto}\""),
                ..repo
            }),
            PorNome::Nenhum => Err(format!(
                "nenhum repositório com grafo corresponde a \"{texto}\". Conhecidos:\n{}",
                lista_de_conhecidos(&conhecidos)
            )),
            PorNome::Varios(varios) => Err(erro_de_varios(texto, &varios)),
        };
    }
    let conhecidos = conhecidos(cofre, pastas_projeto);
    match conhecidos.as_slice() {
        [(repo, _)] => Ok(repo.clone()),
        [] => Err(format!(
            "{}. Gere o grafo com `graphify update <pasta>` ou passe `path`.",
            lista_de_conhecidos(&conhecidos)
        )),
        _ => Err(format!(
            "há {} repositórios com grafo; passe `path` (caminho, nome do projeto ou .graphify):\n{}",
            conhecidos.len(),
            lista_de_conhecidos(&conhecidos)
        )),
    }
}

impl Repositorio {
    /// Diz se o repositório tem o `graph.json` (a `code_search` funciona sem ele, só por texto).
    pub fn tem_grafo(&self) -> bool {
        self.grafo.is_file()
    }
}

fn repositorio_sem_grafo(raiz: &Path, origem: String) -> Repositorio {
    Repositorio {
        raiz: raiz.to_path_buf(),
        grafo: raiz.join(PASTA_SAIDA).join(ARQUIVO_GRAFO),
        origem,
    }
}

/// Lê um `.graphify` sem exigir que o grafo já exista (basta a pasta do projeto existir).
fn ler_ponte_sem_exigir_grafo(arquivo: &Path) -> Option<Repositorio> {
    let texto = fs::read_to_string(arquivo).ok()?;
    let ponte: ArquivoPonte = serde_json::from_str(&texto).ok()?;
    let raiz = PathBuf::from(&ponte.projeto_caminho);
    raiz.is_dir()
        .then(|| repositorio_sem_grafo(&raiz, format!("arquivo .graphify {}", arquivo.display())))
}

/// Raiz do repositório de um caminho sem grafo e fora dos repositórios conhecidos: a pasta mais
/// próxima, subindo, que tem `.git`; sem ela, a própria pasta (ou a pasta do arquivo).
fn raiz_sem_grafo(caminho: &Path) -> PathBuf {
    let inicio = if caminho.is_file() {
        caminho.parent().unwrap_or(caminho)
    } else {
        caminho
    };
    inicio
        .ancestors()
        .find(|pasta| pasta.join(".git").exists())
        .unwrap_or(inicio)
        .to_path_buf()
}

/// Raiz do repositório conhecido (`.graphify` do cofre ou Pasta de Projeto) que contém o caminho;
/// com mais de um, o mais interno.
fn raiz_conhecida_que_contem(
    caminho: &Path,
    cofre: &Path,
    pastas_projeto: &[PathBuf],
) -> Option<PathBuf> {
    let alvo = chave(caminho);
    conhecidos_sem_exigir_grafo(cofre, pastas_projeto)
        .into_iter()
        .map(|(repo, _)| repo.raiz)
        .filter(|raiz| {
            let base = chave(raiz);
            alvo == base || alvo.starts_with(&format!("{base}/"))
        })
        .max_by_key(|raiz| chave(raiz).len())
}

/// Repositórios que o app conhece pelo `.graphify` do cofre e pelas Pastas de Projeto, com ou
/// sem grafo, cada um com os nomes pelos quais pode ser pedido.
fn conhecidos_sem_exigir_grafo(
    cofre: &Path,
    pastas_projeto: &[PathBuf],
) -> Vec<(Repositorio, Vec<String>)> {
    let mut mapa: BTreeMap<String, (Repositorio, Vec<String>)> = BTreeMap::new();
    for ponte in arquivos_ponte(cofre) {
        let Some(repo) = ler_ponte_sem_exigir_grafo(&ponte) else {
            continue;
        };
        let mut nomes = Vec::new();
        if let Some(stem) = ponte.file_stem() {
            nomes.push(stem.to_string_lossy().to_string());
        }
        if let Some(pai) = ponte.parent().and_then(|p| p.file_name()) {
            nomes.push(pai.to_string_lossy().to_string());
        }
        if let Some(nome) = repo.raiz.file_name() {
            nomes.push(nome.to_string_lossy().to_string());
        }
        mapa.entry(chave(&repo.raiz))
            .or_insert_with(|| (repo, Vec::new()))
            .1
            .extend(nomes);
    }
    for pasta in pastas_projeto.iter().filter(|p| p.is_dir()) {
        let repo = repositorio_sem_grafo(pasta, format!("pasta de projeto {}", pasta.display()));
        let nome = pasta
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        mapa.entry(chave(&repo.raiz))
            .or_insert_with(|| (repo, Vec::new()))
            .1
            .push(nome);
    }
    mapa.into_values().collect()
}

/// O que o `resolver` não achou, achado sem exigir grafo; `None` quando também assim não dá
/// para escolher um repositório (o erro do `resolver` vale).
fn resolver_sem_grafo(
    entrada: Option<&str>,
    cofre: &Path,
    pastas_projeto: &[PathBuf],
) -> Option<Repositorio> {
    let entrada = entrada.map(str::trim).filter(|t| !t.is_empty());
    let Some(texto) = entrada else {
        // Sem `path`: só vale quando nenhum repositório com grafo é conhecido (com mais de um, o
        // erro de repositório ambíguo do `resolver` é o certo).
        if !conhecidos(cofre, pastas_projeto).is_empty() {
            return None;
        }
        let todos = conhecidos_sem_exigir_grafo(cofre, pastas_projeto);
        return match todos.as_slice() {
            [(repo, _)] => Some(repo.clone()),
            _ => None,
        };
    };
    let direto = PathBuf::from(texto);
    let candidatos = if direto.is_absolute() {
        vec![direto]
    } else {
        vec![cofre.join(texto), direto]
    };
    for caminho in candidatos {
        if !caminho.exists() {
            continue;
        }
        if caminho.extension().and_then(|e| e.to_str()) == Some("graphify") {
            return ler_ponte_sem_exigir_grafo(&caminho);
        }
        let raiz = raiz_conhecida_que_contem(&caminho, cofre, pastas_projeto)
            .unwrap_or_else(|| raiz_sem_grafo(&caminho));
        return Some(repositorio_sem_grafo(
            &raiz,
            format!("caminho {}", caminho.display()),
        ));
    }
    let todos = conhecidos_sem_exigir_grafo(cofre, pastas_projeto);
    match achar_por_nome(texto, &todos) {
        PorNome::Um(repo) => Some(Repositorio {
            origem: format!("nome \"{texto}\""),
            ..repo
        }),
        // Sem candidato ou com vários: o erro do `resolver` (com a lista) é o que vale.
        _ => None,
    }
}

/// Como [`resolver`], mas aceita repositório sem `graphify-out/graph.json` (AIE-219): a
/// `code_search` responde só por texto e avisa (`no_graph`). Um caminho que existe vale como
/// repositório (a pasta mais próxima com `.git`, ou a própria pasta). Os erros de repositório
/// ambíguo e não achado são os de [`resolver`].
pub fn resolver_para_busca(
    entrada: Option<&str>,
    cofre: &Path,
    pastas_projeto: &[PathBuf],
) -> Result<Repositorio, String> {
    resolver(entrada, cofre, pastas_projeto)
        .or_else(|erro| resolver_sem_grafo(entrada, cofre, pastas_projeto).ok_or(erro))
}

// ------------------------------------------------------- monorepo e subprojetos (AIE-224)

/// Arquivos que marcam a raiz de um subprojeto dentro de um repositório (monorepo): o manifesto
/// do pacote, do crate, do módulo ou do projeto.
pub const MARCADORES_DE_SUBPROJETO: [&str; 11] = [
    "package.json",
    "Cargo.toml",
    "pyproject.toml",
    "setup.py",
    "go.mod",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "composer.json",
    "Gemfile",
    "deno.json",
];

/// Pastas que nunca são subprojeto (dependências e saídas de build).
const PASTAS_QUE_NAO_SAO_SUBPROJETO: [&str; 5] =
    ["node_modules", "target", "dist", "build", ".git"];

fn tem_marcador_de_subprojeto(pasta: &Path) -> bool {
    MARCADORES_DE_SUBPROJETO
        .iter()
        .any(|m| pasta.join(m).is_file())
}

/// Subprojeto de um monorepo a que o caminho pertence: a pasta mais interna, entre o caminho (ou a
/// pasta do arquivo) e a raiz, que tem um manifesto ([`MARCADORES_DE_SUBPROJETO`]). A raiz do
/// repositório nunca conta (o repositório inteiro não é subprojeto de si mesmo); sem manifesto
/// abaixo da raiz, `None`. Devolve o caminho relativo à raiz, com `/`.
pub fn subprojeto_do_caminho(raiz: &Path, caminho: &Path) -> Option<String> {
    let raiz = fs::canonicalize(raiz).ok()?;
    let alvo = fs::canonicalize(caminho).ok()?;
    let dentro = alvo.strip_prefix(&raiz).ok()?;
    let mut partes: Vec<String> = dentro
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    // Um arquivo vale pela pasta dele.
    if alvo.is_file() {
        partes.pop();
    }
    if partes
        .iter()
        .any(|p| PASTAS_QUE_NAO_SAO_SUBPROJETO.contains(&p.as_str()))
    {
        return None;
    }
    while !partes.is_empty() {
        let mut pasta = raiz.clone();
        pasta.extend(&partes);
        if tem_marcador_de_subprojeto(&pasta) {
            return Some(partes.join("/"));
        }
        partes.pop();
    }
    None
}

/// Escopo que a `code_search` assume quando o `path` aponta para dentro de um subprojeto do
/// repositório já escolhido: o subprojeto vira o `folder` padrão (o agente pode mudar com `folder`
/// ou passando a raiz do repositório em `path`). `None` quando `entrada` não é um caminho que
/// existe dentro do repositório (nome, `.graphify`, raiz) ou não está num subprojeto.
pub fn escopo_do_subprojeto(
    repo: &Repositorio,
    entrada: Option<&str>,
    cofre: &Path,
) -> Option<String> {
    let texto = entrada.map(str::trim).filter(|t| !t.is_empty())?;
    let direto = PathBuf::from(texto);
    let candidatos = if direto.is_absolute() {
        vec![direto]
    } else {
        vec![cofre.join(texto), direto]
    };
    let caminho = candidatos.into_iter().find(|c| c.exists())?;
    if caminho.extension().and_then(|e| e.to_str()) == Some("graphify") {
        return None;
    }
    subprojeto_do_caminho(&repo.raiz, &caminho)
}

// ------------------------------------------------------------------ vínculo do projeto (AIE-220)

/// Como um repositório se liga a um Projeto do cofre (a pasta `Projetos/<Projeto>/`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VinculoProjeto {
    /// O `.graphify` na pasta do Projeto aponta para o repositório: o vínculo oficial.
    Graphify { pasta: PathBuf },
    /// Sem `.graphify`: o nome da pasta do repositório casa com uma só pasta de `Projetos/`.
    Nome { pasta: PathBuf },
    /// Mais de uma pasta serve (mais de um `.graphify` aponta para o repositório, ou o nome casa
    /// com várias pastas de `Projetos/`): devolve a lista em vez de adivinhar. `por` diz de onde
    /// veio (`graphify` ou `nome`).
    Ambiguo {
        pastas: Vec<PathBuf>,
        por: &'static str,
    },
    /// O repositório não tem Projeto no cofre.
    Nenhum,
}

/// Menor tamanho do nome normalizado para valer a comparação por trecho (`contains`).
const TAMANHO_MINIMO_NOME_PARCIAL: usize = 4;

fn projeto_por_nome(raiz: &Path, cofre: &Path, ja_ligadas: &HashSet<String>) -> VinculoProjeto {
    let nome = raiz
        .file_name()
        .map(|n| normalizar_nome(&n.to_string_lossy()))
        .unwrap_or_default();
    if nome.is_empty() {
        return VinculoProjeto::Nenhum;
    }
    let Ok(itens) = fs::read_dir(cofre.join(PASTA_PROJETOS)) else {
        return VinculoProjeto::Nenhum;
    };
    let mut iguais: BTreeSet<PathBuf> = BTreeSet::new();
    let mut parecidas: BTreeSet<PathBuf> = BTreeSet::new();
    for item in itens.flatten() {
        let pasta = item.path();
        let Some(nome_pasta) = pasta.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        // Pasta com `.graphify` (de outro repositório) já tem vínculo oficial: não casa por nome.
        if !pasta.is_dir() || nome_pasta.starts_with('.') || ja_ligadas.contains(&chave(&pasta)) {
            continue;
        }
        let candidato = normalizar_nome(&nome_pasta);
        if candidato == nome {
            iguais.insert(pasta);
        } else if candidato.len() >= TAMANHO_MINIMO_NOME_PARCIAL
            && nome.len() >= TAMANHO_MINIMO_NOME_PARCIAL
            && (candidato.contains(&nome) || nome.contains(&candidato))
        {
            parecidas.insert(pasta);
        }
    }
    // Nome igual vence nome parecido; só com um candidato o vínculo vale.
    let achadas = if iguais.is_empty() { parecidas } else { iguais };
    let mut pastas: Vec<PathBuf> = achadas.into_iter().collect();
    match pastas.len() {
        0 => VinculoProjeto::Nenhum,
        1 => VinculoProjeto::Nome {
            pasta: pastas.remove(0),
        },
        _ => VinculoProjeto::Ambiguo {
            pastas,
            por: "nome",
        },
    }
}

/// Acha o Projeto do cofre a que o repositório pertence. O `.graphify` em `Projetos/<Projeto>/` é
/// o vínculo oficial (a pasta onde está é o Projeto; o caminho dentro dele é o repositório). Sem
/// ele, casa o nome da pasta do repositório com uma pasta de `Projetos/`; se mais de uma serve,
/// devolve a lista em vez de adivinhar.
pub fn projeto_do_repositorio(raiz: &Path, cofre: &Path) -> VinculoProjeto {
    let alvo = chave(raiz);
    let mut ligadas: BTreeSet<PathBuf> = BTreeSet::new();
    let mut com_ponte: HashSet<String> = HashSet::new();
    for ponte in arquivos_ponte(cofre) {
        let Some(pasta) = ponte.parent() else {
            continue;
        };
        com_ponte.insert(chave(pasta));
        let Ok(texto) = fs::read_to_string(&ponte) else {
            continue;
        };
        let Ok(dados) = serde_json::from_str::<ArquivoPonte>(&texto) else {
            continue;
        };
        if chave(Path::new(&dados.projeto_caminho)) == alvo {
            ligadas.insert(pasta.to_path_buf());
        }
    }
    let mut pastas: Vec<PathBuf> = ligadas.into_iter().collect();
    match pastas.len() {
        0 => projeto_por_nome(raiz, cofre, &com_ponte),
        1 => VinculoProjeto::Graphify {
            pasta: pastas.remove(0),
        },
        _ => VinculoProjeto::Ambiguo {
            pastas,
            por: "graphify",
        },
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use tempfile::TempDir;

    fn repo_com_grafo(base: &Path, nome: &str) -> PathBuf {
        let raiz = base.join(nome);
        fs::create_dir_all(raiz.join(PASTA_SAIDA).join("x")).unwrap();
        fs::write(raiz.join(PASTA_SAIDA).join(ARQUIVO_GRAFO), "{}").unwrap();
        raiz
    }

    #[test]
    fn unico_repositorio_e_escolhido_sozinho() {
        let dir = TempDir::new().unwrap();
        let cofre = dir.path().join("cofre");
        fs::create_dir_all(&cofre).unwrap();
        let raiz = repo_com_grafo(dir.path(), "app");
        let repo = resolver(None, &cofre, std::slice::from_ref(&raiz)).unwrap();
        assert_eq!(repo.raiz, raiz);
    }

    #[test]
    fn caminho_dentro_do_repositorio_sobe_ate_o_grafo() {
        let dir = TempDir::new().unwrap();
        let raiz = repo_com_grafo(dir.path(), "app");
        fs::create_dir_all(raiz.join("src")).unwrap();
        fs::write(raiz.join("src").join("lib.rs"), "").unwrap();
        let alvo = raiz.join("src").join("lib.rs");
        let repo = resolver(Some(alvo.to_str().unwrap()), dir.path(), &[]).unwrap();
        assert_eq!(repo.raiz, raiz);
    }

    #[test]
    fn ponte_do_cofre_e_nome_do_projeto() {
        let dir = TempDir::new().unwrap();
        let cofre = dir.path().join("cofre");
        let raiz = repo_com_grafo(dir.path(), "ai-ecosystem-app");
        let outro = repo_com_grafo(dir.path(), "timesheet");
        let pasta = cofre.join("Projetos").join("AI Ecosystem - App");
        fs::create_dir_all(&pasta).unwrap();
        // Mesmo formato que o app grava: `graphify_out` relativo à raiz do repositório.
        let ponte = serde_json::json!({
            "versao": 1,
            "projeto_caminho": raiz.to_string_lossy(),
            "graphify_out": PASTA_SAIDA,
        });
        fs::write(pasta.join("App.graphify"), ponte.to_string()).unwrap();
        let repo = resolver(
            Some("AI Ecosystem - App"),
            &cofre,
            std::slice::from_ref(&outro),
        )
        .unwrap();
        assert_eq!(repo.raiz, raiz);
        let erro = resolver(None, &cofre, &[outro]).unwrap_err();
        assert!(erro.contains("há 2 repositórios"), "{erro}");
    }

    #[test]
    fn graphify_out_da_ponte_vale_a_partir_da_raiz_do_repositorio() {
        let dir = TempDir::new().unwrap();
        let raiz = repo_com_grafo(dir.path(), "app");
        let absoluto = raiz.join(PASTA_SAIDA).to_string_lossy().to_string();
        for saida in [Some(PASTA_SAIDA.to_string()), Some(absoluto), None] {
            let ponte = serde_json::json!({
                "projeto_caminho": raiz.to_string_lossy(),
                "graphify_out": saida,
            });
            let arquivo = dir.path().join("App.graphify");
            fs::write(&arquivo, ponte.to_string()).unwrap();
            let repo = ler_ponte(&arquivo).unwrap();
            assert_eq!(repo.grafo, raiz.join(PASTA_SAIDA).join(ARQUIVO_GRAFO));
        }
    }

    #[test]
    fn busca_aceita_caminho_sem_grafo_e_sobe_ate_o_git() {
        let dir = TempDir::new().unwrap();
        let raiz = dir.path().join("sem-grafo");
        fs::create_dir_all(raiz.join(".git")).unwrap();
        fs::create_dir_all(raiz.join("src")).unwrap();
        fs::write(raiz.join("src").join("a.rs"), "").unwrap();
        // `resolver` exige o grafo; `resolver_para_busca` aceita o caminho.
        let alvo = raiz.join("src").join("a.rs");
        assert!(resolver(Some(alvo.to_str().unwrap()), dir.path(), &[]).is_err());
        let repo = resolver_para_busca(Some(alvo.to_str().unwrap()), dir.path(), &[]).unwrap();
        assert_eq!(repo.raiz, raiz);
        assert!(!repo.tem_grafo());
        assert!(repo.origem.starts_with("caminho "));
        // Sem `.git` em nenhuma pasta acima, vale a própria pasta.
        let solta = dir.path().join("solta");
        fs::create_dir_all(&solta).unwrap();
        let repo = resolver_para_busca(Some(solta.to_str().unwrap()), dir.path(), &[]).unwrap();
        assert_eq!(repo.raiz, solta);
    }

    #[test]
    fn busca_com_grafo_continua_igual_e_acha_o_unico_repositorio_sem_grafo() {
        let dir = TempDir::new().unwrap();
        let cofre = dir.path().join("cofre");
        fs::create_dir_all(&cofre).unwrap();
        let com = repo_com_grafo(dir.path(), "com");
        let repo = resolver_para_busca(None, &cofre, std::slice::from_ref(&com)).unwrap();
        assert!(repo.tem_grafo());
        // Só um repositório conhecido e ele não tem grafo: vale por texto.
        let sem = dir.path().join("sem");
        fs::create_dir_all(&sem).unwrap();
        let repo = resolver_para_busca(None, &cofre, std::slice::from_ref(&sem)).unwrap();
        assert_eq!(repo.raiz, sem);
        assert!(!repo.tem_grafo());
        // Um caminho dentro de uma Pasta de Projeto sem grafo vale como a raiz dela, mesmo sem `.git`.
        fs::create_dir_all(sem.join("src")).unwrap();
        fs::write(sem.join("src").join("a.rs"), "").unwrap();
        let dentro = sem.join("src").join("a.rs");
        let repo = resolver_para_busca(
            Some(dentro.to_str().unwrap()),
            &cofre,
            std::slice::from_ref(&sem),
        )
        .unwrap();
        assert_eq!(repo.raiz, sem);
        // Com um com grafo e outro sem, sem `path` o erro de ambiguidade continua o do `resolver`
        // (o que tem grafo é o único conhecido: escolhido sozinho).
        let repo = resolver_para_busca(None, &cofre, &[com.clone(), sem.clone()]).unwrap();
        assert_eq!(repo.raiz, com);
        // Dois sem grafo: não dá para escolher e a mensagem é a de sempre.
        let outro = dir.path().join("outro");
        fs::create_dir_all(&outro).unwrap();
        let erro = resolver_para_busca(None, &cofre, &[sem, outro]).unwrap_err();
        assert!(erro.contains("graphify update"), "{erro}");
    }

    #[test]
    fn busca_acha_pelo_nome_um_projeto_cuja_ponte_nao_tem_grafo() {
        let dir = TempDir::new().unwrap();
        let cofre = dir.path().join("cofre");
        let raiz = dir.path().join("novo-projeto");
        fs::create_dir_all(&raiz).unwrap();
        let pasta = cofre.join("Projetos").join("Novo Projeto");
        fs::create_dir_all(&pasta).unwrap();
        let ponte = serde_json::json!({
            "projeto_caminho": raiz.to_string_lossy(),
            "graphify_out": PASTA_SAIDA,
        });
        fs::write(pasta.join("Novo.graphify"), ponte.to_string()).unwrap();
        assert!(resolver(Some("Novo Projeto"), &cofre, &[]).is_err());
        let repo = resolver_para_busca(Some("Novo Projeto"), &cofre, &[]).unwrap();
        assert_eq!(repo.raiz, raiz);
        assert!(!repo.tem_grafo());
        // Pelo caminho do próprio `.graphify` e sem `path` (único conhecido) também.
        let repo =
            resolver_para_busca(Some("Projetos/Novo Projeto/Novo.graphify"), &cofre, &[]).unwrap();
        assert_eq!(repo.raiz, raiz);
        let repo = resolver_para_busca(None, &cofre, &[]).unwrap();
        assert_eq!(repo.raiz, raiz);
        // Nome que não existe: o erro lista o que o app conhece, como antes.
        let erro = resolver_para_busca(Some("nada-disso"), &cofre, &[]).unwrap_err();
        assert!(erro.contains("Conhecidos"), "{erro}");
    }

    #[test]
    fn sem_grafo_explica_como_gerar() {
        let dir = TempDir::new().unwrap();
        let erro = resolver(None, dir.path(), &[]).unwrap_err();
        assert!(erro.contains("graphify update"), "{erro}");
    }

    fn projeto_no_cofre(cofre: &Path, nome: &str) -> PathBuf {
        let pasta = cofre.join("Projetos").join(nome);
        fs::create_dir_all(&pasta).unwrap();
        pasta
    }

    fn ligar(pasta: &Path, repositorio: &Path) {
        let ponte = serde_json::json!({
            "versao": 1,
            "projeto_caminho": repositorio.to_string_lossy(),
            "graphify_out": PASTA_SAIDA,
        });
        fs::write(pasta.join("Vinculo.graphify"), ponte.to_string()).unwrap();
    }

    #[test]
    fn vinculo_pelo_graphify_vale_mesmo_com_nome_diferente() {
        let dir = TempDir::new().unwrap();
        let cofre = dir.path().join("cofre");
        let raiz = dir.path().join("codigo-do-app");
        fs::create_dir_all(&raiz).unwrap();
        let pasta = projeto_no_cofre(&cofre, "Meu Produto");
        ligar(&pasta, &raiz);
        // Uma pasta com o nome do repositório não atrapalha: o `.graphify` é o vínculo oficial.
        projeto_no_cofre(&cofre, "Codigo do App");
        assert_eq!(
            projeto_do_repositorio(&raiz, &cofre),
            VinculoProjeto::Graphify { pasta }
        );
    }

    #[test]
    fn vinculo_por_nome_sem_graphify_e_ignora_pasta_ligada_a_outro_repositorio() {
        let dir = TempDir::new().unwrap();
        let cofre = dir.path().join("cofre");
        let raiz = dir.path().join("ai-ecosystem-app");
        fs::create_dir_all(&raiz).unwrap();
        let pasta = projeto_no_cofre(&cofre, "AI Ecosystem - App");
        projeto_no_cofre(&cofre, "Arquivo");
        assert_eq!(
            projeto_do_repositorio(&raiz, &cofre),
            VinculoProjeto::Nome {
                pasta: pasta.clone()
            }
        );
        // Se a pasta tem `.graphify` de outro repositório, ela já tem dono: não casa por nome.
        ligar(&pasta, &dir.path().join("outro-repositorio"));
        assert_eq!(
            projeto_do_repositorio(&raiz, &cofre),
            VinculoProjeto::Nenhum
        );
    }

    #[test]
    fn vinculo_por_nome_aceita_trecho_do_nome_quando_nao_ha_igual() {
        let dir = TempDir::new().unwrap();
        let cofre = dir.path().join("cofre");
        let raiz = dir.path().join("timesheet");
        fs::create_dir_all(&raiz).unwrap();
        let pasta = projeto_no_cofre(&cofre, "Timesheet Reports App");
        assert_eq!(
            projeto_do_repositorio(&raiz, &cofre),
            VinculoProjeto::Nome { pasta }
        );
        // Nome curto demais não vale por trecho.
        let curto = dir.path().join("app");
        fs::create_dir_all(&curto).unwrap();
        assert_eq!(
            projeto_do_repositorio(&curto, &cofre),
            VinculoProjeto::Nenhum
        );
    }

    #[test]
    fn vinculo_ambiguo_devolve_a_lista_em_vez_de_adivinhar() {
        let dir = TempDir::new().unwrap();
        let cofre = dir.path().join("cofre");
        let raiz = dir.path().join("timesheet");
        fs::create_dir_all(&raiz).unwrap();
        let a = projeto_no_cofre(&cofre, "Timesheet Reports");
        let b = projeto_no_cofre(&cofre, "Timesheet Contratos");
        let VinculoProjeto::Ambiguo { pastas, por } = projeto_do_repositorio(&raiz, &cofre) else {
            panic!("devia ser ambíguo");
        };
        assert_eq!(por, "nome");
        assert_eq!(pastas, vec![b.clone(), a.clone()]);
        // Dois `.graphify` apontando para o mesmo repositório também são ambíguos.
        ligar(&a, &raiz);
        ligar(&b, &raiz);
        let VinculoProjeto::Ambiguo { pastas, por } = projeto_do_repositorio(&raiz, &cofre) else {
            panic!("devia ser ambíguo");
        };
        assert_eq!(por, "graphify");
        assert_eq!(pastas.len(), 2);
    }

    #[test]
    fn vinculo_sem_projeto_no_cofre() {
        let dir = TempDir::new().unwrap();
        let raiz = dir.path().join("sozinho");
        fs::create_dir_all(&raiz).unwrap();
        // Cofre sem `Projetos/` e cofre que nem existe.
        assert_eq!(
            projeto_do_repositorio(&raiz, dir.path()),
            VinculoProjeto::Nenhum
        );
        assert_eq!(
            projeto_do_repositorio(&raiz, &dir.path().join("nada")),
            VinculoProjeto::Nenhum
        );
    }

    // ------------------------------------------------ vários repositórios e monorepo (AIE-224)

    fn ligar_como(pasta: &Path, nome: &str, repositorio: &Path) {
        let ponte = serde_json::json!({
            "versao": 1,
            "projeto_caminho": repositorio.to_string_lossy(),
            "graphify_out": PASTA_SAIDA,
        });
        fs::write(pasta.join(nome), ponte.to_string()).unwrap();
    }

    #[test]
    fn nome_igual_vence_nome_parecido() {
        let dir = TempDir::new().unwrap();
        let cofre = dir.path().join("cofre");
        let api = repo_com_grafo(dir.path(), "timesheet-api");
        let web = repo_com_grafo(dir.path(), "timesheet");
        fs::create_dir_all(&cofre).unwrap();
        let pastas = [api.clone(), web.clone()];
        // "timesheet" é o nome exato de um e só um pedaço do nome do outro: o exato vence.
        let repo = resolver(Some("timesheet"), &cofre, &pastas).unwrap();
        assert_eq!(repo.raiz, web);
        // Sem nome igual, o trecho vale; com dois trechos iguais, erro com a lista.
        let repo = resolver(Some("sheet-api"), &cofre, &pastas).unwrap();
        assert_eq!(repo.raiz, api);
        let erro = resolver(Some("sheet"), &cofre, &pastas).unwrap_err();
        assert!(erro.contains("corresponde a 2 repositórios"), "{erro}");
        assert!(erro.contains("timesheet-api"), "{erro}");
        // Texto sem letra nem número nunca casa com tudo.
        let erro = resolver(Some("--"), &cofre, &pastas).unwrap_err();
        assert!(erro.contains("Conhecidos"), "{erro}");
    }

    #[test]
    fn projeto_com_mais_de_um_repositorio_pede_o_caminho_em_vez_de_adivinhar() {
        let dir = TempDir::new().unwrap();
        let cofre = dir.path().join("cofre");
        let front = repo_com_grafo(dir.path(), "loja-front");
        let back = repo_com_grafo(dir.path(), "loja-back");
        let pasta = projeto_no_cofre(&cofre, "Loja");
        ligar_como(&pasta, "Front.graphify", &front);
        ligar_como(&pasta, "Back.graphify", &back);
        // O nome do Projeto serve aos dois repositórios: erro com os dois e os nomes de cada um.
        let erro = resolver(Some("Loja"), &cofre, &[]).unwrap_err();
        assert!(erro.contains("corresponde a 2 repositórios"), "{erro}");
        assert!(
            erro.contains("loja-front") && erro.contains("loja-back"),
            "{erro}"
        );
        assert!(erro.contains("Front") && erro.contains("Back"), "{erro}");
        // Sem `path` também é erro; com o nome do repositório, o certo; com o `.graphify`, idem.
        assert!(resolver(None, &cofre, &[]).is_err());
        let repo = resolver(Some("loja-back"), &cofre, &[]).unwrap();
        assert_eq!(repo.raiz, back);
        let ponte = pasta.join("Front.graphify");
        let repo = resolver(Some(ponte.to_str().unwrap()), &cofre, &[]).unwrap();
        assert_eq!(repo.raiz, front);
        // Dois `.graphify` e uma Pasta de Projeto para o mesmo repositório contam como um só.
        ligar_como(&pasta, "Front 2.graphify", &front);
        let erro = resolver(Some("Loja"), &cofre, std::slice::from_ref(&front)).unwrap_err();
        assert!(erro.contains("corresponde a 2 repositórios"), "{erro}");
    }

    fn monorepo(base: &Path) -> PathBuf {
        let raiz = base.join("mono");
        for pasta in [
            ".git",
            "packages/web/src",
            "packages/api/src/rotas",
            "packages/api/vendor/node_modules/lib",
            "docs",
        ] {
            fs::create_dir_all(raiz.join(pasta)).unwrap();
        }
        fs::write(raiz.join("package.json"), "{}").unwrap();
        fs::write(raiz.join("packages/web/package.json"), "{}").unwrap();
        fs::write(raiz.join("packages/web/src/Tela.tsx"), "").unwrap();
        fs::write(raiz.join("packages/api/Cargo.toml"), "").unwrap();
        fs::write(raiz.join("packages/api/src/rotas/usuarios.rs"), "").unwrap();
        fs::write(
            raiz.join("packages/api/vendor/node_modules/lib/package.json"),
            "{}",
        )
        .unwrap();
        raiz
    }

    #[test]
    fn subprojeto_e_a_pasta_mais_interna_com_manifesto_abaixo_da_raiz() {
        let dir = TempDir::new().unwrap();
        let raiz = monorepo(dir.path());
        let sub = |rel: &str| subprojeto_do_caminho(&raiz, &raiz.join(rel));
        // A própria pasta do subprojeto, uma pasta e um arquivo dentro dele.
        assert_eq!(sub("packages/web").as_deref(), Some("packages/web"));
        assert_eq!(sub("packages/web/src").as_deref(), Some("packages/web"));
        assert_eq!(
            sub("packages/web/src/Tela.tsx").as_deref(),
            Some("packages/web")
        );
        assert_eq!(
            sub("packages/api/src/rotas/usuarios.rs").as_deref(),
            Some("packages/api")
        );
        // A raiz do repositório (que também tem manifesto) e pastas sem manifesto acima não contam.
        assert_eq!(sub(""), None);
        assert_eq!(sub("docs"), None);
        assert_eq!(sub("packages"), None);
        // Dependências (`node_modules`) nunca viram subprojeto.
        assert_eq!(sub("packages/api/vendor/node_modules/lib"), None);
        // Fora do repositório: nada.
        assert_eq!(subprojeto_do_caminho(&raiz, dir.path()), None);
    }

    #[test]
    fn escopo_do_subprojeto_so_vale_para_caminho_que_existe_no_repositorio() {
        let dir = TempDir::new().unwrap();
        let cofre = dir.path().join("cofre");
        fs::create_dir_all(&cofre).unwrap();
        let raiz = monorepo(dir.path());
        let repo = repositorio_sem_grafo(&raiz, "teste".into());
        let escopo = |entrada: Option<&str>| escopo_do_subprojeto(&repo, entrada, &cofre);
        let web = raiz.join("packages/web");
        assert_eq!(
            escopo(Some(web.to_str().unwrap())).as_deref(),
            Some("packages/web")
        );
        assert_eq!(escopo(Some(raiz.to_str().unwrap())), None);
        assert_eq!(escopo(None), None);
        assert_eq!(escopo(Some("monorepo")), None);
        assert_eq!(escopo(Some("   ")), None);
    }

    #[test]
    fn monorepo_sem_grafo_resolve_para_a_raiz_com_git() {
        let dir = TempDir::new().unwrap();
        let cofre = dir.path().join("cofre");
        fs::create_dir_all(&cofre).unwrap();
        let raiz = monorepo(dir.path());
        let arquivo = raiz.join("packages/web/src/Tela.tsx");
        // O repositório é a pasta com `.git`, não o subprojeto; o subprojeto vira escopo.
        let repo = resolver_para_busca(Some(arquivo.to_str().unwrap()), &cofre, &[]).unwrap();
        assert_eq!(chave(&repo.raiz), chave(&raiz));
        assert_eq!(
            escopo_do_subprojeto(&repo, Some(arquivo.to_str().unwrap()), &cofre).as_deref(),
            Some("packages/web")
        );
    }

    #[test]
    fn grafo_mais_interno_vence_no_monorepo() {
        let dir = TempDir::new().unwrap();
        let cofre = dir.path().join("cofre");
        fs::create_dir_all(&cofre).unwrap();
        let raiz = monorepo(dir.path());
        for pasta in [raiz.clone(), raiz.join("packages/api")] {
            fs::create_dir_all(pasta.join(PASTA_SAIDA)).unwrap();
            fs::write(pasta.join(PASTA_SAIDA).join(ARQUIVO_GRAFO), "{}").unwrap();
        }
        // Dentro de `packages/api`, o grafo do subprojeto é o repositório: sem escopo extra.
        let dentro = raiz.join("packages/api/src/rotas/usuarios.rs");
        let repo = resolver(Some(dentro.to_str().unwrap()), &cofre, &[]).unwrap();
        assert_eq!(repo.raiz, raiz.join("packages/api"));
        assert_eq!(
            escopo_do_subprojeto(&repo, Some(dentro.to_str().unwrap()), &cofre),
            None
        );
        // Em `packages/web` (sem grafo próprio) vale o grafo da raiz, com o subprojeto de escopo.
        let web = raiz.join("packages/web/src/Tela.tsx");
        let repo = resolver(Some(web.to_str().unwrap()), &cofre, &[]).unwrap();
        assert_eq!(repo.raiz, raiz);
        assert_eq!(
            escopo_do_subprojeto(&repo, Some(web.to_str().unwrap()), &cofre).as_deref(),
            Some("packages/web")
        );
        // Conhecidos pela Pasta de Projeto: o mais interno que contém o caminho.
        let repo = resolver_para_busca(
            Some(dentro.to_str().unwrap()),
            &cofre,
            &[raiz.clone(), raiz.join("packages/api")],
        )
        .unwrap();
        assert_eq!(repo.raiz, raiz.join("packages/api"));
    }
}
