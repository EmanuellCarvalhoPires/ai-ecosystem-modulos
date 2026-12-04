//! Formato e idioma de datas: tokens estilo moment.js, formato padrão e idioma configuráveis.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ai_ecosystem_core::compartilhado::ServicosCompartilhados;
use ai_ecosystem_core::config::{Config, ConfigKanban, ConfigLogs, ConfigScripts, ConfigTemplates};
use ai_ecosystem_core::nativos::{ContextoModulo, ModuloNativo};
use ai_ecosystem_core::pastas::ARQUIVO_CONFIG;
use ai_ecosystem_templates::carregador::ConfiguracaoMoldes;
use ai_ecosystem_templates::filtros::{
    formatar_data, formatar_data_com_idioma, formatar_valor_data_com_idioma, idioma_por_codigo,
    IdiomaData, CODIGO_IDIOMA_PADRAO, FORMATO_DATA_PADRAO, IDIOMAS, IDIOMA_EN, IDIOMA_PT_BR,
};
use ai_ecosystem_templates::modulo::ModuloTemplates;
use ai_ecosystem_templates::motor::{Canal, Motor, OpcoesMotor};
use chrono::{DateTime, Datelike, Local, TimeZone};
use serde_json::{json, Map, Value as Json};
use tempfile::tempdir;

fn local(ano: i32, mes: u32, dia: u32, h: u32, m: u32, s: u32) -> DateTime<Local> {
    Local
        .with_ymd_and_hms(ano, mes, dia, h, m, s)
        .single()
        .expect("horário local válido")
}

/// Terça-feira, 3 de fevereiro de 2026, 21:07:03.
fn terca_a_noite() -> DateTime<Local> {
    local(2026, 2, 3, 21, 7, 3)
}

/// Segunda-feira, 19 de outubro de 2026, 14:05:09.
fn relogio_fixo() -> DateTime<Local> {
    local(2026, 10, 19, 14, 5, 9)
}

fn pt(data: DateTime<Local>, formato: &str) -> String {
    formatar_data_com_idioma(data, formato, &IDIOMA_PT_BR)
}

fn en(data: DateTime<Local>, formato: &str) -> String {
    formatar_data_com_idioma(data, formato, &IDIOMA_EN)
}

fn mapa_vazio() -> Map<String, Json> {
    Map::new()
}

fn motor_com(formato: Option<&str>, idioma: &'static IdiomaData) -> Motor {
    let mut opcoes = OpcoesMotor {
        agora: Arc::new(relogio_fixo),
        idioma_datas: idioma,
        ..Default::default()
    };
    if let Some(f) = formato {
        opcoes.formato_data_padrao = f.to_string();
    }
    Motor::novo(opcoes)
}

fn renderizar(motor: &Motor, fonte: &str) -> String {
    motor
        .renderizar(fonte, &mapa_vazio(), Canal::Obsidian)
        .expect("renderização deve suceder")
}

// ---------------------------------------------------------------------------
// Tokens do formatador
// ---------------------------------------------------------------------------

#[test]
fn todos_os_tokens_em_pt_br() {
    let d = terca_a_noite();
    assert_eq!(pt(d, "YYYY"), "2026");
    assert_eq!(pt(d, "YY"), "26");
    assert_eq!(pt(d, "MMMM"), "fevereiro");
    assert_eq!(pt(d, "MMM"), "fev");
    assert_eq!(pt(d, "MM"), "02");
    assert_eq!(pt(d, "M"), "2");
    assert_eq!(pt(d, "DD"), "03");
    assert_eq!(pt(d, "D"), "3");
    assert_eq!(pt(d, "dddd"), "terça-feira");
    assert_eq!(pt(d, "ddd"), "ter");
    assert_eq!(pt(d, "HH"), "21");
    assert_eq!(pt(d, "H"), "21");
    assert_eq!(pt(d, "hh"), "09");
    assert_eq!(pt(d, "h"), "9");
    assert_eq!(pt(d, "mm"), "07");
    assert_eq!(pt(d, "m"), "7");
    assert_eq!(pt(d, "ss"), "03");
    assert_eq!(pt(d, "s"), "3");
    assert_eq!(pt(d, "A"), "PM");
    assert_eq!(pt(d, "a"), "pm");
}

#[test]
fn todos_os_tokens_em_ingles() {
    let d = terca_a_noite();
    assert_eq!(en(d, "MMMM"), "February");
    assert_eq!(en(d, "MMM"), "Feb");
    assert_eq!(en(d, "dddd"), "Tuesday");
    assert_eq!(en(d, "ddd"), "Tue");
    assert_eq!(en(d, "A"), "PM");
    assert_eq!(en(d, "a"), "pm");
    assert_eq!(
        en(d, "dddd, MMMM D, YYYY h:mm A"),
        "Tuesday, February 3, 2026 9:07 PM"
    );
    // Tokens numéricos não dependem do idioma.
    assert_eq!(
        en(d, "YYYY YY MM M DD D HH H hh h mm m ss s"),
        pt(d, "YYYY YY MM M DD D HH H hh h mm m ss s")
    );
}

#[test]
fn tokens_de_uma_letra_sem_zero_a_esquerda() {
    let d = local(2026, 3, 5, 4, 8, 6);
    assert_eq!(pt(d, "D/M/YY H:m:s"), "5/3/26 4:8:6");
    assert_eq!(pt(d, "DD/MM/YYYY HH:mm:ss"), "05/03/2026 04:08:06");
}

#[test]
fn nomes_de_mes_e_de_dia_conferem_com_a_tabela_dos_dois_idiomas() {
    for idioma in IDIOMAS {
        for mes in 1..=12u32 {
            let d = local(2026, mes, 15, 10, 0, 0);
            let indice = (mes - 1) as usize;
            assert_eq!(
                formatar_data_com_idioma(d, "MMMM", idioma),
                idioma.meses[indice]
            );
            assert_eq!(
                formatar_data_com_idioma(d, "MMM", idioma),
                idioma.meses_abreviados[indice]
            );
        }
        // 1º de março de 2026 é domingo.
        for dia in 1..=7u32 {
            let d = local(2026, 3, dia, 10, 0, 0);
            let indice = (dia - 1) as usize;
            assert_eq!(
                formatar_data_com_idioma(d, "dddd", idioma),
                idioma.dias_da_semana[indice],
                "dia {dia}"
            );
            assert_eq!(
                formatar_data_com_idioma(d, "ddd", idioma),
                idioma.dias_abreviados[indice]
            );
        }
    }
}

#[test]
fn tabela_pt_br_tem_os_nomes_pedidos() {
    assert_eq!(
        IDIOMA_PT_BR.meses,
        [
            "janeiro",
            "fevereiro",
            "março",
            "abril",
            "maio",
            "junho",
            "julho",
            "agosto",
            "setembro",
            "outubro",
            "novembro",
            "dezembro"
        ]
    );
    assert_eq!(
        IDIOMA_PT_BR.meses_abreviados,
        ["jan", "fev", "mar", "abr", "mai", "jun", "jul", "ago", "set", "out", "nov", "dez"]
    );
    assert_eq!(
        IDIOMA_PT_BR.dias_da_semana,
        [
            "domingo",
            "segunda-feira",
            "terça-feira",
            "quarta-feira",
            "quinta-feira",
            "sexta-feira",
            "sábado"
        ]
    );
    assert_eq!(
        IDIOMA_PT_BR.dias_abreviados,
        ["dom", "seg", "ter", "qua", "qui", "sex", "sáb"]
    );
    assert_eq!((IDIOMA_PT_BR.manha, IDIOMA_PT_BR.tarde), ("AM", "PM"));
    assert_eq!(IDIOMA_EN.meses[0], "January");
    assert_eq!(IDIOMA_EN.meses_abreviados[11], "Dec");
    assert_eq!(IDIOMA_EN.dias_da_semana[0], "Sunday");
    assert_eq!(IDIOMA_EN.dias_abreviados[6], "Sat");
}

#[test]
fn idioma_por_codigo_aceita_so_os_codigos_exatos() {
    assert_eq!(idioma_por_codigo("pt-BR"), Some(&IDIOMA_PT_BR));
    assert_eq!(idioma_por_codigo("en"), Some(&IDIOMA_EN));
    assert_eq!(idioma_por_codigo(CODIGO_IDIOMA_PADRAO), Some(&IDIOMA_PT_BR));
    for invalido in ["", "pt", "pt-br", "PT-BR", "es", "en-US", " en"] {
        assert_eq!(idioma_por_codigo(invalido), None, "{invalido:?}");
    }
}

#[test]
fn hh_e_h_na_meia_noite_e_no_meio_dia() {
    let meia_noite = local(2026, 3, 1, 0, 30, 0);
    let meio_dia = local(2026, 3, 1, 12, 30, 0);
    let uma_da_tarde = local(2026, 3, 1, 13, 30, 0);
    let onze_da_noite = local(2026, 3, 1, 23, 30, 0);
    let uma_da_manha = local(2026, 3, 1, 1, 30, 0);

    assert_eq!(pt(meia_noite, "hh h HH H A a"), "12 12 00 0 AM am");
    assert_eq!(pt(meio_dia, "hh h HH H A a"), "12 12 12 12 PM pm");
    assert_eq!(pt(uma_da_tarde, "hh h A"), "01 1 PM");
    assert_eq!(pt(onze_da_noite, "hh h A"), "11 11 PM");
    assert_eq!(pt(uma_da_manha, "hh h A a"), "01 1 AM am");
}

#[test]
fn a_maiusculo_e_minusculo_em_pt_br_e_en() {
    let manha = local(2026, 3, 1, 8, 0, 0);
    let tarde = local(2026, 3, 1, 20, 0, 0);
    for formatar in [pt, en] {
        assert_eq!(formatar(manha, "A"), "AM");
        assert_eq!(formatar(manha, "a"), "am");
        assert_eq!(formatar(tarde, "A"), "PM");
        assert_eq!(formatar(tarde, "a"), "pm");
    }
}

#[test]
fn escape_de_texto_literal_entre_colchetes() {
    let d = terca_a_noite();
    assert_eq!(
        pt(d, "dddd, D [de] MMMM [de] YYYY"),
        "terça-feira, 3 de fevereiro de 2026"
    );
    assert_eq!(pt(d, "DD/MM/YYYY [às] HH:mm"), "03/02/2026 às 21:07");
    assert_eq!(pt(d, "[data: YYYY]"), "data: YYYY");
    assert_eq!(pt(d, "[YYYY] YYYY"), "YYYY 2026");
    assert_eq!(pt(d, "[]"), "");
    assert_eq!(pt(d, "[A][a]"), "Aa");
    assert_eq!(pt(d, "[[x]"), "[x");
    // Colchete sem fechamento sai literal.
    assert_eq!(pt(d, "[xyz"), "[xyz");
    assert_eq!(pt(d, "YYYY]"), "2026]");
}

#[test]
fn formato_sem_tokens_sai_igual() {
    let d = terca_a_noite();
    assert_eq!(pt(d, "texto fixo"), "texto fixo");
    assert_eq!(pt(d, "---///:::"), "---///:::");
    assert_eq!(pt(d, ""), "");
    assert_eq!(pt(d, "ção ÃO ñ"), "ção ÃO ñ");
}

#[test]
fn tokens_sao_sensiveis_a_maiusculas() {
    let d = terca_a_noite();
    // `yyyy`, `dd` e `mmm` não são tokens; `mm` é minuto e `MM` é mês.
    assert_eq!(pt(d, "yyyy"), "yyyy");
    assert_eq!(pt(d, "dd"), "dd");
    assert_eq!(pt(d, "MM mm"), "02 07");
    assert_eq!(pt(d, "mmm"), "077");
}

#[test]
fn leitura_da_esquerda_para_a_direita_pelo_maior_token_sem_reprocessar() {
    let d = terca_a_noite();
    assert_eq!(pt(d, "YYYYY"), "2026Y");
    assert_eq!(pt(d, "MMMMM"), "fevereiro2");
    assert_eq!(pt(d, "DDD"), "033");
    assert_eq!(pt(d, "dddddd"), "terça-feiradd");
    assert_eq!(pt(d, "MMMMMMMM"), "fevereirofevereiro");
    assert_eq!(pt(d, "HHH"), "2121");

    // Nomes que contêm letras de tokens (a, s, m, d...) não são reprocessados.
    let sabado = local(2026, 3, 7, 10, 0, 0);
    assert_eq!(pt(sabado, "dddd"), "sábado");
    assert_eq!(pt(sabado, "MMMM"), "março");
    assert_eq!(pt(sabado, "[sábado] dddd"), "sábado sábado");
    assert_eq!(en(sabado, "dddd MMMM"), "Saturday March");
    assert_eq!(pt(local(2026, 9, 7, 10, 0, 0), "MMMM"), "setembro");
    assert_eq!(pt(local(2026, 12, 7, 10, 0, 0), "MMMM"), "dezembro");
}

#[test]
fn ano_de_dois_digitos_e_horas_com_zero() {
    assert_eq!(pt(local(2005, 1, 2, 3, 4, 5), "YY YYYY"), "05 2005");
    assert_eq!(pt(local(2100, 1, 2, 3, 4, 5), "YY"), "00");
}

#[test]
fn formatar_data_sem_idioma_usa_pt_br() {
    let d = terca_a_noite();
    assert_eq!(formatar_data(d, "dddd MMMM"), "terça-feira fevereiro");
    assert_eq!(formatar_data(d, FORMATO_DATA_PADRAO), "2026-02-03");
}

/// Reprodução do formatador antigo (substituições em cadeia) para provar a paridade.
fn formatar_antigo(d: DateTime<Local>, formato: &str) -> String {
    use chrono::Timelike;
    formato
        .replace("YYYY", &format!("{:04}", d.year()))
        .replace("MM", &format!("{:02}", d.month()))
        .replace("DD", &format!("{:02}", d.day()))
        .replace("HH", &format!("{:02}", d.hour()))
        .replace("mm", &format!("{:02}", d.minute()))
        .replace("ss", &format!("{:02}", d.second()))
}

#[test]
fn formatos_reais_dos_moldes_seguem_identicos_ao_formatador_antigo() {
    // Formatos usados em `{% now %}` e `date_fmt` nos 25 moldes reais do cofre.
    let formatos = [
        "YYYY-MM-DD",
        "DD/MM/YYYY",
        "DD/MM/YYYY - HH:mm",
        "DD-MM-YYYY",
        "DD/MM/YYYY HH:mm:ss",
        "YYYY/MM/DD",
    ];
    let datas = [
        local(2026, 1, 1, 0, 0, 0),
        local(2026, 2, 3, 21, 7, 3),
        local(2026, 10, 19, 14, 5, 9),
        local(2026, 12, 31, 23, 59, 59),
        local(1999, 7, 9, 12, 0, 0),
    ];
    for formato in formatos {
        for data in datas {
            let esperado = formatar_antigo(data, formato);
            assert_eq!(pt(data, formato), esperado, "{formato:?} em pt-BR");
            assert_eq!(en(data, formato), esperado, "{formato:?} em en");
            assert_eq!(formatar_data(data, formato), esperado, "{formato:?}");
        }
    }
}

#[test]
fn formatar_valor_data_com_idioma_usa_o_idioma() {
    let fixo = relogio_fixo();
    let em_ingles =
        formatar_valor_data_com_idioma(&json!("now"), "dddd MMMM", fixo, None, &IDIOMA_EN)
            .expect("data válida");
    assert_eq!(em_ingles, "Monday October");
    let em_pt = formatar_valor_data_com_idioma(
        &json!("2026-03-07T12:00:00"),
        "dddd, D [de] MMMM",
        fixo,
        None,
        &IDIOMA_PT_BR,
    )
    .expect("data válida");
    assert_eq!(em_pt, "sábado, 7 de março");
}

// ---------------------------------------------------------------------------
// Formato padrão e idioma no motor
// ---------------------------------------------------------------------------

#[test]
fn sem_configuracao_o_motor_se_comporta_como_antes() {
    let motor = Motor::novo(OpcoesMotor {
        agora: Arc::new(relogio_fixo),
        ..Default::default()
    });
    assert_eq!(renderizar(&motor, "{% now %}"), "2026-10-19");
    assert_eq!(renderizar(&motor, "{{ 'now' | date_fmt }}"), "2026-10-19");
    assert_eq!(
        renderizar(&motor, "{% now 'DD/MM/YYYY - HH:mm' %}"),
        "19/10/2026 - 14:05"
    );
    assert_eq!(
        renderizar(&motor, "{{ 'now' | date_fmt: 'DD/MM/YYYY HH:mm:ss' }}"),
        "19/10/2026 14:05:09"
    );
}

#[test]
fn formato_padrao_vale_em_date_fmt_e_now_sem_argumento() {
    let motor = motor_com(Some("DD/MM/YYYY"), &IDIOMA_PT_BR);
    assert_eq!(renderizar(&motor, "{% now %}"), "19/10/2026");
    assert_eq!(renderizar(&motor, "{{ 'now' | date_fmt }}"), "19/10/2026");
    assert_eq!(renderizar(&motor, "{{ '' | date_fmt }}"), "19/10/2026");
    assert_eq!(
        renderizar(&motor, "{{ '2026-03-07T12:00:00' | date_fmt }}"),
        "07/03/2026"
    );
    // Argumento vazio também cai no padrão da configuração.
    assert_eq!(
        renderizar(&motor, "{{ 'now' | date_fmt: '' }}"),
        "19/10/2026"
    );
    assert_eq!(renderizar(&motor, "{% now '' %}"), "19/10/2026");
}

#[test]
fn formato_explicito_vence_o_padrao() {
    let motor = motor_com(Some("DD/MM/YYYY"), &IDIOMA_PT_BR);
    assert_eq!(renderizar(&motor, "{% now 'YYYY' %}"), "2026");
    assert_eq!(
        renderizar(&motor, "{{ 'now' | date_fmt: 'MM-DD' }}"),
        "10-19"
    );
    assert_eq!(
        renderizar(
            &motor,
            "{{ '19/10/2026' | date_fmt: 'YYYY-MM-DD', 'DD/MM/YYYY' }}"
        ),
        "2026-10-19"
    );
}

#[test]
fn today_e_now_iso_continuam_iso_com_qualquer_configuracao() {
    let motor = motor_com(Some("dddd, D [de] MMMM [de] YYYY"), &IDIOMA_EN);
    assert_eq!(renderizar(&motor, "{{ today }}"), "2026-10-19");
    let iso = renderizar(&motor, "{{ now_iso }}");
    let esperado = relogio_fixo()
        .to_utc()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    assert_eq!(iso, esperado);

    let padrao = Motor::novo(OpcoesMotor {
        agora: Arc::new(relogio_fixo),
        ..Default::default()
    });
    assert_eq!(renderizar(&padrao, "{{ today }}"), "2026-10-19");
    assert_eq!(renderizar(&padrao, "{{ now_iso }}"), esperado);
}

#[test]
fn idioma_configurado_vale_em_date_fmt_e_now() {
    let motor_en = motor_com(Some("dddd, MMMM D, YYYY"), &IDIOMA_EN);
    assert_eq!(
        renderizar(&motor_en, "{% now %}"),
        "Monday, October 19, 2026"
    );
    assert_eq!(
        renderizar(&motor_en, "{{ 'now' | date_fmt }}"),
        "Monday, October 19, 2026"
    );
    assert_eq!(renderizar(&motor_en, "{% now 'ddd MMM' %}"), "Mon Oct");

    let motor_pt = motor_com(Some("dddd, D [de] MMMM [de] YYYY"), &IDIOMA_PT_BR);
    assert_eq!(
        renderizar(&motor_pt, "{% now %}"),
        "segunda-feira, 19 de outubro de 2026"
    );
    assert_eq!(renderizar(&motor_pt, "{% now 'ddd MMM' %}"), "seg out");
}

// ---------------------------------------------------------------------------
// Resolução da configuração e leitura em tempo de execução
// ---------------------------------------------------------------------------

#[test]
fn configuracao_resolvida_aplica_formato_e_idioma_validos() {
    let tmp = tempdir().expect("tempdir");
    let padrao = ConfiguracaoMoldes::carregar(tmp.path(), &ConfigTemplates::default());
    assert_eq!(padrao.formato_data_padrao, "YYYY-MM-DD");
    assert_eq!(padrao.idioma_datas, &IDIOMA_PT_BR);

    let cfg = ConfiguracaoMoldes::carregar(
        tmp.path(),
        &ConfigTemplates {
            formato_data_padrao: Some("DD/MM/YYYY".to_string()),
            idioma_datas: Some("en".to_string()),
            ..ConfigTemplates::default()
        },
    );
    assert_eq!(cfg.formato_data_padrao, "DD/MM/YYYY");
    assert_eq!(cfg.idioma_datas, &IDIOMA_EN);

    // Valores inválidos (a validação os recusa antes de salvar) mantêm o padrão.
    let invalida = ConfiguracaoMoldes::carregar(
        tmp.path(),
        &ConfigTemplates {
            formato_data_padrao: Some("   ".to_string()),
            idioma_datas: Some("es".to_string()),
            ..ConfigTemplates::default()
        },
    );
    assert_eq!(invalida.formato_data_padrao, "YYYY-MM-DD");
    assert_eq!(invalida.idioma_datas, &IDIOMA_PT_BR);
}

fn contexto(cofre: &Path, dados: &Path, templates: ConfigTemplates) -> ContextoModulo {
    gravar_config(dados, cofre, templates);
    ContextoModulo {
        pasta_cofre: cofre.to_path_buf(),
        pasta_dados: dados.to_path_buf(),
        pastas_projeto: Vec::new(),
        limite_resposta: 40_000,
        chave: None,
        aprovacoes: None,
        espera_aprovacao: Duration::from_secs(120),
        servicos: ServicosCompartilhados::novo(),
    }
}

fn gravar_config(dados: &Path, cofre: &Path, templates: ConfigTemplates) {
    let cfg = Config {
        versao: 1,
        pasta_cofre: cofre.to_path_buf(),
        porta: 28457,
        senha_hash: String::new(),
        retencao_dias: 30,
        limite_resposta: 40_000,
        porta_plugin: None,
        pastas_projeto: Some(Vec::new()),
        pastas_indexadas: Vec::new(),
        logs: ConfigLogs::default(),
        scripts: ConfigScripts::default(),
        kanban: ConfigKanban::default(),
        templates,
        animacoes: Default::default(),
        sticky: Default::default(),
        ordem_modulos: Vec::new(),
        caminhos: Default::default(),
        verificar_atualizacoes_ao_abrir: true,
        modo_desenvolvedor: false,
    };
    let json_cfg = serde_json::to_string_pretty(&cfg).expect("serializar config");
    fs::write(dados.join(ARQUIVO_CONFIG), json_cfg).expect("gravar config.json");
}

const MOLDE_DATAS: &str = "\
---
template_id: datas
description: Molde de teste de datas
target_path: Notas/datas.md
fields:
  titulo:
    type: string
    required: false
---
Padrao={% now %} | Filtro={{ 'now' | date_fmt }} | Explicito={% now 'YYYY' %} | Hoje={{ today }}";

fn previa(modulo: &ModuloTemplates) -> String {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let res = rt.block_on(modulo.chamar("template:datas", json!({ "data": {}, "preview": true })));
    assert_eq!(res["isError"], json!(false), "{res}");
    let texto = res["content"][0]["text"].as_str().expect("texto MCP");
    let corpo: Json = serde_json::from_str(texto).expect("json da prévia");
    corpo["markdown"].as_str().expect("markdown").to_string()
}

#[test]
fn configuracao_de_datas_vale_na_proxima_chamada_sem_reiniciar() {
    let tmp = tempdir().expect("tempdir");
    let cofre = tmp.path().join("cofre");
    let dados = tmp.path().join("dados");
    fs::create_dir_all(cofre.join("Templates/AI")).expect("cofre");
    fs::create_dir_all(&dados).expect("dados");
    fs::write(cofre.join("Templates/AI/datas.md"), MOLDE_DATAS).expect("molde");

    let ctx = contexto(&cofre, &dados, ConfigTemplates::default());
    let modulo = ModuloTemplates::com_relogio(&ctx, Arc::new(relogio_fixo));

    // Configuração ausente: comportamento antigo.
    assert_eq!(
        previa(&modulo),
        "Padrao=2026-10-19 | Filtro=2026-10-19 | Explicito=2026 | Hoje=2026-10-19"
    );

    // Troca o formato e o idioma no config.json com o módulo já aberto.
    gravar_config(
        &dados,
        &cofre,
        ConfigTemplates {
            formato_data_padrao: Some("dddd, D [de] MMMM [de] YYYY".to_string()),
            idioma_datas: Some("pt-BR".to_string()),
            ..ConfigTemplates::default()
        },
    );
    assert_eq!(
        previa(&modulo),
        "Padrao=segunda-feira, 19 de outubro de 2026 | Filtro=segunda-feira, 19 de outubro de 2026 | Explicito=2026 | Hoje=2026-10-19"
    );

    gravar_config(
        &dados,
        &cofre,
        ConfigTemplates {
            formato_data_padrao: Some("dddd, MMMM D, YYYY".to_string()),
            idioma_datas: Some("en".to_string()),
            ..ConfigTemplates::default()
        },
    );
    assert_eq!(
        previa(&modulo),
        "Padrao=Monday, October 19, 2026 | Filtro=Monday, October 19, 2026 | Explicito=2026 | Hoje=2026-10-19"
    );

    // Volta à configuração padrão.
    gravar_config(&dados, &cofre, ConfigTemplates::default());
    assert_eq!(
        previa(&modulo),
        "Padrao=2026-10-19 | Filtro=2026-10-19 | Explicito=2026 | Hoje=2026-10-19"
    );
}
