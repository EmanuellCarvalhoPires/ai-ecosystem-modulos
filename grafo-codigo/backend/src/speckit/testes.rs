use std::fs;
use std::path::Path;
use std::process::Command;

use tempfile::TempDir;

use super::*;

// ------------------------------------------------------------------ montagem de Speckits de teste

fn escrever(raiz: &Path, rel: &str, texto: &str) {
    let caminho = raiz.join(rel);
    fs::create_dir_all(caminho.parent().unwrap()).unwrap();
    fs::write(caminho, texto).unwrap();
}

const MAPA_DE_CRATES: &str = "---
tags:
  - speckit
---

# Mapa de Módulos e Rastreabilidade: App

> Estado em **30/11/2026**. Quadro de tickets abaixo.

| Nº | Módulo | Crates e áreas | Marco | Notas |
|---|---|---|---|---|
| **002** | Casca, Navegação e Design System | UI transversal: `ui/src/casca`, `tema`, `estilos`; `core/aparencia.rs` | M10 | [[002 Casca, Navegação e Design System - Especificação\\|E]] |
| **004** | Busca e Índice | `index` (BM25 próprio, tools `search`, `find`) | M2 | [[x\\|E]] |
| **013** | Forge Preview | `forge-preview` (órfão); `ui/telas/forge-preview` | - | [[x\\|E]] |

## 2. Matriz ticket para módulo

| Ticket | Título | Coluna | Módulo dono |
|---|---|---|---|
| AIE-1 | Dashboard | Backlog | 002 |
";

const MAPA_DE_ARQUIVOS: &str = "---
tags:
  - speckit
---

# Mapa de Módulos e Rastreabilidade

## Módulos e código
| Módulo | Requisitos centrais | Código principal | ADR e entregas |
|---|---|---|---|
| 006 Aprovação de Horas | fila por lançamento | `approval*.ts`, `leadPermissions.ts` | ADR 0002 |
| 007 Capacity Planner | capacidade, alocação | `capacity*.ts`, `capacityCalc.ts`, `styles/` | ADR 0003 |

## Tickets abertos já existentes
| Ticket | Onde | Estado em 01/12/2026 | Módulo |
|---|---|---|---|
| TIM-9 | Kanban TIM | sem descrição | 009 |
";

fn nota(projeto: &Path, pasta: &str, nome: &str, tipo: &str, corpo: &str) {
    escrever(
        projeto,
        &format!("Speckit/Módulos/{pasta}/{nome} - {tipo}.md"),
        &format!("---\ntags:\n  - speckit\n---\n\n# {nome}: {tipo}\n\n{corpo}"),
    );
}

/// Speckit com o formato do AI Ecosystem App (mapa por crates e áreas).
fn projeto_de_crates(cofre: &Path) -> PathBuf {
    let projeto = cofre.join("Projetos/AI Ecosystem - App");
    escrever(
        &projeto,
        "Speckit/09 Mapa de Módulos e Rastreabilidade - App.md",
        MAPA_DE_CRATES,
    );
    let pasta = "002 Casca, Navegação e Design System";
    let nome = pasta;
    nota(
        &projeto,
        pasta,
        nome,
        "Especificação",
        "> Estado em **30/11/2026**, como o módulo é hoje.\n\n## 1. Visão do módulo\n\nO módulo 002 é a **interface transversal** do app: a casca de oito zonas, a navegação entre módulos e abas, os temas e a aparência. Fim.\n\n## 4. Requisitos funcionais\n\n### Casca e navegação\n- **FR-002-003** Os ícones da barra de módulos são reordenáveis por arraste, e a ordem fica persistida em `ordem_modulos`. `[NEEDS CLARIFICATION: arraste com mouse físico não foi verificado no app.]`\n- **FR-002-004** O painel esquerdo tem quatro visões de arquivos.\n\n### Temas\n- **FR-002-020** Os temas são instaláveis. `[NEEDS CLARIFICATION]`\n",
    );
    nota(
        &projeto,
        pasta,
        nome,
        "Plano",
        "> Estado em **30/11/2026**.\n\n## 1. Resumo\n\nResumo do plano da casca.\n\n## 4. Estrutura real do módulo\n\n```\nui/src/\n  casca/\n    BarraModulos.tsx  ordemModulos.ts      # ribbon e reordenação\n# comentário que não é título\n```\n\nCitados: `BarraModulos.tsx`, `ui/src/casca/ordemModulos.ts` e `ui/src/casca/ArquivoQueSumiu.tsx`.\n\nOutra parte: `crates/core/src/aparencia.rs`.\n",
    );
    nota(
        &projeto,
        pasta,
        nome,
        "Dados e Contratos",
        "## 1. Dados\n\nO estado da barra fica em `localStorage`.\n",
    );
    nota(
        &projeto,
        pasta,
        nome,
        "Tarefas",
        "## Novas tarefas propostas\n\n### NT-002-01 - Reordenar os ícones da barra de módulos\n- Prioridade: P1\n\n### NT-002-02 - Contraste no escuro dos temas\n- Prioridade: P2\n",
    );
    let outra = "004 Busca e Índice";
    for tipo in ["Especificação", "Plano", "Dados e Contratos", "Tarefas"] {
        nota(
            &projeto,
            outra,
            outra,
            tipo,
            "## 1. Visão do módulo\n\nA busca ranqueada do cofre e o índice de notas, sem relação com a casca.\n",
        );
    }
    projeto
}

/// Speckit com o formato do Timesheet (mapa por arquivos, "Estado em" com a branch).
fn projeto_de_arquivos(cofre: &Path) -> PathBuf {
    let projeto = cofre.join("Projetos/Timesheet Reports App");
    escrever(
        &projeto,
        "Speckit/09 Mapa de Módulos e Rastreabilidade - Timesheet Reports.md",
        MAPA_DE_ARQUIVOS,
    );
    let pasta = "006 Aprovação de Horas";
    let cabeca = "Estado em 01/12/2026, `feature/DEVAT-129` (`4c28a81`).";
    nota(
        &projeto,
        pasta,
        pasta,
        "Especificação",
        &format!(
            "> {cabeca}\n\n## 1. Visão do módulo\nO líder do projeto aprova ou reprova **cada lançamento**. Não há envio de período nem trava.\n\n## 4. Requisitos funcionais\n- **FR-001** `[Implementado]` Estados Pendente, Aprovado e Alterado após aprovação.\n- **FR-006** Histórico das decisões de aprovação: não existe. `[NEEDS CLARIFICATION]` (Q-03).\n"
        ),
    );
    nota(
        &projeto,
        pasta,
        pasta,
        "Plano",
        &format!(
            "> {cabeca}\n\n## Estrutura\nServidor: `approval.ts`, `approvalStore.ts`, `leadPermissions.ts`.\nTela: `ApprovalList.tsx`, `index.ts`.\n\n## Checagem da constituição\nI: apagar e restaurar só `asUser`.\n"
        ),
    );
    nota(
        &projeto,
        pasta,
        pasta,
        "Tarefas",
        &format!("> {cabeca}\n\n## Novas tarefas propostas\nNenhuma.\n"),
    );
    nota(
        &projeto,
        pasta,
        pasta,
        "Dados e Contratos",
        "## Dados\nFila.\n",
    );
    projeto
}

fn termos(texto: &[&str]) -> Vec<String> {
    texto.iter().map(|t| (*t).to_string()).collect()
}

fn indice_do_codigo(raiz: &Path, arquivos: &[&str]) -> IndiceTexto {
    IndiceTexto::de_arquivos(raiz, arquivos.iter().map(|a| (*a, "export const x = 1;\n")))
}

fn consultar(
    speckit: &Speckit,
    consulta: &[&str],
    editar: &[&str],
    codigo: &IndiceTexto,
) -> Vec<ModuloSpeckit> {
    let consulta = termos(consulta);
    let editar = termos(editar);
    speckit.consultar(&EntradaConsulta {
        consulta: &consulta,
        editar: &editar,
        codigo,
    })
}

// ------------------------------------------------------------------ datas

#[test]
fn data_do_estado_em_e_o_limite_do_dia() {
    let d = estado_em("> Estado em **30/11/2026**, como o módulo é hoje.").unwrap();
    assert_eq!(d, Data::nova(2026, 11, 30).unwrap());
    assert_eq!(d.br(), "30/11/2026");
    assert_eq!(d.iso(), "2026-11-30");
    // Sem asteriscos e com a branch depois (formato do Timesheet).
    let d = estado_em("Estado em 01/12/2026, `feature/DEVAT-129` (`4c28a81`).").unwrap();
    assert_eq!(d, Data::nova(2026, 12, 1).unwrap());
    assert!(estado_em("sem data").is_none());
    assert!(estado_em("Estado em 45/13/2026").is_none());
    // 1970-01-01 acaba em 86400; 2000-01-01 começa em 946684800.
    assert_eq!(Data::nova(1970, 1, 1).unwrap().depois_do_dia(), 86_400);
    assert_eq!(
        Data::nova(1999, 12, 31).unwrap().depois_do_dia(),
        946_684_800
    );
}

// ------------------------------------------------------------------ referências de código

#[test]
fn referencia_casa_crate_pasta_arquivo_e_glob() {
    let casa = |r: &str, c: &str| RefCodigo::de(r).unwrap().casa(c);
    // Nome de crate (como no Mapa do AI Ecosystem) e pasta.
    assert!(casa("core", "crates/core/src/config.rs"));
    assert!(!casa("core", "crates/index/src/lib.rs"));
    assert!(casa("ui/src/casca", "ui/src/casca/BarraModulos.tsx"));
    assert!(!casa("ui/src/casca", "ui/src/telas/casca.tsx"));
    // Nome de crate com arquivo no meio do caminho.
    assert!(casa("core/aparencia.rs", "crates/core/src/aparencia.rs"));
    assert!(!casa("core/aparencia.rs", "crates/core/src/aparencia.tsx"));
    assert!(casa("src-tauri/lib.rs", "src-tauri/src/lib.rs"));
    assert!(casa(".github/workflows/ci.yml", ".github/workflows/ci.yml"));
    // Arquivo só pelo nome (como no Mapa do Timesheet) e glob.
    assert!(casa("jira.ts", "src/resolvers/jira.ts"));
    assert!(!casa("jira.ts", "src/resolvers/jiraUsers.ts"));
    assert!(casa("approval*.ts", "src/approvalStore.ts"));
    assert!(casa("approval*.ts", "src/approval.ts"));
    assert!(!casa("approval*.ts", "src/approval/Lista.tsx"));
    assert!(casa(
        "frontend/logic/pdf*",
        "static/frontend/logic/pdfExport.ts"
    ));
    assert!(casa("styles/", "static/src/styles/botao.css"));
    // Arquivo termina no arquivo; pasta vale para tudo dentro.
    assert!(!casa("resolvers/index.ts", "src/resolvers/index.ts.bak"));
    assert!(casa("resolvers/index.ts", "src/resolvers/index.ts"));
    // Maiúsculas e barras invertidas não importam.
    assert!(casa("TimesheetGrid.tsx", "static\\src\\timesheetgrid.TSX"));
    // Não é caminho: espaços, símbolos e nomes curtos demais.
    assert!(RefCodigo::de("duas palavras").is_none());
    assert!(RefCodigo::de("{{Grupo.campo}}").is_none());
    assert!(RefCodigo::de("ui").is_none());
}

#[test]
fn mapa_le_a_coluna_de_codigo_nos_dois_formatos() {
    let crates = ler_mapa(MAPA_DE_CRATES);
    let refs = &crates["002"];
    assert!(refs.iter().any(|r| r.casa("ui/src/casca/Casca.tsx")));
    assert!(refs.iter().any(|r| r.casa("ui/src/tema/aplicar.ts")));
    assert!(refs.iter().any(|r| r.casa("crates/core/src/aparencia.rs")));
    assert!(crates["004"]
        .iter()
        .any(|r| r.casa("crates/index/src/lib.rs")));
    // A tabela de tickets (sem coluna de código) não vira referência; o número vem de qualquer
    // das duas primeiras colunas.
    assert_eq!(crates.len(), 3);
    assert!(crates["013"]
        .iter()
        .any(|r| r.casa("ui/src/telas/forge-preview/Tela.tsx")));
    let arquivos = ler_mapa(MAPA_DE_ARQUIVOS);
    assert!(arquivos["006"]
        .iter()
        .any(|r| r.casa("src/resolvers/approvalStore.ts")));
    assert!(arquivos["007"]
        .iter()
        .any(|r| r.casa("src/capacityCalc.ts")));
    assert_eq!(arquivos.len(), 2, "a tabela de tickets abertos não conta");
}

// ------------------------------------------------------------------ carregar e abrir

#[test]
fn carrega_os_modulos_e_o_estado_do_mapa() {
    let dir = TempDir::new().unwrap();
    let projeto = projeto_de_crates(dir.path());
    let speckit = Speckit::carregar(&projeto, dir.path()).unwrap();
    assert_eq!(speckit.projeto(), "AI Ecosystem - App");
    assert_eq!(speckit.total_modulos(), 2);
    assert_eq!(speckit.estado_do_mapa, Data::nova(2026, 11, 30));
    // Sem a pasta Speckit ou sem módulos: erro com o motivo.
    let vazio = dir.path().join("Projetos/Vazio");
    fs::create_dir_all(&vazio).unwrap();
    assert!(Speckit::carregar(&vazio, dir.path())
        .err()
        .unwrap()
        .contains("não tem a pasta `Speckit/`"));
    fs::create_dir_all(vazio.join("Speckit")).unwrap();
    assert!(Speckit::carregar(&vazio, dir.path())
        .err()
        .unwrap()
        .contains("não tem módulos"));
}

fn ligar(pasta: &Path, repositorio: &Path) {
    let ponte = serde_json::json!({
        "versao": 1,
        "projeto_caminho": repositorio.to_string_lossy(),
        "graphify_out": "graphify-out",
    });
    fs::write(pasta.join("Vinculo.graphify"), ponte.to_string()).unwrap();
}

#[test]
fn abrir_pelo_graphify_pelo_nome_ambiguo_e_sem_projeto() {
    let dir = TempDir::new().unwrap();
    let cofre = dir.path().join("cofre");
    let projeto = projeto_de_crates(&cofre);
    // Pelo nome da pasta (o repositório tem o nome do projeto, sem .graphify).
    let raiz = dir.path().join("ai-ecosystem-app");
    fs::create_dir_all(&raiz).unwrap();
    let Abertura::Aberta { speckit, vinculo } = abrir(&raiz, &cofre) else {
        panic!("devia abrir pelo nome");
    };
    assert_eq!(vinculo, "name");
    assert_eq!(speckit.projeto(), "AI Ecosystem - App");
    // Pelo `.graphify`: vale mesmo com o repositório de outro nome.
    let outro = dir.path().join("codigo-sem-nome-parecido");
    fs::create_dir_all(&outro).unwrap();
    ligar(&projeto, &outro);
    let Abertura::Aberta { vinculo, .. } = abrir(&outro, &cofre) else {
        panic!("devia abrir pelo .graphify");
    };
    assert_eq!(vinculo, "graphify");
    // Com o `.graphify` apontando para outro repositório, o nome não vale mais.
    let Abertura::Sem { motivo, arquivos } = abrir(&raiz, &cofre) else {
        panic!("a pasta já tem dono");
    };
    assert!(motivo.contains("não tem Projeto no cofre"), "{motivo}");
    assert!(arquivos.is_empty());
    // Ambíguo: duas pastas de projeto com o mesmo trecho de nome.
    let cofre2 = dir.path().join("cofre2");
    fs::create_dir_all(cofre2.join("Projetos/Timesheet Reports")).unwrap();
    fs::create_dir_all(cofre2.join("Projetos/Timesheet Contratos")).unwrap();
    let ts = dir.path().join("timesheet");
    fs::create_dir_all(&ts).unwrap();
    let Abertura::Sem { motivo, arquivos } = abrir(&ts, &cofre2) else {
        panic!("devia ser ambíguo");
    };
    assert!(motivo.contains("mais de uma pasta"), "{motivo}");
    assert_eq!(
        arquivos,
        ["Projetos/Timesheet Contratos", "Projetos/Timesheet Reports"]
    );
    // Projeto achado, mas sem Speckit.
    let cofre3 = dir.path().join("cofre3");
    fs::create_dir_all(cofre3.join("Projetos/Sem Speckit App")).unwrap();
    let sem = dir.path().join("sem-speckit-app");
    fs::create_dir_all(&sem).unwrap();
    let Abertura::Sem { motivo, .. } = abrir(&sem, &cofre3) else {
        panic!("sem Speckit");
    };
    assert!(motivo.contains("não tem a pasta `Speckit/`"), "{motivo}");
}

// ------------------------------------------------------------------ a consulta

#[test]
fn modulo_achado_pelo_mapa_e_pela_busca_vem_primeiro_e_diz_os_caminhos() {
    let dir = TempDir::new().unwrap();
    let projeto = projeto_de_crates(dir.path());
    let speckit = Speckit::carregar(&projeto, dir.path()).unwrap();
    let codigo = indice_do_codigo(
        dir.path(),
        &[
            "ui/src/casca/BarraModulos.tsx",
            "ui/src/casca/ordemModulos.ts",
            "crates/index/src/lib.rs",
        ],
    );
    let modulos = consultar(
        &speckit,
        &["ordem", "icones", "barra", "modulos"],
        &["ui/src/casca/BarraModulos.tsx", "crates/index/src/lib.rs"],
        &codigo,
    );
    // O 002 vem pela busca (os termos estão nas notas dele) e pelo mapa (o arquivo é da casca).
    let casca = &modulos[0];
    assert_eq!(casca.numero, "002");
    assert_eq!(casca.nome, "Casca, Navegação e Design System");
    assert_eq!(casca.achado_por, ["busca", "mapa"]);
    assert_eq!(casca.arquivos_do_editar, ["ui/src/casca/BarraModulos.tsx"]);
    // O 004 só tem o arquivo `index` no mapa: vem só pelo mapa, depois.
    let busca = modulos.iter().find(|m| m.numero == "004").unwrap();
    assert_eq!(busca.achado_por, ["mapa"]);
    assert!(modulos.len() <= MAXIMO_MODULOS);
}

#[test]
fn modulo_so_pela_busca_sem_arquivo_no_mapa() {
    let dir = TempDir::new().unwrap();
    let projeto = projeto_de_crates(dir.path());
    let speckit = Speckit::carregar(&projeto, dir.path()).unwrap();
    let codigo = indice_do_codigo(dir.path(), &["ui/src/outra/Tela.tsx"]);
    let modulos = consultar(
        &speckit,
        &["temas", "instalaveis", "contraste"],
        &["ui/src/outra/Tela.tsx"],
        &codigo,
    );
    assert_eq!(modulos.len(), 1, "{modulos:#?}");
    assert_eq!(modulos[0].numero, "002");
    assert_eq!(modulos[0].achado_por, ["busca"]);
    assert!(modulos[0].arquivos_do_editar.is_empty());
    // Nada casa: nada de Speckit.
    let nada = consultar(&speckit, &["zzzxxxyyy", "qqqwwweee"], &[], &codigo);
    assert!(nada.is_empty());
    // Sem termos nenhum e sem editar, também nada.
    assert!(consultar(&speckit, &[], &[], &codigo).is_empty());
}

#[test]
fn ponteiros_do_modulo_secao_resumo_requisitos_estrutura_e_pendencias() {
    let dir = TempDir::new().unwrap();
    let projeto = projeto_de_crates(dir.path());
    let speckit = Speckit::carregar(&projeto, dir.path()).unwrap();
    let codigo = indice_do_codigo(
        dir.path(),
        &[
            "ui/src/casca/BarraModulos.tsx",
            "ui/src/casca/ordemModulos.ts",
            "crates/core/src/aparencia.rs",
        ],
    );
    let modulos = consultar(
        &speckit,
        &["ordem", "icones", "barra", "modulos"],
        &["ui/src/casca/BarraModulos.tsx"],
        &codigo,
    );
    let m = modulos.iter().find(|m| m.numero == "002").unwrap();
    // A nota e a seção que mais combinam com os termos.
    assert_eq!(m.tipo_da_nota, "Especificação");
    assert!(m
        .nota
        .ends_with("002 Casca, Navegação e Design System - Especificação.md"));
    assert!(
        m.nota
            .starts_with("Projetos/AI Ecosystem - App/Speckit/Módulos/"),
        "{}",
        m.nota
    );
    assert_eq!(m.secao.as_deref(), Some("Casca e navegação"));
    // Resumo de uma linha (sem markdown) a partir da "Visão do módulo".
    assert!(
        m.resumo
            .starts_with("O módulo 002 é a interface transversal do app"),
        "{}",
        m.resumo
    );
    assert!(!m.resumo.contains("**"));
    assert!(m.resumo.chars().count() <= MAXIMO_RESUMO + 1);
    // Requisitos que combinam com os termos (só os que têm termos nas linhas).
    assert_eq!(m.requisitos, ["FR-002-003"]);
    // "Estrutura" do Plano, com o `# comentário` do bloco de código fora das seções.
    let (plano, titulo) = m.estrutura.as_ref().unwrap();
    assert!(plano.ends_with("- Plano.md"));
    assert_eq!(titulo, "Estrutura real do módulo");
    // Tarefas abertas (a ligada ao pedido primeiro) e itens NEEDS CLARIFICATION.
    assert_eq!(m.tarefas_abertas, 2);
    assert_eq!(m.tarefas[0].0, "NT-002-01");
    assert_eq!(m.tarefas[0].1, "Reordenar os ícones da barra de módulos");
    assert_eq!(m.esclarecimentos, 2);
    assert_eq!(
        m.esclarecimentos_mostrados[0],
        "arraste com mouse físico não foi verificado no app."
    );
    // Sem texto depois do marcador, vale o texto da linha.
    assert!(m.esclarecimentos_mostrados[1].contains("Os temas são instaláveis"));
    // "Estado em" da nota.
    assert_eq!(m.estado_em, Data::nova(2026, 11, 30));
}

#[test]
fn arquivos_citados_so_os_que_existem_fora_do_editar_e_ligados_ao_pedido() {
    let dir = TempDir::new().unwrap();
    let projeto = projeto_de_crates(dir.path());
    let speckit = Speckit::carregar(&projeto, dir.path()).unwrap();
    // `BarraModulos.tsx` (só o nome) e `ordemModulos.ts` (caminho completo) existem;
    // `ArquivoQueSumiu.tsx` não existe; `aparencia.rs` existe, mas não tem termo do pedido.
    let codigo = indice_do_codigo(
        dir.path(),
        &[
            "ui/src/casca/BarraModulos.tsx",
            "ui/src/casca/ordemModulos.ts",
            "crates/core/src/aparencia.rs",
        ],
    );
    let modulos = consultar(
        &speckit,
        &["ordem", "barra", "modulos"],
        &["ui/src/casca/BarraModulos.tsx"],
        &codigo,
    );
    let m = modulos.iter().find(|m| m.numero == "002").unwrap();
    // `BarraModulos.tsx` já está no editar: não repete; o inexistente não aparece.
    assert_eq!(m.citados, ["ui/src/casca/ordemModulos.ts"]);
    // Fora do editar, o arquivo citado aparece (sem editar nenhum arquivo, os dois voltam).
    let sem_editar = consultar(&speckit, &["ordem", "barra", "modulos"], &[], &codigo);
    let m = sem_editar.iter().find(|m| m.numero == "002").unwrap();
    assert_eq!(
        m.citados,
        [
            "ui/src/casca/BarraModulos.tsx",
            "ui/src/casca/ordemModulos.ts"
        ]
    );
}

#[test]
fn formato_de_arquivos_do_timesheet_acha_o_modulo_e_resolve_nomes_soltos() {
    let dir = TempDir::new().unwrap();
    let projeto = projeto_de_arquivos(dir.path());
    let speckit = Speckit::carregar(&projeto, dir.path()).unwrap();
    // `index.ts` existe em dois lugares: nome ambíguo demais para citar. Os outros são únicos.
    let codigo = indice_do_codigo(
        dir.path(),
        &[
            "src/resolvers/approvalStore.ts",
            "src/resolvers/leadPermissions.ts",
            "src/resolvers/approvalTrigger.ts",
            "src/resolvers/index.ts",
            "static/index.ts",
            "static/ApprovalList.tsx",
        ],
    );
    let modulos = consultar(
        &speckit,
        &["aprovacao", "approval", "decisoes", "historico"],
        &["src/resolvers/approvalStore.ts"],
        &codigo,
    );
    let m = modulos.iter().find(|m| m.numero == "006").unwrap();
    assert!(m.achado_por.contains(&"mapa"));
    assert_eq!(m.arquivos_do_editar, ["src/resolvers/approvalStore.ts"]);
    // "Estrutura" sem número no título; "Estado em" com a branch depois.
    assert_eq!(m.estrutura.as_ref().unwrap().1, "Estrutura");
    assert_eq!(m.estado_em, Data::nova(2026, 12, 1));
    // Tarefas: "Nenhuma." não conta; o NEEDS CLARIFICATION sem texto usa o da linha.
    assert_eq!(m.tarefas_abertas, 0);
    assert_eq!(m.esclarecimentos, 1);
    assert!(
        m.esclarecimentos_mostrados[0].contains("Histórico das decisões de aprovação"),
        "{:?}",
        m.esclarecimentos_mostrados
    );
    assert_eq!(m.requisitos, ["FR-006"]);
    // O módulo 007 só vem se o arquivo dele estiver no editar.
    assert!(modulos.iter().all(|m| m.numero != "007"));
    // Citados: nome solto resolvido para o caminho único; `index.ts` (2 lugares) fora.
    let sem_editar = consultar(&speckit, &["approval", "aprovacao"], &[], &codigo);
    let m = sem_editar.iter().find(|m| m.numero == "006").unwrap();
    assert!(
        m.citados
            .contains(&"src/resolvers/leadPermissions.ts".to_string())
            || m.citados
                .contains(&"src/resolvers/approvalStore.ts".to_string()),
        "{:?}",
        m.citados
    );
    assert!(
        m.citados.iter().all(|c| !c.ends_with("index.ts")),
        "{:?}",
        m.citados
    );
}

#[test]
fn no_maximo_tres_modulos() {
    let dir = TempDir::new().unwrap();
    let projeto = dir.path().join("Projetos/Muitos");
    let mut mapa = String::from("| Módulo | Código principal |\n|---|---|\n");
    for n in 1..=5 {
        let pasta = format!("00{n} Modulo {n}");
        nota(
            &projeto,
            &pasta,
            &pasta,
            "Especificação",
            &format!("## 1. Visão do módulo\n\nO módulo trata do relatório mensal número {n} do sistema.\n"),
        );
        mapa.push_str(&format!("| 00{n} Modulo {n} | `pasta{n}` |\n"));
    }
    escrever(&projeto, "Speckit/09 Mapa de Módulos.md", &mapa);
    let speckit = Speckit::carregar(&projeto, dir.path()).unwrap();
    let editar: Vec<String> = (1..=5)
        .map(|n| format!("src/pasta{n}/arquivo.rs"))
        .collect();
    let editar_ref: Vec<&str> = editar.iter().map(String::as_str).collect();
    let codigo = indice_do_codigo(dir.path(), &editar_ref);
    let modulos = consultar(&speckit, &["relatorio", "mensal"], &editar_ref, &codigo);
    assert_eq!(modulos.len(), MAXIMO_MODULOS);
    // Empate: ordem do número do módulo.
    let numeros: Vec<&str> = modulos.iter().map(|m| m.numero.as_str()).collect();
    assert!(numeros.windows(2).all(|p| p[0] < p[1]), "{numeros:?}");
}

// ------------------------------------------------------------------ git: o que mudou depois

fn git_em(raiz: &Path, data: Option<&str>, args: &[&str]) -> bool {
    let mut comando = Command::new("git");
    comando
        .args([
            "-c",
            "user.name=teste",
            "-c",
            "user.email=teste@exemplo.com",
        ])
        .args(args)
        .current_dir(raiz);
    if let Some(data) = data {
        comando
            .env("GIT_AUTHOR_DATE", data)
            .env("GIT_COMMITTER_DATE", data);
    }
    comando
        .output()
        .map(|s| s.status.success())
        .unwrap_or(false)
}

#[test]
fn arquivos_mudados_depois_do_estado_em_pelo_git_sem_segredos() {
    let dir = TempDir::new().unwrap();
    let raiz = dir.path();
    if !git_em(raiz, None, &["init", "-q"]) {
        return; // sem git no PATH não há como medir
    }
    for arquivo in ["a.rs", "b.rs", "c.rs"] {
        escrever(raiz, arquivo, "fn x() {}\n");
    }
    assert!(git_em(raiz, Some("2026-01-10T12:00:00"), &["add", "."]));
    assert!(git_em(
        raiz,
        Some("2026-01-10T12:00:00"),
        &["commit", "-q", "-m", "base"]
    ));
    let todos: Vec<String> = ["a.rs", "b.rs", "c.rs", "d.rs", "inexistente.rs"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let fev = Data::nova(2026, 2, 1).unwrap();
    // Tudo commitado antes do "Estado em" e limpo: nada mudou depois.
    assert!(arquivos_mudados_depois(raiz, &todos, fev).is_empty());
    // `b.rs` ganha um commit em março: mudou depois do "Estado em" de fevereiro.
    escrever(raiz, "b.rs", "fn x() { 1; }\n");
    assert!(git_em(raiz, Some("2026-03-05T12:00:00"), &["add", "."]));
    assert!(git_em(
        raiz,
        Some("2026-03-05T12:00:00"),
        &["commit", "-q", "-m", "muda b"]
    ));
    assert_eq!(arquivos_mudados_depois(raiz, &todos, fev), ["b.rs"]);
    // Um "Estado em" depois do commit de março não vê a mudança.
    let abril = Data::nova(2026, 4, 1).unwrap();
    assert!(arquivos_mudados_depois(raiz, &todos, abril).is_empty());
    // Árvore de trabalho: `c.rs` modificado e `d.rs` novo valem pela data do arquivo (agora).
    escrever(raiz, "c.rs", "fn x() { 2; }\n");
    escrever(raiz, "d.rs", "fn novo() {}\n");
    assert_eq!(
        arquivos_mudados_depois(raiz, &todos, abril),
        ["c.rs", "d.rs"]
    );
    let futuro = Data::nova(2200, 1, 1).unwrap();
    assert!(arquivos_mudados_depois(raiz, &todos, futuro).is_empty());
    // Lista vazia e pasta que não é repositório: vazio, sem erro.
    assert!(arquivos_mudados_depois(raiz, &[], fev).is_empty());
    let fora = TempDir::new().unwrap();
    assert!(arquivos_mudados_depois(fora.path(), &todos, fev).is_empty());
}

#[test]
fn aviso_de_speckit_velho_lista_modulos_e_arquivos() {
    let modulo = |numero: &str, arquivos: &[&str]| ModuloSpeckit {
        numero: numero.into(),
        nome: "Nome".into(),
        achado_por: vec!["mapa"],
        nota: "n.md".into(),
        tipo_da_nota: "Plano",
        secao: None,
        resumo: String::new(),
        requisitos: vec![],
        estrutura: None,
        tarefas_abertas: 0,
        tarefas: vec![],
        esclarecimentos: 0,
        esclarecimentos_mostrados: vec![],
        estado_em: Data::nova(2026, 11, 30),
        arquivos_do_editar: vec![],
        citados: vec![],
        mudaram_depois: arquivos.iter().map(|a| (*a).to_string()).collect(),
    };
    assert!(aviso_de_speckit_velho(&[modulo("002", &[])]).is_none());
    let (texto, arquivos) =
        aviso_de_speckit_velho(&[modulo("002", &["a.rs", "b.rs"]), modulo("004", &["b.rs"])])
            .unwrap();
    assert_eq!(arquivos, ["a.rs", "b.rs"]);
    assert!(
        texto.contains("módulo 002 (Estado em 30/11/2026): 2;"),
        "{texto}"
    );
    assert!(texto.contains("módulo 004"), "{texto}");
    assert!(texto.contains("pode estar velho"), "{texto}");
}

#[test]
fn secoes_ignoram_titulos_em_bloco_de_codigo_e_limpam_numeracao_e_marcas() {
    let texto = "# 002 Casca: Plano\n\nabertura\n\n## 4. Estrutura real do módulo\n\n```\n# Portões de UI\nnpm test\n```\n\n### História 1 - Entrar (P1) `[Implementado]`\ncorpo da história\n";
    let secoes = dividir_em_secoes(texto);
    let titulos: Vec<&str> = secoes.iter().map(|s| s.titulo.as_str()).collect();
    assert_eq!(
        titulos,
        [
            "",
            "Casca: Plano",
            "Estrutura real do módulo",
            "História 1 - Entrar (P1)"
        ]
    );
    assert_eq!(secoes[2].nivel, 2);
    assert!(secoes[2].corpo.contains("# Portões de UI"));
    assert!(secoes[3].corpo.contains("corpo da história"));
}

#[test]
fn resumo_pega_a_primeira_frase_sem_markdown() {
    let linha = limpar_markdown(
        "O módulo é a **interface transversal** do app, veja [[outra nota|a nota]] e [o site](http://x). Segunda frase.",
    );
    assert_eq!(
        resumo_de_uma_linha(&linha),
        "O módulo é a interface transversal do app, veja a nota e o site."
    );
    let comprida = "palavra ".repeat(60);
    let resumo = resumo_de_uma_linha(comprida.trim());
    assert!(resumo.ends_with('…'), "{resumo}");
    assert!(resumo.chars().count() <= MAXIMO_RESUMO + 1);
}
