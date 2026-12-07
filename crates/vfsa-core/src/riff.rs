//! Parser estrutural da família RIFF: WAV (inclui Broadcast Wave e RF64) e AVI.
//!
//! Um chunk é: identificador (4 bytes), tamanho (32 bits), conteúdo e um byte
//! de preenchimento se o tamanho for ímpar. `RIFF` e `LIST` contêm um tipo de
//! 4 bytes seguido de sub-chunks; seus nós se chamam `RIFF:WAVE`, `LIST:INFO` etc.

use crate::model::{Diagnostic, Field, Node, ParsedFile, Severity, Value, BYTES_PREVIEW};
use crate::reader::{as_text, Cur};

const MAX_DEPTH: u32 = 16;

pub fn detect(data: &[u8]) -> bool {
    data.len() >= 12 && matches!(&data[0..4], b"RIFF" | b"RIFX" | b"RF64")
}

pub fn parse(data: &[u8]) -> ParsedFile {
    let mut p = Parser {
        data,
        diags: Vec::new(),
        big_endian: &data[0..4] == b"RIFX",
        rf64: &data[0..4] == b"RF64",
        ds64_data_size: None,
        stream_type: String::new(),
    };
    let root = p.walk(0, data.len() as u64, "", 0);
    let mut file = ParsedFile { format: "RIFF".into(), size: data.len() as u64, root, diagnostics: p.diags };
    file.finalize();
    file
}

/// Tipo de campo; a ordem dos bytes é a do arquivo (little-endian, salvo RIFX).
#[derive(Clone, Copy)]
enum G {
    U16,
    U32,
    I32,
    U64,
    FourCC,
    /// Texto em campo de tamanho fixo, terminado por NUL.
    Text(u64),
    Bytes(u64),
    /// Resto do chunk: texto se parecer texto, senão bytes.
    Rest,
}

type Spec = &'static [(&'static str, G)];

const FMT: Spec = &[
    ("wFormatTag", G::U16),
    ("nChannels", G::U16),
    ("nSamplesPerSec", G::U32),
    ("nAvgBytesPerSec", G::U32),
    ("nBlockAlign", G::U16),
    ("wBitsPerSample", G::U16),
];
const FMT_EXT: Spec = &[("wValidBitsPerSample", G::U16), ("dwChannelMask", G::U32), ("SubFormat", G::Bytes(16))];
const BEXT: Spec = &[
    ("Description", G::Text(256)),
    ("Originator", G::Text(32)),
    ("OriginatorReference", G::Text(32)),
    ("OriginationDate", G::Text(10)),
    ("OriginationTime", G::Text(8)),
    ("TimeReference", G::U64),
    ("Version", G::U16),
    ("UMID", G::Bytes(64)),
    ("LoudnessAndReserved", G::Bytes(190)),
    ("CodingHistory", G::Rest),
];
const DS64: Spec = &[("riffSize", G::U64), ("dataSize", G::U64), ("sampleCount", G::U64), ("tableLength", G::U32)];
const AVIH: Spec = &[
    ("dwMicroSecPerFrame", G::U32),
    ("dwMaxBytesPerSec", G::U32),
    ("dwPaddingGranularity", G::U32),
    ("dwFlags", G::U32),
    ("dwTotalFrames", G::U32),
    ("dwInitialFrames", G::U32),
    ("dwStreams", G::U32),
    ("dwSuggestedBufferSize", G::U32),
    ("dwWidth", G::U32),
    ("dwHeight", G::U32),
];
const STRH: Spec = &[
    ("fccType", G::FourCC),
    ("fccHandler", G::FourCC),
    ("dwFlags", G::U32),
    ("wPriority", G::U16),
    ("wLanguage", G::U16),
    ("dwInitialFrames", G::U32),
    ("dwScale", G::U32),
    ("dwRate", G::U32),
    ("dwStart", G::U32),
    ("dwLength", G::U32),
    ("dwSuggestedBufferSize", G::U32),
    ("dwQuality", G::U32),
    ("dwSampleSize", G::U32),
];
const BITMAPINFO: Spec = &[
    ("biSize", G::U32),
    ("biWidth", G::I32),
    ("biHeight", G::I32),
    ("biPlanes", G::U16),
    ("biBitCount", G::U16),
    ("biCompression", G::FourCC),
    ("biSizeImage", G::U32),
    ("biXPelsPerMeter", G::I32),
    ("biYPelsPerMeter", G::I32),
    ("biClrUsed", G::U32),
    ("biClrImportant", G::U32),
];
const REST: Spec = &[("value", G::Rest)];

fn format_tag_name(tag: u64) -> Option<&'static str> {
    Some(match tag {
        0x0001 => "PCM",
        0x0002 => "MS ADPCM",
        0x0003 => "IEEE float",
        0x0006 => "A-law",
        0x0007 => "µ-law",
        0x0011 => "IMA ADPCM",
        0x0031 => "GSM 6.10",
        0x0050 => "MPEG",
        0x0055 => "MP3",
        0x00FF => "AAC",
        0x2000 => "AC-3",
        0xFFFE => "WAVE_FORMAT_EXTENSIBLE",
        _ => return None,
    })
}

struct Parser<'a> {
    data: &'a [u8],
    diags: Vec<Diagnostic>,
    big_endian: bool,
    rf64: bool,
    /// Tamanho real do chunk `data` em arquivos RF64 (lido do `ds64`).
    ds64_data_size: Option<u64>,
    /// `fccType` do `strh` mais recente (AVI); decide como ler o `strf`.
    stream_type: String,
}

impl<'a> Parser<'a> {
    fn diag(&mut self, severity: Severity, code: &str, offset: u64, message: String) {
        self.diags.push(Diagnostic { severity, code: code.into(), message, offset });
    }

    fn uint(&self, cur: &mut Cur, n: u64) -> Option<u64> {
        if self.big_endian {
            cur.uint_be(n)
        } else {
            cur.uint_le(n)
        }
    }

    /// `list_type`: tipo do RIFF/LIST que contém estes chunks ("" na raiz).
    fn walk(&mut self, start: u64, end: u64, list_type: &str, depth: u32) -> Vec<Node> {
        let mut out = Vec::new();
        if depth > MAX_DEPTH {
            self.diag(Severity::Error, "RIFF-PROFUNDIDADE", start, "Aninhamento de listas além do limite; conteúdo não analisado.".into());
            return out;
        }
        let mut pos = start;
        while pos < end {
            let left = end - pos;
            let slice = &self.data[pos as usize..end as usize];
            if left < 8 || !slice[..4].iter().all(|c| (0x20..=0x7E).contains(c)) {
                let n = slice.len();
                if slice.iter().all(|b| *b == 0) {
                    self.diag(Severity::Info, "RIFF-PREENCHIMENTO-ZEROS", pos, format!("{n} bytes zerados após o último chunk."));
                } else {
                    let (sev, onde) = if depth == 0 { (Severity::Error, "do arquivo") } else { (Severity::Warning, "da lista") };
                    self.diag(sev, "RIFF-DADOS-NAO-RECONHECIDOS", pos, format!("{n} bytes no fim {onde} não formam um chunk válido."));
                }
                break;
            }
            let id: [u8; 4] = slice[..4].try_into().unwrap();
            let id_str = String::from_utf8_lossy(&id).into_owned();
            let mut cur = Cur::new(self.data, pos + 4, end);
            let declared = self.uint(&mut cur, 4).unwrap_or(0);
            let avail = left - 8;
            let mut size = declared;
            if self.rf64 && declared == 0xFFFF_FFFF {
                // Em RF64 o tamanho real vem do chunk ds64.
                size = match &id {
                    b"data" => self.ds64_data_size.unwrap_or(avail).min(avail),
                    _ => avail,
                };
            } else if size > avail {
                self.diag(Severity::Error, "RIFF-CHUNK-TRUNCADO", pos, format!("Chunk '{id_str}' declara {size} bytes, mas só há {avail} disponíveis."));
                size = avail;
            }
            let body_end = pos + 8 + size;
            let mut node = Node {
                id: 0,
                name: id_str,
                path: String::new(),
                offset: pos,
                size: 8 + size,
                header_size: 8,
                fields: Vec::new(),
                children: Vec::new(),
            };
            if matches!(&id, b"RIFF" | b"RIFX" | b"RF64" | b"LIST") {
                let mut c = Cur::new(self.data, pos + 8, body_end);
                match c.take(4) {
                    Some(t) => {
                        let form = String::from_utf8_lossy(t).into_owned();
                        node.fields.push(field("form_type", Value::Text(form.clone()), pos + 8, 4, None));
                        node.name = format!("{}:{}", node.name, form);
                        node.header_size = 12;
                        node.children = self.walk(pos + 12, body_end, &form, depth + 1);
                    }
                    None => self.diag(Severity::Warning, "RIFF-CAMPOS-TRUNCADOS", pos, format!("Lista '{}' sem o tipo de 4 bytes.", node.name)),
                }
            } else {
                self.body(&mut node, &id, list_type, body_end);
            }
            out.push(node);
            pos = body_end;
            // Byte de preenchimento após conteúdo de tamanho ímpar.
            if size % 2 == 1 && pos < end {
                pos += 1;
            }
        }
        out
    }

    fn body(&mut self, node: &mut Node, id: &[u8; 4], list_type: &str, end: u64) {
        let mut cur = Cur::new(self.data, node.offset + 8, end);
        let spec: Option<Spec> = match id {
            _ if list_type == "INFO" => Some(REST),
            b"fmt " => Some(FMT),
            b"bext" => Some(BEXT),
            b"ds64" => Some(DS64),
            b"avih" => Some(AVIH),
            b"strh" => Some(STRH),
            b"strf" => match self.stream_type.as_str() {
                "vids" => Some(BITMAPINFO),
                "auds" => Some(FMT),
                _ => None,
            },
            b"strn" | b"iXML" | b"_PMX" | b"JUNK" | b"PAD " | b"ISFT" | b"IDIT" | b"axml" => Some(REST),
            b"fact" => Some(&[("dwSampleLength", G::U32)]),
            _ => None,
        };
        let Some(spec) = spec else {
            if id == b"idx1" {
                node.fields.push(field("entries", Value::UInt((end - cur.pos) / 16), cur.pos, end - cur.pos, None));
            }
            return;
        };
        if !self.decode(&mut cur, spec, &mut node.fields) {
            self.diag(Severity::Warning, "RIFF-CAMPOS-TRUNCADOS", node.offset, format!("Chunk '{}' é menor que o esperado para seus campos.", node.name));
            return;
        }
        match id {
            b"strh" => self.stream_type = node.field("fccType").map(|f| f.value.to_string()).unwrap_or_default(),
            b"ds64" => {
                if let Some(Value::UInt(n)) = node.field("dataSize").map(|f| &f.value) {
                    self.ds64_data_size = Some(*n);
                }
            }
            _ => {}
        }
        // Extensão do formato de áudio (fmt e strf de áudio).
        let is_audio_format = id == b"fmt " || (id == b"strf" && self.stream_type == "auds");
        if is_audio_format {
            let tag = match node.field("wFormatTag").map(|f| &f.value) {
                Some(Value::UInt(t)) => *t,
                _ => 0,
            };
            if let Some(f) = node.fields.iter_mut().find(|f| f.name == "wFormatTag") {
                f.note = format_tag_name(tag).map(str::to_string);
            }
            if cur.left() >= 2 {
                self.decode(&mut cur, &[("cbSize", G::U16)], &mut node.fields);
                if tag == 0xFFFE && cur.left() >= 22 {
                    self.decode(&mut cur, FMT_EXT, &mut node.fields);
                }
            }
        }
    }

    fn decode(&self, cur: &mut Cur, spec: Spec, out: &mut Vec<Field>) -> bool {
        spec.iter().all(|(name, g)| self.decode_one(cur, name, *g, out).is_some())
    }

    fn decode_one(&self, cur: &mut Cur, name: &str, g: G, out: &mut Vec<Field>) -> Option<()> {
        let off = cur.pos;
        let value = match g {
            G::U16 => Value::UInt(self.uint(cur, 2)?),
            G::U32 => Value::UInt(self.uint(cur, 4)?),
            G::I32 => Value::Int(self.uint(cur, 4)? as u32 as i32 as i64),
            G::U64 => Value::UInt(self.uint(cur, 8)?),
            G::FourCC => Value::Text(fourcc(cur.take(4)?)),
            G::Text(n) => Value::Text(text(cur.take(n)?).unwrap_or_default()),
            G::Bytes(n) => {
                let b = cur.take(n)?;
                Value::Bytes(b[..b.len().min(BYTES_PREVIEW)].to_vec())
            }
            G::Rest => {
                let b = cur.rest();
                if b.is_empty() {
                    return Some(());
                }
                match text(b) {
                    Some(t) => Value::Text(t),
                    None => Value::Bytes(b[..b.len().min(BYTES_PREVIEW)].to_vec()),
                }
            }
        };
        out.push(field(name, value, off, cur.pos - off, None));
        Some(())
    }
}

fn field(name: &str, value: Value, offset: u64, size: u64, note: Option<String>) -> Field {
    Field { name: name.into(), value, offset, size, note }
}

fn fourcc(b: &[u8]) -> String {
    if b.iter().all(|c| *c == 0) {
        return String::new();
    }
    b.iter().map(|c| if (0x20..=0x7E).contains(c) { (*c as char).to_string() } else { format!("\\x{c:02X}") }).collect()
}

/// Texto até o primeiro NUL: UTF-8 se válido, senão Latin-1 (comum em chunks
/// INFO gravados por programas Windows). `None` se houver bytes de controle.
fn text(b: &[u8]) -> Option<String> {
    let b = &b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())];
    if b.is_empty() {
        return Some(String::new());
    }
    if let Some(t) = as_text(b) {
        return Some(t);
    }
    let printable = b.iter().all(|c| *c >= 0x20 && *c != 0x7F || matches!(*c, b'\n' | b'\r' | b'\t'));
    printable.then(|| b.iter().take(4096).map(|c| *c as char).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut v = id.to_vec();
        v.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        v.extend_from_slice(payload);
        if payload.len() % 2 == 1 {
            v.push(0);
        }
        v
    }

    fn wav() -> Vec<u8> {
        let fmt: Vec<u8> = [1u16.to_le_bytes().to_vec(), 2u16.to_le_bytes().to_vec(), 44100u32.to_le_bytes().to_vec(), 176400u32.to_le_bytes().to_vec(), 4u16.to_le_bytes().to_vec(), 16u16.to_le_bytes().to_vec()].concat();
        let info = [b"INFO".to_vec(), chunk(b"ISFT", b"Lavf62.12.101"), chunk(b"IART", b"Jo\xE3o")].concat();
        let body = [b"WAVE".to_vec(), chunk(b"fmt ", &fmt), chunk(b"LIST", &info), chunk(b"data", &[1, 2, 3, 4, 5, 6, 7, 8])].concat();
        chunk(b"RIFF", &body)
    }

    fn text_of(n: &Node, name: &str) -> String {
        n.field(name).unwrap().value.to_string()
    }

    #[test]
    fn wav_arvore_e_campos() {
        let data = wav();
        let f = crate::parse(&data);
        assert_eq!(f.format, "RIFF");
        assert_eq!(f.diagnostics, vec![]);
        let riff = f.find("RIFF:WAVE").unwrap();
        assert_eq!((riff.offset, riff.size, riff.header_size), (0, data.len() as u64, 12));
        let fmt = f.find("RIFF:WAVE/fmt ").unwrap();
        assert_eq!(fmt.field("wFormatTag").unwrap().note.as_deref(), Some("PCM"));
        assert_eq!(text_of(fmt, "nSamplesPerSec"), "44100");
        assert_eq!(fmt.field("nSamplesPerSec").unwrap().offset, fmt.offset + 12);
        assert_eq!(text_of(f.find("RIFF:WAVE/LIST:INFO/ISFT").unwrap(), "value"), "Lavf62.12.101");
        assert_eq!(text_of(f.find("RIFF:WAVE/LIST:INFO/IART").unwrap(), "value"), "João"); // Latin-1
        let d = f.find("RIFF:WAVE/data").unwrap();
        assert_eq!(d.offset + d.size, data.len() as u64);
    }

    #[test]
    fn truncado_e_dados_apos_o_fim() {
        let data = wav();
        let f = crate::parse(&data[..data.len() - 5]);
        let codes: Vec<_> = f.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(codes, ["RIFF-CHUNK-TRUNCADO", "RIFF-CHUNK-TRUNCADO"]); // RIFF e data
        assert_eq!(f.find("RIFF:WAVE/data").unwrap().size, 8 + 3);

        let mut extra = wav();
        let end = extra.len() as u64;
        extra.extend_from_slice(&[0xFF; 9]);
        let f = crate::parse(&extra);
        assert_eq!((f.diagnostics[0].code.as_str(), f.diagnostics[0].offset), ("RIFF-DADOS-NAO-RECONHECIDOS", end));
    }

    #[test]
    fn avi_strf_depende_do_strh() {
        let mut strh = b"vidsH264".to_vec();
        strh.extend_from_slice(&[0; 40]);
        let mut bih = 40u32.to_le_bytes().to_vec();
        bih.extend_from_slice(&640i32.to_le_bytes());
        bih.extend_from_slice(&480i32.to_le_bytes());
        bih.extend_from_slice(&[1, 0, 24, 0]);
        bih.extend_from_slice(b"H264");
        bih.extend_from_slice(&[0; 20]);
        let strl = [b"strl".to_vec(), chunk(b"strh", &strh), chunk(b"strf", &bih)].concat();
        let hdrl = [b"hdrl".to_vec(), chunk(b"avih", &[0; 40]), chunk(b"LIST", &strl)].concat();
        let data = chunk(b"RIFF", &[b"AVI ".to_vec(), chunk(b"LIST", &hdrl), chunk(b"JUNK", &[0; 6])].concat());
        let f = crate::parse(&data);
        assert_eq!(f.diagnostics, vec![]);
        let strf = f.find("RIFF:AVI /LIST:hdrl/LIST:strl/strf").unwrap();
        assert_eq!(text_of(strf, "biWidth"), "640");
        assert_eq!(text_of(strf, "biCompression"), "H264");
        assert_eq!(text_of(f.find("RIFF:AVI /LIST:hdrl/LIST:strl/strh").unwrap(), "fccHandler"), "H264");
    }

    #[test]
    fn nenhum_prefixo_ou_byte_corrompido_causa_panico() {
        let data = wav();
        for n in 0..=data.len() {
            let _ = crate::parse(&data[..n]);
        }
        for i in 0..data.len() {
            let mut d = data.clone();
            d[i] ^= 0xFF;
            let _ = crate::parse(&d);
        }
    }
}
