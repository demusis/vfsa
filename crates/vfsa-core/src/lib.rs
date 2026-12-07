//! Núcleo do VFSA: modelo estrutural comum a todos os formatos e os parsers
//! que o produzem. Todo nó e todo campo carrega o intervalo de bytes de onde
//! foi lido, para que a interface possa sincronizar árvore, propriedades e hex.

pub mod dahua;
pub mod ebml;
mod ebml_schema;
pub mod facts;
pub mod isobmff;
pub mod jpeg;
pub mod model;
pub mod mp3;
pub mod nal;
pub mod ogg;
pub mod reader;
pub mod riff;
pub mod source;
pub mod ts;

pub use facts::{MediaFacts, Track};
pub use model::{Diagnostic, Field, Node, ParsedFile, Severity, Value};
pub use source::Evidence;

/// Identifica o formato pelo conteúdo e devolve a árvore estrutural.
/// Nunca falha: conteúdo não reconhecido ou corrompido vira diagnóstico.
pub fn parse(data: &[u8]) -> ParsedFile {
    if isobmff::detect(data) {
        return isobmff::parse(data);
    }
    if riff::detect(data) {
        return riff::parse(data);
    }
    if ogg::detect(data) {
        return ogg::parse(data);
    }
    if ebml::detect(data) {
        return ebml::parse(data);
    }
    if dahua::detect(data) {
        return dahua::parse(data);
    }
    if jpeg::detect(data) {
        return jpeg::parse(data);
    }
    if ts::detect(data) {
        return ts::parse(data);
    }
    if mp3::detect(data) {
        return mp3::parse(data);
    }
    ParsedFile {
        format: "desconhecido".into(),
        size: data.len() as u64,
        root: Vec::new(),
        diagnostics: vec![Diagnostic {
            severity: Severity::Info,
            code: "FORMATO-NAO-RECONHECIDO".into(),
            message: "Nenhum parser estrutural reconheceu o início do arquivo.".into(),
            offset: 0,
        }],
    }
}
