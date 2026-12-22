//! Geometria das janelas flutuantes: funções puras sobre retângulos em pixels físicos, para
//! testar sem Tauri nem monitor de verdade.

use crate::nomes::ROTULO_FOCO;
use crate::tipos::{EstadoJanela, TipoJanela};

/// Tamanho padrão (lógico) da janela de nota.
pub const TAMANHO_NOTA: (f64, f64) = (300.0, 320.0);
/// Tamanho padrão (lógico) da janela do widget de Foco.
pub const TAMANHO_FOCO: (f64, f64) = (320.0, 190.0);
/// Tamanho (lógico, largura x altura) da janela no modo bolinha: a pílula de 172x48 px com 4 px de
/// margem. Espelhado em `ui/src/janelas/geometriaFoco.ts` (`TAMANHO_JANELA_BOLINHA`); o teste
/// `contrato_do_tamanho_da_bolinha` (Rust) e `geometriaFoco.test.ts` (UI) leem a mesma fonte.
pub const TAMANHO_BOLINHA: (f64, f64) = (180.0, 56.0);
/// Margem, em pixels físicos, entre a janela e a borda do monitor no canto inferior direito.
pub const MARGEM: i32 = 24;
/// Deslocamento de cada janela nova em cascata, em pixels físicos.
const PASSO_CASCATA: i32 = 28;
/// Parte mínima de uma janela, em pixels físicos e em cada eixo, que precisa ficar dentro de um
/// monitor para a posição valer (janela menor que isso precisa estar inteira). Garante que a
/// barra da janela continue ao alcance do mouse.
pub const FOLGA_VISIVEL: i32 = 48;

/// Retângulo em pixels físicos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retangulo {
    pub x: i32,
    pub y: i32,
    pub largura: i32,
    pub altura: i32,
}

impl Retangulo {
    pub fn novo(x: i32, y: i32, largura: i32, altura: i32) -> Self {
        Self {
            x,
            y,
            largura,
            altura,
        }
    }

    /// O ponto está dentro do retângulo.
    pub fn contem(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.largura && py >= self.y && py < self.y + self.altura
    }

    /// Largura e altura da parte comum com `outro` (zero em cada eixo sem sobreposição).
    pub fn sobreposicao(&self, outro: &Retangulo) -> (i32, i32) {
        let largura = (self.x + self.largura).min(outro.x + outro.largura) - self.x.max(outro.x);
        let altura = (self.y + self.altura).min(outro.y + outro.altura) - self.y.max(outro.y);
        (largura.max(0), altura.max(0))
    }
}

/// Monitor conhecido: nome do sistema, área de trabalho e se é o principal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    pub nome: Option<String>,
    pub area: Retangulo,
    pub principal: bool,
}

/// Tamanho padrão (lógico) de cada tipo de janela.
pub fn tamanho_padrao(tipo: TipoJanela) -> (f64, f64) {
    match tipo {
        TipoJanela::Nota => TAMANHO_NOTA,
        TipoJanela::Foco => TAMANHO_FOCO,
    }
}

fn principal(monitores: &[Monitor]) -> Option<&Monitor> {
    monitores
        .iter()
        .find(|m| m.principal)
        .or_else(|| monitores.first())
}

/// Posição no canto inferior direito do monitor principal, com a margem. `cascata` desloca a
/// janela para cima e para a esquerda, para as janelas novas não ficarem empilhadas.
pub fn canto_inferior_direito(
    monitores: &[Monitor],
    largura: i32,
    altura: i32,
    cascata: u32,
) -> Option<(i32, i32)> {
    let area = principal(monitores)?.area;
    let passo = PASSO_CASCATA * (cascata % 8) as i32;
    let x = (area.x + area.largura - largura - MARGEM - passo).max(area.x);
    let y = (area.y + area.altura - altura - MARGEM - passo).max(area.y);
    Some((x, y))
}

/// A janela tem pelo menos `FOLGA_VISIVEL` pixels (ou ela inteira, se for menor) dentro da área,
/// em cada eixo.
pub fn visivel_com_folga(janela: Retangulo, area: Retangulo) -> bool {
    let (largura, altura) = janela.sobreposicao(&area);
    largura >= janela.largura.min(FOLGA_VISIVEL) && altura >= janela.altura.min(FOLGA_VISIVEL)
}

/// Posição para restaurar uma janela. Vale a posição salva se o monitor salvo ainda existe (ou
/// não foi registrado) e a janela tem folga visível (`visivel_com_folga`) em algum monitor atual;
/// senão, o canto inferior direito do monitor principal. Sem nenhum monitor, devolve a posição
/// salva.
pub fn posicao_restaurada(
    salvo: Retangulo,
    monitor_salvo: Option<&str>,
    monitores: &[Monitor],
) -> (i32, i32) {
    if monitores.is_empty() {
        return (salvo.x, salvo.y);
    }
    let monitor_existe =
        monitor_salvo.is_none_or(|nome| monitores.iter().any(|m| m.nome.as_deref() == Some(nome)));
    let visivel = monitores.iter().any(|m| visivel_com_folga(salvo, m.area));
    if monitor_existe && visivel {
        return (salvo.x, salvo.y);
    }
    canto_inferior_direito(monitores, salvo.largura, salvo.altura, 0).unwrap_or((salvo.x, salvo.y))
}

/// Posição que põe `janela` inteira dentro de `area`, deslocando o mínimo. Janela maior que a
/// área fica no canto superior esquerdo dela.
pub fn manter_dentro(janela: Retangulo, area: Retangulo) -> (i32, i32) {
    let maximo_x = (area.x + area.largura - janela.largura).max(area.x);
    let maximo_y = (area.y + area.altura - janela.altura).max(area.y);
    (
        janela.x.clamp(area.x, maximo_x),
        janela.y.clamp(area.y, maximo_y),
    )
}

/// Monitor com a maior parte da janela dentro (empate: o primeiro da lista).
fn monitor_mais_sobreposto<'a>(
    monitores: &'a [Monitor],
    janela: &Retangulo,
) -> Option<&'a Monitor> {
    let mut melhor: Option<(&Monitor, i64)> = None;
    for monitor in monitores {
        let (largura, altura) = janela.sobreposicao(&monitor.area);
        let area_comum = i64::from(largura) * i64::from(altura);
        if melhor.is_none_or(|(_, atual)| area_comum > atual) {
            melhor = Some((monitor, area_comum));
        }
    }
    melhor.map(|(monitor, _)| monitor)
}

/// Posição segura da bolinha: ela fica sempre INTEIRA dentro da área útil do monitor em que está
/// (o que tem a maior parte dela). Se nenhum pedaço dela toca um monitor atual (como uma bolinha
/// gravada em x=1937 numa tela de 1920 px), vai para o canto inferior direito do monitor
/// principal. Sem nenhum monitor, não mexe.
pub fn bolinha_dentro(bolinha: Retangulo, monitores: &[Monitor]) -> (i32, i32) {
    if monitores.is_empty() {
        return (bolinha.x, bolinha.y);
    }
    if let Some(monitor) = monitor_mais_sobreposto(monitores, &bolinha) {
        let (largura, altura) = bolinha.sobreposicao(&monitor.area);
        if largura > 0 && altura > 0 {
            return manter_dentro(bolinha, monitor.area);
        }
    }
    canto_inferior_direito(monitores, bolinha.largura, bolinha.altura, 0)
        .unwrap_or((bolinha.x, bolinha.y))
}

/// Posição da bolinha ao reduzir `atual` (a janela normal): o canto inferior direito da janela,
/// mas sempre inteira dentro da área útil do monitor em que a janela está. Uma janela arrastada
/// para a borda (só o centro dentro da tela) reduzia para uma bolinha fora do monitor, sem como
/// alcançá-la. `tamanho` é a largura e a altura físicas da bolinha.
pub fn reduzir_para_bolinha(
    atual: Retangulo,
    tamanho: (i32, i32),
    monitores: &[Monitor],
) -> (i32, i32) {
    let (x, y) = ancorar_baixo_direita(atual, tamanho.0, tamanho.1);
    let bolinha = Retangulo::novo(x, y, tamanho.0, tamanho.1);
    match monitor_mais_sobreposto(monitores, &atual) {
        None => (x, y),
        Some(monitor) if visivel_com_folga(atual, monitor.area) => {
            manter_dentro(bolinha, monitor.area)
        }
        Some(_) => bolinha_dentro(bolinha, monitores),
    }
}

/// A janela em modo bolinha gravada, no tamanho ATUAL da bolinha (`tamanho`, físico). O estado
/// antigo pode ter a bolinha de outro formato (o orbe de 56x56): o canto superior direito fica onde
/// estava e a janela cresce (ou encolhe) para a esquerda e para baixo, como o card.
pub fn bolinha_no_tamanho_atual(salvo: Retangulo, tamanho: (i32, i32)) -> Retangulo {
    let (x, y) = ancorar_cima_direita(salvo, tamanho.0, tamanho.1);
    Retangulo::novo(x, y, tamanho.0, tamanho.1)
}

/// Retângulo final da bolinha gravada ao abrir ou restaurar: migra para o tamanho atual
/// (`bolinha_no_tamanho_atual`) e a deixa inteira dentro da área útil (`posicao_segura`).
pub fn bolinha_restaurada(
    salvo: Retangulo,
    tamanho: (i32, i32),
    monitor_salvo: Option<&str>,
    monitores: &[Monitor],
) -> Retangulo {
    let migrada = bolinha_no_tamanho_atual(salvo, tamanho);
    let (x, y) = posicao_segura(migrada, true, monitor_salvo, monitores);
    Retangulo::novo(x, y, tamanho.0, tamanho.1)
}

/// Posição final de uma janela ao abrir ou restaurar. Janela normal: `posicao_restaurada`.
/// Bolinha: sempre inteira dentro da área útil (`bolinha_dentro`); se o monitor salvo sumiu, vai
/// para o canto do principal. Vale também para resgatar uma janela que já existe e ficou fora da
/// tela (compare com a posição atual).
pub fn posicao_segura(
    salvo: Retangulo,
    bolinha: bool,
    monitor_salvo: Option<&str>,
    monitores: &[Monitor],
) -> (i32, i32) {
    if !bolinha {
        return posicao_restaurada(salvo, monitor_salvo, monitores);
    }
    let monitor_existe = monitores.is_empty()
        || monitor_salvo
            .is_none_or(|nome| monitores.iter().any(|m| m.nome.as_deref() == Some(nome)));
    if monitor_existe {
        bolinha_dentro(salvo, monitores)
    } else {
        canto_inferior_direito(monitores, salvo.largura, salvo.altura, 0)
            .unwrap_or((salvo.x, salvo.y))
    }
}

/// Uma janela a abrir na inicialização do app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AberturaInicial {
    pub rotulo: String,
    pub tipo: TipoJanela,
    pub nota_id: Option<String>,
}

/// Janelas a abrir quando o app inicia: com `restaurar`, as que estavam abertas na última sessão;
/// com `abrir_foco`, também o widget de Foco, mesmo que estivesse fechado. Cada rótulo aparece
/// uma vez (o Foco que já estava aberto não é duplicado). O Foco vai por último.
pub fn janelas_para_iniciar(
    janelas: &[EstadoJanela],
    restaurar: bool,
    abrir_foco: bool,
) -> Vec<AberturaInicial> {
    let mut lista: Vec<AberturaInicial> = Vec::new();
    if restaurar {
        for janela in janelas.iter().filter(|j| j.aberta) {
            if lista.iter().all(|a| a.rotulo != janela.rotulo) {
                lista.push(AberturaInicial {
                    rotulo: janela.rotulo.clone(),
                    tipo: janela.tipo,
                    nota_id: janela.nota_id.clone(),
                });
            }
        }
    }
    if abrir_foco && lista.iter().all(|a| a.rotulo != ROTULO_FOCO) {
        lista.push(AberturaInicial {
            rotulo: ROTULO_FOCO.to_string(),
            tipo: TipoJanela::Foco,
            nota_id: None,
        });
    }
    lista
}

/// Nova posição para mudar o tamanho mantendo o canto inferior direito no mesmo lugar.
pub fn ancorar_baixo_direita(atual: Retangulo, nova_largura: i32, nova_altura: i32) -> (i32, i32) {
    (
        atual.x + atual.largura - nova_largura,
        atual.y + atual.altura - nova_altura,
    )
}

/// Nova posição para mudar o tamanho mantendo o canto superior direito no mesmo lugar: a janela
/// cresce para baixo e para a esquerda.
pub fn ancorar_cima_direita(atual: Retangulo, nova_largura: i32, _nova_altura: i32) -> (i32, i32) {
    (atual.x + atual.largura - nova_largura, atual.y)
}

/// Área útil do monitor em que o ponto cai; sem nenhum, a do principal.
pub fn area_do_ponto(monitores: &[Monitor], px: i32, py: i32) -> Option<Retangulo> {
    monitores
        .iter()
        .find(|m| m.area.contem(px, py))
        .or_else(|| principal(monitores))
        .map(|m| m.area)
}

/// Como `ancorar_cima_direita`, mas, se o retângulo novo (`nova_largura` x `nova_altura`) não
/// couber na `area`, desloca a janela o mínimo necessário: para cima se passaria da borda
/// inferior e para a direita se passaria da borda esquerda (e, por fim, o que passar da borda
/// direita ou de cima volta para dentro). Se a janela for maior que a área, vale o canto
/// superior esquerdo da área.
pub fn ancorar_cima_direita_cabendo(
    atual: Retangulo,
    nova_largura: i32,
    nova_altura: i32,
    area: Option<Retangulo>,
) -> (i32, i32) {
    let (mut x, mut y) = ancorar_cima_direita(atual, nova_largura, nova_altura);
    let Some(area) = area else {
        return (x, y);
    };
    let direita = area.x + area.largura;
    let baixo = area.y + area.altura;
    if x + nova_largura > direita {
        x = direita - nova_largura;
    }
    if y + nova_altura > baixo {
        y = baixo - nova_altura;
    }
    (x.max(area.x), y.max(area.y))
}

#[cfg(test)]
mod testes {
    use super::*;

    /// Largura e altura (físicas, a 100%) da janela da bolinha.
    const L: i32 = TAMANHO_BOLINHA.0 as i32;
    const A: i32 = TAMANHO_BOLINHA.1 as i32;

    fn dois_monitores() -> Vec<Monitor> {
        vec![
            Monitor {
                nome: Some("\\\\.\\DISPLAY1".to_string()),
                area: Retangulo::novo(0, 0, 1920, 1080),
                principal: true,
            },
            Monitor {
                nome: Some("\\\\.\\DISPLAY2".to_string()),
                area: Retangulo::novo(1920, 0, 1280, 1024),
                principal: false,
            },
        ]
    }

    #[test]
    fn posicao_valida_no_monitor_salvo_e_mantida() {
        let salvo = Retangulo::novo(2000, 100, 300, 320);
        let pos = posicao_restaurada(salvo, Some("\\\\.\\DISPLAY2"), &dois_monitores());
        assert_eq!(pos, (2000, 100));
    }

    #[test]
    fn monitor_salvo_ausente_vai_para_o_canto_do_principal() {
        let salvo = Retangulo::novo(2000, 100, 300, 320);
        let so_o_principal = vec![dois_monitores().remove(0)];
        let pos = posicao_restaurada(salvo, Some("\\\\.\\DISPLAY2"), &so_o_principal);
        assert_eq!(pos, (1920 - 300 - MARGEM, 1080 - 320 - MARGEM));
    }

    #[test]
    fn posicao_fora_de_todos_os_monitores_vai_para_o_canto() {
        let salvo = Retangulo::novo(5000, 4000, 320, 190);
        let pos = posicao_restaurada(salvo, None, &dois_monitores());
        assert_eq!(pos, (1920 - 320 - MARGEM, 1080 - 190 - MARGEM));
    }

    #[test]
    fn sem_monitores_a_posicao_salva_e_devolvida() {
        let salvo = Retangulo::novo(10, 20, 300, 320);
        assert_eq!(posicao_restaurada(salvo, None, &[]), (10, 20));
    }

    #[test]
    fn monitor_principal_e_o_marcado_ou_o_primeiro() {
        let mut monitores = dois_monitores();
        monitores[0].principal = false;
        monitores[1].principal = true;
        let pos = canto_inferior_direito(&monitores, 300, 320, 0).unwrap();
        assert_eq!(pos, (1920 + 1280 - 300 - MARGEM, 1024 - 320 - MARGEM));
        monitores[1].principal = false;
        let pos = canto_inferior_direito(&monitores, 300, 320, 0).unwrap();
        assert_eq!(pos.0, 1920 - 300 - MARGEM);
    }

    #[test]
    fn cascata_desloca_e_nunca_sai_do_monitor() {
        let a = canto_inferior_direito(&dois_monitores(), 300, 320, 0).unwrap();
        let b = canto_inferior_direito(&dois_monitores(), 300, 320, 1).unwrap();
        assert_eq!((a.0 - b.0, a.1 - b.1), (PASSO_CASCATA, PASSO_CASCATA));
        let pequeno = vec![Monitor {
            nome: None,
            area: Retangulo::novo(0, 0, 400, 400),
            principal: true,
        }];
        let pos = canto_inferior_direito(&pequeno, 380, 380, 7).unwrap();
        assert!(pos.0 >= 0 && pos.1 >= 0);
    }

    #[test]
    fn ancora_mantem_o_canto_inferior_direito() {
        let atual = Retangulo::novo(1000, 700, L, A);
        let (x, y) = ancorar_baixo_direita(atual, 300, 320);
        assert_eq!((x + 300, y + 320), (1000 + L, 700 + A));
        let (x2, y2) = ancorar_baixo_direita(Retangulo::novo(x, y, 300, 320), L, A);
        assert_eq!((x2, y2), (1000, 700));
    }

    #[test]
    fn ancora_cima_direita_cresce_para_baixo_e_para_a_esquerda() {
        let bolinha = Retangulo::novo(1000, 300, L, A);
        let (x, y) = ancorar_cima_direita(bolinha, 300, 320);
        assert_eq!((x, y), (880, 300));
        // O canto superior direito não se mexe.
        assert_eq!((x + 300, y), (1000 + L, 300));
        // Voltar ao tamanho da bolinha a partir do card devolve a posição dela.
        let (x2, y2) = ancorar_cima_direita(Retangulo::novo(x, y, 300, 320), L, A);
        assert_eq!((x2, y2), (1000, 300));
    }

    #[test]
    fn cabendo_na_area_a_posicao_nao_muda() {
        let area = Some(Retangulo::novo(0, 0, 1920, 1040));
        let bolinha = Retangulo::novo(1000, 300, L, A);
        assert_eq!(
            ancorar_cima_direita_cabendo(bolinha, 300, 320, area),
            ancorar_cima_direita(bolinha, 300, 320)
        );
        assert_eq!(
            ancorar_cima_direita_cabendo(bolinha, 300, 320, None),
            (880, 300)
        );
    }

    #[test]
    fn passando_da_borda_inferior_sobe_o_minimo() {
        let area = Some(Retangulo::novo(0, 0, 1920, 1040));
        // Bolinha perto do fundo da área: o card de 320 sairia por baixo.
        let bolinha = Retangulo::novo(1000, 900, L, A);
        let (x, y) = ancorar_cima_direita_cabendo(bolinha, 300, 320, area);
        assert_eq!((x, y), (880, 1040 - 320));
        // A janela inteira cabe, encostada no fundo.
        assert_eq!(y + 320, 1040);
    }

    #[test]
    fn passando_da_borda_esquerda_desloca_para_a_direita() {
        let area = Some(Retangulo::novo(0, 0, 1920, 1040));
        let bolinha = Retangulo::novo(100, 300, L, A);
        let (x, y) = ancorar_cima_direita_cabendo(bolinha, 300, 320, area);
        assert_eq!((x, y), (0, 300));
    }

    #[test]
    fn canto_inferior_esquerdo_ajusta_os_dois_eixos() {
        let area = Some(Retangulo::novo(0, 0, 1920, 1040));
        let bolinha = Retangulo::novo(24, 980, L, A);
        assert_eq!(
            ancorar_cima_direita_cabendo(bolinha, 300, 320, area),
            (0, 720)
        );
    }

    #[test]
    fn area_com_origem_negativa_e_respeitada() {
        // Monitor à esquerda do principal.
        let area = Some(Retangulo::novo(-1920, 0, 1920, 1040));
        let bolinha = Retangulo::novo(-1900, 990, L, A);
        let (x, y) = ancorar_cima_direita_cabendo(bolinha, 300, 320, area);
        assert_eq!((x, y), (-1920, 720));
    }

    #[test]
    fn passando_da_borda_direita_volta_para_dentro() {
        let area = Some(Retangulo::novo(0, 0, 1000, 800));
        // Bolinha encostada além da direita: o card não pode sair por ali.
        let bolinha = Retangulo::novo(990, 100, L, A);
        let (x, _) = ancorar_cima_direita_cabendo(bolinha, 300, 320, area);
        assert_eq!(x + 300, 1000);
    }

    #[test]
    fn janela_maior_que_a_area_fica_no_canto_superior_esquerdo() {
        let area = Some(Retangulo::novo(0, 0, 200, 200));
        let bolinha = Retangulo::novo(100, 100, L, A);
        assert_eq!(
            ancorar_cima_direita_cabendo(bolinha, 300, 320, area),
            (0, 0)
        );
    }

    #[test]
    fn area_do_ponto_acha_o_monitor_ou_cai_no_principal() {
        let monitores = dois_monitores();
        assert_eq!(
            area_do_ponto(&monitores, 2000, 100),
            Some(Retangulo::novo(1920, 0, 1280, 1024))
        );
        assert_eq!(
            area_do_ponto(&monitores, 50, 50),
            Some(Retangulo::novo(0, 0, 1920, 1080))
        );
        // Fora de todos: o principal.
        assert_eq!(
            area_do_ponto(&monitores, 9000, 9000),
            Some(Retangulo::novo(0, 0, 1920, 1080))
        );
        assert_eq!(area_do_ponto(&[], 0, 0), None);
    }

    /// Monitor principal 1920x1080 com a barra de tarefas de 48 px (área útil de 1032 px).
    fn monitor_do_usuario() -> Vec<Monitor> {
        vec![Monitor {
            nome: Some("\\\\.\\DISPLAY1".to_string()),
            area: Retangulo::novo(0, 0, 1920, 1032),
            principal: true,
        }]
    }

    /// Canto inferior direito do monitor do usuário para uma bolinha: o destino de quem está fora.
    const CANTO: (i32, i32) = (1920 - L - MARGEM, 1032 - A - MARGEM);
    const DISPLAY1: Option<&str> = Some("\\\\.\\DISPLAY1");
    const DISPLAY9: Option<&str> = Some("\\\\.\\DISPLAY9");

    #[test]
    fn bolinha_gravada_fora_da_tela_volta_para_o_canto_do_principal() {
        // Estado parecido com o do defeito original: bolinha gravada em x=1937, além dos 1920 px.
        let salvo = Retangulo::novo(1937, 487, L, A);
        let monitores = monitor_do_usuario();
        assert_eq!(posicao_restaurada(salvo, DISPLAY1, &monitores), CANTO);
        assert_eq!(posicao_segura(salvo, true, DISPLAY1, &monitores), CANTO);
        assert_eq!(bolinha_dentro(salvo, &monitores), CANTO);
    }

    #[test]
    fn janela_com_o_centro_dentro_mas_quase_toda_fora_nao_vale() {
        // Antes valia só o centro: y=990 tem o centro (1018) dentro e só 42 dos 56 px visíveis.
        let monitores = monitor_do_usuario();
        let quase_fora = Retangulo::novo(1000, 990, L, A);
        assert!(quase_fora.contem(quase_fora.x + L / 2, quase_fora.y + A / 2));
        assert!(!visivel_com_folga(quase_fora, monitores[0].area));
        assert_eq!(posicao_restaurada(quase_fora, None, &monitores), CANTO);
        // A bolinha, com o centro dentro, só é puxada para dentro (não pula para o canto).
        assert_eq!(
            posicao_segura(quase_fora, true, None, &monitores),
            (1000, 1032 - A)
        );
        // Monitor salvo que sumiu: a bolinha vai para o canto do principal.
        assert_eq!(
            posicao_segura(quase_fora, true, DISPLAY9, &monitores),
            CANTO
        );
    }

    #[test]
    fn bolinha_com_folga_mas_parcialmente_fora_e_puxada_para_dentro() {
        let monitores = monitor_do_usuario();
        // 50 px visíveis (folga ok): a posição de restauração vale, mas a bolinha entra inteira.
        let parcial = Retangulo::novo(1870, 487, L, A);
        assert_eq!(posicao_restaurada(parcial, None, &monitores), (1870, 487));
        assert_eq!(
            posicao_segura(parcial, true, None, &monitores),
            (1920 - L, 487)
        );
        // Janela normal na mesma posição só precisa da folga.
        assert_eq!(
            posicao_segura(parcial, false, None, &monitores),
            (1870, 487)
        );
        // Dentro: não muda.
        let dentro = Retangulo::novo(1920 - L, 1032 - A, L, A);
        assert_eq!(
            posicao_segura(dentro, true, None, &monitores),
            (1920 - L, 1032 - A)
        );
    }

    #[test]
    fn reduzir_card_arrastado_para_a_borda_nao_deixa_a_bolinha_fora_da_tela() {
        let monitores = monitor_do_usuario();
        // Card de 320x288 arrastado para a direita: só o centro precisa estar na tela, então a
        // borda direita (1993) passa de 1920. O canto inferior direito vira a bolinha.
        let card = Retangulo::novo(1673, 255, 320, 288);
        assert!(monitores[0]
            .area
            .contem(card.x + card.largura / 2, card.y + card.altura / 2));
        // Conta sem salvaguarda: a pílula sairia 73 px da tela.
        assert_eq!(ancorar_baixo_direita(card, L, A), (1813, 487));
        // Com a salvaguarda a bolinha fica inteira na área útil.
        let (x, y) = reduzir_para_bolinha(card, (L, A), &monitores);
        assert_eq!((x, y), (1920 - L, 487));
        assert!(x + L <= 1920 && y + A <= 1032);
    }

    #[test]
    fn reduzir_card_embaixo_da_area_util_sobe_a_bolinha() {
        let monitores = monitor_do_usuario();
        // Card pendurado para baixo da barra de tarefas (centro ainda na tela).
        let card = Retangulo::novo(1000, 900, 320, 288);
        assert_eq!(ancorar_baixo_direita(card, L, A), (1140, 1132));
        assert_eq!(
            reduzir_para_bolinha(card, (L, A), &monitores),
            (1140, 1032 - A)
        );
    }

    #[test]
    fn reduzir_card_normal_dentro_da_tela_nao_muda_a_conta() {
        let monitores = monitor_do_usuario();
        let card = Retangulo::novo(1576, 720, 320, 288);
        assert_eq!(
            reduzir_para_bolinha(card, (L, A), &monitores),
            ancorar_baixo_direita(card, L, A)
        );
        assert_eq!(reduzir_para_bolinha(card, (L, A), &monitores), (1716, 952));
        // Sem monitores não há com o que comparar: vale a conta.
        assert_eq!(reduzir_para_bolinha(card, (L, A), &[]), (1716, 952));
    }

    #[test]
    fn bolinha_no_meio_de_dois_monitores_fica_no_que_tem_mais_dela() {
        let monitores = dois_monitores();
        // 120 px no principal (que acaba em 1920) e 60 no segundo: fica no principal.
        let bolinha = Retangulo::novo(1800, 300, L, A);
        assert_eq!(bolinha_dentro(bolinha, &monitores), (1920 - L, 300));
        // 70 px no principal e 110 no segundo: vai para dentro do segundo.
        let bolinha = Retangulo::novo(1850, 300, L, A);
        assert_eq!(bolinha_dentro(bolinha, &monitores), (1920, 300));
    }

    #[test]
    fn bolinha_antiga_de_56_px_migra_para_a_pilula_mantendo_o_canto_superior_direito() {
        let monitores = monitor_do_usuario();
        // O estado do usuário: janela `foco` com bolinha: true e 56x56 gravado.
        let antiga = Retangulo::novo(1800, 487, 56, 56);
        let nova = bolinha_restaurada(antiga, (L, A), DISPLAY1, &monitores);
        assert_eq!((nova.largura, nova.altura), (L, A));
        // O canto superior direito (1856, 487) não se mexe: a pílula cresce para a esquerda.
        assert_eq!((nova.x + nova.largura, nova.y), (1856, 487));
        assert_eq!((nova.x, nova.y), (1676, 487));
        // Gravada no canto de sempre (1840, 976): continua dentro da área útil.
        let no_canto = bolinha_restaurada(
            Retangulo::novo(1840, 976, 56, 56),
            (L, A),
            DISPLAY1,
            &monitores,
        );
        assert_eq!(no_canto, Retangulo::novo(1716, 976, L, A));
        assert!(no_canto.x + no_canto.largura <= 1920 && no_canto.y + no_canto.altura <= 1032);
    }

    #[test]
    fn migracao_da_bolinha_nunca_deixa_a_pilula_fora_do_monitor() {
        let monitores = monitor_do_usuario();
        // Perto da borda esquerda: 56 px em x=100 viram uma pílula que sairia por x=-24.
        let r = bolinha_restaurada(
            Retangulo::novo(100, 300, 56, 56),
            (L, A),
            DISPLAY1,
            &monitores,
        );
        assert_eq!((r.x, r.y), (0, 300));
        // Canto direito além da tela (o defeito antigo, x=1937): a pílula entra inteira.
        let parcial = bolinha_restaurada(
            Retangulo::novo(1937, 487, 56, 56),
            (L, A),
            DISPLAY1,
            &monitores,
        );
        assert_eq!((parcial.x, parcial.y), (1920 - L, 487));
        // De vez fora de qualquer monitor: vai para o canto do principal.
        let fora = bolinha_restaurada(
            Retangulo::novo(2100, 487, 56, 56),
            (L, A),
            DISPLAY1,
            &monitores,
        );
        assert_eq!((fora.x, fora.y), CANTO);
        // Monitor gravado que sumiu: também para o canto.
        let sem_monitor = bolinha_restaurada(
            Retangulo::novo(1800, 487, 56, 56),
            (L, A),
            DISPLAY9,
            &monitores,
        );
        assert_eq!((sem_monitor.x, sem_monitor.y), CANTO);
        // Embaixo da área útil: sobe o necessário.
        let baixo = bolinha_restaurada(
            Retangulo::novo(1800, 1010, 56, 56),
            (L, A),
            DISPLAY1,
            &monitores,
        );
        assert_eq!(baixo.y + baixo.altura, 1032);
    }

    #[test]
    fn migracao_com_escala_de_tela_usa_o_tamanho_fisico() {
        // 150%: 56 lógicos são 84 físicos, e a pílula, 270x84.
        let monitores = vec![Monitor {
            nome: Some("\\\\.\\DISPLAY1".to_string()),
            area: Retangulo::novo(0, 0, 2880, 1620),
            principal: true,
        }];
        let r = bolinha_restaurada(
            Retangulo::novo(2000, 400, 84, 84),
            (270, 84),
            DISPLAY1,
            &monitores,
        );
        assert_eq!(r, Retangulo::novo(2000 + 84 - 270, 400, 270, 84));
    }

    #[test]
    fn migracao_e_idempotente_no_tamanho_novo() {
        let monitores = monitor_do_usuario();
        let ja_nova = Retangulo::novo(1500, 300, L, A);
        let uma_vez = bolinha_restaurada(ja_nova, (L, A), DISPLAY1, &monitores);
        assert_eq!(uma_vez, ja_nova);
        assert_eq!(
            bolinha_restaurada(uma_vez, (L, A), DISPLAY1, &monitores),
            uma_vez
        );
    }

    #[test]
    fn manter_dentro_desloca_o_minimo_e_respeita_origem_negativa() {
        let area = Retangulo::novo(-1920, 0, 1920, 1040);
        assert_eq!(
            manter_dentro(Retangulo::novo(-30, 1000, 56, 56), area),
            (-56, 984)
        );
        assert_eq!(
            manter_dentro(Retangulo::novo(-2000, -10, 56, 56), area),
            (-1920, 0)
        );
        // Maior que a área: canto superior esquerdo.
        assert_eq!(
            manter_dentro(
                Retangulo::novo(50, 50, 300, 300),
                Retangulo::novo(0, 0, 200, 200)
            ),
            (0, 0)
        );
    }

    #[test]
    fn folga_exige_a_janela_inteira_quando_ela_e_menor_que_o_minimo() {
        let area = Retangulo::novo(0, 0, 1000, 800);
        let pequena = Retangulo::novo(990, 100, 40, 40);
        assert!(!visivel_com_folga(pequena, area));
        assert!(visivel_com_folga(Retangulo::novo(960, 100, 40, 40), area));
        // Card de 320x288: 48 px visíveis em cada eixo bastam.
        assert!(visivel_com_folga(Retangulo::novo(952, 100, 320, 288), area));
        assert!(!visivel_com_folga(
            Retangulo::novo(953, 100, 320, 288),
            area
        ));
        assert_eq!(
            Retangulo::novo(0, 0, 10, 10).sobreposicao(&Retangulo::novo(20, 20, 10, 10)),
            (0, 0)
        );
    }

    fn estado_da_janela(rotulo: &str, tipo: TipoJanela, aberta: bool) -> EstadoJanela {
        EstadoJanela {
            rotulo: rotulo.to_string(),
            tipo,
            nota_id: (tipo == TipoJanela::Nota).then(|| "Minha nota".to_string()),
            x: 0,
            y: 0,
            largura: TAMANHO_BOLINHA.0,
            altura: TAMANHO_BOLINHA.1,
            largura_normal: None,
            altura_normal: None,
            monitor: None,
            aberta,
            fixada: true,
            protegida: false,
            protecao_suportada: false,
            bolinha: false,
        }
    }

    fn rotulos(lista: &[AberturaInicial]) -> Vec<&str> {
        lista.iter().map(|a| a.rotulo.as_str()).collect()
    }

    #[test]
    fn inicio_abre_o_foco_mesmo_que_estivesse_fechado() {
        let estado = vec![
            estado_da_janela("sticky-minha-nota", TipoJanela::Nota, true),
            estado_da_janela("foco", TipoJanela::Foco, false),
        ];
        let lista = janelas_para_iniciar(&estado, true, true);
        assert_eq!(rotulos(&lista), vec!["sticky-minha-nota", "foco"]);
        assert_eq!(lista[0].nota_id.as_deref(), Some("Minha nota"));
        assert_eq!(lista[1].tipo, TipoJanela::Foco);
        assert_eq!(lista[1].nota_id, None);
    }

    #[test]
    fn inicio_nao_duplica_o_foco_que_a_restauracao_ja_reabriu() {
        let estado = vec![estado_da_janela("foco", TipoJanela::Foco, true)];
        let lista = janelas_para_iniciar(&estado, true, true);
        assert_eq!(rotulos(&lista), vec!["foco"]);
    }

    #[test]
    fn inicio_sem_a_opcao_so_restaura_as_que_estavam_abertas() {
        let estado = vec![
            estado_da_janela("sticky-minha-nota", TipoJanela::Nota, true),
            estado_da_janela("foco", TipoJanela::Foco, false),
        ];
        let lista = janelas_para_iniciar(&estado, true, false);
        assert_eq!(rotulos(&lista), vec!["sticky-minha-nota"]);
        // Nem restaurar nem abrir o Foco: nada.
        assert!(janelas_para_iniciar(&estado, false, false).is_empty());
    }

    #[test]
    fn inicio_abre_o_foco_mesmo_sem_restaurar_as_janelas() {
        let estado = vec![estado_da_janela(
            "sticky-minha-nota",
            TipoJanela::Nota,
            true,
        )];
        let lista = janelas_para_iniciar(&estado, false, true);
        assert_eq!(rotulos(&lista), vec!["foco"]);
        // Primeira execução do app: sem estado nenhum, o Foco abre.
        assert_eq!(
            rotulos(&janelas_para_iniciar(&[], true, true)),
            vec!["foco"]
        );
    }

    #[test]
    fn tamanhos_padrao_seguem_o_adr() {
        assert_eq!(tamanho_padrao(TipoJanela::Nota), (300.0, 320.0));
        assert_eq!(tamanho_padrao(TipoJanela::Foco), (320.0, 190.0));
        assert_eq!(TAMANHO_BOLINHA, (180.0, 56.0));
    }

    /// Valor de `export const NOME = <número>;` no código TypeScript.
    fn constante_ts(codigo: &str, nome: &str) -> f64 {
        let marca = format!("export const {nome} = ");
        let resto = codigo
            .split(&marca)
            .nth(1)
            .unwrap_or_else(|| panic!("`{nome}` não existe em geometriaFoco.ts"));
        resto
            .split(';')
            .next()
            .and_then(|valor| valor.trim().parse().ok())
            .unwrap_or_else(|| panic!("`{nome}` não é um número simples em geometriaFoco.ts"))
    }

    /// Contrato com a interface: a janela da bolinha é a pílula (largura x altura) mais a margem
    /// dos dois lados, nos dois idiomas. `geometriaFoco.test.ts` confere o mesmo lendo este arquivo.
    #[test]
    fn contrato_do_tamanho_da_bolinha() {
        let caminho = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../ai-ecosystem-app/ui/src/janelas/geometriaFoco.ts");
        let codigo = std::fs::read_to_string(&caminho)
            .unwrap_or_else(|e| panic!("não consegui ler {}: {e}", caminho.display()));
        let largura = constante_ts(&codigo, "LARGURA_BOLINHA");
        let altura = constante_ts(&codigo, "ALTURA_BOLINHA");
        let margem = constante_ts(&codigo, "MARGEM_BOLINHA");
        assert_eq!(
            (largura + 2.0 * margem, altura + 2.0 * margem),
            TAMANHO_BOLINHA,
            "ui/src/janelas/geometriaFoco.ts e TAMANHO_BOLINHA (crates/sticky/src/janelas.rs) divergem"
        );
    }
}
