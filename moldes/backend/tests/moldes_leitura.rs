use std::fs;
use std::path::Path;
use std::sync::Arc;

use ai_ecosystem_core::config::ConfigTemplates;
use ai_ecosystem_templates::analise::{
    analisar_campos, analisar_nota_de_molde, dividir_frontmatter, limpar_corpo,
    verificar_definicao, OpcoesVerificacaoDefinicao,
};
use ai_ecosystem_templates::carregador::{schema_do_molde, CarregadorDeMoldes, ConfiguracaoMoldes};
use ai_ecosystem_templates::dados::{
    montar_mensagem_de_dados_invalidos, para_caminho_markdown, validar_dados,
    verificar_caminho_do_cofre, OpcoesDeDados,
};
use ai_ecosystem_templates::motor::{Motor, OpcoesMotor};
use ai_ecosystem_templates::tipos::{
    CodigoErro, DefinicaoDeMolde, EspecDeCampo, NivelProblema, RegraDeColisao, TipoDeCampo,
};
use chrono::{Local, TimeZone};
use serde_json::json;
use tempfile::tempdir;

fn escrever_arquivo(raiz: &Path, relativo: &str, conteudo: &str) {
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

// ---------------------------------------------------------------------------
// Testes 9.1: Análise de frontmatter, campos e configuração
// ---------------------------------------------------------------------------

#[test]
fn moldes_analisa_frontmatter_e_campos() {
    let md = [
        "---",
        "template_id: sprint_review",
        "description: Sprint review summary",
        "target_path: Sprints/{{ sprint | slug }}.md",
        "collision_rule: overwrite",
        "fields:",
        "  sprint:",
        "    type: string",
        "    required: true",
        "    description: Sprint name",
        "  velocity: number",
        "  tasks:",
        "    type: table",
        "    columns: [Key, Status]",
        "---",
        "",
        "# Sprint {{ sprint }}",
        "Velocity: {{ velocity }}",
        "{{ tasks | markdown_table }}",
    ]
    .join("\n");

    let analisada = analisar_nota_de_molde("Templates/AI/sprint_review.md", &md);
    assert!(analisada.e_molde);
    assert!(analisada.problemas.is_empty(), "{:?}", analisada.problemas);
    assert_eq!(analisada.template_id.as_deref(), Some("sprint_review"));
    assert_eq!(
        analisada.definicao,
        Some(DefinicaoDeMolde {
            id: "sprint_review".to_string(),
            description: "Sprint review summary".to_string(),
            target_path: Some("Sprints/{{ sprint | slug }}.md".to_string()),
            collision_rule: Some(RegraDeColisao::Overwrite),
            fields: vec![
                EspecDeCampo {
                    name: "sprint".to_string(),
                    tipo: TipoDeCampo::String,
                    required: true,
                    description: Some("Sprint name".to_string()),
                    columns: None,
                    default: None,
                },
                EspecDeCampo {
                    name: "velocity".to_string(),
                    tipo: TipoDeCampo::Number,
                    required: false,
                    description: None,
                    columns: None,
                    default: None,
                },
                EspecDeCampo {
                    name: "tasks".to_string(),
                    tipo: TipoDeCampo::Table,
                    required: false,
                    description: None,
                    columns: Some(vec!["Key".to_string(), "Status".to_string()]),
                    default: None,
                },
            ],
            append_block: None,
            index_block: None,
            index_heading: None,
            body: "# Sprint {{ sprint }}\nVelocity: {{ velocity }}\n{{ tasks | markdown_table }}"
                .to_string(),
            source_path: "Templates/AI/sprint_review.md".to_string(),
        })
    );
}

#[test]
fn moldes_nota_sem_template_id_nao_e_molde() {
    let comum = analisar_nota_de_molde(
        "Templates/AI/README.md",
        "---\ntitle: Just a note\n---\nHello",
    );
    assert!(!comum.e_molde);
    assert!(comum.definicao.is_none());
    assert!(comum.problemas.is_empty());

    let sem_fm = analisar_nota_de_molde("Templates/AI/plain.md", "# Apenas markdown");
    assert!(!sem_fm.e_molde);
    assert!(sem_fm.definicao.is_none());
    assert!(sem_fm.problemas.is_empty());
}

#[test]
fn moldes_problema_de_id_invalido() {
    let tmp = tempdir().expect("tempdir");
    escrever_arquivo(
        tmp.path(),
        "Templates/AI/invalido.md",
        "---\ntemplate_id: 'invalid id with spaces!'\ndescription: Test\n---\nBody",
    );
    let carregador = CarregadorDeMoldes::novo(tmp.path(), ConfiguracaoMoldes::default());
    let lista = carregador.resultado_lista();
    assert!(lista.templates.is_empty());
    assert_eq!(lista.problems.len(), 1);
    assert_eq!(lista.problems[0].level, NivelProblema::Error);
    assert_eq!(lista.problems[0].note, "Templates/AI/invalido.md");
    assert!(lista.problems[0]
        .message
        .contains("template_id \"invalid id with spaces!\" is not valid"));
}

#[test]
fn moldes_yaml_invalido_so_reporta_se_cita_template_id() {
    let sem_id = analisar_nota_de_molde(
        "Templates/AI/yaml_quebrado_comum.md",
        "---\ntitle: [unclosed\n---\nCorpo",
    );
    assert!(!sem_id.e_molde);
    assert!(sem_id.definicao.is_none());
    assert!(sem_id.problemas.is_empty());

    let com_id = analisar_nota_de_molde(
        "Templates/AI/yaml_quebrado_molde.md",
        "---\ntemplate_id: meu_molde\nfields: [unclosed\n---\nCorpo",
    );
    assert!(com_id.e_molde);
    assert!(com_id.definicao.is_none());
    assert_eq!(com_id.problemas.len(), 1);
    assert_eq!(com_id.problemas[0].level, NivelProblema::Error);
    assert!(com_id.problemas[0]
        .message
        .starts_with("The frontmatter is not valid YAML: "));
}

#[test]
fn configuracao_moldes_le_data_json_do_plugin() {
    let tmp = tempdir().expect("tempdir");
    escrever_arquivo(
        tmp.path(),
        ".obsidian/plugins/ai-templates/data.json",
        r#"{
          "templatesFolder": "Moldes\\Personalizados/",
          "defaultCollisionRule": "error",
          "allowedImageFolders": [" {tmpdir} ", "C:/imgs", "{tmpdir}"],
          "base64LimitMb": 999,
          "classicMarkdownLinks": true
        }"#,
    );

    let cfg = ConfiguracaoMoldes::carregar(tmp.path(), &ConfigTemplates::default());
    assert_eq!(cfg.pasta_dos_moldes, "Moldes/Personalizados");
    assert_eq!(cfg.regra_de_colisao_padrao, RegraDeColisao::Error);
    assert_eq!(
        cfg.pastas_de_imagem_permitidas,
        vec!["{tmpdir}".to_string(), "C:/imgs".to_string()]
    );
    assert_eq!(cfg.limite_base64_mb, 50.0);
    assert!(cfg.links_markdown_classicos);

    // JSON corrompido ou campos inválidos caem nos padrões sem erro.
    escrever_arquivo(
        tmp.path(),
        ".obsidian/plugins/ai-templates/data.json",
        "{ inválido",
    );
    let fallback = ConfiguracaoMoldes::carregar(tmp.path(), &ConfigTemplates::default());
    assert_eq!(fallback, ConfiguracaoMoldes::default());
}

#[test]
fn configuracao_moldes_sobrepoe_com_config_do_app() {
    let tmp = tempdir().expect("tempdir");
    escrever_arquivo(
        tmp.path(),
        ".obsidian/plugins/ai-templates/data.json",
        r#"{
          "templatesFolder": "Templates/Plugin",
          "defaultCollisionRule": "overwrite",
          "allowedImageFolders": ["{tmpdir}"],
          "base64LimitMb": 1.5,
          "classicMarkdownLinks": false
        }"#,
    );

    let app_cfg = ConfigTemplates {
        pasta_dos_moldes: Some("Moldes/App".to_string()),
        regra_de_colisao: Some("error".to_string()),
        pastas_de_imagem: Some(vec!["  {tmpdir}/app  ".to_string(), String::new()]),
        limite_base64_mb: Some(12.345),
        links_markdown_classicos: Some(true),
        formato_data_padrao: None,
        idioma_datas: None,
        ler_dados_do_plugin: true,
    };

    let cfg = ConfiguracaoMoldes::carregar(tmp.path(), &app_cfg);
    assert_eq!(cfg.pasta_dos_moldes, "Moldes/App");
    assert_eq!(cfg.regra_de_colisao_padrao, RegraDeColisao::Error);
    assert_eq!(
        cfg.pastas_de_imagem_permitidas,
        vec!["{tmpdir}/app".to_string()]
    );
    assert_eq!(cfg.limite_base64_mb, 12.35);
    assert!(cfg.links_markdown_classicos);
}

#[test]
fn espelho_parse_fields_e_parse_template_note() {
    let md_bom = "\u{FEFF}---  \r\ntemplate_id: com_bom\r\ndescription: Com BOM\r\nappend_block: \"Linha extra  \"\r\nindex_block: \"- [[{{ titulo }}]]\"\r\nindex_heading: \"  ## Índice  \"\r\n---  \r\n  \r\n  Corpo\r\n";
    let dividida = dividir_frontmatter(md_bom);
    assert!(dividida.yaml.is_some());
    assert_eq!(limpar_corpo(&dividida.corpo), "  Corpo\n");
    let analisada = analisar_nota_de_molde("Templates/AI/bom.md", md_bom);
    let def = analisada.definicao.expect("definição válida");
    assert_eq!(def.append_block.as_deref(), Some("Linha extra"));
    assert_eq!(def.index_heading.as_deref(), Some("## Índice"));

    let raw_bad_fields = json!({
        "123bad": { "type": "string" },
        "good_name": { "type": "unknown_type" },
        "non_table_cols": { "type": "string", "columns": ["A"] }
    });
    let parsed_bad = analisar_campos(Some(&raw_bad_fields));
    assert_eq!(parsed_bad.errors().len(), 3);

    let par_incompleto = analisar_nota_de_molde(
        "Templates/AI/par.md",
        "---\ntemplate_id: par\ndescription: Par\nindex_block: '- item'\n---\nOk",
    );
    assert!(par_incompleto.definicao.is_none());
    assert!(par_incompleto.problemas.iter().any(|p| p
        .message
        .contains("index_block and index_heading go together")));
}

trait ExtCampos {
    fn errors(&self) -> &[String];
}

impl ExtCampos for ai_ecosystem_templates::analise::CamposAnalisados {
    fn errors(&self) -> &[String] {
        &self.erros
    }
}

#[test]
fn espelho_check_definition() {
    let motor = Motor::novo(OpcoesMotor::default());
    let def = DefinicaoDeMolde {
        id: "test_tpl".to_string(),
        description: "Test".to_string(),
        target_path: Some("Logs/{{ today }}-{{ undeclared_path | slug }}.md".to_string()),
        collision_rule: None,
        fields: vec![
            EspecDeCampo {
                name: "declared_used".to_string(),
                tipo: TipoDeCampo::String,
                required: true,
                description: None,
                columns: None,
                default: None,
            },
            EspecDeCampo {
                name: "declared_unused".to_string(),
                tipo: TipoDeCampo::String,
                required: false,
                description: None,
                columns: None,
                default: None,
            },
        ],
        append_block: None,
        index_block: None,
        index_heading: None,
        body: "# {{ declared_used }}\n{{ undeclared_body }}\n{{ now_iso }}".to_string(),
        source_path: "Templates/AI/test_tpl.md".to_string(),
    };

    let loose = verificar_definicao(
        &def,
        &motor,
        OpcoesVerificacaoDefinicao {
            exigir_declaradas: false,
            pasta_de_config: ".obsidian",
        },
    );
    assert!(loose.erros.is_empty(), "{:?}", loose.erros);
    assert!(loose
        .avisos
        .iter()
        .any(|w| w.contains("\"undeclared_body\"")));
    assert!(loose
        .avisos
        .iter()
        .any(|w| w.contains("\"undeclared_path\"")));
    assert!(loose
        .avisos
        .iter()
        .any(|w| w.contains("\"declared_unused\"")));

    let strict = verificar_definicao(
        &def,
        &motor,
        OpcoesVerificacaoDefinicao {
            exigir_declaradas: true,
            pasta_de_config: ".obsidian",
        },
    );
    assert!(strict
        .erros
        .iter()
        .any(|e| e.contains("\"undeclared_body\"")));
    assert!(strict
        .erros
        .iter()
        .any(|e| e.contains("\"undeclared_path\"")));
}

// ---------------------------------------------------------------------------
// Testes 9.2: Carregador, lista, busca e schema
// ---------------------------------------------------------------------------

#[test]
fn moldes_lista_e_ordem() {
    let tmp = tempdir().expect("tempdir");
    escrever_arquivo(
        tmp.path(),
        "Templates/AI/zeta.md",
        "---\ntemplate_id: z_tpl\ndescription: Segundo\nfields:\n  x: string\n---\n{{ x }}",
    );
    escrever_arquivo(
        tmp.path(),
        "Templates/AI/Sub/alpha.md",
        "---\ntemplate_id: a_tpl\ndescription: Primeiro por caminho\nfields:\n  x: string\n---\n{{ x }}",
    );
    escrever_arquivo(
        tmp.path(),
        "Templates/AI/.oculta/ignorado.md",
        "---\ntemplate_id: hidden_tpl\ndescription: Ignorado\n---\nOi",
    );
    escrever_arquivo(
        tmp.path(),
        "Templates/AI/notas.txt",
        "---\ntemplate_id: nao_md\ndescription: Ignorado\n---\nOi",
    );

    let carregador = CarregadorDeMoldes::novo(tmp.path(), ConfiguracaoMoldes::default());
    let lista = carregador.listar();
    assert_eq!(lista.len(), 2);
    // Ordem lexicográfica por caminho: Sub/alpha.md vem antes de zeta.md.
    assert_eq!(lista[0].id, "a_tpl");
    assert_eq!(lista[0].description, "Primeiro por caminho");
    assert_eq!(lista[1].id, "z_tpl");
    assert_eq!(lista[1].description, "Segundo");
}

#[test]
fn moldes_schema_com_exemplo() {
    let def = DefinicaoDeMolde {
        id: "relatorio_sprint".to_string(),
        description: "Relatório de Sprint com tabela".to_string(),
        target_path: Some("Relatorios/{{ today }}-{{ titulo | slug }}".to_string()),
        collision_rule: None,
        fields: vec![
            EspecDeCampo {
                name: "titulo".to_string(),
                tipo: TipoDeCampo::String,
                required: true,
                description: Some("Título da sprint".to_string()),
                columns: None,
                default: None,
            },
            EspecDeCampo {
                name: "itens".to_string(),
                tipo: TipoDeCampo::Table,
                required: true,
                description: None,
                columns: Some(vec!["Ticket".to_string(), "Status".to_string()]),
                default: None,
            },
            EspecDeCampo {
                name: "nota_extra".to_string(),
                tipo: TipoDeCampo::String,
                required: false,
                description: None,
                columns: None,
                default: Some(json!("Sem observações")),
            },
        ],
        append_block: None,
        index_block: None,
        index_heading: None,
        body: "# {{ titulo }}".to_string(),
        source_path: "Templates/AI/relatorio_sprint.md".to_string(),
    };

    let schema = schema_do_molde(&def, RegraDeColisao::Incremental);
    assert_eq!(schema.id, "relatorio_sprint");
    assert_eq!(schema.collision_rule, RegraDeColisao::Incremental);
    assert_eq!(
        schema.target_path.as_deref(),
        Some("Relatorios/{{ today }}-{{ titulo | slug }}")
    );
    assert_eq!(
        schema.example.get("titulo"),
        Some(&json!("<Título da sprint>"))
    );
    assert_eq!(
        schema.example.get("itens"),
        Some(&json!({ "headers": ["Ticket", "Status"], "rows": [["...", "..."]] }))
    );
    assert_eq!(
        schema.example.get("nota_extra"),
        Some(&json!("Sem observações"))
    );
    assert!(schema
        .notes
        .iter()
        .any(|n| n.starts_with("table: send { \"headers\":")));
    assert!(schema
        .notes
        .iter()
        .any(|n| n.starts_with("target_path comes from the template;")));

    let serializado = serde_json::to_value(&schema).expect("serializar schema");
    assert_eq!(serializado["collisionRule"], json!("incremental"));
    assert_eq!(
        serializado["targetPath"],
        json!("Relatorios/{{ today }}-{{ titulo | slug }}")
    );
}

#[test]
fn moldes_exigir_inexistente_erro_do_plugin() {
    let tmp = tempdir().expect("tempdir");
    let carregador_vazio = CarregadorDeMoldes::novo(tmp.path(), ConfiguracaoMoldes::default());
    let err_vazio = carregador_vazio
        .exigir("missing")
        .expect_err("molde inexistente deve falhar");
    assert_eq!(err_vazio.codigo, CodigoErro::NotFound);
    assert_eq!(err_vazio.codigo.status_http(), 404);
    assert_eq!(
        err_vazio.mensagem,
        "Template \"missing\" was not found. There are no templates yet."
    );

    escrever_arquivo(
        tmp.path(),
        "Templates/AI/a.md",
        "---\ntemplate_id: ata_reuniao\ndescription: Ata\nfields:\n  x: string\n---\n{{ x }}",
    );
    escrever_arquivo(
        tmp.path(),
        "Templates/AI/b.md",
        "---\ntemplate_id: resumo_ticket\ndescription: Resumo\nfields:\n  x: string\n---\n{{ x }}",
    );
    let err_lista = carregador_vazio
        .exigir("  missing  ")
        .expect_err("molde inexistente deve listar disponíveis");
    assert_eq!(
        err_lista.mensagem,
        "Template \"missing\" was not found. Available templates: ata_reuniao, resumo_ticket."
    );
}

#[test]
fn espelho_template_loader_duplicado_e_sem_cache() {
    let tmp = tempdir().expect("tempdir");
    escrever_arquivo(
        tmp.path(),
        "Templates/AI/a.md",
        "---\ntemplate_id: dup_id\ndescription: First\nfields:\n  x: string\n---\n{{ x }}",
    );
    escrever_arquivo(
        tmp.path(),
        "Templates/AI/b.md",
        "---\ntemplate_id: dup_id\ndescription: Second\nfields:\n  x: string\n---\n{{ x }}",
    );

    let carregador = CarregadorDeMoldes::novo(tmp.path(), ConfiguracaoMoldes::default());
    let primeira = carregador.carregar();
    assert_eq!(primeira.moldes.len(), 1);
    assert_eq!(primeira.moldes[0].description, "First");
    assert!(primeira
        .problemas
        .iter()
        .any(|p| p.message.contains("already used by \"Templates/AI/a.md\"")));

    // Sem cache: ao gravar c.md no disco, a chamada seguinte já enxerga o novo molde.
    escrever_arquivo(
        tmp.path(),
        "Templates/AI/c.md",
        "---\ntemplate_id: third_id\ndescription: Third\nfields:\n  x: string\n---\n{{ x }}",
    );
    assert_eq!(carregador.listar().len(), 2);
}

// ---------------------------------------------------------------------------
// Testes 9.3: Validação de dados e proteção de caminhos
// ---------------------------------------------------------------------------

#[test]
fn dados_erro_lista_campos_e_exemplo() {
    let campos = vec![
        EspecDeCampo {
            name: "titulo".to_string(),
            tipo: TipoDeCampo::String,
            required: true,
            description: Some("Título da nota".to_string()),
            columns: None,
            default: None,
        },
        EspecDeCampo {
            name: "ativo".to_string(),
            tipo: TipoDeCampo::Boolean,
            required: true,
            description: None,
            columns: None,
            default: None,
        },
    ];

    let res = validar_dados(
        &campos,
        &json!({ "ativo": "sim" }),
        OpcoesDeDados::default(),
    );
    assert_eq!(res.erros.len(), 2);
    let msg = montar_mensagem_de_dados_invalidos("meu_molde", &res.erros);
    assert_eq!(
        msg,
        "The data does not match the template \"meu_molde\". Fix and try again:\n\
         - Field \"titulo\" (string) is required: Título da nota\n\
         - Field \"ativo\" (boolean): must be true or false, got \"sim\".\n\
         Call get_template_schema for the fields and an example."
    );
}

#[test]
fn dados_aplica_padroes_e_converte_numero_em_texto() {
    let campos = vec![
        EspecDeCampo {
            name: "nota_extra".to_string(),
            tipo: TipoDeCampo::String,
            required: false,
            description: None,
            columns: None,
            default: Some(json!("Sem observações")),
        },
        EspecDeCampo {
            name: "sprint".to_string(),
            tipo: TipoDeCampo::Number,
            required: true,
            description: None,
            columns: None,
            default: None,
        },
        EspecDeCampo {
            name: "codigo".to_string(),
            tipo: TipoDeCampo::String,
            required: true,
            description: None,
            columns: None,
            default: None,
        },
        EspecDeCampo {
            name: "publicado".to_string(),
            tipo: TipoDeCampo::Boolean,
            required: true,
            description: None,
            columns: None,
            default: None,
        },
        EspecDeCampo {
            name: "tags".to_string(),
            tipo: TipoDeCampo::List,
            required: false,
            description: None,
            columns: None,
            default: None,
        },
    ];

    let res = validar_dados(
        &campos,
        &json!({
            "sprint": "42",
            "codigo": 123,
            "publicado": "true",
            "tags": "unica",
            "__proto__": "ignorado",
            "extra": 99
        }),
        OpcoesDeDados {
            agora: Arc::new(data_fixa),
            verificar_imagem: None,
        },
    );

    assert!(res.erros.is_empty(), "{:?}", res.erros);
    assert_eq!(res.dados.get("nota_extra"), Some(&json!("Sem observações")));
    assert_eq!(res.dados.get("sprint"), Some(&json!(42)));
    assert_eq!(res.dados.get("codigo"), Some(&json!("123")));
    assert_eq!(res.dados.get("publicado"), Some(&json!(true)));
    assert_eq!(res.dados.get("tags"), Some(&json!(["unica"])));
    assert_eq!(res.dados.get("extra"), Some(&json!(99)));
    assert!(!res.dados.contains_key("__proto__"));
    assert_eq!(
        res.avisos,
        vec![
            "Field \"__proto__\" was ignored.".to_string(),
            "Field \"extra\" is not declared in the template; it was passed as is.".to_string(),
        ]
    );
}

#[test]
fn dados_tabela_como_lista_de_objetos() {
    let campos = vec![EspecDeCampo {
        name: "itens".to_string(),
        tipo: TipoDeCampo::Table,
        required: true,
        description: None,
        columns: Some(vec!["Ticket".to_string(), "Status".to_string()]),
        default: None,
    }];

    let res = validar_dados(
        &campos,
        &json!({
            "itens": [
                { "Ticket": "ATL-10", "Status": "Concluído" },
                { "Ticket": "ATL-11", "Status": "Em Progresso" }
            ]
        }),
        OpcoesDeDados::default(),
    );

    assert!(res.erros.is_empty(), "{:?}", res.erros);
    assert!(res.avisos.is_empty(), "{:?}", res.avisos);
    assert_eq!(
        res.dados.get("itens"),
        Some(&json!({
            "headers": ["Ticket", "Status"],
            "rows": [
                ["ATL-10", "Concluído"],
                ["ATL-11", "Em Progresso"]
            ]
        }))
    );

    // Coluna declarada faltante gera aviso quando vinda no formato matriz sem essa coluna.
    let res_faltando = validar_dados(
        &campos,
        &json!({
            "itens": { "headers": ["Ticket"], "rows": [["ATL-10"]] }
        }),
        OpcoesDeDados::default(),
    );
    assert!(res_faltando.erros.is_empty());
    assert_eq!(
        res_faltando.avisos,
        vec![
            "Field \"itens\": the table has the columns [Ticket] but the template declares [Ticket, Status] (missing: Status)."
        ]
    );
}

#[test]
fn espelho_validate_data_tipos_e_objetos() {
    let campos = vec![
        EspecDeCampo {
            name: "data".to_string(),
            tipo: TipoDeCampo::Date,
            required: true,
            description: None,
            columns: None,
            default: None,
        },
        EspecDeCampo {
            name: "meta".to_string(),
            tipo: TipoDeCampo::Object,
            required: false,
            description: None,
            columns: None,
            default: None,
        },
    ];

    let nao_obj = validar_dados(&campos, &json!(["lista"]), OpcoesDeDados::default());
    assert_eq!(
        nao_obj.erros,
        vec!["\"data\" must be a JSON object with the template fields, got a list."]
    );

    let ok = validar_dados(
        &campos,
        &json!({ "data": "2026-10-19", "meta": { "origem": "jira" } }),
        OpcoesDeDados::default(),
    );
    assert!(ok.erros.is_empty(), "{:?}", ok.erros);
    assert_eq!(ok.dados.get("data"), Some(&json!("2026-10-19")));
    assert_eq!(ok.dados.get("meta"), Some(&json!({ "origem": "jira" })));

    let invalido = validar_dados(
        &campos,
        &json!({ "data": "nao-e-data", "meta": [1, 2] }),
        OpcoesDeDados::default(),
    );
    assert_eq!(
        invalido.erros,
        vec![
            "Field \"data\" (date): cannot read \"nao-e-data\" as a date.",
            "Field \"meta\" (object): must be an object, got a list."
        ]
    );

    let opcoes_img = OpcoesDeDados {
        verificar_imagem: Some(Arc::new(|v| {
            if v.as_str() == Some("fora.png") {
                Some("image path is outside allowed folders".to_string())
            } else {
                None
            }
        })),
        ..Default::default()
    };
    let campos_img = vec![EspecDeCampo {
        name: "foto".to_string(),
        tipo: TipoDeCampo::Image,
        required: true,
        description: None,
        columns: None,
        default: None,
    }];
    let img_err = validar_dados(&campos_img, &json!({ "foto": "fora.png" }), opcoes_img);
    assert_eq!(
        img_err.erros,
        vec!["Field \"foto\" (image): image path is outside allowed folders."]
    );
}

#[test]
fn caminhos_recusa_fuga_do_cofre() {
    for caso in [
        "../fora.md",
        "Notas/../../fora.md",
        "/foo/bar.md",
        r"C:\foo\bar.md",
        "d:/foo/bar.md",
        r"\\server\share\file.md",
        "//server/share/file.md",
        "~/Notes/file.md",
        ".obsidian",
        ".obsidian/plugins/ai-templates/data.json",
        ".OBSIDIAN/workspace.json",
    ] {
        let err = verificar_caminho_do_cofre(caso, ".obsidian", "target_path")
            .expect_err("caminho deve ser recusado");
        assert_eq!(err.codigo, CodigoErro::Forbidden);
    }
}

#[test]
fn caminhos_normaliza_barras() {
    assert_eq!(
        verificar_caminho_do_cofre("Notes/Daily/2026-10-19.md", ".obsidian", "target_path")
            .expect("válido"),
        "Notes/Daily/2026-10-19.md"
    );
    assert_eq!(
        verificar_caminho_do_cofre(r"  Notes\Sub\\Item.md  ", ".obsidian", "target_path")
            .expect("válido"),
        "Notes/Sub/Item.md"
    );
    assert_eq!(
        verificar_caminho_do_cofre("./Folder/./Note.md", ".obsidian", "target_path")
            .expect("válido"),
        "Folder/Note.md"
    );
}

#[test]
fn espelho_path_guard_check_vault_path_e_to_markdown_path() {
    for vazio in [
        "",
        "   ",
        "   .   ",
        "Notes/bad\nname.md",
        "Notes/bad\tname.md",
    ] {
        assert_eq!(
            verificar_caminho_do_cofre(vazio, ".obsidian", "target_path")
                .expect_err("vazio ou controle deve falhar")
                .codigo,
            CodigoErro::Forbidden
        );
    }

    for proibido in [":", "*", "?", "\"", "<", ">", "|"] {
        let caminho = format!("Notes/bad{proibido}name.md");
        let err = verificar_caminho_do_cofre(&caminho, ".obsidian", "target_path")
            .expect_err("caractere proibido deve falhar");
        assert!(err.mensagem.contains("cannot contain"));
    }

    for reservado in [
        "Notes/trailing./file.md",
        "Notes/trailing /file.md",
        "CON",
        "Notes/NUL.md",
        "Notes/aux.txt",
        "Notes/COM1.md",
        "Notes/LPT9.md",
    ] {
        assert_eq!(
            verificar_caminho_do_cofre(reservado, ".obsidian", "target_path")
                .expect_err("nome reservado ou sufixo inválido")
                .codigo,
            CodigoErro::Forbidden
        );
    }

    let err_custom =
        verificar_caminho_do_cofre(".Custom-Config/app.json", ".custom-config", "target_path")
            .expect_err("configDir customizado deve ser bloqueado");
    assert_eq!(err_custom.codigo, CodigoErro::Forbidden);
    assert_eq!(
        verificar_caminho_do_cofre(
            ".obsidian/allowed-when-custom.md",
            ".custom-config",
            "target_path"
        )
        .expect("configDir customizado permite .obsidian"),
        ".obsidian/allowed-when-custom.md"
    );

    assert_eq!(para_caminho_markdown("Notes/Test"), "Notes/Test.md");
    assert_eq!(para_caminho_markdown("Notes/Test.md"), "Notes/Test.md");
    assert_eq!(para_caminho_markdown("Notes/Test.MD"), "Notes/Test.MD");
}

#[test]
fn espelho_yaml_default_null_e_objetos() {
    let md = [
        "---",
        "template_id: teste_defaults",
        "description: Defaults variados",
        "fields:",
        "  a: string",
        "  b:",
        "    type: number",
        "    default: 7",
        "  c:",
        "    type: object",
        "---",
        "{{ a }} {{ b }} {{ c }}",
    ]
    .join("\n");

    let analisada = analisar_nota_de_molde("Templates/AI/teste.md", md.as_str());
    let def = analisada.definicao.expect("definição válida");
    let schema = schema_do_molde(&def, RegraDeColisao::Incremental);
    assert_eq!(schema.example.get("a"), Some(&json!("<a>")));
    assert_eq!(schema.example.get("b"), Some(&json!(7)));
    assert_eq!(schema.example.get("c"), Some(&json!({})));
}
