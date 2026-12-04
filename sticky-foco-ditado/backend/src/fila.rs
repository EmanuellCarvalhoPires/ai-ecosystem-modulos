//! Fila de Foco: leitura e gravação do `Fila de Foco.md` (ADR 0016).
//!
//! O arquivo é lido como uma lista de linhas; só as linhas de tarefa são interpretadas. Tudo o
//! mais (título, texto do usuário, comentários, seções desconhecidas) volta exatamente como
//! estava, então editar a fila pelo app nunca perde texto escrito à mão.

use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Mutex;

use ai_ecosystem_core::pastas;
use ai_ecosystem_notas::caminho::{normalizar_relativo_pasta, resolver_pasta_no_cofre};
use chrono::{DateTime, FixedOffset};

use crate::erro::{ErroSticky, ResultadoSticky};
use crate::horario;
use crate::tempo::iso_seg;
use crate::tipos::{FilaFoco, TarefaConcluida, TarefaFoco};

/// Nome do arquivo da fila, na pasta das notas adesivas.
pub const ARQUIVO_FILA: &str = "Fila de Foco.md";

/// Duração máxima de uma tarefa, em minutos (24 h).
pub const DURACAO_MAXIMA_MIN: u32 = 24 * 60;

/// Tamanho máximo, em caracteres, do título de uma tarefa.
const TITULO_MAXIMO: usize = 500;

/// Texto de um arquivo novo.
const ARQUIVO_NOVO: &str =
    "---\ntipo: fila-de-foco\n---\n# Fila de Foco\n\n## Pendentes\n\n## Concluídas\n";

/// Serializa as gravações da fila.
static BLOQUEIO: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Eq)]
enum Linha {
    Pendente(TarefaFoco),
    Concluida(TarefaConcluida),
    Texto(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Secao {
    Nenhuma,
    Pendentes,
    Concluidas,
}

/// Arquivo da fila já interpretado.
#[derive(Debug, Clone)]
struct Arquivo {
    linhas: Vec<Linha>,
    crlf: bool,
    termina_com_quebra: bool,
}

/// Fila de Foco de um cofre.
#[derive(Debug, Clone)]
pub struct Fila {
    cofre: PathBuf,
    pasta: String,
}

impl Fila {
    /// Prepara o acesso à fila; recusa pasta que sai do cofre.
    pub fn novo(cofre: impl Into<PathBuf>, pasta: &str) -> ResultadoSticky<Self> {
        let cofre = cofre.into();
        let limpa = pasta.trim().trim_matches(['/', '\\']);
        let pasta = normalizar_relativo_pasta(limpa)?;
        resolver_pasta_no_cofre(&cofre, &pasta)?;
        Ok(Self { cofre, pasta })
    }

    fn caminho(&self) -> ResultadoSticky<PathBuf> {
        Ok(resolver_pasta_no_cofre(
            &self.cofre,
            &format!("{}/{ARQUIVO_FILA}", self.pasta),
        )?)
    }

    fn ler_arquivo(&self) -> ResultadoSticky<Arquivo> {
        let caminho = self.caminho()?;
        match fs::read_to_string(&caminho) {
            Ok(texto) => Ok(interpretar(&texto)),
            Err(erro) if erro.kind() == ErrorKind::NotFound => Ok(interpretar(ARQUIVO_NOVO)),
            Err(erro) => Err(ErroSticky::Disco(format!("{}: {erro}", caminho.display()))),
        }
    }

    /// A fila como está no disco (arquivo ausente: fila vazia; nada é criado ao ler).
    pub fn ler(&self) -> ResultadoSticky<FilaFoco> {
        Ok(self.ler_arquivo()?.fila())
    }

    /// Lê, altera e grava sob o bloqueio.
    fn alterar<T>(
        &self,
        alteracao: impl FnOnce(&mut Arquivo) -> ResultadoSticky<T>,
    ) -> ResultadoSticky<(T, FilaFoco)> {
        let _guarda = BLOQUEIO.lock().unwrap_or_else(|e| e.into_inner());
        let caminho = self.caminho()?;
        let mut arquivo = self.ler_arquivo()?;
        let resultado = alteracao(&mut arquivo)?;
        if let Some(pasta) = caminho.parent() {
            fs::create_dir_all(pasta)?;
        }
        pastas::gravar_atomico(&caminho, arquivo.renderizar().as_bytes())?;
        Ok((resultado, arquivo.fila()))
    }

    /// Acrescenta uma tarefa no fim das pendentes.
    pub fn adicionar(
        &self,
        titulo: &str,
        duracao_min: Option<u32>,
        horario: Option<&str>,
    ) -> ResultadoSticky<FilaFoco> {
        let tarefa = TarefaFoco {
            titulo: validar_titulo(titulo)?,
            duracao_min: validar_duracao(duracao_min)?,
            horario: horario::validar(horario)?,
        };
        self.alterar(|arquivo| {
            arquivo.inserir_pendente(tarefa);
            Ok(())
        })
        .map(|(_, fila)| fila)
    }

    /// Troca título, timer e horário da tarefa do índice, se ela ainda tiver o título esperado
    /// (`None` em `duracao_min` ou `horario` remove o valor).
    pub fn editar(
        &self,
        indice: usize,
        titulo_esperado: &str,
        titulo: &str,
        duracao_min: Option<u32>,
        horario: Option<&str>,
    ) -> ResultadoSticky<FilaFoco> {
        let nova = TarefaFoco {
            titulo: validar_titulo(titulo)?,
            duracao_min: validar_duracao(duracao_min)?,
            horario: horario::validar(horario)?,
        };
        self.alterar(|arquivo| {
            let posicao = arquivo.posicao_da_pendente(indice, titulo_esperado)?;
            arquivo.linhas[posicao] = Linha::Pendente(nova);
            Ok(())
        })
        .map(|(_, fila)| fila)
    }

    /// Remove a tarefa do índice, se ela ainda tiver o título esperado.
    pub fn remover(&self, indice: usize, titulo_esperado: &str) -> ResultadoSticky<FilaFoco> {
        self.alterar(|arquivo| {
            let posicao = arquivo.posicao_da_pendente(indice, titulo_esperado)?;
            arquivo.linhas.remove(posicao);
            Ok(())
        })
        .map(|(_, fila)| fila)
    }

    /// Move a tarefa de `de` para `para` (limitado ao fim da lista).
    pub fn mover(
        &self,
        de: usize,
        para: usize,
        titulo_esperado: &str,
    ) -> ResultadoSticky<FilaFoco> {
        self.alterar(|arquivo| {
            arquivo.posicao_da_pendente(de, titulo_esperado)?;
            arquivo.mover_pendente(de, para);
            Ok(())
        })
        .map(|(_, fila)| fila)
    }

    /// Manda a tarefa atual para o fim das pendentes.
    pub fn pular(&self, titulo_esperado: &str) -> ResultadoSticky<FilaFoco> {
        self.alterar(|arquivo| {
            arquivo.posicao_da_pendente(0, titulo_esperado)?;
            arquivo.mover_pendente(0, usize::MAX);
            Ok(())
        })
        .map(|(_, fila)| fila)
    }

    /// Conclui a tarefa atual: sai das pendentes e entra no topo das concluídas com a data e a
    /// hora locais, o tempo gasto (minutos arredondados para cima, no mínimo 1) e o timer.
    /// `duracao_min` sobrescreve o timer da tarefa (o do timer em andamento, se foi alterado).
    pub fn concluir(
        &self,
        titulo_esperado: &str,
        gasto_seg: u64,
        duracao_min: Option<u32>,
        agora: DateTime<FixedOffset>,
    ) -> ResultadoSticky<FilaFoco> {
        self.concluir_indice(0, titulo_esperado, gasto_seg, duracao_min, agora)
    }

    /// Conclui a pendente do índice (AIE-47, tool `focus_task_update`), se ela ainda tiver o
    /// título esperado; o resto é igual a [`Fila::concluir`].
    pub fn concluir_indice(
        &self,
        indice: usize,
        titulo_esperado: &str,
        gasto_seg: u64,
        duracao_min: Option<u32>,
        agora: DateTime<FixedOffset>,
    ) -> ResultadoSticky<FilaFoco> {
        self.alterar(|arquivo| {
            let posicao = arquivo.posicao_da_pendente(indice, titulo_esperado)?;
            let Linha::Pendente(tarefa) = arquivo.linhas.remove(posicao) else {
                unreachable!("posicao_da_pendente só devolve linhas de tarefa");
            };
            arquivo.inserir_concluida(TarefaConcluida {
                titulo: tarefa.titulo,
                concluida_em: iso_seg(agora),
                gasto_min: gasto_em_minutos(gasto_seg),
                duracao_min: duracao_min.or(tarefa.duracao_min),
            });
            Ok(())
        })
        .map(|(_, fila)| fila)
    }
}

/// Minutos gastos: arredondados para cima, no mínimo 1.
pub fn gasto_em_minutos(gasto_seg: u64) -> u32 {
    let minutos = gasto_seg.div_ceil(60).max(1);
    u32::try_from(minutos).unwrap_or(u32::MAX)
}

fn validar_titulo(titulo: &str) -> ResultadoSticky<String> {
    let limpo = titulo
        .replace("<!--", "")
        .replace("-->", "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if limpo.is_empty() {
        return Err(ErroSticky::Invalido(
            "A tarefa precisa de um título.".to_string(),
        ));
    }
    if limpo.chars().count() > TITULO_MAXIMO {
        return Err(ErroSticky::Invalido(format!(
            "O título da tarefa passa de {TITULO_MAXIMO} caracteres."
        )));
    }
    Ok(limpo)
}

fn validar_duracao(duracao_min: Option<u32>) -> ResultadoSticky<Option<u32>> {
    match duracao_min {
        Some(0) => Err(ErroSticky::Invalido(
            "A duração do timer precisa ser de pelo menos 1 minuto.".to_string(),
        )),
        Some(m) if m > DURACAO_MAXIMA_MIN => Err(ErroSticky::Invalido(
            "A duração do timer passa de 24 horas.".to_string(),
        )),
        outra => Ok(outra),
    }
}

// ---- Interpretação e escrita do arquivo ----

fn interpretar(texto: &str) -> Arquivo {
    let texto = texto.strip_prefix('\u{feff}').unwrap_or(texto);
    let crlf = texto.contains("\r\n");
    let normal = texto.replace("\r\n", "\n");
    let termina_com_quebra = normal.ends_with('\n');
    let mut partes: Vec<&str> = normal.split('\n').collect();
    if termina_com_quebra {
        partes.pop();
    }

    let mut linhas = Vec::with_capacity(partes.len());
    let mut secao = Secao::Nenhuma;
    let mut no_frontmatter = partes.first().is_some_and(|l| l.trim_end() == "---");
    for (indice, linha) in partes.iter().enumerate() {
        if no_frontmatter {
            linhas.push(Linha::Texto((*linha).to_string()));
            if indice > 0 && linha.trim_end() == "---" {
                no_frontmatter = false;
            }
            continue;
        }
        let aparada = linha.trim();
        if aparada.starts_with("# ") || aparada.starts_with("## ") {
            secao = match aparada
                .trim_start_matches('#')
                .trim()
                .to_lowercase()
                .as_str()
            {
                "pendentes" => Secao::Pendentes,
                "concluídas" | "concluidas" => Secao::Concluidas,
                _ => Secao::Nenhuma,
            };
            linhas.push(Linha::Texto((*linha).to_string()));
            continue;
        }
        let interpretada = match secao {
            Secao::Pendentes => interpretar_pendente(linha).map(Linha::Pendente),
            Secao::Concluidas => interpretar_concluida(linha).map(Linha::Concluida),
            Secao::Nenhuma => None,
        };
        linhas.push(interpretada.unwrap_or_else(|| Linha::Texto((*linha).to_string())));
    }
    Arquivo {
        linhas,
        crlf,
        termina_com_quebra,
    }
}

/// Separa `texto <!-- conteudo -->` em (texto, conteúdo do comentário).
fn separar_comentario(texto: &str) -> (&str, Option<&str>) {
    let aparado = texto.trim_end();
    if let (Some(inicio), true) = (aparado.rfind("<!--"), aparado.ends_with("-->")) {
        let conteudo = &aparado[inicio + 4..aparado.len() - 3];
        return (aparado[..inicio].trim_end(), Some(conteudo.trim()));
    }
    (aparado, None)
}

/// Valor do token `chave:valor` do comentário.
fn token<'a>(comentario: &'a str, chave: &str) -> Option<&'a str> {
    comentario
        .split_whitespace()
        .find_map(|parte| parte.strip_prefix(chave)?.strip_prefix(':'))
}

fn minutos_do_token(valor: &str) -> Option<u32> {
    valor.strip_suffix('m')?.parse().ok()
}

fn interpretar_pendente(linha: &str) -> Option<TarefaFoco> {
    let texto = linha.trim_start().strip_prefix("- [ ] ")?;
    let (titulo, comentario) = separar_comentario(texto);
    let duracao = comentario
        .and_then(|c| token(c, "timer"))
        .and_then(minutos_do_token);
    let horario = comentario
        .and_then(|c| token(c, "horario"))
        .filter(|h| horario::interpretar(h).is_some())
        .map(str::to_string);
    // Comentário sem timer nem horário válidos faz parte do texto do usuário.
    let (titulo, duracao_min, horario) = if duracao.is_some() || horario.is_some() {
        (titulo.trim().to_string(), duracao, horario)
    } else {
        (texto.trim().to_string(), None, None)
    };
    if titulo.is_empty() {
        return None;
    }
    Some(TarefaFoco {
        titulo,
        duracao_min,
        horario,
    })
}

fn interpretar_concluida(linha: &str) -> Option<TarefaConcluida> {
    let aparada = linha.trim_start();
    let texto = aparada
        .strip_prefix("- [x] ")
        .or_else(|| aparada.strip_prefix("- [X] "))?;
    let (visivel, comentario) = separar_comentario(texto);
    let comentario = comentario?;
    let concluida_em = token(comentario, "concluida")?.to_string();
    let gasto_min = token(comentario, "gasto")
        .and_then(minutos_do_token)
        .unwrap_or(0);
    let duracao_min = token(comentario, "timer").and_then(minutos_do_token);

    // O texto visível é "titulo · data · N min"; o título pode ter " · " dentro.
    let mut partes = visivel.rsplitn(3, " · ");
    let (ultima, meio, resto) = (partes.next(), partes.next(), partes.next());
    let titulo = match (ultima, meio, resto) {
        (Some(u), Some(m), Some(r)) if u.trim_end().ends_with("min") && m.contains('/') => r,
        _ => visivel,
    };
    let titulo = titulo.trim().to_string();
    if titulo.is_empty() {
        return None;
    }
    Some(TarefaConcluida {
        titulo,
        concluida_em,
        gasto_min,
        duracao_min,
    })
}

fn renderizar_pendente(tarefa: &TarefaFoco) -> String {
    let mut tokens = Vec::new();
    if let Some(minutos) = tarefa.duracao_min {
        tokens.push(format!("timer:{minutos}m"));
    }
    if let Some(horario) = &tarefa.horario {
        tokens.push(format!("horario:{horario}"));
    }
    if tokens.is_empty() {
        format!("- [ ] {}", tarefa.titulo)
    } else {
        format!("- [ ] {} <!-- {} -->", tarefa.titulo, tokens.join(" "))
    }
}

fn renderizar_concluida(tarefa: &TarefaConcluida) -> String {
    let data = DateTime::parse_from_rfc3339(&tarefa.concluida_em)
        .map(|d| d.format("%d/%m/%Y %H:%M").to_string())
        .unwrap_or_else(|_| tarefa.concluida_em.clone());
    let timer = tarefa
        .duracao_min
        .map(|m| format!(" timer:{m}m"))
        .unwrap_or_default();
    format!(
        "- [x] {} · {data} · {} min <!-- concluida:{} gasto:{}m{timer} -->",
        tarefa.titulo, tarefa.gasto_min, tarefa.concluida_em, tarefa.gasto_min
    )
}

impl Arquivo {
    fn renderizar(&self) -> String {
        let quebra = if self.crlf { "\r\n" } else { "\n" };
        let mut saida = self
            .linhas
            .iter()
            .map(|linha| match linha {
                Linha::Pendente(t) => renderizar_pendente(t),
                Linha::Concluida(t) => renderizar_concluida(t),
                Linha::Texto(t) => t.clone(),
            })
            .collect::<Vec<_>>()
            .join(quebra);
        if self.termina_com_quebra {
            saida.push_str(quebra);
        }
        saida
    }

    fn fila(&self) -> FilaFoco {
        let mut fila = FilaFoco::default();
        for linha in &self.linhas {
            match linha {
                Linha::Pendente(t) => fila.pendentes.push(t.clone()),
                Linha::Concluida(t) => fila.concluidas.push(t.clone()),
                Linha::Texto(_) => {}
            }
        }
        fila
    }

    /// Posições (na lista de linhas) das tarefas pendentes, em ordem.
    fn posicoes_pendentes(&self) -> Vec<usize> {
        self.linhas
            .iter()
            .enumerate()
            .filter_map(|(i, l)| matches!(l, Linha::Pendente(_)).then_some(i))
            .collect()
    }

    /// Posição da pendente de índice `indice`, conferindo o título esperado: se a fila mudou
    /// fora do app, devolve `conflito:` e nada é gravado.
    fn posicao_da_pendente(&self, indice: usize, esperado: &str) -> ResultadoSticky<usize> {
        let posicao = self.posicoes_pendentes().get(indice).copied();
        match posicao.map(|p| &self.linhas[p]) {
            Some(Linha::Pendente(t)) if t.titulo == esperado => Ok(posicao.unwrap_or_default()),
            _ => Err(ErroSticky::Conflito(
                "a Fila de Foco mudou fora do app; recarregue a fila.".to_string(),
            )),
        }
    }

    fn mover_pendente(&mut self, de: usize, para: usize) {
        let posicoes = self.posicoes_pendentes();
        let mut tarefas: Vec<TarefaFoco> = posicoes
            .iter()
            .filter_map(|p| match &self.linhas[*p] {
                Linha::Pendente(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        if de >= tarefas.len() {
            return;
        }
        let item = tarefas.remove(de);
        tarefas.insert(para.min(tarefas.len()), item);
        for (posicao, tarefa) in posicoes.into_iter().zip(tarefas) {
            self.linhas[posicao] = Linha::Pendente(tarefa);
        }
    }

    fn cabecalho(&self, secao: Secao) -> Option<usize> {
        let alvos: &[&str] = match secao {
            Secao::Pendentes => &["pendentes"],
            Secao::Concluidas => &["concluídas", "concluidas"],
            Secao::Nenhuma => return None,
        };
        self.linhas.iter().position(|linha| match linha {
            Linha::Texto(t) => {
                let aparada = t.trim();
                aparada.starts_with("## ")
                    && alvos.contains(
                        &aparada
                            .trim_start_matches('#')
                            .trim()
                            .to_lowercase()
                            .as_str(),
                    )
            }
            _ => false,
        })
    }

    /// Cria o cabeçalho da seção se faltar e devolve a posição dele.
    fn garantir_cabecalho(&mut self, secao: Secao) -> usize {
        if let Some(posicao) = self.cabecalho(secao) {
            return posicao;
        }
        let titulo = if secao == Secao::Pendentes {
            "## Pendentes"
        } else {
            "## Concluídas"
        };
        let ponto = match (secao, self.cabecalho(Secao::Concluidas)) {
            (Secao::Pendentes, Some(concluidas)) => concluidas,
            _ => self.linhas.len(),
        };
        let novas = [
            Linha::Texto(titulo.to_string()),
            Linha::Texto(String::new()),
        ];
        if ponto == self.linhas.len() && !self.linhas.is_empty() {
            self.linhas.push(Linha::Texto(String::new()));
            self.linhas.extend(novas);
            self.termina_com_quebra = true;
            return self.linhas.len() - 2;
        }
        for (i, linha) in novas.into_iter().enumerate() {
            self.linhas.insert(ponto + i, linha);
        }
        ponto
    }

    /// Insere logo depois do cabeçalho (pulando a linha em branco que o segue).
    fn inserir_no_topo(&mut self, cabecalho: usize, linha: Linha) {
        let mut posicao = cabecalho + 1;
        if matches!(self.linhas.get(posicao), Some(Linha::Texto(t)) if t.trim().is_empty()) {
            posicao += 1;
        } else {
            self.linhas.insert(posicao, Linha::Texto(String::new()));
            posicao += 1;
        }
        self.linhas.insert(posicao, linha);
        self.separar_do_proximo_cabecalho(posicao);
    }

    fn separar_do_proximo_cabecalho(&mut self, posicao: usize) {
        if matches!(self.linhas.get(posicao + 1), Some(Linha::Texto(t)) if t.trim_start().starts_with('#'))
        {
            self.linhas.insert(posicao + 1, Linha::Texto(String::new()));
        }
    }

    fn inserir_pendente(&mut self, tarefa: TarefaFoco) {
        let cabecalho = self.garantir_cabecalho(Secao::Pendentes);
        let fim_da_secao = self
            .cabecalho(Secao::Concluidas)
            .unwrap_or(self.linhas.len());
        let ultima = self
            .posicoes_pendentes()
            .into_iter()
            .rfind(|p| *p > cabecalho && *p < fim_da_secao);
        match ultima {
            Some(posicao) => {
                self.linhas.insert(posicao + 1, Linha::Pendente(tarefa));
                self.separar_do_proximo_cabecalho(posicao + 1);
            }
            None => self.inserir_no_topo(cabecalho, Linha::Pendente(tarefa)),
        }
    }

    fn inserir_concluida(&mut self, tarefa: TarefaConcluida) {
        let cabecalho = self.garantir_cabecalho(Secao::Concluidas);
        self.inserir_no_topo(cabecalho, Linha::Concluida(tarefa));
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    const EXEMPLO: &str = "---\ntipo: fila-de-foco\n---\n# Fila de Foco\n\n## Pendentes\n\n- [ ] Revisar o PR do Clonador (DEVAT-52) <!-- timer:60m -->\n- [ ] Organizar a pasta Anexos do cofre\n\n## Concluídas\n\n- [x] Conferir pipeline #188 · 26/11/2026 09:41 · 22 min <!-- concluida:2026-11-26T09:41:00-03:00 gasto:22m timer:30m -->\n";

    fn agora(texto: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(texto).unwrap()
    }

    fn preparar(conteudo: Option<&str>) -> (tempfile::TempDir, Fila) {
        let cofre = tempfile::tempdir().unwrap();
        if let Some(texto) = conteudo {
            let pasta = cofre.path().join("Sticky Notes");
            fs::create_dir_all(&pasta).unwrap();
            fs::write(pasta.join(ARQUIVO_FILA), texto).unwrap();
        }
        let fila = Fila::novo(cofre.path(), "Sticky Notes").unwrap();
        (cofre, fila)
    }

    fn texto_no_disco(cofre: &tempfile::TempDir) -> String {
        fs::read_to_string(cofre.path().join("Sticky Notes").join(ARQUIVO_FILA)).unwrap()
    }

    fn titulos(fila: &FilaFoco) -> Vec<&str> {
        fila.pendentes.iter().map(|t| t.titulo.as_str()).collect()
    }

    #[test]
    fn le_o_exemplo_do_adr() {
        let (_cofre, fila) = preparar(Some(EXEMPLO));
        let lida = fila.ler().unwrap();
        assert_eq!(
            lida.pendentes,
            vec![
                TarefaFoco {
                    titulo: "Revisar o PR do Clonador (DEVAT-52)".to_string(),
                    duracao_min: Some(60),
                    horario: None
                },
                TarefaFoco {
                    titulo: "Organizar a pasta Anexos do cofre".to_string(),
                    duracao_min: None,
                    horario: None
                },
            ]
        );
        assert_eq!(
            lida.concluidas,
            vec![TarefaConcluida {
                titulo: "Conferir pipeline #188".to_string(),
                concluida_em: "2026-11-26T09:41:00-03:00".to_string(),
                gasto_min: 22,
                duracao_min: Some(30),
            }]
        );
    }

    #[test]
    fn arquivo_ausente_e_fila_vazia_e_nada_e_criado_ao_ler() {
        let (cofre, fila) = preparar(None);
        assert_eq!(fila.ler().unwrap(), FilaFoco::default());
        assert!(!cofre.path().join("Sticky Notes").exists());
    }

    #[test]
    fn interpretar_e_renderizar_devolve_o_mesmo_texto() {
        assert_eq!(interpretar(EXEMPLO).renderizar(), EXEMPLO);
        let com_crlf = EXEMPLO.replace('\n', "\r\n");
        assert_eq!(interpretar(&com_crlf).renderizar(), com_crlf);
        let sem_quebra_final = EXEMPLO.trim_end();
        assert_eq!(interpretar(sem_quebra_final).renderizar(), sem_quebra_final);
    }

    #[test]
    fn linhas_fora_do_formato_sao_preservadas_ao_gravar() {
        let texto = "---\ntipo: fila-de-foco\nextra: sim\n---\n# Fila de Foco\n\nMinha observação solta.\n\n## Pendentes\n\n- [ ] A\n- [x] marcada na mão\n- item sem caixa\n- [ ] B <!-- outro comentario -->\n<!-- nota oculta -->\n\n## Ideias\n\n- [ ] não é tarefa daqui\n\n## Concluídas\n\n- [x] feita sem comentário\n";
        let (cofre, fila) = preparar(Some(texto));
        let lida = fila.ler().unwrap();
        assert_eq!(titulos(&lida), vec!["A", "B <!-- outro comentario -->"]);
        assert!(lida.concluidas.is_empty());

        fila.adicionar("C", Some(15), None).unwrap();

        let gravado = texto_no_disco(&cofre);
        for preservada in [
            "extra: sim",
            "Minha observação solta.",
            "- [x] marcada na mão",
            "- item sem caixa",
            "<!-- nota oculta -->",
            "## Ideias",
            "- [ ] não é tarefa daqui",
            "- [x] feita sem comentário",
        ] {
            assert!(gravado.contains(preservada), "perdeu: {preservada}");
        }
        assert!(gravado.contains("- [ ] C <!-- timer:15m -->"));
        // A tarefa nova fica junto das pendentes, antes do cabeçalho seguinte.
        assert!(gravado.contains(
            "B <!-- outro comentario -->
- [ ] C <!-- timer:15m -->
"
        ));
        assert!(gravado.find("- [ ] C").unwrap() < gravado.find("## Ideias").unwrap());
    }

    #[test]
    fn adicionar_cria_o_arquivo_com_a_estrutura() {
        let (cofre, fila) = preparar(None);
        let depois = fila.adicionar("Primeira tarefa", Some(25), None).unwrap();
        assert_eq!(titulos(&depois), vec!["Primeira tarefa"]);
        assert_eq!(
            texto_no_disco(&cofre),
            "---\ntipo: fila-de-foco\n---\n# Fila de Foco\n\n## Pendentes\n\n- [ ] Primeira tarefa <!-- timer:25m -->\n\n## Concluídas\n"
        );
        fila.adicionar("Segunda", None, None).unwrap();
        assert!(
            texto_no_disco(&cofre).contains("<!-- timer:25m -->\n- [ ] Segunda\n\n## Concluídas")
        );
    }

    #[test]
    fn adicionar_recusa_titulo_vazio_e_duracao_invalida() {
        let (_cofre, fila) = preparar(None);
        assert!(fila.adicionar("   ", None, None).is_err());
        assert!(fila.adicionar("x", Some(0), None).is_err());
        assert!(fila
            .adicionar("x", Some(DURACAO_MAXIMA_MIN + 1), None)
            .is_err());
    }

    #[test]
    fn titulo_com_quebra_de_linha_e_marcadores_de_comentario_e_limpo() {
        let (_cofre, fila) = preparar(None);
        let depois = fila.adicionar("a\nb <!-- c -->", None, None).unwrap();
        assert_eq!(titulos(&depois), vec!["a b c"]);
    }

    #[test]
    fn editar_troca_titulo_e_timer() {
        let (_cofre, fila) = preparar(Some(EXEMPLO));
        let depois = fila
            .editar(
                1,
                "Organizar a pasta Anexos do cofre",
                "Organizar Anexos",
                Some(10),
                None,
            )
            .unwrap();
        assert_eq!(
            depois.pendentes[1],
            TarefaFoco {
                titulo: "Organizar Anexos".to_string(),
                duracao_min: Some(10),
                horario: None
            }
        );
        let sem_timer = fila
            .editar(
                0,
                "Revisar o PR do Clonador (DEVAT-52)",
                "Revisar o PR",
                None,
                None,
            )
            .unwrap();
        assert_eq!(sem_timer.pendentes[0].duracao_min, None);
    }

    #[test]
    fn horario_e_gravado_junto_do_timer_e_lido_de_volta() {
        let (cofre, fila) = preparar(Some(EXEMPLO));
        fila.adicionar("Reunião", Some(30), Some("15:30")).unwrap();
        fila.adicionar("Só horário", None, Some("08:05")).unwrap();
        let gravado = texto_no_disco(&cofre);
        assert!(gravado.contains("- [ ] Reunião <!-- timer:30m horario:15:30 -->\n"));
        assert!(gravado.contains("- [ ] Só horário <!-- horario:08:05 -->\n"));

        let lida = fila.ler().unwrap();
        assert_eq!(
            lida.pendentes[2],
            TarefaFoco {
                titulo: "Reunião".to_string(),
                duracao_min: Some(30),
                horario: Some("15:30".to_string()),
            }
        );
        assert_eq!(lida.pendentes[3].duracao_min, None);
        assert_eq!(lida.pendentes[3].horario.as_deref(), Some("08:05"));
        // Texto no disco volta idêntico depois de interpretar e renderizar.
        assert_eq!(interpretar(&gravado).renderizar(), gravado);
    }

    #[test]
    fn linha_antiga_so_com_timer_continua_valida_e_sem_horario() {
        let (_cofre, fila) = preparar(Some(EXEMPLO));
        let lida = fila.ler().unwrap();
        assert_eq!(lida.pendentes[0].duracao_min, Some(60));
        assert_eq!(lida.pendentes[0].horario, None);
        assert_eq!(interpretar(EXEMPLO).renderizar(), EXEMPLO);
    }

    #[test]
    fn horario_vem_antes_ou_depois_do_timer_e_horario_invalido_vira_texto() {
        let texto = "## Pendentes\n\n- [ ] A <!-- horario:09:00 timer:10m -->\n- [ ] B <!-- horario:25:00 -->\n- [ ] C <!-- horario:7:30 timer:5m -->\n";
        let (_cofre, fila) = preparar(Some(texto));
        let lida = fila.ler().unwrap();
        assert_eq!(lida.pendentes[0].titulo, "A");
        assert_eq!(lida.pendentes[0].duracao_min, Some(10));
        assert_eq!(lida.pendentes[0].horario.as_deref(), Some("09:00"));
        // Comentário sem timer nem horário válidos fica no texto do usuário.
        assert_eq!(lida.pendentes[1].titulo, "B <!-- horario:25:00 -->");
        assert_eq!(lida.pendentes[1].horario, None);
        // Horário malformado junto de timer válido: o timer vale, o horário é ignorado.
        assert_eq!(lida.pendentes[2].titulo, "C");
        assert_eq!(lida.pendentes[2].duracao_min, Some(5));
        assert_eq!(lida.pendentes[2].horario, None);
    }

    #[test]
    fn horario_invalido_e_recusado_ao_adicionar_e_ao_editar() {
        let (cofre, fila) = preparar(Some(EXEMPLO));
        let antes = texto_no_disco(&cofre);
        for invalido in ["24:00", "12:60", "9:00", "meio-dia"] {
            assert!(matches!(
                fila.adicionar("x", None, Some(invalido)),
                Err(ErroSticky::Invalido(_))
            ));
            assert!(matches!(
                fila.editar(
                    1,
                    "Organizar a pasta Anexos do cofre",
                    "x",
                    None,
                    Some(invalido)
                ),
                Err(ErroSticky::Invalido(_))
            ));
        }
        assert_eq!(texto_no_disco(&cofre), antes);
        // Vazio equivale a "sem horário".
        let depois = fila.adicionar("sem", None, Some("")).unwrap();
        assert_eq!(depois.pendentes[2].horario, None);
    }

    #[test]
    fn editar_troca_e_remove_o_horario() {
        let (cofre, fila) = preparar(Some(EXEMPLO));
        let titulo = "Organizar a pasta Anexos do cofre";
        let com = fila.editar(1, titulo, titulo, None, Some("17:45")).unwrap();
        assert_eq!(com.pendentes[1].horario.as_deref(), Some("17:45"));
        assert!(texto_no_disco(&cofre)
            .contains("- [ ] Organizar a pasta Anexos do cofre <!-- horario:17:45 -->"));
        let sem = fila.editar(1, titulo, titulo, None, None).unwrap();
        assert_eq!(sem.pendentes[1].horario, None);
        assert!(texto_no_disco(&cofre).contains("- [ ] Organizar a pasta Anexos do cofre\n"));
    }

    #[test]
    fn concluir_tarefa_com_horario_grava_como_antes() {
        let (cofre, fila) = preparar(None);
        fila.adicionar("Reunião", Some(30), Some("15:30")).unwrap();
        let depois = fila
            .concluir("Reunião", 600, None, agora("2026-11-26T15:40:00-03:00"))
            .unwrap();
        assert!(depois.pendentes.is_empty());
        assert_eq!(depois.concluidas[0].titulo, "Reunião");
        assert_eq!(depois.concluidas[0].duracao_min, Some(30));
        assert!(!texto_no_disco(&cofre).contains("horario:"));
    }

    #[test]
    fn titulo_esperado_diferente_devolve_conflito_sem_gravar() {
        let (cofre, fila) = preparar(Some(EXEMPLO));
        let antes = texto_no_disco(&cofre);
        let erros = [
            fila.editar(0, "outro", "x", None, None).unwrap_err(),
            fila.remover(0, "outro").unwrap_err(),
            fila.mover(0, 1, "outro").unwrap_err(),
            fila.pular("outro").unwrap_err(),
            fila.concluir("outro", 60, None, agora("2026-11-26T10:00:00-03:00"))
                .unwrap_err(),
            fila.remover(9, "Organizar a pasta Anexos do cofre")
                .unwrap_err(),
        ];
        for erro in erros {
            assert!(matches!(erro, ErroSticky::Conflito(_)), "{erro}");
        }
        assert_eq!(texto_no_disco(&cofre), antes);
    }

    #[test]
    fn remover_tira_so_a_linha_da_tarefa() {
        let (cofre, fila) = preparar(Some(EXEMPLO));
        let depois = fila
            .remover(0, "Revisar o PR do Clonador (DEVAT-52)")
            .unwrap();
        assert_eq!(titulos(&depois), vec!["Organizar a pasta Anexos do cofre"]);
        assert!(!texto_no_disco(&cofre).contains("Revisar o PR"));
    }

    #[test]
    fn mover_reordena_e_limita_ao_fim() {
        let (_cofre, fila) = preparar(Some(EXEMPLO));
        fila.adicionar("C", None, None).unwrap();
        let depois = fila
            .mover(0, 2, "Revisar o PR do Clonador (DEVAT-52)")
            .unwrap();
        assert_eq!(
            titulos(&depois),
            vec![
                "Organizar a pasta Anexos do cofre",
                "C",
                "Revisar o PR do Clonador (DEVAT-52)"
            ]
        );
        let depois = fila
            .mover(2, 0, "Revisar o PR do Clonador (DEVAT-52)")
            .unwrap();
        assert_eq!(
            depois.pendentes[0].titulo,
            "Revisar o PR do Clonador (DEVAT-52)"
        );
        let depois = fila
            .mover(0, 99, "Revisar o PR do Clonador (DEVAT-52)")
            .unwrap();
        assert_eq!(
            depois.pendentes[2].titulo,
            "Revisar o PR do Clonador (DEVAT-52)"
        );
    }

    #[test]
    fn pular_manda_a_atual_para_o_fim() {
        let (_cofre, fila) = preparar(Some(EXEMPLO));
        let depois = fila.pular("Revisar o PR do Clonador (DEVAT-52)").unwrap();
        assert_eq!(
            titulos(&depois),
            vec![
                "Organizar a pasta Anexos do cofre",
                "Revisar o PR do Clonador (DEVAT-52)"
            ]
        );
        assert_eq!(depois.pendentes[1].duracao_min, Some(60));
    }

    #[test]
    fn concluir_vai_para_o_topo_das_concluidas_com_data_gasto_e_timer() {
        let (cofre, fila) = preparar(Some(EXEMPLO));
        let depois = fila
            .concluir(
                "Revisar o PR do Clonador (DEVAT-52)",
                61,
                None,
                agora("2026-11-26T14:05:30-03:00"),
            )
            .unwrap();
        assert_eq!(titulos(&depois), vec!["Organizar a pasta Anexos do cofre"]);
        assert_eq!(depois.concluidas.len(), 2);
        assert_eq!(
            depois.concluidas[0],
            TarefaConcluida {
                titulo: "Revisar o PR do Clonador (DEVAT-52)".to_string(),
                concluida_em: "2026-11-26T14:05:30-03:00".to_string(),
                gasto_min: 2,
                duracao_min: Some(60),
            }
        );
        let gravado = texto_no_disco(&cofre);
        assert!(gravado.contains(
            "- [x] Revisar o PR do Clonador (DEVAT-52) · 26/11/2026 14:05 · 2 min <!-- concluida:2026-11-26T14:05:30-03:00 gasto:2m timer:60m -->\n- [x] Conferir pipeline #188"
        ));
        // E o que foi gravado volta igual quando relido.
        assert_eq!(fila.ler().unwrap(), depois);
    }

    #[test]
    fn gasto_arredonda_para_cima_com_minimo_de_um() {
        assert_eq!(gasto_em_minutos(0), 1);
        assert_eq!(gasto_em_minutos(1), 1);
        assert_eq!(gasto_em_minutos(60), 1);
        assert_eq!(gasto_em_minutos(61), 2);
        assert_eq!(gasto_em_minutos(22 * 60 - 1), 22);
    }

    #[test]
    fn duracao_do_timer_em_andamento_sobrescreve_a_da_tarefa() {
        let (_cofre, fila) = preparar(Some(EXEMPLO));
        let depois = fila
            .concluir(
                "Revisar o PR do Clonador (DEVAT-52)",
                600,
                Some(90),
                agora("2026-11-26T14:00:00-03:00"),
            )
            .unwrap();
        assert_eq!(depois.concluidas[0].duracao_min, Some(90));
    }

    #[test]
    fn concluida_sem_timer_nao_grava_o_token() {
        let (cofre, fila) = preparar(Some(EXEMPLO));
        fila.concluir(
            "Revisar o PR do Clonador (DEVAT-52)",
            60,
            None,
            agora("2026-11-26T14:00:00-03:00"),
        )
        .unwrap();
        fila.concluir(
            "Organizar a pasta Anexos do cofre",
            60,
            None,
            agora("2026-11-26T15:00:00-03:00"),
        )
        .unwrap();
        let gravado = texto_no_disco(&cofre);
        assert!(gravado.contains("gasto:1m -->\n- [x] Revisar"));
    }

    #[test]
    fn titulo_com_ponto_medio_continua_inteiro() {
        let (_cofre, fila) = preparar(None);
        fila.adicionar("Ler A · B", None, None).unwrap();
        fila.concluir("Ler A · B", 60, None, agora("2026-11-26T09:00:00-03:00"))
            .unwrap();
        let lida = fila.ler().unwrap();
        assert_eq!(lida.concluidas[0].titulo, "Ler A · B");
    }

    #[test]
    fn secoes_ausentes_sao_criadas_ao_gravar() {
        let (cofre, fila) = preparar(Some("# Minha lista\n\nTexto.\n"));
        fila.adicionar("Tarefa", None, None).unwrap();
        fila.concluir("Tarefa", 30, None, agora("2026-11-26T09:00:00-03:00"))
            .unwrap();
        let gravado = texto_no_disco(&cofre);
        assert!(gravado.starts_with("# Minha lista\n\nTexto.\n"));
        let lida = fila.ler().unwrap();
        assert!(lida.pendentes.is_empty());
        assert_eq!(lida.concluidas.len(), 1);
    }

    #[test]
    fn pasta_fora_do_cofre_e_recusada() {
        let cofre = tempfile::tempdir().unwrap();
        assert!(Fila::novo(cofre.path(), "../fora").is_err());
    }
}
