//! Ligação com a MediaInfoLib oficial (DLL, BSD-2-Clause), carregada em tempo
//! de execução. Sem a DLL o restante do VFSA continua funcionando.
//!
//! A DLL só é procurada na pasta do executável ou no caminho indicado pela
//! variável `VFSA_MEDIAINFO_DLL`; nunca no PATH do sistema, para que não seja
//! possível carregar por engano (ou por má-fé) outra biblioteca de mesmo nome.

use libloading::Library;
use std::ffi::c_void;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use vfsa_core::{MediaFacts, Track};

#[cfg(windows)]
type WChar = u16;
#[cfg(not(windows))]
type WChar = u32;

#[cfg(windows)]
const DLL_NAME: &str = "MediaInfo.dll";
#[cfg(not(windows))]
const DLL_NAME: &str = "libmediainfo.so.0";

type Handle = *mut c_void;

/// As opções `Inform`, `Details` e `Language` são configuração global da
/// biblioteca, não do handle; as análises são, por isso, serializadas.
static GLOBAL: Mutex<()> = Mutex::new(());

#[derive(Debug)]
pub enum Error {
    /// Nenhuma DLL nos locais permitidos.
    NotFound(Vec<PathBuf>),
    Load(PathBuf, String),
    Open(PathBuf),
    Xml(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotFound(tried) => {
                write!(f, "{DLL_NAME} não encontrada. Locais verificados:")?;
                tried.iter().try_for_each(|p| write!(f, " {};", p.display()))
            }
            Error::Load(p, e) => write!(f, "Falha ao carregar {}: {e}", p.display()),
            Error::Open(p) => write!(f, "A MediaInfoLib não conseguiu abrir {}", p.display()),
            Error::Xml(e) => write!(f, "Saída XML da MediaInfoLib inválida: {e}"),
        }
    }
}

impl std::error::Error for Error {}

struct Api {
    new: unsafe extern "system" fn() -> Handle,
    delete: unsafe extern "system" fn(Handle),
    open: unsafe extern "system" fn(Handle, *const WChar) -> usize,
    close: unsafe extern "system" fn(Handle),
    inform: unsafe extern "system" fn(Handle, usize) -> *const WChar,
    option: unsafe extern "system" fn(Handle, *const WChar, *const WChar) -> *const WChar,
}

pub struct MediaInfo {
    api: Api,
    /// Mantém a biblioteca carregada enquanto `api` existir.
    _lib: Library,
    pub dll_path: PathBuf,
    /// Ex.: "MediaInfoLib - v26.10".
    pub version: String,
}

/// Resultado de uma análise: fatos por trilha e o XML bruto de onde vieram.
pub struct Report {
    pub facts: MediaFacts,
    pub xml: String,
}

impl MediaInfo {
    /// Procura a DLL nos locais permitidos, nesta ordem: `VFSA_MEDIAINFO_DLL`,
    /// pasta do executável e, só em compilações de desenvolvimento, a cópia
    /// em `third_party/mediainfo` do repositório.
    pub fn load() -> Result<Self, Error> {
        let mut candidates = Vec::new();
        if let Some(p) = std::env::var_os("VFSA_MEDIAINFO_DLL") {
            candidates.push(PathBuf::from(p));
        }
        if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
            candidates.push(dir.join(DLL_NAME));
        }
        if cfg!(debug_assertions) {
            candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/mediainfo").join(DLL_NAME));
        }
        match candidates.iter().find(|p| p.is_file()) {
            Some(p) => Self::load_from(p),
            None => Err(Error::NotFound(candidates)),
        }
    }

    pub fn load_from(path: &Path) -> Result<Self, Error> {
        let path = std::fs::canonicalize(path).map_err(|e| Error::Load(path.to_path_buf(), e.to_string()))?;
        let err = |e: libloading::Error| Error::Load(path.clone(), e.to_string());
        // SAFETY: carrega uma DLL de caminho absoluto escolhido pelo aplicativo;
        // as assinaturas abaixo são as de MediaInfoDLL.h (interface C, wchar_t).
        unsafe {
            let lib = Library::new(&path).map_err(err)?;
            let api = Api {
                new: *lib.get(b"MediaInfo_New\0").map_err(err)?,
                delete: *lib.get(b"MediaInfo_Delete\0").map_err(err)?,
                open: *lib.get(b"MediaInfo_Open\0").map_err(err)?,
                close: *lib.get(b"MediaInfo_Close\0").map_err(err)?,
                inform: *lib.get(b"MediaInfo_Inform\0").map_err(err)?,
                option: *lib.get(b"MediaInfo_Option\0").map_err(err)?,
            };
            let mut mi = MediaInfo { api, _lib: lib, dll_path: path, version: String::new() };
            let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
            let h = Session::new(&mi.api);
            mi.version = h.option("Info_Version", "");
            drop(h);
            Ok(mi)
        }
    }

    /// Metadados por trilha (saída MIXML).
    pub fn analyze(&self, file: &Path) -> Result<Report, Error> {
        let xml = self.run(file, "MIXML", "0")?;
        let facts = parse_mixml(&xml)?;
        Ok(Report { facts, xml })
    }

    /// Trace completo do parsing (MicroMediaTrace XML). Lento em arquivos grandes.
    pub fn trace_xml(&self, file: &Path) -> Result<String, Error> {
        self.run(file, "MICRO_XML", "1")
    }

    fn run(&self, file: &Path, inform: &str, details: &str) -> Result<String, Error> {
        let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        let h = Session::new(&self.api);
        h.option("Language", "raw");
        h.option("Details", details);
        h.option("Inform", inform);
        let wpath = path_to_w(file);
        // SAFETY: `wpath` termina em NUL e vive até o fim da chamada.
        if unsafe { (self.api.open)(h.handle, wpath.as_ptr()) } == 0 {
            return Err(Error::Open(file.to_path_buf()));
        }
        // SAFETY: o ponteiro devolvido pertence ao handle e é copiado antes de fechar.
        let out = unsafe { from_w((self.api.inform)(h.handle, 0)) };
        unsafe { (self.api.close)(h.handle) };
        Ok(out)
    }
}

/// Handle da biblioteca, liberado ao sair de escopo.
struct Session<'a> {
    api: &'a Api,
    handle: Handle,
}

impl<'a> Session<'a> {
    fn new(api: &'a Api) -> Self {
        // SAFETY: MediaInfo_New não tem pré-condições.
        Session { api, handle: unsafe { (api.new)() } }
    }

    fn option(&self, name: &str, value: &str) -> String {
        let (n, v) = (str_to_w(name), str_to_w(value));
        // SAFETY: strings terminadas em NUL; o retorno é copiado imediatamente.
        unsafe { from_w((self.api.option)(self.handle, n.as_ptr(), v.as_ptr())) }
    }
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        // SAFETY: handle criado por MediaInfo_New e liberado uma única vez.
        unsafe { (self.api.delete)(self.handle) }
    }
}

#[cfg(windows)]
fn str_to_w(s: &str) -> Vec<WChar> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(not(windows))]
fn str_to_w(s: &str) -> Vec<WChar> {
    s.chars().map(|c| c as u32).chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn path_to_w(p: &Path) -> Vec<WChar> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(not(windows))]
fn path_to_w(p: &Path) -> Vec<WChar> {
    str_to_w(&p.to_string_lossy())
}

/// Copia uma string wchar_t terminada em NUL. Ponteiro nulo vira string vazia.
unsafe fn from_w(p: *const WChar) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0;
    while *p.add(len) != 0 {
        len += 1;
    }
    let s = std::slice::from_raw_parts(p, len);
    #[cfg(windows)]
    {
        String::from_utf16_lossy(s)
    }
    #[cfg(not(windows))]
    {
        s.iter().map(|c| char::from_u32(*c).unwrap_or('\u{FFFD}')).collect()
    }
}

/// Converte o XML do MediaInfo (MIXML) em fatos por trilha. Os campos dentro
/// de `<extra>` entram junto com os demais.
pub fn parse_mixml(xml: &str) -> Result<MediaFacts, Error> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| Error::Xml(e.to_string()))?;
    let mut facts = MediaFacts::default();
    let mut counts: std::collections::HashMap<String, u32> = Default::default();
    for n in doc.descendants().filter(|n| n.is_element()) {
        match n.tag_name().name() {
            "creatingLibrary" => {
                facts.library_version =
                    format!("{} - v{}", n.text().unwrap_or("MediaInfoLib"), n.attribute("version").unwrap_or("?"));
            }
            "track" => {
                let kind = n.attribute("type").unwrap_or("Other").to_string();
                let c = counts.entry(kind.clone()).or_default();
                *c += 1;
                let mut fields = Vec::new();
                for f in n.children().filter(|c| c.is_element()) {
                    if f.tag_name().name() == "extra" {
                        for e in f.children().filter(|c| c.is_element()) {
                            fields.push((e.tag_name().name().to_string(), e.text().unwrap_or("").to_string()));
                        }
                    } else {
                        fields.push((f.tag_name().name().to_string(), f.text().unwrap_or("").to_string()));
                    }
                }
                facts.tracks.push(Track { kind, index: *c, fields });
            }
            _ => {}
        }
    }
    Ok(facts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixml_para_fatos() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<MediaInfo xmlns="https://mediaarea.net/mediainfo" version="2.0">
<creatingLibrary version="26.10" url="https://mediaarea.net/MediaInfo">MediaInfoLib</creatingLibrary>
<media ref="a.mp4">
<track type="General"><Format>MPEG-4</Format><extra><IsStreamable>Yes</IsStreamable></extra></track>
<track type="Audio" typeorder="1"><Format>AAC</Format></track>
<track type="Audio" typeorder="2"><Format>AC-3</Format></track>
</media></MediaInfo>"#;
        let f = parse_mixml(xml).unwrap();
        assert_eq!(f.library_version, "MediaInfoLib - v26.10");
        assert_eq!(f.tracks.len(), 3);
        assert_eq!(f.tracks[0].get("IsStreamable"), Some("Yes"));
        let audio: Vec<_> = f.tracks_of("audio", None).map(|t| (t.index, t.get("Format").unwrap())).collect();
        assert_eq!(audio, [(1, "AAC"), (2, "AC-3")]);
        assert_eq!(f.tracks_of("Audio", Some(2)).count(), 1);
        assert!(parse_mixml("<nao-fechado").is_err());
    }

    /// Usa a DLL real e um arquivo gerado pelo ffmpeg; ignorado se faltar um dos dois.
    #[test]
    fn dll_real() {
        let Ok(mi) = MediaInfo::load() else {
            eprintln!("DLL ausente; teste ignorado");
            return;
        };
        assert!(mi.version.contains("MediaInfoLib"), "{}", mi.version);
        let sample = std::env::temp_dir().join("vfsa-amostras").join("a.mp4");
        if !sample.is_file() {
            eprintln!("amostra ausente; teste ignorado");
            return;
        }
        let r = mi.analyze(&sample).unwrap();
        let general = r.facts.tracks_of("General", None).next().unwrap();
        assert_eq!(general.get("Format"), Some("MPEG-4"));
        assert_eq!(r.facts.tracks_of("Video", Some(1)).next().unwrap().get("Format"), Some("AVC"));
        assert!(mi.trace_xml(&sample).unwrap().contains("MicroMediaTrace"));
        assert!(matches!(mi.analyze(Path::new("Z:/nao/existe.mp4")), Err(Error::Open(_))));
    }
}
