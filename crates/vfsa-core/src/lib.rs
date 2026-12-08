//! Núcleo do VFSA: modelo estrutural comum a todos os formatos e os parsers
//! que o produzem. Todo nó e todo campo carrega o intervalo de bytes de onde
//! foi lido, para que a interface possa sincronizar árvore, propriedades e hex.

pub mod adts;
pub mod amr;
pub mod c2pa;
#[cfg(feature = "c2pa-validacao")]
pub mod c2pa_validacao;
pub mod dahua;
pub mod ebml;
pub mod elementar;
mod ebml_schema;
pub mod extracao;
pub mod facts;
pub mod flac;
pub mod gop;
pub mod isobmff;
pub mod jpeg;
pub mod model;
pub mod mp3;
pub mod nal;
pub mod ogg;
pub mod png;
pub mod ps;
pub mod reader;
pub mod riff;
pub mod source;
pub mod ts;

pub use facts::{MediaFacts, Track};
pub use model::{Diagnostic, Field, Node, ParsedFile, Severity, Value};
pub use source::Evidence;

/// Identifica o formato pelo conteúdo e devolve a árvore estrutural.
/// Nunca falha: conteúdo não reconhecido ou corrompido vira diagnóstico.
/// Com vídeo H.264/H.265 detalhado, acrescenta a análise de GOP (`gop`);
/// com credencial C2PA, a validação dela (`c2pa_validacao`).
pub fn parse(data: &[u8]) -> ParsedFile {
    let mut f = parse_formato(data);
    #[cfg(feature = "c2pa-validacao")]
    c2pa_validacao::anotar(&mut f, data);
    gop::anotar(&mut f);
    f
}

fn parse_formato(data: &[u8]) -> ParsedFile {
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
    if png::detect(data) {
        return png::parse(data);
    }
    if flac::detect(data) {
        return flac::parse(data);
    }
    if amr::detect(data) {
        return amr::parse(data);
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
    if ps::detect(data) {
        return ps::parse(data);
    }
    if elementar::detect(data) {
        return elementar::parse(data);
    }
    // Antes do MP3: o ADTS exige três quadros coerentes e aceita ID3v2 no início.
    if adts::detect(data) {
        return adts::parse(data);
    }
    if mp3::detect(data) {
        return mp3::parse(data);
    }
    // Formato sem leitor: tenta localizar vídeo embutido e, se não houver,
    // ao menos diz o que o arquivo é quando a assinatura inicial é conhecida.
    if let Some(f) = elementar::embutido(data) {
        return f;
    }
    let (code, message) = match elementar::assinatura(data) {
        Some(nome) => ("FORMATO-IDENTIFICADO", format!("Pela assinatura inicial, o arquivo é: {nome}. O VFSA não tem leitor estrutural para esse formato.")),
        None => ("FORMATO-NAO-RECONHECIDO", "Nenhum leitor estrutural reconheceu o início do arquivo.".to_string()),
    };
    ParsedFile {
        format: "desconhecido".into(),
        size: data.len() as u64,
        root: Vec::new(),
        diagnostics: vec![Diagnostic { severity: Severity::Info, code: code.into(), message, offset: 0 }],
    }
}
