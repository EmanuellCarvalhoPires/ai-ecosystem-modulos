//! Notas adesivas: um `.md` por nota na pasta configurada do cofre (ADR 0016).

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ai_ecosystem_core::pastas;
use ai_ecosystem_notas::arquivos::excluir_para_lixeira;
use ai_ecosystem_notas::caminho::{
    normalizar_relativo_pasta, resolver_no_cofre, resolver_pasta_no_cofre,
};
use ai_ecosystem_notas::TAMANHO_MAXIMO_BYTES;
use chrono::{DateTime, FixedOffset, Local};

use crate::erro::{ErroSticky, ResultadoSticky};
use crate::fila::ARQUIVO_FILA;
use crate::frontmatter::{self, Documento};
use crate::nomes::{id_valido, nome_de_arquivo, nome_unico, titulo_do_corpo};
use crate::tempo::{iso_do_arquivo, iso_ms, iso_seg};
use crate::tipos::{NotaAdesiva, COR_MAXIMA};

/// Valor do `tipo` no frontmatter de uma nota adesiva.
pub const TIPO_NOTA: &str = "sticky-note";

/// Diferença mínima, em segundos, entre a modificação do arquivo e o `atualizada_em` para
/// considerar que o arquivo foi editado fora do app.
const TOLERANCIA_EDICAO_EXTERNA_SEG: i64 = 2;

/// Serializa as gravações das notas: duas janelas salvando juntas não se atropelam.
static BLOQUEIO: Mutex<()> = Mutex::new(());

fn bloquear() -> std::sync::MutexGuard<'static, ()> {
    BLOQUEIO.lock().unwrap_or_else(|e| e.into_inner())
}

/// Notas adesivas de um cofre.
#[derive(Debug, Clone)]
pub struct Notas {
    cofre: PathBuf,
    /// Pasta relativa ao cofre, com `/`.
    pasta: String,
}

impl Notas {
    /// Prepara o acesso à pasta das notas; recusa pasta que sai do cofre.
    pub fn novo(cofre: impl Into<PathBuf>, pasta: &str) -> ResultadoSticky<Self> {
        let cofre = cofre.into();
        let limpa = pasta.trim().trim_matches(['/', '\\']);
        let pasta = normalizar_relativo_pasta(limpa)?;
        resolver_pasta_no_cofre(&cofre, &pasta)?;
        Ok(Self { cofre, pasta })
    }

    /// Pasta das notas, relativa ao cofre.
    pub fn pasta(&self) -> &str {
        &self.pasta
    }

    fn pasta_real(&self) -> ResultadoSticky<PathBuf> {
        Ok(resolver_pasta_no_cofre(&self.cofre, &self.pasta)?)
    }

    fn caminho_relativo(&self, id: &str) -> String {
        format!("{}/{id}.md", self.pasta)
    }

    fn caminho_real(&self, id: &str) -> ResultadoSticky<PathBuf> {
        if !id_valido(id) {
            return Err(ErroSticky::Invalido(format!("Id de nota inválido: {id}")));
        }
        Ok(resolver_no_cofre(&self.cofre, &self.caminho_relativo(id))?)
    }

    /// Todas as notas da pasta (inclusive as arquivadas), da mais recente para a mais antiga.
    pub fn listar(&self) -> ResultadoSticky<Vec<NotaAdesiva>> {
        let pasta = self.pasta_real()?;
        let entradas = match fs::read_dir(&pasta) {
            Ok(entradas) => entradas,
            Err(erro) if erro.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(erro) => return Err(erro.into()),
        };
        let mut notas = Vec::new();
        for entrada in entradas.flatten() {
            let caminho = entrada.path();
            let Some(nome) = caminho.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(id) = nome.strip_suffix(".md") else {
                continue;
            };
            if nome == ARQUIVO_FILA || id.starts_with('.') || !caminho.is_file() {
                continue;
            }
            // Arquivo ilegível ou de outro tipo não derruba a lista.
            if let Ok(Some(nota)) = self.ler_arquivo(id, &caminho) {
                notas.push(nota);
            }
        }
        notas.sort_by(|a, b| {
            let (ta, tb) = (instante(&a.atualizada_em), instante(&b.atualizada_em));
            tb.cmp(&ta).then_with(|| a.id.cmp(&b.id))
        });
        Ok(notas)
    }

    /// Lê uma nota pelo id.
    pub fn ler(&self, id: &str) -> ResultadoSticky<NotaAdesiva> {
        let caminho = self.caminho_real(id)?;
        self.ler_arquivo(id, &caminho)?
            .ok_or_else(|| ErroSticky::Invalido(format!("O arquivo {id} não é uma nota adesiva.")))
    }

    /// Lê o arquivo; `None` se o frontmatter diz que é outro tipo de nota.
    fn ler_arquivo(&self, id: &str, caminho: &Path) -> ResultadoSticky<Option<NotaAdesiva>> {
        let documento = ler_documento(caminho, id)?;
        if documento
            .valor("tipo")
            .is_some_and(|tipo| tipo != TIPO_NOTA)
        {
            return Ok(None);
        }
        Ok(Some(NotaAdesiva {
            id: id.to_string(),
            titulo: titulo_do_corpo(&documento.corpo),
            caminho: self.caminho_relativo(id),
            cor: cor_do_documento(&documento),
            arquivada: documento.valor("arquivada").as_deref() == Some("true"),
            criada_em: documento
                .valor("criada_em")
                .unwrap_or_else(|| iso_do_arquivo(caminho)),
            atualizada_em: atualizada_efetiva(&documento, caminho),
            corpo: documento.corpo,
        }))
    }

    /// Cria uma nota vazia (arquivo "Nota sem título", com sufixo se já existir).
    pub fn criar(
        &self,
        cor: Option<u8>,
        agora: DateTime<FixedOffset>,
    ) -> ResultadoSticky<NotaAdesiva> {
        self.criar_com_corpo("", cor, agora)
    }

    /// Cria uma nota já com o corpo (AIE-47, tool `sticky_create`). O nome do arquivo é o título
    /// saneado (primeira linha não vazia), com sufixo ` 2`, ` 3` se já existir; corpo vazio dá
    /// "Nota sem título". Nunca usa o nome do arquivo da Fila de Foco.
    pub fn criar_com_corpo(
        &self,
        corpo: &str,
        cor: Option<u8>,
        agora: DateTime<FixedOffset>,
    ) -> ResultadoSticky<NotaAdesiva> {
        let cor = cor.unwrap_or(0);
        validar_cor(cor)?;
        if corpo.len() as u64 > TAMANHO_MAXIMO_BYTES {
            return Err(ErroSticky::Invalido(
                "A nota passou do tamanho máximo de 2 MB.".to_string(),
            ));
        }
        let corpo = corpo.replace("\r\n", "\n");
        let _guarda = bloquear();
        let pasta = self.pasta_real()?;
        fs::create_dir_all(&pasta)?;
        let mut base = nome_de_arquivo(&titulo_do_corpo(&corpo));
        if ARQUIVO_FILA
            .strip_suffix(".md")
            .is_some_and(|fila| fila.eq_ignore_ascii_case(&base))
        {
            base.push_str(" 2");
        }
        let id = nome_unico(&pasta, &base);
        let mut documento = Documento {
            linhas: Some(Vec::new()),
            corpo,
        };
        documento.definir("tipo", TIPO_NOTA);
        documento.definir("cor", &cor.to_string());
        documento.definir("arquivada", "false");
        documento.definir("criada_em", &iso_seg(agora));
        documento.definir("atualizada_em", &iso_ms(agora));
        let caminho = self.caminho_real(&id)?;
        gravar(&caminho, &documento)?;
        self.ler(&id)
    }

    /// Grava o corpo. Com `versao_esperada` (o `atualizada_em` lido), recusa com `conflito:` se a
    /// nota mudou no disco depois.
    pub fn salvar(
        &self,
        id: &str,
        corpo: &str,
        versao_esperada: Option<&str>,
        agora: DateTime<FixedOffset>,
    ) -> ResultadoSticky<NotaAdesiva> {
        if corpo.len() as u64 > TAMANHO_MAXIMO_BYTES {
            return Err(ErroSticky::Invalido(
                "A nota passou do tamanho máximo de 2 MB.".to_string(),
            ));
        }
        self.alterar(id, versao_esperada, agora, |documento| {
            documento.corpo = corpo.replace("\r\n", "\n");
            Ok(())
        })
    }

    /// Troca a cor da nota.
    pub fn definir_cor(
        &self,
        id: &str,
        cor: u8,
        agora: DateTime<FixedOffset>,
    ) -> ResultadoSticky<NotaAdesiva> {
        validar_cor(cor)?;
        self.alterar(id, None, agora, |documento| {
            documento.definir("cor", &cor.to_string());
            Ok(())
        })
    }

    /// Arquiva ou desarquiva a nota.
    pub fn arquivar(
        &self,
        id: &str,
        arquivada: bool,
        agora: DateTime<FixedOffset>,
    ) -> ResultadoSticky<NotaAdesiva> {
        self.alterar(id, None, agora, |documento| {
            documento.definir("arquivada", if arquivada { "true" } else { "false" });
            Ok(())
        })
    }

    /// Move a nota para a lixeira do cofre; nunca apaga de vez.
    pub fn excluir(&self, id: &str) -> ResultadoSticky<()> {
        let _guarda = bloquear();
        self.caminho_real(id)?;
        excluir_para_lixeira(&self.cofre, &self.caminho_relativo(id))?;
        Ok(())
    }

    /// Lê, confere a versão, aplica a alteração, carimba `atualizada_em` e grava.
    fn alterar(
        &self,
        id: &str,
        versao_esperada: Option<&str>,
        agora: DateTime<FixedOffset>,
        alteracao: impl FnOnce(&mut Documento) -> ResultadoSticky<()>,
    ) -> ResultadoSticky<NotaAdesiva> {
        let _guarda = bloquear();
        let caminho = self.caminho_real(id)?;
        let mut documento = ler_documento(&caminho, id)?;
        if let Some(esperada) = versao_esperada {
            let atual = atualizada_efetiva(&documento, &caminho);
            if atual != esperada {
                return Err(ErroSticky::Conflito(format!(
                    "a nota {id} mudou no disco depois que você a abriu."
                )));
            }
        }
        alteracao(&mut documento)?;
        if documento.valor("tipo").is_none() {
            documento.definir("tipo", TIPO_NOTA);
        }
        if documento.valor("criada_em").is_none() {
            documento.definir("criada_em", &iso_do_arquivo(&caminho));
        }
        documento.definir("atualizada_em", &iso_ms(agora));
        gravar(&caminho, &documento)?;
        self.ler(id)
    }
}

fn validar_cor(cor: u8) -> ResultadoSticky<()> {
    if cor > COR_MAXIMA {
        return Err(ErroSticky::Invalido(format!(
            "Cor inválida: {cor}. Use de 0 a {COR_MAXIMA}."
        )));
    }
    Ok(())
}

fn cor_do_documento(documento: &Documento) -> u8 {
    documento
        .valor("cor")
        .and_then(|v| v.parse::<u8>().ok())
        .filter(|c| *c <= COR_MAXIMA)
        .unwrap_or(0)
}

fn ler_documento(caminho: &Path, id: &str) -> ResultadoSticky<Documento> {
    let metadados = match fs::metadata(caminho) {
        Ok(m) => m,
        Err(erro) if erro.kind() == ErrorKind::NotFound => {
            return Err(ErroSticky::NaoEncontrado(format!(
                "A nota {id} não existe."
            )))
        }
        Err(erro) => return Err(erro.into()),
    };
    if metadados.len() > TAMANHO_MAXIMO_BYTES {
        return Err(ErroSticky::Invalido(format!(
            "A nota {id} passa de 2 MB e não abre como nota adesiva."
        )));
    }
    let texto = fs::read_to_string(caminho)
        .map_err(|erro| ErroSticky::Disco(format!("{}: {erro}", caminho.display())))?;
    Ok(frontmatter::dividir(&texto))
}

fn gravar(caminho: &Path, documento: &Documento) -> ResultadoSticky<()> {
    pastas::gravar_atomico(caminho, documento.montar().as_bytes())?;
    Ok(())
}

fn instante(texto: &str) -> i64 {
    DateTime::parse_from_rfc3339(texto)
        .map(|d| d.timestamp_millis())
        .unwrap_or(0)
}

/// `atualizada_em` do frontmatter; se o arquivo foi modificado bem depois dele (edição no
/// Obsidian, por exemplo), a hora da modificação, para o controle de concorrência perceber.
fn atualizada_efetiva(documento: &Documento, caminho: &Path) -> String {
    let modificado = fs::metadata(caminho)
        .and_then(|m| m.modified())
        .ok()
        .map(|m| DateTime::<Local>::from(m).fixed_offset());
    let registrado = documento.valor("atualizada_em");
    match (registrado, modificado) {
        (Some(texto), Some(mod_)) => match DateTime::parse_from_rfc3339(&texto) {
            Ok(registrada) if (mod_ - registrada).num_seconds() > TOLERANCIA_EDICAO_EXTERNA_SEG => {
                iso_ms(mod_)
            }
            _ => texto,
        },
        (Some(texto), None) => texto,
        (None, Some(mod_)) => iso_ms(mod_),
        (None, None) => String::new(),
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::nomes::TITULO_VAZIO;

    fn agora(texto: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(texto).unwrap()
    }

    fn preparar() -> (tempfile::TempDir, Notas) {
        let cofre = tempfile::tempdir().unwrap();
        let notas = Notas::novo(cofre.path(), "Sticky Notes").unwrap();
        (cofre, notas)
    }

    #[test]
    fn pasta_fora_do_cofre_e_recusada() {
        let cofre = tempfile::tempdir().unwrap();
        assert!(Notas::novo(cofre.path(), "../fora").is_err());
        assert!(Notas::novo(cofre.path(), "C:/outra").is_err());
        assert!(Notas::novo(cofre.path(), "Sticky Notes/").is_ok());
    }

    #[test]
    fn pasta_inexistente_lista_vazio() {
        let (_cofre, notas) = preparar();
        assert!(notas.listar().unwrap().is_empty());
    }

    #[test]
    fn criar_grava_frontmatter_do_adr_e_nome_unico() {
        let (cofre, notas) = preparar();
        let a = notas
            .criar(Some(4), agora("2099-11-26T10:12:00-03:00"))
            .unwrap();
        let b = notas
            .criar(None, agora("2099-11-26T10:13:00-03:00"))
            .unwrap();

        assert_eq!(a.id, "Nota sem título");
        assert_eq!(b.id, "Nota sem título 2");
        assert_eq!(a.cor, 4);
        assert_eq!(b.cor, 0);
        assert_eq!(a.titulo, TITULO_VAZIO);
        assert_eq!(a.caminho, "Sticky Notes/Nota sem título.md");
        assert!(!a.arquivada);
        assert_eq!(a.criada_em, "2099-11-26T10:12:00-03:00");
        assert_eq!(a.atualizada_em, "2099-11-26T10:12:00.000-03:00");
        let texto =
            fs::read_to_string(cofre.path().join("Sticky Notes/Nota sem título.md")).unwrap();
        assert_eq!(
            texto,
            "---\ntipo: sticky-note\ncor: 4\narquivada: false\ncriada_em: 2099-11-26T10:12:00-03:00\natualizada_em: 2099-11-26T10:12:00.000-03:00\n---\n"
        );
    }

    #[test]
    fn criar_com_corpo_usa_o_titulo_no_nome_e_evita_a_fila() {
        let (cofre, notas) = preparar();
        let a = notas
            .criar_com_corpo(
                "# Ligar: fornecedor?

- [ ] prazo",
                Some(2),
                agora("2099-11-26T10:12:00-03:00"),
            )
            .unwrap();
        assert_eq!(a.id, "Ligar fornecedor");
        assert_eq!(a.titulo, "Ligar: fornecedor?");
        assert_eq!(a.cor, 2);
        assert_eq!(
            a.corpo,
            "# Ligar: fornecedor?

- [ ] prazo"
        );
        let b = notas
            .criar_com_corpo("Ligar fornecedor", None, agora("2099-11-26T10:13:00-03:00"))
            .unwrap();
        assert_eq!(b.id, "Ligar fornecedor 2");
        let fila = notas
            .criar_com_corpo("Fila de Foco", None, agora("2099-11-26T10:14:00-03:00"))
            .unwrap();
        assert_eq!(fila.id, "Fila de Foco 2");
        assert!(!cofre.path().join("Sticky Notes/Fila de Foco.md").exists());
        assert_eq!(notas.listar().unwrap().len(), 3);
    }

    #[test]
    fn criar_recusa_cor_invalida() {
        let (_cofre, notas) = preparar();
        let erro = notas
            .criar(Some(7), agora("2099-11-26T10:12:00-03:00"))
            .unwrap_err();
        assert!(matches!(erro, ErroSticky::Invalido(_)));
    }

    #[test]
    fn salvar_atualiza_corpo_titulo_e_versao() {
        let (_cofre, notas) = preparar();
        let criada = notas
            .criar(None, agora("2099-11-26T10:12:00-03:00"))
            .unwrap();

        let salva = notas
            .salvar(
                &criada.id,
                "# Checklist da release\r\n\r\n- [x] Conferir\r\n",
                Some(&criada.atualizada_em),
                agora("2099-11-26T10:42:13.456-03:00"),
            )
            .unwrap();

        assert_eq!(salva.titulo, "Checklist da release");
        assert_eq!(salva.corpo, "# Checklist da release\n\n- [x] Conferir\n");
        assert_eq!(salva.atualizada_em, "2099-11-26T10:42:13.456-03:00");
        assert_eq!(salva.criada_em, criada.criada_em);
        // O nome do arquivo não muda na V1.
        assert_eq!(salva.id, criada.id);
    }

    #[test]
    fn salvar_com_versao_antiga_devolve_conflito_e_nao_grava() {
        let (_cofre, notas) = preparar();
        let criada = notas
            .criar(None, agora("2099-11-26T10:12:00-03:00"))
            .unwrap();
        notas
            .salvar(
                &criada.id,
                "primeira",
                Some(&criada.atualizada_em),
                agora("2099-11-26T10:20:00-03:00"),
            )
            .unwrap();

        let erro = notas
            .salvar(
                &criada.id,
                "segunda",
                Some(&criada.atualizada_em),
                agora("2099-11-26T10:21:00-03:00"),
            )
            .unwrap_err();

        assert!(matches!(erro, ErroSticky::Conflito(_)));
        assert!(erro.to_string().starts_with("conflito:"));
        assert_eq!(notas.ler(&criada.id).unwrap().corpo, "primeira");
    }

    #[test]
    fn edicao_externa_muda_a_versao() {
        let (cofre, notas) = preparar();
        let criada = notas
            .criar(None, agora("2020-01-01T10:00:00-03:00"))
            .unwrap();
        // O frontmatter diz 2020, mas o arquivo foi gravado agora: parece edição externa.
        assert_ne!(criada.atualizada_em, "2020-01-01T10:00:00.000-03:00");
        let erro = notas
            .salvar(
                &criada.id,
                "x",
                Some("2020-01-01T10:00:00.000-03:00"),
                agora("2099-11-26T10:00:00-03:00"),
            )
            .unwrap_err();
        assert!(matches!(erro, ErroSticky::Conflito(_)));
        drop(cofre);
    }

    #[test]
    fn salvar_preserva_chaves_de_frontmatter_desconhecidas() {
        let (cofre, notas) = preparar();
        let pasta = cofre.path().join("Sticky Notes");
        fs::create_dir_all(&pasta).unwrap();
        fs::write(
            pasta.join("Minha.md"),
            "---\ntipo: sticky-note\ntags:\n  - rapida\ncor: 2\n---\nTexto\n",
        )
        .unwrap();

        let salva = notas
            .salvar(
                "Minha",
                "Novo texto\n",
                None,
                agora("2099-11-26T11:00:00-03:00"),
            )
            .unwrap();

        assert_eq!(salva.cor, 2);
        let texto = fs::read_to_string(pasta.join("Minha.md")).unwrap();
        assert!(texto.contains("tags:\n  - rapida\n"));
        assert!(texto.ends_with("---\nNovo texto\n"));
    }

    #[test]
    fn cor_e_arquivar_alteram_so_o_necessario() {
        let (_cofre, notas) = preparar();
        let criada = notas
            .criar(None, agora("2099-11-26T10:12:00-03:00"))
            .unwrap();
        notas
            .salvar(
                &criada.id,
                "Corpo",
                None,
                agora("2099-11-26T10:13:00-03:00"),
            )
            .unwrap();

        let colorida = notas
            .definir_cor(&criada.id, 6, agora("2099-11-26T10:14:00-03:00"))
            .unwrap();
        assert_eq!(colorida.cor, 6);
        assert_eq!(colorida.corpo, "Corpo");
        let arquivada = notas
            .arquivar(&criada.id, true, agora("2099-11-26T10:15:00-03:00"))
            .unwrap();
        assert!(arquivada.arquivada);
        assert_eq!(arquivada.cor, 6);
        assert!(notas
            .definir_cor(&criada.id, 9, agora("2099-11-26T10:16:00-03:00"))
            .is_err());
    }

    #[test]
    fn listar_inclui_arquivadas_ignora_a_fila_e_outros_tipos_e_ordena() {
        let (cofre, notas) = preparar();
        let pasta = cofre.path().join("Sticky Notes");
        let velha = notas
            .criar(None, agora("2099-11-26T09:00:00-03:00"))
            .unwrap();
        notas
            .salvar(&velha.id, "Velha", None, agora("2099-11-26T09:01:00-03:00"))
            .unwrap();
        let nova = notas
            .criar(None, agora("2099-11-26T09:02:00-03:00"))
            .unwrap();
        notas
            .salvar(&nova.id, "Nova", None, agora("2099-11-26T09:03:00-03:00"))
            .unwrap();
        notas
            .arquivar(&nova.id, true, agora("2099-11-26T09:04:00-03:00"))
            .unwrap();
        fs::write(
            pasta.join("Fila de Foco.md"),
            "---\ntipo: fila-de-foco\n---\n# Fila de Foco\n",
        )
        .unwrap();
        fs::write(
            pasta.join("Outra coisa.md"),
            "---\ntipo: reuniao\n---\nTexto\n",
        )
        .unwrap();
        fs::write(pasta.join("anexo.txt"), "x").unwrap();

        let lista = notas.listar().unwrap();

        let ids: Vec<_> = lista.iter().map(|n| n.titulo.as_str()).collect();
        assert_eq!(ids, vec!["Nova", "Velha"]);
        assert!(lista[0].arquivada);
    }

    #[test]
    fn nota_solta_sem_frontmatter_aparece_com_dados_do_arquivo() {
        let (cofre, notas) = preparar();
        let pasta = cofre.path().join("Sticky Notes");
        fs::create_dir_all(&pasta).unwrap();
        fs::write(pasta.join("Solta.md"), "# Ideia\nalgo\n").unwrap();

        let nota = notas.ler("Solta").unwrap();

        assert_eq!(nota.titulo, "Ideia");
        assert_eq!(nota.cor, 0);
        assert!(!nota.atualizada_em.is_empty());
    }

    #[test]
    fn excluir_move_para_a_lixeira_e_id_perigoso_e_recusado() {
        let (cofre, notas) = preparar();
        let criada = notas
            .criar(None, agora("2099-11-26T10:12:00-03:00"))
            .unwrap();

        notas.excluir(&criada.id).unwrap();

        assert!(!cofre
            .path()
            .join("Sticky Notes/Nota sem título.md")
            .exists());
        assert!(cofre.path().join(".trash/Nota sem título.md").exists());
        assert!(matches!(
            notas.ler(&criada.id),
            Err(ErroSticky::NaoEncontrado(_))
        ));
        assert!(matches!(notas.ler("../x"), Err(ErroSticky::Invalido(_))));
        assert!(notas.excluir("a/b").is_err());
    }
}
