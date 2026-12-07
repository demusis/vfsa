//! Metadados por trilha, no vocabulário do MediaInfo (General, Video, Audio…).
//! Fica no núcleo para que o motor de regras não dependa da FFI.

use serde::Serialize;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct MediaFacts {
    /// Versão da biblioteca que gerou os dados, ex.: "MediaInfoLib - v26.10".
    pub library_version: String,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Track {
    /// "General", "Video", "Audio", "Text", "Image", "Menu", "Other".
    pub kind: String,
    /// Ordem entre as trilhas do mesmo tipo, a partir de 1.
    pub index: u32,
    /// Campos na ordem em que o MediaInfo os emite; nomes podem se repetir.
    pub fields: Vec<(String, String)>,
}

impl Track {
    pub fn get(&self, field: &str) -> Option<&str> {
        self.fields.iter().find(|(k, _)| k == field).map(|(_, v)| v.as_str())
    }
}

impl MediaFacts {
    /// Trilhas do tipo `kind` (sem distinguir maiúsculas); `occurrence` None = todas.
    pub fn tracks_of<'a>(&'a self, kind: &'a str, occurrence: Option<u32>) -> impl Iterator<Item = &'a Track> {
        self.tracks
            .iter()
            .filter(move |t| t.kind.eq_ignore_ascii_case(kind) && occurrence.map_or(true, |o| t.index == o))
    }
}
