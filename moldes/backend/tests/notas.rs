use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use ai_ecosystem_core::mcp::Futuro;
use ai_ecosystem_core::segredos::{
    CofreSegredos, MetadadosSegredo, PedidoHttpInterno, RespostaHttpInterna,
};
use ai_ecosystem_templates::carregador::ConfiguracaoMoldes;
use ai_ecosystem_templates::imagens::{
    detectar_tipo_imagem, expandir_pastas_permitidas, verificar_arquivo_local, OrigemAnexo,
    ServicoImagens,
};
use ai_ecosystem_templates::notas::{CriadorDeNotas, PlanoDeNota};
use ai_ecosystem_templates::servico::{ArgsCriarMolde, ArgsNota, ErroServico, ServicoMoldes};
use ai_ecosystem_templates::tipos::{CodigoErro, RegraDeColisao};
use base64::engine::general_purpose::STANDARD as BASE64_PADRAO;
use base64::Engine;
use chrono::{Local, TimeZone};
use serde_json::json;
use tempfile::tempdir;
use zeroize::Zeroizing;

const PNG_BYTES: &[u8] = &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4];
const JPG_BYTES: &[u8] = &[0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10];
const GIF_BYTES: &[u8] = &[0x47, 0x49, 0x46, 0x38, 0x39, 0x61];
const PDF_BYTES: &[u8] = &[0x25, 0x50, 0x44, 0x46, 0x2d, 0x31];
const WEBP_BYTES: &[u8] = &[
    0x52, 0x49, 0x46, 0x46, 0x24, 0x00, 0x00, 0x00, 0x57, 0x45, 0x42, 0x50,
];
const SVG_BYTES: &[u8] = br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg"></svg>"#;

fn escrever_arquivo(raiz: &Path, relativo: &str, conteudo: &[u8]) {
    let destino = raiz.join(relativo);
    if let Some(pai) = destino.parent() {
        fs::create_dir_all(pai).expect("criar pasta pai");
    }
    fs::write(destino, conteudo).expect("gravar arquivo de teste");
}

fn data_fixa() -> chrono::DateTime<Local> {
    Local
        .with_ymd_and_hms(2026, 10, 19, 12, 0, 0)
        .single()
        .expect("data local válida")
}

fn servico_teste(raiz: &Path, cfg: ConfiguracaoMoldes) -> ServicoMoldes {
    ServicoMoldes::com_relogio(raiz, cfg, None, Arc::new(data_fixa))
}

struct CofreSegredosFalso {
    travado: bool,
    valores: BTreeMap<String, String>,
    redigir_segredos: Vec<String>,
    usados: std::sync::Mutex<Vec<String>>,
}

impl CofreSegredosFalso {
    fn novo(valores: BTreeMap<String, String>, travado: bool) -> Arc<Self> {
        let mut segs: Vec<String> = valores.values().cloned().collect();
        segs.sort_by_key(|s| std::cmp::Reverse(s.len()));
        Arc::new(Self {
            travado,
            valores,
            redigir_segredos: segs,
            usados: std::sync::Mutex::new(Vec::new()),
        })
    }
}

impl CofreSegredos for CofreSegredosFalso {
    fn esta_travado(&self) -> bool {
        self.travado
    }

    fn requisicao<'a>(
        &'a self,
        _pedido: PedidoHttpInterno,
        _modulo_chamador: &'a str,
    ) -> Futuro<'a, Result<RespostaHttpInterna, String>> {
        Box::pin(async { Err("não usado".to_string()) })
    }

    fn redigir(&self, texto: &str) -> String {
        let mut out = texto.to_string();
        for s in &self.redigir_segredos {
            if !s.is_empty() {
                out = out.replace(s, "[REDACTED]");
            }
        }
        out
    }

    fn listar_metadados(&self) -> Vec<MetadadosSegredo> {
        Vec::new()
    }

    fn resolver_valores(
        &self,
        nomes: &[String],
    ) -> Result<BTreeMap<String, Zeroizing<String>>, String> {
        if self.travado {
            return Err("Vault locked".to_string());
        }
        let mut out = BTreeMap::new();
        for nome in nomes {
            let val = self
                .valores
                .get(nome)
                .ok_or_else(|| format!("Value não encontrado: {nome}"))?;
            out.insert(nome.clone(), Zeroizing::new(val.clone()));
            self.usados.lock().expect("mutex").push(nome.clone());
        }
        Ok(out)
    }

    fn ambiente_com_segredos(
        &self,
        _mapa: &BTreeMap<String, String>,
        _modulo_chamador: &str,
    ) -> Result<BTreeMap<String, Zeroizing<String>>, String> {
        Ok(BTreeMap::new())
    }

    fn adotar_segredo(
        &self,
        _dono: &str,
        _campo: &str,
        _nome_sugerido: &str,
        _hosts: Vec<String>,
        _valor: Zeroizing<String>,
    ) -> Result<String, String> {
        Err("não usado".to_string())
    }
}

const MOLDE_RELATORIO: &str = "\
---
template_id: relatorio_sprint
description: Relatório de Sprint com tabela
target_path: Relatorios/{{ today }}-{{ titulo | slug }}
fields:
  titulo:
    type: string
    required: true
    description: Título da sprint
  itens:
    type: table
    required: true
    columns: [Ticket, Status]
  nota_extra:
    type: string
    required: false
    default: Sem observações
---

# {{ titulo }}

{{ itens | markdown_table }}

Obs: {{ nota_extra }}";

// ---------------------------------------------------------------------------
// Testes obrigatórios da Etapa 10
// ---------------------------------------------------------------------------

#[test]
fn notas_cria_nota_igual_ao_plugin() {
    let tmp = tempdir().expect("tempdir");
    escrever_arquivo(
        tmp.path(),
        "Templates/AI/relatorio_sprint.md",
        MOLDE_RELATORIO.as_bytes(),
    );
    let servico = servico_teste(tmp.path(), ConfiguracaoMoldes::default());

    let criada = servico
        .criar_nota(ArgsNota {
            template_id: "relatorio_sprint".to_string(),
            data: Some(json!({
                "titulo": "Sprint 42 & Revisão",
                "itens": [{ "Ticket": "ATL-1", "Status": "Done | Validated" }]
            })),
            ..Default::default()
        })
        .expect("criação deve funcionar");

    assert!(criada.success);
    assert_eq!(
        criada.file_path,
        "Relatorios/2026-10-19-sprint-42-revisao.md"
    );
    assert_eq!(
        criada.requested_path,
        "Relatorios/2026-10-19-sprint-42-revisao.md"
    );
    assert!(!criada.renamed);
    assert!(!criada.overwritten);
    assert!(criada.attachments.is_empty());
    assert!(criada.warnings.is_empty());

    let conteudo = fs::read_to_string(
        tmp.path()
            .join("Relatorios/2026-10-19-sprint-42-revisao.md"),
    )
    .expect("ler nota gravada");
    assert!(conteudo.ends_with('\n'));
    assert!(conteudo.contains("# Sprint 42 & Revisão"));
    assert!(conteudo.contains("| ATL-1  | Done \\| Validated |"));
    assert!(conteudo.contains("Obs: Sem observações"));
}

#[test]
fn notas_regra_de_colisao() {
    let tmp = tempdir().expect("tempdir");
    let criador = CriadorDeNotas::novo(tmp.path());

    // Incremental: Nota.md -> Nota 1.md -> Nota 2.md
    let p0 = criador
        .planejar("Notes/Nota.md", RegraDeColisao::Incremental)
        .expect("p0");
    assert_eq!(
        p0,
        PlanoDeNota {
            caminho: "Notes/Nota.md".to_string(),
            pedido: "Notes/Nota.md".to_string(),
            existe: false,
            sobrescrever: false,
            renomeado: false,
        }
    );
    criador
        .escrever(&p0, "First", RegraDeColisao::Incremental)
        .expect("w0");

    let p1 = criador
        .planejar("Notes/Nota.md", RegraDeColisao::Incremental)
        .expect("p1");
    assert_eq!(
        p1,
        PlanoDeNota {
            caminho: "Notes/Nota 1.md".to_string(),
            pedido: "Notes/Nota.md".to_string(),
            existe: true,
            sobrescrever: false,
            renomeado: true,
        }
    );
    criador
        .escrever(&p1, "Second", RegraDeColisao::Incremental)
        .expect("w1");

    let p2 = criador
        .planejar("Notes/Nota.md", RegraDeColisao::Incremental)
        .expect("p2");
    assert_eq!(p2.caminho, "Notes/Nota 2.md");
    criador
        .escrever(&p2, "Third", RegraDeColisao::Incremental)
        .expect("w2");

    assert_eq!(
        fs::read_to_string(tmp.path().join("Notes/Nota.md")).expect("r0"),
        "First"
    );
    assert_eq!(
        fs::read_to_string(tmp.path().join("Notes/Nota 1.md")).expect("r1"),
        "Second"
    );
    assert_eq!(
        fs::read_to_string(tmp.path().join("Notes/Nota 2.md")).expect("r2"),
        "Third"
    );

    // Overwrite substitui no mesmo caminho
    let over = criador
        .planejar("Notes/Nota.md", RegraDeColisao::Overwrite)
        .expect("over");
    assert!(over.sobrescrever);
    assert!(!over.renomeado);
    let res_over = criador
        .escrever(&over, "Substituida", RegraDeColisao::Overwrite)
        .expect("w_over");
    assert!(res_over.sobrescreveu);
    assert_eq!(
        fs::read_to_string(tmp.path().join("Notes/Nota.md")).expect("r_over"),
        "Substituida"
    );

    // Error recusa com texto literal do plugin e código conflict
    let err = criador
        .planejar("Notes/Nota.md", RegraDeColisao::Error)
        .expect_err("error deve recusar");
    assert_eq!(err.codigo, CodigoErro::Conflict);
    assert_eq!(
        err.mensagem,
        "A note already exists at \"Notes/Nota.md\" and the collision rule is \"error\". Choose another target_path or change the template's collision_rule to \"incremental\" or \"overwrite\"."
    );
}

#[test]
fn notas_dados_invalidos_listam_campos() {
    let tmp = tempdir().expect("tempdir");
    escrever_arquivo(
        tmp.path(),
        "Templates/AI/relatorio_sprint.md",
        MOLDE_RELATORIO.as_bytes(),
    );
    let servico = servico_teste(tmp.path(), ConfiguracaoMoldes::default());

    let err = servico
        .criar_nota(ArgsNota {
            template_id: "relatorio_sprint".to_string(),
            data: Some(json!({ "itens": "invalido" })),
            ..Default::default()
        })
        .expect_err("dados inválidos devem falhar");

    let ErroServico::Usuario(u) = err else {
        panic!("esperava ErroDeUsuario");
    };
    assert_eq!(u.codigo, CodigoErro::InvalidInput);
    assert!(u.mensagem.starts_with(
        "The data does not match the template \"relatorio_sprint\". Fix and try again:\n- "
    ));
    assert!(u
        .mensagem
        .contains("Field \"titulo\" (string) is required: Título da sprint"));
    assert!(u.mensagem.contains("Field \"itens\" (table):"));
    assert!(u
        .mensagem
        .ends_with("Call get_template_schema for the fields and an example."));
}

#[test]
fn notas_data_file_e_data_vencem() {
    let tmp = tempdir().expect("tempdir");
    escrever_arquivo(
        tmp.path(),
        "Templates/AI/relatorio_sprint.md",
        MOLDE_RELATORIO.as_bytes(),
    );
    escrever_arquivo(
        tmp.path(),
        "Temp/payload.json",
        serde_json::to_string(&json!({
            "titulo": "Do Arquivo",
            "itens": [
                { "Ticket": "ATL-10", "Status": "Concluído" },
                { "Ticket": "ATL-11", "Status": "Em Progresso" }
            ],
            "nota_extra": "Vindo do data_file"
        }))
        .expect("json")
        .as_bytes(),
    );

    let servico = servico_teste(tmp.path(), ConfiguracaoMoldes::default());
    let criada = servico
        .criar_nota(ArgsNota {
            template_id: "relatorio_sprint".to_string(),
            data_file: Some(json!("Temp/payload.json")),
            data: Some(json!({ "titulo": "Sprint Sobrescrita" })),
            ..Default::default()
        })
        .expect("data_file + override deve funcionar");

    assert_eq!(
        criada.file_path,
        "Relatorios/2026-10-19-sprint-sobrescrita.md"
    );
    let salvo = fs::read_to_string(
        tmp.path()
            .join("Relatorios/2026-10-19-sprint-sobrescrita.md"),
    )
    .expect("ler nota");
    assert!(salvo.contains("# Sprint Sobrescrita"));
    assert!(salvo.contains("Obs: Vindo do data_file"));
    assert!(salvo.contains("| ATL-10 | Concluído    |"));
}

#[test]
fn notas_preview_nao_grava() {
    let tmp = tempdir().expect("tempdir");
    escrever_arquivo(
        tmp.path(),
        "Templates/AI/relatorio_sprint.md",
        MOLDE_RELATORIO.as_bytes(),
    );
    let servico = servico_teste(tmp.path(), ConfiguracaoMoldes::default());

    let prev = servico
        .preview(
            ArgsNota {
                template_id: "relatorio_sprint".to_string(),
                data: Some(json!({
                    "titulo": "Sprint <42>",
                    "itens": [{ "Ticket": "ATL-1", "Status": "A & B" }]
                })),
                ..Default::default()
            },
            Some(&json!("telegram")),
        )
        .expect("preview telegram");

    assert_eq!(
        prev.target_path.as_deref(),
        Some("Relatorios/2026-10-19-sprint-42.md")
    );
    assert!(prev.markdown.contains("# Sprint &lt;42&gt;"));
    assert!(prev.markdown.contains("<pre>"));
    assert!(prev.warnings.is_empty());
    assert!(!tmp.path().join("Relatorios").exists());
}

#[test]
fn notas_valores_do_cofre_so_na_criacao() {
    let tmp = tempdir().expect("tempdir");
    escrever_arquivo(
        tmp.path(),
        "Templates/AI/conn.md",
        b"---\ntemplate_id: conn\ndescription: Connection\ntarget_path: Out/{{ nome | slug }}.md\nfields:\n  nome: string\n  token: string\n---\nToken: {{ token }}\n",
    );

    let mut mapa = BTreeMap::new();
    mapa.insert("VAL_HOST".to_string(), "valor-real-cofre".to_string());
    let cofre = CofreSegredosFalso::novo(mapa.clone(), false);
    let servico = ServicoMoldes::com_relogio(
        tmp.path(),
        ConfiguracaoMoldes::default(),
        Some(Arc::clone(&cofre) as Arc<dyn CofreSegredos>),
        Arc::new(data_fixa),
    );

    // No preview o placeholder fica intacto e o cofre não é consultado
    let prev = servico
        .preview(
            ArgsNota {
                template_id: "conn".to_string(),
                data: Some(json!({ "nome": "Jira", "token": "{{secret:VAL_HOST}}" })),
                ..Default::default()
            },
            None,
        )
        .expect("preview");
    assert!(prev.markdown.contains("Token: {{secret:VAL_HOST}}"));
    assert!(!prev.markdown.contains("valor-real-cofre"));
    assert!(cofre.usados.lock().expect("mutex").is_empty());

    // Na criação, Value do cofre é resolvido e escrito na nota
    let criada = servico
        .criar_nota(ArgsNota {
            template_id: "conn".to_string(),
            data: Some(json!({
                "nome": "Jira",
                "token": "{{secret:VAL_HOST}} + {{secret:DESCONHECIDO}} + {{basic:CREDS}}"
            })),
            ..Default::default()
        })
        .expect("criar nota");
    assert_eq!(criada.file_path, "Out/jira.md");
    assert_eq!(
        cofre.usados.lock().expect("mutex").as_slice(),
        &["VAL_HOST".to_string()]
    );
    let texto = fs::read_to_string(tmp.path().join("Out/jira.md")).expect("ler nota");
    assert!(texto.contains("Token: valor-real-cofre + {{secret:DESCONHECIDO}} + {{basic:CREDS}}"));

    // Com o cofre travado, devolve entrada como está sem quebrar
    let cofre_travado = CofreSegredosFalso::novo(mapa, true);
    let servico_travado = ServicoMoldes::com_relogio(
        tmp.path(),
        ConfiguracaoMoldes::default(),
        Some(cofre_travado),
        Arc::new(data_fixa),
    );
    let criada_trav = servico_travado
        .criar_nota(ArgsNota {
            template_id: "conn".to_string(),
            data: Some(json!({ "nome": "Travado", "token": "{{secret:VAL_HOST}}" })),
            ..Default::default()
        })
        .expect("cofre travado mantém placeholder");
    assert_eq!(criada_trav.file_path, "Out/travado.md");
    let texto_trav = fs::read_to_string(tmp.path().join("Out/travado.md")).expect("ler");
    assert!(texto_trav.contains("Token: {{secret:VAL_HOST}}"));
}

#[test]
fn imagens_recusa_pasta_nao_permitida() {
    let tmp_vault = tempdir().expect("vault");
    let tmp_permitida = tempdir().expect("permitida");
    let tmp_proibida = tempdir().expect("proibida");
    let fora_png = tmp_proibida.path().join("segredo.png");
    fs::write(&fora_png, PNG_BYTES).expect("gravar fora.png");

    let cfg = ConfiguracaoMoldes {
        pastas_de_imagem_permitidas: vec![tmp_permitida.path().to_string_lossy().into_owned()],
        ..Default::default()
    };
    let svc = ServicoImagens::novo(tmp_vault.path(), &cfg);
    let err = svc
        .resolver(
            &json!(fora_png.to_string_lossy().into_owned()),
            "diagrama",
            "Notes/Doc.md",
            true,
        )
        .expect_err("pasta fora das permitidas deve ser recusada");

    assert_eq!(err.codigo, CodigoErro::Forbidden);
    assert!(err
        .mensagem
        .contains("is outside the folders allowed for local images"));
    assert!(!tmp_vault.path().join("Attachments").exists());
}

#[test]
fn imagens_base64_acima_do_limite() {
    let tmp_vault = tempdir().expect("vault");
    let mut padded = vec![0u8; 240];
    padded[..PNG_BYTES.len()].copy_from_slice(PNG_BYTES);
    let bare_b64 = BASE64_PADRAO.encode(&padded);
    assert!(bare_b64.len() >= 256);

    let cfg = ConfiguracaoMoldes {
        limite_base64_mb: 0.00001, // ~10 bytes
        ..Default::default()
    };
    let svc = ServicoImagens::novo(tmp_vault.path(), &cfg);
    let err = svc
        .resolver(
            &json!({ "base64": bare_b64 }),
            "chart",
            "Notes/Doc.md",
            true,
        )
        .expect_err("acima do limite deve falhar");
    assert_eq!(err.codigo, CodigoErro::TooLarge);
    assert!(err.mensagem.contains("the base64 image is about"));
    assert!(err.mensagem.contains("bytes; the limit is"));
}

#[test]
fn imagens_grava_na_pasta_de_anexos() {
    let tmp_vault = tempdir().expect("vault");
    let tmp_local = tempdir().expect("tmpdir imagens");
    let pasta_claude = tmp_local.path().join("claude");
    fs::create_dir_all(&pasta_claude).expect("mkdir");
    let local_png = pasta_claude.join("architecture.png");
    fs::write(&local_png, PNG_BYTES).expect("gravar png");

    // 1. Pasta configurada explicitamente em app.json ("Anexos")
    escrever_arquivo(
        tmp_vault.path(),
        ".obsidian/app.json",
        br#"{"attachmentFolderPath": "Anexos", "newLinkFormat": "shortest"}"#,
    );
    let cfg = ConfiguracaoMoldes::default();
    let svc = ServicoImagens::novo(tmp_vault.path(), &cfg).com_tmpdir(tmp_local.path());
    let r1 = svc
        .resolver(
            &json!(local_png.to_string_lossy().into_owned()),
            "diagrama",
            "Notes/Design.md",
            true,
        )
        .expect("resolver local em Anexos");
    assert_eq!(r1.origem, OrigemAnexo::Local);
    assert_eq!(r1.imagem.caminho_cofre, "Anexos/architecture.png");
    assert_eq!(r1.imagem.texto_link, "architecture.png");
    assert_eq!(
        fs::read(tmp_vault.path().join("Anexos/architecture.png")).expect("bytes"),
        PNG_BYTES
    );

    // 2. Mesma pasta da nota ("./") e subpasta ("./imgs")
    escrever_arquivo(
        tmp_vault.path(),
        ".obsidian/app.json",
        br#"{"attachmentFolderPath": "./", "newLinkFormat": "shortest"}"#,
    );
    let r2 = svc
        .resolver(
            &json!(format!(
                "data:image/png;base64,{}",
                BASE64_PADRAO.encode(PNG_BYTES)
            )),
            "Screen Shot",
            "Projetos/Doc.md",
            true,
        )
        .expect("resolver em ./");
    assert_eq!(r2.imagem.caminho_cofre, "Projetos/screen-shot.png");

    escrever_arquivo(
        tmp_vault.path(),
        ".obsidian/app.json",
        br#"{"attachmentFolderPath": "./imgs"}"#,
    );
    let r3 = svc
        .resolver(
            &json!(local_png.to_string_lossy().into_owned()),
            "diagrama",
            "Projetos/Doc.md",
            true,
        )
        .expect("resolver em ./imgs");
    assert_eq!(r3.imagem.caminho_cofre, "Projetos/imgs/architecture.png");
}

#[test]
fn molde_criar_valida_variaveis() {
    let tmp = tempdir().expect("tempdir");
    let servico = servico_teste(tmp.path(), ConfiguracaoMoldes::default());

    let err_undeclared = servico
        .criar_molde(ArgsCriarMolde {
            template_id: Some(json!("broken_vars")),
            description: Some(json!("Broken")),
            target_path: Some(json!("Logs/test.md")),
            fields: Some(json!({ "a": { "type": "string" } })),
            markdown_body: Some(json!("{{ a }} {{ undeclared }}")),
            ..Default::default()
        })
        .expect_err("variável não declarada deve falhar");
    let ErroServico::Usuario(u1) = err_undeclared else {
        panic!("esperava ErroDeUsuario");
    };
    assert!(u1.mensagem.contains("The template was not saved"));
    assert!(u1.mensagem.contains("\"undeclared\""));
    assert!(!tmp.path().join("Templates/AI/broken_vars.md").exists());

    let err_sintaxe = servico
        .criar_molde(ArgsCriarMolde {
            template_id: Some(json!("broken_syntax")),
            description: Some(json!("Broken")),
            target_path: Some(json!("Logs/test.md")),
            fields: Some(json!({ "a": { "type": "string" } })),
            markdown_body: Some(json!("{% if a %}unclosed")),
            ..Default::default()
        })
        .expect_err("erro de sintaxe Liquid deve falhar");
    assert!(matches!(err_sintaxe, ErroServico::Usuario(_)));
    assert!(!tmp.path().join("Templates/AI/broken_syntax.md").exists());
}

#[test]
fn molde_criar_e_substituir_pelo_id() {
    let tmp = tempdir().expect("tempdir");
    let servico = servico_teste(tmp.path(), ConfiguracaoMoldes::default());

    let criado = servico
        .criar_molde(ArgsCriarMolde {
            template_id: Some(json!("daily_log")),
            description: Some(json!("Daily log with task table")),
            target_path: Some(json!("Logs/{{ today }}-{{ titulo | slug }}.md")),
            fields: Some(json!({
                "titulo": { "type": "string", "required": true },
                "tarefas": { "type": "table", "columns": ["Ticket", "Status"] }
            })),
            markdown_body: Some(json!("# {{ titulo }}\n\n{{ tarefas | markdown_table }}\n")),
            ..Default::default()
        })
        .expect("criar molde");
    assert!(criado.success);
    assert!(criado.created);
    assert_eq!(criado.note, "Templates/AI/daily_log.md");
    assert!(tmp.path().join("Templates/AI/daily_log.md").is_file());

    // Substitui o existente pelo mesmo template_id
    let atualizado = servico
        .criar_molde(ArgsCriarMolde {
            template_id: Some(json!("daily_log")),
            description: Some(json!("Updated daily log")),
            target_path: Some(json!("Logs/{{ today }}-{{ titulo | slug }}.md")),
            fields: Some(json!({
                "titulo": { "type": "string", "required": true }
            })),
            markdown_body: Some(json!("# {{ titulo }} (v2)\n")),
            ..Default::default()
        })
        .expect("atualizar molde existente");
    assert!(!atualizado.created);
    assert_eq!(atualizado.note, "Templates/AI/daily_log.md");
    let schema = servico.schema("daily_log").expect("ler atualizado");
    assert_eq!(schema.description, "Updated daily log");
}

// ---------------------------------------------------------------------------
// Espelhos dos testes Vitest (`attachment-and-notes`, `path-guard`, `secret-values`)
// ---------------------------------------------------------------------------

#[test]
fn espelho_detect_image_type_magic_bytes() {
    assert_eq!(detectar_tipo_imagem(PNG_BYTES), Some("png"));
    assert_eq!(detectar_tipo_imagem(JPG_BYTES), Some("jpg"));
    assert_eq!(detectar_tipo_imagem(GIF_BYTES), Some("gif"));
    assert_eq!(detectar_tipo_imagem(WEBP_BYTES), Some("webp"));
    assert_eq!(detectar_tipo_imagem(SVG_BYTES), Some("svg"));
    assert_eq!(detectar_tipo_imagem(PDF_BYTES), Some("pdf"));
    assert_eq!(detectar_tipo_imagem(&[0x00, 0x01, 0x02, 0x03]), None);
}

#[test]
fn espelho_attachment_service_save_false_vault_e_base64() {
    let tmp_vault = tempdir().expect("vault");
    let tmp_local = tempdir().expect("tmpdir");
    let local_png = tmp_local.path().join("architecture.png");
    fs::write(&local_png, PNG_BYTES).expect("local png");

    let svc = ServicoImagens::novo(tmp_vault.path(), &ConfiguracaoMoldes::default())
        .com_tmpdir(tmp_local.path());

    // 1. Preview (save = false) não escreve nada no disco
    let p_local = svc
        .resolver(
            &json!(local_png.to_string_lossy().into_owned()),
            "diagrama",
            "Notes/Design.md",
            false,
        )
        .expect("preview local");
    assert_eq!(p_local.origem, OrigemAnexo::Local);
    assert!(p_local.salvo.is_none());

    let data_uri = format!("data:image/png;base64,{}", BASE64_PADRAO.encode(PNG_BYTES));
    let p_b64 = svc
        .resolver(&json!(data_uri), "foto", "Notes/Design.md", false)
        .expect("preview b64");
    assert_eq!(p_b64.origem, OrigemAnexo::Base64);
    assert_eq!(p_b64.imagem.caminho_cofre, "foto.png");
    assert!(p_b64.salvo.is_none());

    // 2. Imagem já existente no cofre (nome e wikilink ![[...|300]]) não duplica
    escrever_arquivo(tmp_vault.path(), "Assets/existing-logo.png", PNG_BYTES);
    let v1 = svc
        .resolver(&json!("existing-logo.png"), "logo", "Notes/Doc.md", true)
        .expect("vault direto");
    assert_eq!(v1.origem, OrigemAnexo::Vault);
    assert_eq!(v1.imagem.caminho_cofre, "Assets/existing-logo.png");
    assert_eq!(v1.imagem.texto_link, "existing-logo.png");
    assert!(v1.salvo.is_none());

    let v2 = svc
        .resolver(
            &json!("![[existing-logo.png|300]]"),
            "logo",
            "Notes/Doc.md",
            true,
        )
        .expect("vault wikilink");
    assert_eq!(v2.imagem.caminho_cofre, "Assets/existing-logo.png");

    // 3. Base64 com nome customizado e rejeição de bytes não-imagem
    let mut padded = vec![0u8; 240];
    padded[..PNG_BYTES.len()].copy_from_slice(PNG_BYTES);
    let bare = BASE64_PADRAO.encode(&padded);
    let b2 = svc
        .resolver(
            &json!({ "base64": bare, "filename": "custom-name.png" }),
            "chart",
            "Notes/Doc.md",
            true,
        )
        .expect("b64 filename custom");
    assert_eq!(b2.imagem.caminho_cofre, "custom-name.png");
    assert!(tmp_vault.path().join("custom-name.png").is_file());

    let bad_b64 = format!(
        "data:application/octet-stream;base64,{}",
        BASE64_PADRAO.encode([1u8, 2, 3, 4, 5, 6, 7, 8])
    );
    assert!(svc
        .resolver(&json!(bad_b64), "bad", "Notes/Doc.md", true)
        .is_err());
}

#[test]
fn espelho_note_creator_ensure_folder() {
    let tmp = tempdir().expect("tempdir");
    let criador = CriadorDeNotas::novo(tmp.path());

    criador
        .garantir_pasta("Projects/2026/Q4")
        .expect("criar árvore");
    assert!(tmp.path().join("Projects/2026/Q4").is_dir());

    escrever_arquivo(tmp.path(), "Projects/blocker", b"file content");
    let err = criador
        .garantir_pasta("Projects/blocker/sub")
        .expect_err("arquivo bloqueando pasta deve falhar");
    assert_eq!(err.codigo, CodigoErro::Conflict);
    assert!(err
        .mensagem
        .contains("\"Projects/blocker\" is a file, so the folder"));
}

#[test]
fn espelho_path_guard_check_local_file() {
    let tmp_local = tempdir().expect("tmpdir");
    let allowed_dir = tmp_local.path().join("claude");
    let outside_dir = tempdir().expect("outside");
    fs::create_dir_all(&allowed_dir).expect("mkdir");

    let expanded = expandir_pastas_permitidas(
        &[
            "{tmpdir}".to_string(),
            "{tmpdir}/claude".to_string(),
            "  ".to_string(),
            "{tmpdir}".to_string(),
        ],
        tmp_local.path(),
    );
    assert_eq!(
        expanded,
        vec![tmp_local.path().to_path_buf(), allowed_dir.clone()]
    );

    let valid_file = allowed_dir.join("chart.png");
    fs::write(&valid_file, PNG_BYTES).expect("valid png");
    let checked = verificar_arquivo_local(
        &valid_file.to_string_lossy(),
        &["{tmpdir}/claude".to_string()],
        tmp_local.path(),
        None,
    )
    .expect("valid local image");
    assert_eq!(checked.extensao, "png");
    assert_eq!(checked.nome_arquivo, "chart.png");

    let allowed = vec!["{tmpdir}".to_string()];
    assert_eq!(
        verificar_arquivo_local("", &allowed, tmp_local.path(), None)
            .expect_err("vazio")
            .codigo,
        CodigoErro::Forbidden
    );
    assert_eq!(
        verificar_arquivo_local(
            "https://example.com/a.png",
            &allowed,
            tmp_local.path(),
            None
        )
        .expect_err("url")
        .codigo,
        CodigoErro::Forbidden
    );
    assert_eq!(
        verificar_arquivo_local("relative/path/a.png", &allowed, tmp_local.path(), None)
            .expect_err("relativo")
            .codigo,
        CodigoErro::Forbidden
    );
    assert_eq!(
        verificar_arquivo_local(
            &tmp_local.path().join("script.exe").to_string_lossy(),
            &allowed,
            tmp_local.path(),
            None
        )
        .expect_err("exe")
        .codigo,
        CodigoErro::Forbidden
    );

    let outside_file = outside_dir.path().join("secret.png");
    fs::write(&outside_file, PNG_BYTES).expect("outside");
    assert_eq!(
        verificar_arquivo_local(
            &outside_file.to_string_lossy(),
            &["{tmpdir}/claude".to_string()],
            tmp_local.path(),
            None,
        )
        .expect_err("fora")
        .codigo,
        CodigoErro::Forbidden
    );

    let folder_png = allowed_dir.join("folder.png");
    fs::create_dir_all(&folder_png).expect("dir png");
    assert_eq!(
        verificar_arquivo_local(
            &folder_png.to_string_lossy(),
            &["{tmpdir}/claude".to_string()],
            tmp_local.path(),
            None,
        )
        .expect_err("diretorio")
        .codigo,
        CodigoErro::Forbidden
    );

    let huge_png = allowed_dir.join("huge.png");
    fs::write(&huge_png, vec![0u8; 5000]).expect("huge");
    assert_eq!(
        verificar_arquivo_local(
            &huge_png.to_string_lossy(),
            &["{tmpdir}/claude".to_string()],
            tmp_local.path(),
            Some(1000),
        )
        .expect_err("limite tamanho")
        .codigo,
        CodigoErro::Forbidden
    );
}

#[test]
fn espelho_template_com_imagem_e_nota() {
    let tmp_vault = tempdir().expect("vault");
    let tmp_local = tempdir().expect("local");
    fs::create_dir_all(tmp_local.path().join("claude")).expect("mkdir");
    let img = tmp_local.path().join("claude/foto.png");
    fs::write(&img, PNG_BYTES).expect("img");

    escrever_arquivo(
        tmp_vault.path(),
        ".obsidian/app.json",
        br#"{"attachmentFolderPath": "Anexos"}"#,
    );
    escrever_arquivo(
        tmp_vault.path(),
        "Templates/AI/com_imagem.md",
        b"---\ntemplate_id: com_imagem\ndescription: Com imagem\ntarget_path: Galeria/{{ titulo | slug }}.md\nfields:\n  titulo:\n    type: string\n    required: true\n  foto:\n    type: image\n    required: true\n---\n# {{ titulo }}\n{{ foto | obsidian_image: 400 }}\n",
    );

    let servico =
        servico_teste(tmp_vault.path(), ConfiguracaoMoldes::default()).com_tmpdir(tmp_local.path());
    let criada = servico
        .criar_nota(ArgsNota {
            template_id: "com_imagem".to_string(),
            data: Some(json!({
                "titulo": "Dia Um",
                "foto": img.to_string_lossy().into_owned()
            })),
            ..Default::default()
        })
        .expect("criar nota com imagem");

    assert_eq!(criada.attachments.len(), 1);
    assert_eq!(criada.attachments[0].path, "Anexos/foto.png");
    assert_eq!(criada.attachments[0].source, "local");
    assert_eq!(criada.attachments[0].bytes, PNG_BYTES.len());
    assert!(tmp_vault.path().join("Anexos/foto.png").is_file());
    let nota = fs::read_to_string(tmp_vault.path().join("Galeria/dia-um.md")).expect("nota");
    assert!(nota.contains("![[foto.png|400]]"));

    // Se o canal telegram renderizar no preview, também respeita Canal::Telegram
    let prev_ok = servico
        .preview(
            ArgsNota {
                template_id: "com_imagem".to_string(),
                data: Some(json!({ "titulo": "X", "foto": img.to_string_lossy().into_owned() })),
                ..Default::default()
            },
            None,
        )
        .expect("preview imagem");
    assert!(prev_ok.markdown.contains("![[foto.png|400]]"));
    // Ainda só existe 1 cópia de foto.png criada antes (preview não gravou outra)
    assert!(!tmp_vault.path().join("Anexos/foto 1.png").exists());
}
