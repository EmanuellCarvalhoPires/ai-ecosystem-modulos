use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_ecosystem_templates::filtros::{formatar_valor_data, FORMATO_DATA_PADRAO};
use ai_ecosystem_templates::motor::{
    Canal, ErroMolde, Motor, OpcoesMotor, ResultadoValidacao, TipoErroMolde, BUILTIN_VARIABLES,
};
use ai_ecosystem_templates::tabela::{
    celula_para_texto, criar_json_html_seguro, criar_json_imagem, escapar_celula,
    escapar_html_telegram, formatar_tabela_markdown, formatar_tabela_telegram, largura_exibicao,
    normalizar_tabela, preencher_largura, renderizar_tabela_markdown, renderizar_tabela_telegram,
    MatrizTabela, OpcoesTabela,
};
use chrono::{DateTime, Local, SecondsFormat, TimeZone};
use serde_json::{json, Map, Value as Json};

fn relogio_fixo_utc() -> DateTime<Local> {
    DateTime::parse_from_rfc3339("2026-10-19T15:30:45.000Z")
        .expect("RFC3339 válido")
        .with_timezone(&Local)
}

fn relogio_local(ano: i32, mes: u32, dia: u32, h: u32, m: u32, s: u32) -> DateTime<Local> {
    Local
        .with_ymd_and_hms(ano, mes, dia, h, m, s)
        .single()
        .expect("horário local válido")
}

fn motor_padrao() -> Motor {
    Motor::novo(OpcoesMotor {
        agora: Arc::new(relogio_fixo_utc),
        ..Default::default()
    })
}

fn mapa(v: Json) -> Map<String, Json> {
    v.as_object().cloned().expect("objeto JSON esperado")
}

// ---------------------------------------------------------------------------
// Testes nomeados obrigatórios da Etapa 8
// ---------------------------------------------------------------------------

#[test]
fn motor_renderiza_e_nao_escapa_no_obsidian() {
    let motor = motor_padrao();
    let saida = motor
        .renderizar(
            "# {{ titulo }}",
            &mapa(json!({ "titulo": "Olá & <mundo> \"aspas\" 'simples'" })),
            Canal::Obsidian,
        )
        .expect("renderização deve suceder");
    assert_eq!(saida, "# Olá & <mundo> \"aspas\" 'simples'");
    assert!(!saida.contains("&amp;"));
    assert!(!saida.contains("&lt;"));
}

#[test]
fn motor_filtro_desconhecido_e_erro_de_sintaxe() {
    let motor = motor_padrao();
    let res = motor.validar("Linha 1\n{{ titulo | filtro_inexistente }}");
    match res {
        ResultadoValidacao::Erro(err) => {
            assert_eq!(err.tipo, TipoErroMolde::Sintaxe);
            assert_eq!(err.linha, Some(2));
            assert!(err.coluna.is_some());
            assert!(
                err.mensagem.contains("line 2, column "),
                "mensagem inesperada: {}",
                err.mensagem
            );
        }
        ResultadoValidacao::Ok { variaveis } => {
            panic!("esperava erro de sintaxe, obteve Ok({variaveis:?})")
        }
    }
}

#[test]
fn motor_variavel_ausente_vira_vazio() {
    let motor = motor_padrao();
    let saida = motor
        .renderizar(
            "Antes [{{ ausente }}] e [{{ obj.campo }}] Depois",
            &mapa(json!({ "obj": {} })),
            Canal::Obsidian,
        )
        .expect("variável ausente não deve falhar");
    assert_eq!(saida, "Antes [] e [] Depois");
}

#[test]
fn motor_limite_de_parse() {
    let motor = motor_padrao();
    let grande = "a".repeat(200_001);
    match motor.validar(&grande) {
        ResultadoValidacao::Erro(err) => {
            assert_eq!(err.tipo, TipoErroMolde::Limite);
            assert!(err
                .mensagem
                .starts_with("The template used too many resources and was stopped: "));
        }
        ResultadoValidacao::Ok { .. } => panic!("esperava erro de limite de parse"),
    }
}

#[test]
fn motor_tag_now_usa_o_relogio() {
    let fixo = relogio_local(2026, 11, 15, 9, 4, 3);
    let motor = Motor::novo(OpcoesMotor {
        agora: Arc::new(move || fixo),
        ..Default::default()
    });
    let saida = motor
        .renderizar(
            "Data: {% now \"YYYY-MM-DD\" %} / {% now 'DD/MM/YYYY HH:mm:ss' %}",
            &Map::new(),
            Canal::Obsidian,
        )
        .expect("tag now deve renderizar");
    assert_eq!(saida, "Data: 2026-11-15 / 15/11/2026 09:04:03");
}

#[test]
fn motor_canal_telegram_escapa_e_preserva_tabela() {
    let motor = motor_padrao();
    let saida = motor
        .renderizar(
            "{{ x }}\n{{ itens | markdown_table }}",
            &mapa(json!({
                "x": "a & b < c > d",
                "itens": {
                    "headers": ["Col & 1"],
                    "rows": [["v < 1"]]
                }
            })),
            Canal::Telegram,
        )
        .expect("canal telegram deve renderizar");

    assert!(saida.contains("a &amp; b &lt; c &gt; d"));
    assert!(saida.contains("<pre>Col &amp; 1\n-------\nv &lt; 1</pre>"));
}

#[test]
fn motor_valida_lista_variaveis() {
    let motor = motor_padrao();
    assert_eq!(BUILTIN_VARIABLES, ["today", "now_iso"]);
    let fonte = "{% assign x = 1 %}{% for item in itens %}{{ item.nome }} {{ extra }}{% endfor %}{{ x }}{{ titulo }}";
    match motor.validar(fonte) {
        ResultadoValidacao::Ok { variaveis } => {
            assert_eq!(variaveis, vec!["itens", "extra", "titulo"]);
        }
        ResultadoValidacao::Erro(err) => panic!("não esperava erro: {err}"),
    }
}

#[test]
fn motor_render_com_tempo_estourado_vira_limite() {
    let motor = Motor::novo(OpcoesMotor {
        limite_render: Duration::from_millis(25),
        ..Default::default()
    });
    let err = motor
        .renderizar(
            "{% for i in (1..100000) %}{% for j in (1..1000) %}{{ i }}{% endfor %}{% endfor %}",
            &Map::new(),
            Canal::Obsidian,
        )
        .expect_err("laço enorme deve estourar limite de renderização");
    assert_eq!(err.tipo, TipoErroMolde::Limite);
    assert!(err
        .mensagem
        .starts_with("The template used too many resources and was stopped: "));
}

#[test]
fn filtros_slug_safe_filename_md_escape_wikilink_bullet_list() {
    let motor = motor_padrao();
    assert_eq!(
        motor
            .renderizar(
                "{{ t | slug }}",
                &mapa(json!({ "t": "Ação & Reação: Teste 01!" })),
                Canal::Obsidian,
            )
            .unwrap(),
        "acao-reacao-teste-01"
    );
    assert_eq!(
        motor
            .renderizar(
                "{{ t | safe_filename }}",
                &mapa(json!({ "t": " ..Relatório: \"Q1/Q2\"*?<>|#[].. " })),
                Canal::Obsidian,
            )
            .unwrap(),
        "Relatório Q1 Q2"
    );
    assert_eq!(
        motor
            .renderizar(
                "{{ t | md_escape }}",
                &mapa(json!({ "t": "*bold* [link](x) | #tag" })),
                Canal::Obsidian,
            )
            .unwrap(),
        "\\*bold\\* \\[link\\]\\(x\\) \\| \\#tag"
    );
    assert_eq!(
        motor
            .renderizar(
                "{{ t | wikilink }}",
                &mapa(json!({ "t": "[[MOC - Projetos|Alias]]" })),
                Canal::Obsidian,
            )
            .unwrap(),
        "[[MOC - ProjetosAlias]]"
    );
    assert_eq!(
        motor
            .renderizar(
                "{{ t | bullet_list }}",
                &mapa(json!({ "t": ["A", "B\nC", 3] })),
                Canal::Obsidian,
            )
            .unwrap(),
        "- A\n- B C\n- 3"
    );
}

#[test]
fn filtro_date_fmt() {
    let fixo = relogio_local(2026, 10, 19, 14, 5, 9);
    let motor = Motor::novo(OpcoesMotor {
        agora: Arc::new(move || fixo),
        ..Default::default()
    });
    let dt_iso = relogio_local(2026, 1, 5, 8, 0, 0)
        .to_utc()
        .to_rfc3339_opts(SecondsFormat::Millis, true);

    let out = motor
        .renderizar(
            "{{ 'now' | date_fmt: 'DD/MM/YYYY HH:mm:ss' }}|{{ dt | date_fmt: 'YYYY/MM/DD' }}|{{ 'now' | date_fmt }}",
            &mapa(json!({ "dt": dt_iso })),
            Canal::Obsidian,
        )
        .unwrap();
    assert_eq!(out, "19/10/2026 14:05:09|2026/01/05|2026-10-19");

    assert_eq!(
        formatar_valor_data(
            &json!("19/10/2026"),
            FORMATO_DATA_PADRAO,
            fixo,
            Some("DD/MM/YYYY")
        )
        .unwrap(),
        "2026-10-19"
    );
}

#[test]
fn tabela_markdown_alinha_e_escapa() {
    let motor = motor_padrao();
    let out = motor
        .renderizar(
            "{{ t | markdown_table }}",
            &mapa(json!({
                "t": {
                    "headers": ["ID", "Descrição"],
                    "rows": [["1", "a | b\nc"]]
                }
            })),
            Canal::Obsidian,
        )
        .unwrap();
    assert_eq!(
        out,
        "| ID  | Descrição   |\n| :-- | :---------- |\n| 1   | a \\| b<br>c |"
    );
}

#[test]
fn tabela_telegram_bloco_monoespacado() {
    let out = formatar_tabela_telegram(
        &json!({
            "headers": ["Tag", "Expr"],
            "rows": [["<b>", "x < 1 & y > 0\nfim"]]
        }),
        &OpcoesTabela::default(),
    )
    .unwrap();
    assert_eq!(
        out,
        "<pre>Tag | Expr\n--- | -----------------\n&lt;b&gt; | x &lt; 1 &amp; y &gt; 0 fim</pre>"
    );
}

// ---------------------------------------------------------------------------
// Espelhos de `tests/engine/template-engine.test.ts`
// ---------------------------------------------------------------------------

#[test]
fn espelho_renderiza_no_canal_obsidian_sem_escapar_html() {
    let motor = motor_padrao();
    let out = motor
        .renderizar(
            "Title: {{ title }} | Raw: {{ expr }}",
            &mapa(json!({
                "title": "Tom & Jerry \"Quote\" 'Single'",
                "expr": "a < b && c > d"
            })),
            Canal::Obsidian,
        )
        .unwrap();
    assert_eq!(
        out,
        "Title: Tom & Jerry \"Quote\" 'Single' | Raw: a < b && c > d"
    );
    assert!(!out.contains("&amp;"));
    assert!(!out.contains("&lt;"));
}

#[test]
fn espelho_escapa_html_no_canal_telegram_e_preserva_safe_html() {
    let motor = motor_padrao();
    let out = motor
        .renderizar(
            "<b>{{ title }}</b>\n{{ items | markdown_table }}\n{{ safe }}",
            &mapa(json!({
                "title": "Alert <script> & Co",
                "items": {
                    "headers": ["Col <1>", "Val & 2"],
                    "rows": [["a < b", "c > d"]]
                },
                "safe": criar_json_html_seguro("<i>already safe</i>")
            })),
            Canal::Telegram,
        )
        .unwrap();
    assert!(out.contains("<b>Alert &lt;script&gt; &amp; Co</b>"));
    assert!(out.contains(
        "<pre>Col &lt;1&gt; | Val &amp; 2\n------- | -------\na &lt; b   | c &gt; d</pre>"
    ));
    assert!(out.contains("<i>already safe</i>"));
}

#[test]
fn espelho_filtro_markdown_table_com_ordenacao_de_colunas() {
    let motor = motor_padrao();
    let out = motor
        .renderizar(
            "{{ rows | markdown_table: \"Ticket\", \"Status\" }}",
            &mapa(json!({
                "rows": [
                    { "Status": "Done", "Ticket": "ATL-1" },
                    { "Status": "In Progress", "Ticket": "ATL-2" }
                ]
            })),
            Canal::Obsidian,
        )
        .unwrap();
    assert_eq!(
        out,
        "| Ticket | Status      |\n| :----- | :---------- |\n| ATL-1  | Done        |\n| ATL-2  | In Progress |"
    );
}

#[test]
fn espelho_filtro_obsidian_image_wikilink_e_markdown_classico() {
    let classic = Arc::new(Mutex::new(false));
    let classic_cb = Arc::clone(&classic);
    let motor = Motor::novo(OpcoesMotor {
        agora: Arc::new(relogio_fixo_utc),
        links_markdown_classicos: Arc::new(move || *classic_cb.lock().expect("lock")),
        ..Default::default()
    });
    let dados = mapa(json!({
        "img": criar_json_imagem("Attachments/diagram (1).png", "diagram (1).png")
    }));

    assert_eq!(
        motor
            .renderizar("{{ img }}", &dados, Canal::Obsidian)
            .unwrap(),
        "![[diagram (1).png]]"
    );
    assert_eq!(
        motor
            .renderizar("{{ img | obsidian_image: 500 }}", &dados, Canal::Obsidian)
            .unwrap(),
        "![[diagram (1).png|500]]"
    );
    assert_eq!(
        motor
            .renderizar(
                "{{ img | obsidian_image: width: 320 }}",
                &dados,
                Canal::Obsidian
            )
            .unwrap(),
        "![[diagram (1).png|320]]"
    );
    assert_eq!(
        motor
            .renderizar(
                "{{ \"![[manual.png|100]]\" | obsidian_image: 400 }}",
                &Map::new(),
                Canal::Obsidian
            )
            .unwrap(),
        "![[manual.png|400]]"
    );
    assert_eq!(
        motor
            .renderizar("{{ img | obsidian_image: 500 }}", &dados, Canal::Telegram)
            .unwrap(),
        "diagram (1).png"
    );

    *classic.lock().expect("lock") = true;
    assert_eq!(
        motor
            .renderizar("{{ img | obsidian_image: 500 }}", &dados, Canal::Obsidian)
            .unwrap(),
        "![|500](Attachments/diagram%20%281%29.png)"
    );
    assert_eq!(
        motor
            .renderizar("{{ img | obsidian_image }}", &dados, Canal::Obsidian)
            .unwrap(),
        "![](Attachments/diagram%20%281%29.png)"
    );

    let err = motor
        .renderizar(
            "{{ img | obsidian_image: \"bad\" }}",
            &dados,
            Canal::Obsidian,
        )
        .expect_err("largura inválida deve falhar");
    assert_eq!(err.tipo, TipoErroMolde::Renderizacao);
}

#[test]
fn espelho_formata_datas_date_fmt_now_e_variaveis_internas() {
    let local_date = relogio_local(2026, 10, 19, 14, 5, 9);
    let motor = Motor::novo(OpcoesMotor {
        agora: Arc::new(move || local_date),
        ..Default::default()
    });
    let dt = relogio_local(2026, 1, 5, 8, 0, 0)
        .to_utc()
        .to_rfc3339_opts(SecondsFormat::Millis, true);
    let out = motor
        .renderizar(
            "Today={{ today }} | ISO={{ now_iso }} | Tag={% now \"YYYY-MM-DD\" %} | Filter={{ \"now\" | date_fmt: \"DD/MM/YYYY HH:mm:ss\" }} | Custom={{ dt | date_fmt: \"YYYY/MM/DD\" }}",
            &mapa(json!({ "dt": dt })),
            Canal::Obsidian,
        )
        .unwrap();

    assert!(out.contains("Today=2026-10-19"));
    assert!(out.contains(&format!(
        "ISO={}",
        local_date
            .to_utc()
            .to_rfc3339_opts(SecondsFormat::Millis, true)
    )));
    assert!(out.contains("Tag=2026-10-19"));
    assert!(out.contains("Filter=19/10/2026 14:05:09"));
    assert!(out.contains("Custom=2026/01/05"));

    let err = motor
        .renderizar(
            "{{ \"not-a-date\" | date_fmt: \"YYYY-MM-DD\" }}",
            &Map::new(),
            Canal::Obsidian,
        )
        .expect_err("data inválida deve gerar ErroMolde");
    assert_eq!(err.tipo, TipoErroMolde::Renderizacao);
}

#[test]
fn espelho_filtros_slug_safe_filename_md_escape_wikilink_bullet_list() {
    let motor = motor_padrao();
    assert_eq!(
        motor
            .renderizar(
                "{{ text | slug }}",
                &mapa(json!({ "text": "Ação & Reação: Teste 01!" })),
                Canal::Obsidian
            )
            .unwrap(),
        "acao-reacao-teste-01"
    );
    assert_eq!(
        motor
            .renderizar(
                "{{ text | safe_filename }}",
                &mapa(json!({ "text": " ..Relatório: \"Q1/Q2\"*?<>|#[].. " })),
                Canal::Obsidian
            )
            .unwrap(),
        "Relatório Q1 Q2"
    );
    assert_eq!(
        motor
            .renderizar(
                "{{ text | md_escape }}",
                &mapa(json!({ "text": "*bold* [link](x) | #tag" })),
                Canal::Obsidian
            )
            .unwrap(),
        "\\*bold\\* \\[link\\]\\(x\\) \\| \\#tag"
    );
    assert_eq!(
        motor
            .renderizar(
                "{{ page | wikilink }}",
                &mapa(json!({ "page": "[[MOC - Projetos|Alias]]" })),
                Canal::Obsidian
            )
            .unwrap(),
        "[[MOC - ProjetosAlias]]"
    );
    assert_eq!(
        motor
            .renderizar(
                "{{ page | wikilink }}",
                &mapa(json!({ "page": "Nota Simples" })),
                Canal::Obsidian
            )
            .unwrap(),
        "[[Nota Simples]]"
    );
    assert_eq!(
        motor
            .renderizar(
                "{{ blank_val | wikilink }}",
                &mapa(json!({ "blank_val": "   " })),
                Canal::Obsidian
            )
            .unwrap(),
        ""
    );
    assert_eq!(
        motor
            .renderizar(
                "{{ list | bullet_list }}",
                &mapa(json!({ "list": ["First", "Second\nLine", 3] })),
                Canal::Obsidian
            )
            .unwrap(),
        "- First\n- Second Line\n- 3"
    );
    assert_eq!(
        motor
            .renderizar(
                "{{ single | bullet_list }}",
                &mapa(json!({ "single": "Only one" })),
                Canal::Obsidian
            )
            .unwrap(),
        "- Only one"
    );
    assert_eq!(
        motor
            .renderizar(
                "{{ none | bullet_list }}",
                &mapa(json!({ "none": "" })),
                Canal::Obsidian
            )
            .unwrap(),
        ""
    );
}

#[test]
fn espelho_bloqueia_tags_include_render_layout_block() {
    let motor = motor_padrao();
    for tag in [
        "{% include \"secret.md\" %}",
        "{% render \"secret.md\" %}",
        "{% layout \"base.md\" %}",
        "{% block content %}hi{% endblock %}",
    ] {
        match motor.validar(tag) {
            ResultadoValidacao::Ok { .. } => panic!("tag {tag} deveria ser bloqueada"),
            ResultadoValidacao::Erro(err) => assert_eq!(err.tipo, TipoErroMolde::Sintaxe),
        }
        assert!(motor.renderizar(tag, &Map::new(), Canal::Obsidian).is_err());
    }
}

#[test]
fn espelho_aplica_limites_parse_render_e_saida() {
    let motor_parse = Motor::novo(OpcoesMotor {
        limite_parse: 20,
        ..Default::default()
    });
    let err_parse = motor_parse
        .renderizar(
            "{{ 'a very long template source exceeding twenty chars' }}",
            &Map::new(),
            Canal::Obsidian,
        )
        .expect_err("excedeu parseLimit");
    assert_eq!(err_parse.tipo, TipoErroMolde::Limite);
    assert!(err_parse.mensagem.to_ascii_lowercase().contains("limit"));

    let motor_saida = Motor::novo(OpcoesMotor {
        limite_saida: 100,
        ..Default::default()
    });
    let err_saida = motor_saida
        .renderizar(
            "{% for i in (1..5000) %}{{ i }}{% endfor %}",
            &Map::new(),
            Canal::Obsidian,
        )
        .expect_err("excedeu limite de saída");
    assert_eq!(err_saida.tipo, TipoErroMolde::Limite);

    let motor_render = Motor::novo(OpcoesMotor {
        limite_render: Duration::from_millis(1),
        ..Default::default()
    });
    let err_render = motor_render
        .renderizar(
            "{% for i in (1..100000) %}{% for j in (1..1000) %}{{ i }}{% endfor %}{% endfor %}",
            &Map::new(),
            Canal::Obsidian,
        )
        .expect_err("excedeu renderLimit");
    assert_eq!(err_render.tipo, TipoErroMolde::Limite);
}

#[test]
fn espelho_valida_extrai_variaveis_globais_ignorando_loop_e_assign() {
    let motor = motor_padrao();
    let res = motor.validar(
        "{% assign local_var = 10 %}# {{ titulo }}\n{% for item in itens %}{{ item.nome }} {{ extra }}{% endfor %}{{ local_var }}",
    );
    match res {
        ResultadoValidacao::Ok { mut variaveis } => {
            variaveis.sort();
            assert_eq!(variaveis, vec!["extra", "itens", "titulo"]);
        }
        ResultadoValidacao::Erro(err) => panic!("não esperava erro: {err}"),
    }
}

#[test]
fn espelho_valida_reporta_erro_de_sintaxe_com_linha_e_coluna() {
    let motor = motor_padrao();
    let res = motor.validar("Line 1\nLine 2 {% if unclosed %}\nLine 3");
    match res {
        ResultadoValidacao::Erro(err) => {
            assert_eq!(err.tipo, TipoErroMolde::Sintaxe);
            assert!(err.linha.is_some());
            assert!(err.coluna.is_some());
            assert!(
                err.mensagem.contains("line ") && err.mensagem.contains(", column "),
                "mensagem inesperada: {}",
                err.mensagem
            );
        }
        ResultadoValidacao::Ok { .. } => panic!("esperava erro de sintaxe"),
    }
}

// ---------------------------------------------------------------------------
// Espelhos de `tests/engine/table-formatter.test.ts`
// ---------------------------------------------------------------------------

#[test]
fn espelho_tabela_null_viram_celulas_vazias() {
    assert_eq!(celula_para_texto(&Json::Null), "");
    assert_eq!(escapar_celula(&Json::Null), "");
}

#[test]
fn espelho_tabela_formata_primitivos_datas_e_objetos() {
    assert_eq!(celula_para_texto(&json!("hello")), "hello");
    assert_eq!(celula_para_texto(&json!(42)), "42");
    assert_eq!(celula_para_texto(&json!(true)), "true");
    assert_eq!(celula_para_texto(&json!({ "a": 1 })), "{\"a\":1}");
}

#[test]
fn espelho_tabela_escapa_pipes_e_quebras_com_br() {
    assert_eq!(escapar_celula(&json!("a | b | c")), "a \\| b \\| c");
    assert_eq!(
        escapar_celula(&json!("line 1\nline 2\r\nline 3\rline 4")),
        "line 1<br>line 2<br>line 3<br>line 4"
    );
    assert_eq!(
        escapar_celula(&json!("cmd | grep foo\nnext | line")),
        "cmd \\| grep foo<br>next \\| line"
    );
}

#[test]
fn espelho_tabela_display_width_e_pad_to_width() {
    assert_eq!(largura_exibicao("abc"), 3);
    assert_eq!(largura_exibicao("a\u{0301}"), 1);
    assert_eq!(largura_exibicao("ação"), 4);
    assert_eq!(largura_exibicao("日本語"), 6);
    assert_eq!(largura_exibicao("🚀"), 2);
    assert_eq!(preencher_largura("oi", 5), "oi   ");
    assert_eq!(preencher_largura("🚀", 4), "🚀  ");
}

#[test]
fn espelho_tabela_normaliza_matriz_headers_rows() {
    let matriz = normalizar_tabela(
        &json!({
            "headers": ["Key", "Summary"],
            "rows": [
                ["ATL-1", "First issue"],
                ["ATL-2"],
                ["ATL-3", "Third", "Extra cell"]
            ]
        }),
        &OpcoesTabela::default(),
    )
    .unwrap();
    assert_eq!(matriz.cabecalhos, vec!["Key", "Summary", "Column 3"]);
    assert_eq!(
        matriz.linhas,
        vec![
            vec![json!("ATL-1"), json!("First issue"), json!("")],
            vec![json!("ATL-2"), json!(""), json!("")],
            vec![json!("ATL-3"), json!("Third"), json!("Extra cell")],
        ]
    );
}

#[test]
fn espelho_tabela_normaliza_lista_de_objetos_uniao_de_chaves() {
    let matriz = normalizar_tabela(
        &json!([
            { "ticket": "ATL-1", "status": "Done" },
            { "ticket": "ATL-2", "owner": "Ana" }
        ]),
        &OpcoesTabela::default(),
    )
    .unwrap();
    assert_eq!(matriz.cabecalhos, vec!["ticket", "status", "owner"]);
    assert_eq!(
        matriz.linhas,
        vec![
            vec![json!("ATL-1"), json!("Done"), Json::Null],
            vec![json!("ATL-2"), Json::Null, json!("Ana")],
        ]
    );
}

#[test]
fn espelho_tabela_respeita_ordem_das_colunas_declaradas() {
    let matriz = normalizar_tabela(
        &json!([
            { "extra": "X", "status": "Open", "ticket": "ATL-10" },
            { "ticket": "ATL-11", "status": "Closed", "extra": "Y" }
        ]),
        &OpcoesTabela {
            colunas: vec!["ticket".to_string(), "status".to_string()],
        },
    )
    .unwrap();
    assert_eq!(matriz.cabecalhos, vec!["ticket", "status", "extra"]);
    assert_eq!(
        matriz.linhas,
        vec![
            vec![json!("ATL-10"), json!("Open"), json!("X")],
            vec![json!("ATL-11"), json!("Closed"), json!("Y")],
        ]
    );
}

#[test]
fn espelho_tabela_aceita_lista_de_arrays_com_colunas_declaradas() {
    let matriz = normalizar_tabela(
        &json!([["ATL-1", "Open"], ["ATL-2", "Done"]]),
        &OpcoesTabela {
            colunas: vec!["Ticket".to_string(), "Status".to_string()],
        },
    )
    .unwrap();
    assert_eq!(matriz.cabecalhos, vec!["Ticket", "Status"]);
    assert_eq!(
        matriz.linhas,
        vec![
            vec![json!("ATL-1"), json!("Open")],
            vec![json!("ATL-2"), json!("Done")],
        ]
    );
}

#[test]
fn espelho_tabela_aceita_rows_de_objetos_sem_headers() {
    let matriz = normalizar_tabela(
        &json!({ "rows": [{ "a": 1, "b": 2 }] }),
        &OpcoesTabela::default(),
    )
    .unwrap();
    assert_eq!(matriz.cabecalhos, vec!["a", "b"]);
    assert_eq!(matriz.linhas, vec![vec![json!(1), json!(2)]]);
}

#[test]
fn espelho_tabela_erro_em_formatos_invalidos() {
    for entrada in [
        json!("not a table"),
        json!(123),
        json!({}),
        json!({ "headers": "bad", "rows": [] }),
        json!({ "headers": [], "rows": "bad" }),
        json!([1, 2, 3]),
        json!({ "headers": ["A"], "rows": ["bad row"] }),
    ] {
        assert!(
            normalizar_tabela(&entrada, &OpcoesTabela::default()).is_err(),
            "deveria falhar para {entrada}"
        );
    }
}

#[test]
fn espelho_tabela_markdown_alinhada_deterministica() {
    let md = formatar_tabela_markdown(
        &json!({
            "headers": ["ID", "Description", "Notes"],
            "rows": [
                ["1", "Simple", null],
                ["2", "Has | pipe\nand newline", null]
            ]
        }),
        &OpcoesTabela::default(),
    )
    .unwrap();

    let linhas: Vec<&str> = md.lines().collect();
    assert_eq!(
        linhas,
        vec![
            "| ID  | Description                | Notes |",
            "| :-- | :------------------------- | :---- |",
            "| 1   | Simple                     |       |",
            "| 2   | Has \\| pipe<br>and newline |       |",
        ]
    );
}

#[test]
fn espelho_tabela_markdown_cabecalhos_vazios_retorna_vazio() {
    assert_eq!(
        renderizar_tabela_markdown(&MatrizTabela {
            cabecalhos: vec![],
            linhas: vec![],
        }),
        ""
    );
}

#[test]
fn espelho_tabela_telegram_bloco_pre_escapado() {
    assert_eq!(
        escapar_html_telegram("a < b & c > d"),
        "a &lt; b &amp; c &gt; d"
    );
    let html = formatar_tabela_telegram(
        &json!({
            "headers": ["Tag", "Expr"],
            "rows": [
                ["<b>", "x < 10 & y > 5\nnext"],
                [null, null]
            ]
        }),
        &OpcoesTabela::default(),
    )
    .unwrap();
    assert_eq!(
        html,
        "<pre>Tag | Expr\n--- | -------------------\n&lt;b&gt; | x &lt; 10 &amp; y &gt; 5 next\n    |</pre>"
    );
}

#[test]
fn espelho_tabela_telegram_cabecalhos_vazios_retorna_vazio() {
    assert_eq!(
        renderizar_tabela_telegram(&MatrizTabela {
            cabecalhos: vec![],
            linhas: vec![],
        }),
        ""
    );
}

// Cobertura extra para ErroMolde Display
#[test]
fn erro_molde_implementa_display() {
    let e = ErroMolde {
        mensagem: "x".to_string(),
        tipo: TipoErroMolde::Renderizacao,
        linha: Some(1),
        coluna: Some(2),
    };
    assert_eq!(e.to_string(), "x");
}
