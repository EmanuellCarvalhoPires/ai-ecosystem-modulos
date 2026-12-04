//! Resolução e gravação de imagens/anexos locais, do cofre ou em base64 (`attachment-service.ts` e `path-guard.ts`).

use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use ai_ecosystem_core::pastas::gravar_atomico;
use base64::engine::general_purpose::STANDARD as BASE64_PADRAO;
use base64::Engine;
use regex::Regex;
use serde::Serialize;
use serde_json::Value as Json;

use crate::carregador::ConfiguracaoMoldes;
use crate::dados::normalizar_caminho_obsidian;
use crate::filtros::{nome_arquivo_seguro, slug};
use crate::notas::CriadorDeNotas;
use crate::tabela::ValorImagem;
use crate::tipos::ErroDeUsuario;
use crate::TOKEN_TMPDIR;

/// Extensões aceitas para imagens e anexos (`IMAGE_EXTENSIONS` no TS).
pub const IMAGE_EXTENSIONS: [&str; 7] = ["png", "jpg", "jpeg", "gif", "webp", "svg", "pdf"];

/// Tamanho máximo permitido para arquivos locais de imagem/anexo (`MAX_LOCAL_FILE_BYTES` no TS).
pub const MAX_LOCAL_FILE_BYTES: u64 = 25 * 1024 * 1024;

const MIN_CHARS_BASE64_PURO: usize = 256;

fn regex_url_esquema() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^[a-z][a-z0-9+.-]{1,}://").expect("regex esquema url"))
}

fn regex_data_uri() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^data:([^;,]*)(?:;[^,]*)*;base64,").expect("regex data uri"))
}

fn regex_base64_corpo() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9+/]+={0,2}$").expect("regex base64"))
}

fn regex_wikilink_imagem() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^!?\[\[([^\]|]+)(?:\|[^\]]*)?\]\]$").expect("regex wikilink"))
}

/// Origem de um anexo resolvido (`AttachmentSource` no TS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrigemAnexo {
    Local,
    Vault,
    Base64,
}

impl OrigemAnexo {
    /// Nome serializado em minúsculas, igual ao retorno JSON do plugin.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Vault => "vault",
            Self::Base64 => "base64",
        }
    }
}

/// Metadados de um anexo efetivamente salvo no cofre (`SavedAttachment` no TS).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AnexoSalvo {
    pub field: String,
    #[serde(rename = "vaultPath")]
    pub vault_path: String,
    pub source: String,
    pub created: bool,
    pub bytes: usize,
}

/// Resultado da resolução de um campo de imagem (`ResolvedAttachment` no TS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImagemResolvida {
    /// Valor de imagem enviado ao motor Liquid (`{"__aie":"imagem",...}`).
    pub valor: Json,
    pub imagem: ValorImagem,
    pub origem: OrigemAnexo,
    pub salvo: Option<AnexoSalvo>,
}

/// Dados de um arquivo local validado (`LocalFile` no TS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArquivoLocal {
    pub caminho_real: PathBuf,
    pub extensao: &'static str,
    pub nome_arquivo: String,
    pub tamanho: u64,
}

/// Extrai a extensão em minúsculas sem o ponto (`extensionOf` no TS).
pub fn extensao_de(caminho: &str) -> String {
    let nome = caminho.rsplit(['\\', '/']).next().unwrap_or("");
    match nome.rfind('.') {
        Some(dot) if dot > 0 => nome[dot + 1..].to_lowercase(),
        _ => String::new(),
    }
}

/// Informa se `ext` pertence às extensões aceitas (`isImageExtension` no TS).
pub fn eh_extensao_imagem(ext: &str) -> Option<&'static str> {
    IMAGE_EXTENSIONS
        .iter()
        .copied()
        .find(|aceita| *aceita == ext)
}

/// Detecta o tipo da imagem pelos bytes iniciais (`detectImageType` no TS).
pub fn detectar_tipo_imagem(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, 0x50, 0x4e, 0x47]) {
        return Some("png");
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("jpg");
    }
    if bytes.starts_with(&[0x47, 0x49, 0x46, 0x38]) {
        return Some("gif");
    }
    if bytes.starts_with(&[0x25, 0x50, 0x44, 0x46]) {
        return Some("pdf");
    }
    if bytes.len() >= 12
        && bytes.starts_with(&[0x52, 0x49, 0x46, 0x46])
        && bytes[8..12] == [0x57, 0x45, 0x42, 0x50]
    {
        return Some("webp");
    }
    let limite = bytes.len().min(512);
    let inicio = String::from_utf8_lossy(&bytes[..limite])
        .trim_start()
        .to_lowercase();
    if inicio.starts_with("<svg") || (inicio.starts_with("<?xml") && inicio.contains("<svg")) {
        return Some("svg");
    }
    None
}

fn remover_prefixo_unc_windows(caminho: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(texto) = caminho.to_str() {
            if let Some(resto) = texto.strip_prefix(r"\\?\UNC\") {
                return PathBuf::from(format!(r"\\{resto}"));
            }
            if let Some(resto) = texto.strip_prefix(r"\\?\") {
                return PathBuf::from(resto);
            }
        }
    }
    caminho
}

fn normalizar_caminho_lexico(caminho: &Path) -> PathBuf {
    let mut saida = PathBuf::new();
    for comp in caminho.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(saida.components().next_back(), Some(Component::Normal(_))) {
                    saida.pop();
                } else {
                    saida.push(comp.as_os_str());
                }
            }
            other => saida.push(other.as_os_str()),
        }
    }
    remover_prefixo_unc_windows(saida)
}

/// Expande `{tmpdir}` e remove duplicatas preservando a ordem (`expandAllowedFolders` no TS).
pub fn expandir_pastas_permitidas(pastas: &[String], tmpdir: &Path) -> Vec<PathBuf> {
    let mut saida: Vec<PathBuf> = Vec::new();
    for pasta in pastas {
        let aparada = pasta.trim();
        if aparada.is_empty() {
            continue;
        }
        let expandida = if let Some(resto) = aparada.strip_prefix(TOKEN_TMPDIR) {
            let sufixo = resto.trim_start_matches(['/', '\\']);
            if sufixo.is_empty() {
                tmpdir.to_path_buf()
            } else {
                tmpdir.join(sufixo)
            }
        } else {
            PathBuf::from(aparada)
        };
        let resolvida = normalizar_caminho_lexico(&expandida);
        if !saida.iter().any(|p| p == &resolvida) {
            saida.push(resolvida);
        }
    }
    saida
}

fn chave_componente(comp: &OsStr, insensivel: bool) -> String {
    let s = comp.to_string_lossy();
    if insensivel {
        s.to_lowercase()
    } else {
        s.into_owned()
    }
}

fn esta_dentro(base: &Path, alvo: &Path, insensivel: bool) -> bool {
    let comps_base: Vec<String> = base
        .components()
        .map(|c| chave_componente(c.as_os_str(), insensivel))
        .collect();
    let comps_alvo: Vec<String> = alvo
        .components()
        .map(|c| chave_componente(c.as_os_str(), insensivel))
        .collect();
    if comps_alvo.len() < comps_base.len() {
        return false;
    }
    comps_alvo[..comps_base.len()] == comps_base[..]
}

fn parece_caminho_absoluto(texto: &str) -> bool {
    let bytes = texto.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/'))
        || texto.starts_with(r"\\")
        || texto.starts_with('/')
}

/// Valida um arquivo local de imagem antes de copiá-lo para o cofre (`checkLocalFile` no TS).
pub fn verificar_arquivo_local(
    entrada: &str,
    pastas_permitidas: &[String],
    tmpdir: &Path,
    max_bytes: Option<u64>,
) -> Result<ArquivoLocal, ErroDeUsuario> {
    let aparado = entrada.trim();
    if aparado.is_empty() {
        return Err(ErroDeUsuario::proibido("The image path is empty."));
    }
    if aparado.chars().any(char::is_control) {
        return Err(ErroDeUsuario::proibido(
            "The image path contains control characters.",
        ));
    }
    if regex_url_esquema().is_match(aparado) {
        return Err(ErroDeUsuario::proibido(format!(
            "\"{aparado}\" is a URL. Save the image to a file in an allowed folder and send its path instead."
        )));
    }
    if !parece_caminho_absoluto(aparado) && !Path::new(aparado).is_absolute() {
        return Err(ErroDeUsuario::proibido(format!(
            "The image path \"{aparado}\" is not absolute. Send the full path of the file on disk."
        )));
    }

    let resolvido = normalizar_caminho_lexico(Path::new(aparado));
    let ext_str = extensao_de(&resolvido.to_string_lossy());
    let Some(ext_declarada) = eh_extensao_imagem(&ext_str) else {
        let msg_ext = if ext_str.is_empty() {
            "no extension".to_string()
        } else {
            format!("the extension .{ext_str}")
        };
        return Err(ErroDeUsuario::proibido(format!(
            "\"{aparado}\" has {msg_ext}, which is not accepted. Accepted: {}.",
            IMAGE_EXTENSIONS.join(", ")
        )));
    };

    let permitidas = expandir_pastas_permitidas(pastas_permitidas, tmpdir);
    if permitidas.is_empty() {
        return Err(ErroDeUsuario::proibido(
            "No folder is allowed for local images. Add one in the AI Templates settings.",
        ));
    }

    let real = fs::canonicalize(&resolvido)
        .map(remover_prefixo_unc_windows)
        .map_err(|_| {
            ErroDeUsuario::proibido(format!(
                "The image file \"{aparado}\" does not exist or cannot be read."
            ))
        })?;

    let permitidas_reais: Vec<PathBuf> = permitidas
        .iter()
        .map(|p| {
            fs::canonicalize(p)
                .map(remover_prefixo_unc_windows)
                .unwrap_or_else(|_| p.clone())
        })
        .collect();

    let insensivel = cfg!(windows) || cfg!(target_os = "macos");
    if !permitidas_reais
        .iter()
        .any(|pasta| esta_dentro(pasta, &real, insensivel))
    {
        let lista_permitidas: Vec<String> = permitidas
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        return Err(ErroDeUsuario::proibido(format!(
            "The image \"{aparado}\" is outside the folders allowed for local images ({}). Save it in one of them, or ask the user to add its folder in the AI Templates settings.",
            lista_permitidas.join(", ")
        )));
    }

    let ext_real_str = extensao_de(&real.to_string_lossy());
    if eh_extensao_imagem(&ext_real_str).is_none() {
        let rotulo_ext = if ext_real_str.is_empty() {
            "no extension".to_string()
        } else {
            format!(".{ext_real_str}")
        };
        return Err(ErroDeUsuario::proibido(format!(
            "\"{aparado}\" points to a file that is not an image or attachment ({rotulo_ext})."
        )));
    }

    let meta = fs::metadata(&real).map_err(|_| {
        ErroDeUsuario::proibido(format!("The image file \"{aparado}\" cannot be read."))
    })?;
    if !meta.is_file() {
        return Err(ErroDeUsuario::proibido(format!(
            "\"{aparado}\" is not a file."
        )));
    }
    let limite = max_bytes.unwrap_or(MAX_LOCAL_FILE_BYTES);
    if meta.len() > limite {
        return Err(ErroDeUsuario::proibido(format!(
            "The image \"{aparado}\" is {} bytes; the limit is {limite} bytes.",
            meta.len()
        )));
    }

    let nome_arquivo = resolvido
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| format!("image.{ext_declarada}"));

    Ok(ArquivoLocal {
        caminho_real: real,
        extensao: ext_declarada,
        nome_arquivo,
        tamanho: meta.len(),
    })
}

enum EntradaClassificada {
    Local {
        valor: String,
    },
    Base64 {
        valor: String,
        nome_arquivo: Option<String>,
    },
    Vault {
        valor: String,
    },
}

fn classificar_entrada(entrada: &Json) -> Result<EntradaClassificada, ErroDeUsuario> {
    if let Some(s) = entrada.as_str() {
        let texto = s.trim();
        if texto.is_empty() {
            return Err(ErroDeUsuario::entrada_invalida("the image is empty."));
        }
        if regex_data_uri().is_match(texto) {
            return Ok(EntradaClassificada::Base64 {
                valor: texto.to_string(),
                nome_arquivo: None,
            });
        }
        let compacto: String = texto.chars().filter(|c| !c.is_whitespace()).collect();
        if compacto.chars().count() >= MIN_CHARS_BASE64_PURO
            && regex_base64_corpo().is_match(&compacto)
        {
            return Ok(EntradaClassificada::Base64 {
                valor: compacto,
                nome_arquivo: None,
            });
        }
        if parece_caminho_absoluto(texto) {
            return Ok(EntradaClassificada::Local {
                valor: texto.to_string(),
            });
        }
        return Ok(EntradaClassificada::Vault {
            valor: texto.to_string(),
        });
    }

    if let Some(obj) = entrada.as_object() {
        let nome_arquivo = obj
            .get("filename")
            .and_then(Json::as_str)
            .map(str::to_string);
        if let Some(caminho) = obj.get("path").and_then(Json::as_str) {
            return Ok(EntradaClassificada::Local {
                valor: caminho.trim().to_string(),
            });
        }
        if let Some(b64) = obj.get("base64").and_then(Json::as_str) {
            return Ok(EntradaClassificada::Base64 {
                valor: b64.trim().to_string(),
                nome_arquivo,
            });
        }
        if let Some(vault) = obj
            .get("vault")
            .or_else(|| obj.get("name"))
            .and_then(Json::as_str)
        {
            return Ok(EntradaClassificada::Vault {
                valor: vault.trim().to_string(),
            });
        }
    }

    Err(ErroDeUsuario::entrada_invalida(
        "an image must be the absolute path of a local file, the name of a file that is already in the vault, base64 text, or an object { \"path\" } / { \"base64\", \"filename\"? } / { \"vault\" }.",
    ))
}

#[derive(Debug, Default)]
struct ConfigAppObsidian {
    pasta_anexos: String,
    formato_link: String,
}

fn ler_app_json(raiz: &Path, pasta_config: &str) -> ConfigAppObsidian {
    let mut cfg = ConfigAppObsidian {
        pasta_anexos: String::new(),
        formato_link: "shortest".to_string(),
    };
    let caminho = raiz.join(pasta_config).join("app.json");
    let Ok(texto) = fs::read_to_string(caminho) else {
        return cfg;
    };
    let Ok(Json::Object(mapa)) = serde_json::from_str::<Json>(&texto) else {
        return cfg;
    };
    if let Some(pasta) = mapa.get("attachmentFolderPath").and_then(Json::as_str) {
        cfg.pasta_anexos = pasta.trim().to_string();
    }
    if let Some(formato) = mapa.get("newLinkFormat").and_then(Json::as_str) {
        cfg.formato_link = formato.trim().to_string();
    }
    cfg
}

fn pasta_pai(caminho: &str) -> String {
    match normalizar_caminho_obsidian(caminho).rfind('/') {
        Some(pos) => normalizar_caminho_obsidian(caminho)[..pos].to_string(),
        None => String::new(),
    }
}

fn remover_extensao_curta(nome: &str) -> &str {
    if let Some(pos) = nome.rfind('.') {
        let sufixo = &nome[pos + 1..];
        if (1..=5).contains(&sufixo.len()) && sufixo.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return &nome[..pos];
        }
    }
    nome
}

fn limpar_nome_arquivo(nome: &str, ext: &str) -> String {
    let base = remover_extensao_curta(nome);
    let limpo = nome_arquivo_seguro(base);
    let caule = if limpo.is_empty() { "image" } else { &limpo };
    format!("{caule}.{ext}")
}

fn coletar_todos_arquivos_cofre(pasta: &Path, prefixo: &str, saida: &mut Vec<String>) {
    let Ok(entradas) = fs::read_dir(pasta) else {
        return;
    };
    for entrada in entradas.flatten() {
        let nome = entrada.file_name();
        let Some(nome_str) = nome.to_str() else {
            continue;
        };
        let Ok(tipo) = entrada.file_type() else {
            continue;
        };
        let rel = if prefixo.is_empty() {
            nome_str.to_string()
        } else {
            format!("{prefixo}/{nome_str}")
        };
        if tipo.is_dir() {
            if nome_str.starts_with('.') {
                continue;
            }
            coletar_todos_arquivos_cofre(&entrada.path(), &rel, saida);
        } else if tipo.is_file() {
            saida.push(rel);
        }
    }
}

/// Serviço de validação, resolução e salvamento de anexos e imagens (`AttachmentService` no TS).
#[derive(Debug, Clone)]
pub struct ServicoImagens {
    pub raiz: PathBuf,
    pub pastas_permitidas: Vec<String>,
    pub limite_base64_mb: f64,
    pub pasta_de_config: String,
    pub tmpdir: PathBuf,
}

impl ServicoImagens {
    /// Constrói o serviço a partir da raiz do cofre e da [`ConfiguracaoMoldes`].
    pub fn novo(raiz: impl Into<PathBuf>, config: &ConfiguracaoMoldes) -> Self {
        Self {
            raiz: raiz.into(),
            pastas_permitidas: config.pastas_de_imagem_permitidas.clone(),
            limite_base64_mb: config.limite_base64_mb,
            pasta_de_config: ".obsidian".to_string(),
            tmpdir: std::env::temp_dir(),
        }
    }

    /// Sobrescreve o diretório temporário usado na expansão de `{tmpdir}` (útil em testes).
    pub fn com_tmpdir(mut self, tmpdir: impl Into<PathBuf>) -> Self {
        self.tmpdir = tmpdir.into();
        self
    }

    /// Sobrescreve a pasta de configuração do Obsidian (padrão `.obsidian`).
    pub fn com_pasta_de_config(mut self, pasta: impl Into<String>) -> Self {
        self.pasta_de_config = pasta.into();
        self
    }

    /// Verifica apenas o formato da entrada de imagem para [`crate::dados::validar_dados`] (`describeInputProblem` no TS).
    pub fn descrever_problema_de_entrada(&self, entrada: &Json) -> Option<String> {
        classificar_entrada(entrada).err().map(|e| e.mensagem)
    }

    /// Resolve a entrada (`local`, `vault` ou `base64`), salvando no cofre somente se `salvar == true`.
    pub fn resolver(
        &self,
        entrada: &Json,
        campo: &str,
        caminho_origem: &str,
        salvar: bool,
    ) -> Result<ImagemResolvida, ErroDeUsuario> {
        match classificar_entrada(entrada)? {
            EntradaClassificada::Local { valor } => {
                self.de_local(&valor, campo, caminho_origem, salvar)
            }
            EntradaClassificada::Base64 {
                valor,
                nome_arquivo,
            } => self.de_base64(
                &valor,
                nome_arquivo.as_deref(),
                campo,
                caminho_origem,
                salvar,
            ),
            EntradaClassificada::Vault { valor } => self.de_cofre(&valor, caminho_origem),
        }
    }

    fn encontrar_arquivo_no_cofre(&self, linkpath: &str) -> Option<String> {
        let limpo = normalizar_caminho_obsidian(linkpath);
        if limpo.is_empty() {
            return None;
        }
        if self.raiz.join(&limpo).is_file() {
            return Some(limpo);
        }
        let mut todos = Vec::new();
        coletar_todos_arquivos_cofre(&self.raiz, "", &mut todos);
        todos.sort();
        let sufixo = format!("/{limpo}");
        if let Some(exato) = todos.iter().find(|p| *p == &limpo || p.ends_with(&sufixo)) {
            return Some(exato.clone());
        }
        let limpo_min = limpo.to_lowercase();
        let sufixo_min = format!("/{limpo_min}");
        todos
            .into_iter()
            .find(|p| p.to_lowercase() == limpo_min || p.to_lowercase().ends_with(&sufixo_min))
    }

    fn texto_link_para(&self, caminho_cofre: &str, caminho_origem: &str) -> String {
        let app_cfg = ler_app_json(&self.raiz, &self.pasta_de_config);
        match app_cfg.formato_link.as_str() {
            "absolute" => caminho_cofre.to_string(),
            "relative" => {
                let dir_origem = pasta_pai(caminho_origem);
                if dir_origem.is_empty() {
                    caminho_cofre.to_string()
                } else {
                    let prefixo = format!("{dir_origem}/");
                    if let Some(rel) = caminho_cofre.strip_prefix(&prefixo) {
                        rel.to_string()
                    } else {
                        caminho_cofre.to_string()
                    }
                }
            }
            _ => {
                let nome = caminho_cofre.rsplit('/').next().unwrap_or(caminho_cofre);
                let mut todos = Vec::new();
                coletar_todos_arquivos_cofre(&self.raiz, "", &mut todos);
                let repetidos = todos
                    .iter()
                    .filter(|p| {
                        p.rsplit('/')
                            .next()
                            .is_some_and(|n| n.eq_ignore_ascii_case(nome))
                    })
                    .count();
                if repetidos <= 1 {
                    nome.to_string()
                } else {
                    caminho_cofre.to_string()
                }
            }
        }
    }

    fn caminho_anexo_disponivel(&self, nome_arquivo: &str, caminho_origem: &str) -> String {
        let app_cfg = ler_app_json(&self.raiz, &self.pasta_de_config);
        let dir = match app_cfg.pasta_anexos.as_str() {
            "" | "/" => String::new(),
            "." | "./" => pasta_pai(caminho_origem),
            bruto if bruto.starts_with("./") => {
                let sub = normalizar_caminho_obsidian(&bruto[2..]);
                let pai = pasta_pai(caminho_origem);
                if pai.is_empty() {
                    sub
                } else if sub.is_empty() {
                    pai
                } else {
                    format!("{pai}/{sub}")
                }
            }
            bruto => normalizar_caminho_obsidian(bruto),
        };

        let montar = |nome: &str| -> String {
            if dir.is_empty() {
                nome.to_string()
            } else {
                format!("{dir}/{nome}")
            }
        };

        let base_candidato = montar(nome_arquivo);
        if !self.raiz.join(&base_candidato).exists() {
            return base_candidato;
        }
        let (caule, ext) = match nome_arquivo.rfind('.') {
            Some(pos) if pos > 0 => (&nome_arquivo[..pos], &nome_arquivo[pos..]),
            _ => (nome_arquivo, ""),
        };
        for n in 1.. {
            let candidato = montar(&format!("{caule} {n}{ext}"));
            if !self.raiz.join(&candidato).exists() {
                return candidato;
            }
        }
        base_candidato
    }

    fn de_cofre(&self, nome: &str, caminho_origem: &str) -> Result<ImagemResolvida, ErroDeUsuario> {
        let alvo = regex_wikilink_imagem()
            .captures(nome)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str())
            .unwrap_or(nome)
            .trim();
        let Some(encontrado) = self.encontrar_arquivo_no_cofre(alvo) else {
            return Err(ErroDeUsuario::nao_encontrado(format!(
                "the image \"{alvo}\" was not found. Send the absolute path of a local file in an allowed folder, the name of a file that already is in the vault, or base64."
            )));
        };
        let ext = extensao_de(&encontrado);
        if eh_extensao_imagem(&ext).is_none() {
            return Err(ErroDeUsuario::proibido(format!(
                "\"{encontrado}\" is not an accepted image or attachment type ({}).",
                IMAGE_EXTENSIONS.join(", ")
            )));
        }
        let texto_link = self.texto_link_para(&encontrado, caminho_origem);
        let imagem = ValorImagem::novo(&encontrado, &texto_link);
        Ok(ImagemResolvida {
            valor: imagem.para_json(),
            imagem,
            origem: OrigemAnexo::Vault,
            salvo: None,
        })
    }

    fn de_local(
        &self,
        caminho: &str,
        campo: &str,
        caminho_origem: &str,
        salvar: bool,
    ) -> Result<ImagemResolvida, ErroDeUsuario> {
        let arquivo = verificar_arquivo_local(
            caminho,
            &self.pastas_permitidas,
            &self.tmpdir,
            Some(MAX_LOCAL_FILE_BYTES),
        )?;
        let nome_arquivo = limpar_nome_arquivo(&arquivo.nome_arquivo, arquivo.extensao);
        if !salvar {
            let imagem = ValorImagem::novo(&nome_arquivo, &nome_arquivo);
            return Ok(ImagemResolvida {
                valor: imagem.para_json(),
                imagem,
                origem: OrigemAnexo::Local,
                salvo: None,
            });
        }
        let bytes = fs::read(&arquivo.caminho_real).map_err(|erro| {
            ErroDeUsuario::proibido(format!(
                "The image file \"{caminho}\" cannot be read: {erro}"
            ))
        })?;
        self.gravar_anexo(
            &bytes,
            &nome_arquivo,
            OrigemAnexo::Local,
            campo,
            caminho_origem,
        )
    }

    fn de_base64(
        &self,
        texto: &str,
        nome_pedido: Option<&str>,
        campo: &str,
        caminho_origem: &str,
        salvar: bool,
    ) -> Result<ImagemResolvida, ErroDeUsuario> {
        let sem_prefixo = regex_data_uri().replace(texto, "");
        let corpo: String = sem_prefixo.chars().filter(|c| !c.is_whitespace()).collect();
        if corpo.is_empty() || !regex_base64_corpo().is_match(&corpo) {
            return Err(ErroDeUsuario::entrada_invalida(
                "the base64 text is not valid base64.",
            ));
        }
        let limite_bytes = (self.limite_base64_mb * 1024.0 * 1024.0).floor() as usize;
        let estimado = (corpo.len() * 3) / 4;
        if estimado > limite_bytes {
            return Err(ErroDeUsuario::grande_demais(format!(
                "the base64 image is about {estimado} bytes; the limit is {limite_bytes} bytes. Save the image to a local file in an allowed folder and send its path instead (it also costs far fewer tokens)."
            )));
        }
        let bytes = BASE64_PADRAO.decode(corpo.as_bytes()).map_err(|_| {
            ErroDeUsuario::entrada_invalida("the base64 text could not be decoded.")
        })?;
        let Some(tipo) = detectar_tipo_imagem(&bytes) else {
            return Err(ErroDeUsuario::entrada_invalida(format!(
                "the base64 data is not one of the accepted types ({}).",
                IMAGE_EXTENSIONS.join(", ")
            )));
        };

        let caule_pedido = nome_pedido
            .map(|n| nome_arquivo_seguro(remover_extensao_curta(n)))
            .unwrap_or_default();
        let caule = if !caule_pedido.is_empty() {
            caule_pedido
        } else {
            let s = slug(campo);
            if s.is_empty() {
                "image".to_string()
            } else {
                s
            }
        };
        let nome_arquivo = format!("{caule}.{tipo}");
        if !salvar {
            let imagem = ValorImagem::novo(&nome_arquivo, &nome_arquivo);
            return Ok(ImagemResolvida {
                valor: imagem.para_json(),
                imagem,
                origem: OrigemAnexo::Base64,
                salvo: None,
            });
        }
        self.gravar_anexo(
            &bytes,
            &nome_arquivo,
            OrigemAnexo::Base64,
            campo,
            caminho_origem,
        )
    }

    fn gravar_anexo(
        &self,
        bytes: &[u8],
        nome_arquivo: &str,
        origem: OrigemAnexo,
        campo: &str,
        caminho_origem: &str,
    ) -> Result<ImagemResolvida, ErroDeUsuario> {
        let destino = self.caminho_anexo_disponivel(nome_arquivo, caminho_origem);
        let criador = CriadorDeNotas::novo(&self.raiz).com_pasta_de_config(&self.pasta_de_config);
        let dir = pasta_pai(&destino);
        criador.garantir_pasta(&dir)?;
        let caminho_disco = self.raiz.join(&destino);
        gravar_atomico(&caminho_disco, bytes).map_err(|erro| {
            ErroDeUsuario::conflito(format!("Could not save attachment \"{destino}\": {erro}"))
        })?;
        let texto_link = self.texto_link_para(&destino, caminho_origem);
        let imagem = ValorImagem::novo(&destino, &texto_link);
        Ok(ImagemResolvida {
            valor: imagem.para_json(),
            imagem,
            origem,
            salvo: Some(AnexoSalvo {
                field: campo.to_string(),
                vault_path: destino,
                source: origem.as_str().to_string(),
                created: true,
                bytes: bytes.len(),
            }),
        })
    }
}
