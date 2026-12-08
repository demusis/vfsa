//! Parser estrutural de EBML / Matroska (MKV, MKA, WebM).
//!
//! É um caminhador genérico guiado pela tabela `ebml_schema` (gerada do
//! esquema do MediaConch): cada elemento é ID de tamanho variável, tamanho de
//! tamanho variável e conteúdo. Elementos "master" contêm outros elementos; os
//! demais viram um nó com o campo `value`.

use crate::ebml_schema::{Tipo, ELEMENTOS};
use crate::isobmff::mac_time;
use crate::model::{Diagnostic, Field, Node, ParsedFile, Severity, Value, BYTES_PREVIEW};
use crate::nal::{self, Codec};

const MAX_DEPTH: u32 = 16;
/// Máximo de diagnósticos repetitivos (elemento desconhecido, pai inválido).
const MAX_REPETIDOS: u32 = 50;
/// IDs desconhecidos seguidos, em um mesmo nível, antes de desistir dele.
const MAX_DESCONHECIDOS_SEGUIDOS: u32 = 3;

const ID_EBML: u32 = 0x1A45_DFA3;
const ID_CRC32: u32 = 0xBF;
const ID_VOID: u32 = 0xEC;
const ID_SIMPLE_BLOCK: u32 = 0xA3;
const ID_BLOCK: u32 = 0xA1;
/// Segundos entre 1904-01-01 e 2001-01-01 (época das datas Matroska).
const EPOCA_2001_DESDE_1904: i64 = 2_082_844_800 + 978_307_200;

pub fn detect(data: &[u8]) -> bool {
    data.starts_with(&ID_EBML.to_be_bytes())
}

pub fn parse(data: &[u8]) -> ParsedFile {
    let mut p = Parser { data, diags: Vec::new(), desconhecidos: 0, pais_invalidos: 0 };
    let (mut root, _) = p.walk(0, data.len() as u64, 0, false, 0);
    inserir_nal(data, &mut root);
    let mut file = ParsedFile { format: "Matroska".into(), size: data.len() as u64, root, diagnostics: p.diags };
    file.finalize();
    file
}

/// Limite de unidades NAL detalhadas por arquivo (memória).
const MAX_NAL: usize = 600_000;

/// Em trilhas de vídeo H.264/H.265, cada bloco ganha como filhos as suas
/// unidades NAL. Blocos com "lacing" (vários quadros em um bloco) ficam como estão.
fn inserir_nal(data: &[u8], root: &mut [Node]) {
    // Trilha -> (codec, bytes do prefixo de tamanho), do CodecPrivate (avcC/hvcC).
    let mut trilhas: Vec<(u64, Codec, u64, nal::Contexto)> = Vec::new();
    for seg in root.iter().filter(|n| n.name == "Segment") {
        for te in seg.children.iter().filter(|n| n.name == "Tracks").flat_map(|t| &t.children).filter(|n| n.name == "TrackEntry") {
            let filho = |nome: &str| te.children.iter().find(|c| c.name == nome).and_then(|c| c.field("value"));
            let (Some(num), Some(id), Some(priv_)) = (filho("TrackNumber"), filho("CodecID"), filho("CodecPrivate")) else { continue };
            let (codec, pos) = match id.value.to_string().as_str() {
                "V_MPEG4/ISO/AVC" => (Codec::H264, 4),
                "V_MPEGH/ISO/HEVC" => (Codec::H265, 21),
                _ => continue,
            };
            if let (Value::UInt(n), Some(b)) = (&num.value, data.get((priv_.offset + pos) as usize)) {
                let cfg = data.get(priv_.offset as usize..priv_.offset.saturating_add(priv_.size).min(data.len() as u64) as usize).unwrap_or(&[]);
                trilhas.push((*n, codec, (b & 3) as u64 + 1, nal::Contexto::da_configuracao(codec, cfg)));
            }
        }
    }
    if trilhas.is_empty() {
        return;
    }
    fn rec(data: &[u8], nos: &mut [Node], trilhas: &mut [(u64, Codec, u64, nal::Contexto)], total: &mut usize) {
        for n in nos {
            if matches!(n.name.as_str(), "SimpleBlock" | "Block") {
                let (Some(Value::UInt(t)), Some(flags)) = (n.field("track_number").map(|f| &f.value), n.field("flags")) else { continue };
                let Some((_, codec, len, ctx)) = trilhas.iter_mut().find(|x| x.0 == *t) else { continue };
                // Bits 1-2 das flags: lacing.
                if matches!(flags.value, Value::UInt(f) if f & 0x06 == 0) && *total < MAX_NAL {
                    n.children = nal::length_prefixed_com(data, flags.offset + 1, n.offset + n.size, *len, *codec, ctx);
                    *total += n.children.len();
                }
            } else {
                rec(data, &mut n.children, trilhas, total);
            }
        }
    }
    rec(data, root, &mut trilhas, &mut 0);
}

fn esquema(id: u32) -> Option<(&'static str, Tipo, u32)> {
    ELEMENTOS.binary_search_by_key(&id, |e| e.0).ok().map(|i| (ELEMENTOS[i].1, ELEMENTOS[i].2, ELEMENTOS[i].3))
}

/// CRC-32 (IEEE 802.3), como usado pelo elemento CRC-32 do EBML.
pub(crate) fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, e) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *e = c;
    }
    !data.iter().fold(!0u32, |c, b| table[((c ^ *b as u32) & 0xFF) as usize] ^ (c >> 8))
}

/// Inteiro de tamanho variável em `data[pos..end]`, com até `max` bytes.
/// Devolve (valor, bytes lidos, todos os bits de valor em 1).
/// `manter_marcador`: os IDs incluem o bit marcador; os tamanhos não.
fn vint(data: &[u8], pos: u64, end: u64, max: u32, manter_marcador: bool) -> Option<(u64, u64, bool)> {
    let first = *data.get(pos as usize).filter(|_| pos < end)?;
    let len = first.leading_zeros() + 1;
    if len > max || pos + len as u64 > end {
        return None;
    }
    let bytes = &data[pos as usize..(pos + len as u64) as usize];
    let raw = bytes.iter().fold(0u64, |a, b| (a << 8) | *b as u64);
    let mask = (1u64 << (7 * len)) - 1;
    let value = raw & mask;
    Some((if manter_marcador { raw } else { value }, len as u64, value == mask))
}

struct Parser<'a> {
    data: &'a [u8],
    diags: Vec<Diagnostic>,
    desconhecidos: u32,
    pais_invalidos: u32,
}

impl<'a> Parser<'a> {
    fn diag(&mut self, severity: Severity, code: &str, offset: u64, message: String) {
        self.diags.push(Diagnostic { severity, code: code.into(), message, offset });
    }

    /// Lê os elementos de `[start, end)`. Se o pai tem tamanho desconhecido
    /// (`pai_aberto`), para ao encontrar um elemento que não é filho dele.
    /// Devolve os nós e a posição onde parou.
    fn walk(&mut self, start: u64, end: u64, pai: u32, pai_aberto: bool, depth: u32) -> (Vec<Node>, u64) {
        let mut out = Vec::new();
        let mut pos = start;
        let mut desconhecidos_seguidos = 0;
        while pos < end {
            let slice = &self.data[pos as usize..end as usize];
            let Some((id, id_len, _)) = vint(self.data, pos, end, 4, true) else {
                self.residuo(pos, slice, depth);
                return (out, end);
            };
            let id = id as u32;
            let conhecido = esquema(id);
            let global = matches!(id, ID_CRC32 | ID_VOID);
            if let Some((_, _, pai_esperado)) = conhecido {
                if pai_aberto && !global && pai_esperado != pai {
                    return (out, pos); // pertence a um nível acima
                }
            }
            let Some((size, size_len, aberto)) = vint(self.data, pos + id_len, end, 8, false) else {
                self.diag(Severity::Error, "EBML-CABECALHO-TRUNCADO", pos, "Cabeçalho de elemento incompleto ou com tamanho inválido.".into());
                return (out, end);
            };
            let nome = conhecido.map_or_else(|| format!("0x{id:X}"), |c| c.0.to_string());
            match conhecido {
                None => {
                    desconhecidos_seguidos += 1;
                    if desconhecidos_seguidos > MAX_DESCONHECIDOS_SEGUIDOS {
                        // Vários IDs desconhecidos em sequência: não é EBML válido daqui em diante.
                        let primeiro = out.len() + 1 - desconhecidos_seguidos as usize;
                        let inicio = out.get(primeiro).map_or(pos, |n: &Node| n.offset);
                        out.truncate(primeiro);
                        self.residuo(inicio, &self.data[inicio as usize..end as usize], depth);
                        return (out, end);
                    }
                    self.desconhecidos += 1;
                    if self.desconhecidos <= MAX_REPETIDOS {
                        self.diag(Severity::Info, "EBML-ELEMENTO-DESCONHECIDO", pos, format!("Elemento {nome} não consta do esquema Matroska."));
                    }
                }
                Some((_, _, pai_esperado)) => {
                    desconhecidos_seguidos = 0;
                    if !global && pai_esperado != pai {
                        self.pais_invalidos += 1;
                        if self.pais_invalidos <= MAX_REPETIDOS {
                            let esperado = esquema(pai_esperado).map_or("a raiz", |e| e.0);
                            self.diag(Severity::Warning, "EBML-PAI-INVALIDO", pos, format!("Elemento '{nome}' fora do lugar: o esquema o prevê dentro de {esperado}."));
                        }
                    }
                }
            }

            let header = id_len + size_len;
            let body_start = pos + header;
            let tipo = conhecido.map_or(Tipo::Binary, |c| c.1);
            let mut body_end = if aberto {
                if tipo != Tipo::Master {
                    self.diag(Severity::Error, "EBML-TAMANHO-INVALIDO", pos, format!("Elemento '{nome}' com tamanho desconhecido, o que só é permitido em elementos master."));
                }
                end
            } else if size > end - body_start {
                self.diag(Severity::Error, "EBML-ELEMENTO-TRUNCADO", pos, format!("Elemento '{nome}' declara {size} bytes, mas só há {} disponíveis.", end - body_start));
                end
            } else {
                body_start + size
            };

            let mut node = Node { id: 0, name: nome, path: String::new(), offset: pos, size: 0, header_size: header, fields: Vec::new(), children: Vec::new() };
            if tipo == Tipo::Master && depth < MAX_DEPTH {
                let (children, reached) = self.walk(body_start, body_end, id, aberto, depth + 1);
                node.children = children;
                if aberto {
                    body_end = reached;
                }
                self.confere_crc(&mut node, body_end);
            } else {
                if tipo == Tipo::Master {
                    self.diag(Severity::Error, "EBML-PROFUNDIDADE", pos, "Aninhamento de elementos além do limite; conteúdo não analisado.".into());
                }
                self.folha(&mut node, id, tipo, body_start, body_end);
            }
            node.size = body_end - pos;
            out.push(node);
            pos = body_end;
        }
        (out, pos)
    }

    /// Bytes que não formam um elemento, no fim de um nível.
    fn residuo(&mut self, pos: u64, slice: &[u8], depth: u32) {
        let n = slice.len();
        if slice.iter().all(|b| *b == 0) {
            self.diag(Severity::Info, "EBML-PREENCHIMENTO-ZEROS", pos, format!("{n} bytes zerados após o último elemento."));
        } else {
            let (sev, onde) = if depth == 0 { (Severity::Error, "do arquivo") } else { (Severity::Warning, "do elemento") };
            self.diag(sev, "EBML-DADOS-NAO-RECONHECIDOS", pos, format!("{n} bytes no fim {onde} não formam um elemento EBML válido."));
        }
    }

    /// Se o master começa com um elemento CRC-32, confere-o contra o restante do conteúdo.
    fn confere_crc(&mut self, master: &mut Node, body_end: u64) {
        let Some(crc) = master.children.first_mut().filter(|c| c.name == "CRC-32" && c.size - c.header_size == 4) else {
            return;
        };
        let inicio = crc.offset + crc.size;
        let gravado = u32::from_le_bytes(self.data[(inicio - 4) as usize..inicio as usize].try_into().unwrap());
        let calculado = crc32(&self.data[inicio as usize..body_end as usize]);
        let valido = gravado == calculado;
        if let Some(f) = crc.fields.first_mut() {
            f.note = Some(if valido { format!("0x{gravado:08X}, válido") } else { format!("0x{gravado:08X}, INVÁLIDO (calculado 0x{calculado:08X})") });
        }
        if !valido {
            let (offset, nome) = (crc.offset, master.name.clone());
            self.diag(Severity::Error, "EBML-CRC-INVALIDO", offset, format!("CRC-32 de '{nome}' é 0x{gravado:08X}, mas o conteúdo dá 0x{calculado:08X}: o elemento foi alterado ou está corrompido."));
        }
    }

    fn folha(&mut self, node: &mut Node, id: u32, tipo: Tipo, start: u64, end: u64) {
        let b = &self.data[start as usize..end as usize];
        let size = end - start;
        let mut push = |name: &str, value: Value, offset: u64, size: u64, note: Option<String>| {
            node.fields.push(Field { name: name.into(), value, offset, size, note });
        };
        let bytes = |b: &[u8]| Value::Bytes(b[..b.len().min(BYTES_PREVIEW)].to_vec());
        let be = |b: &[u8]| b.iter().fold(0u64, |a, x| (a << 8) | *x as u64);
        match tipo {
            _ if matches!(id, ID_SIMPLE_BLOCK | ID_BLOCK) => {
                // Cabeçalho do bloco: trilha, tempo relativo ao cluster e flags.
                if let Some((trilha, n, _)) = vint(self.data, start, end, 8, false) {
                    push("track_number", Value::UInt(trilha), start, n, None);
                    if size >= n + 3 {
                        let t = &b[n as usize..];
                        push("timecode", Value::Int(i16::from_be_bytes([t[0], t[1]]) as i64), start + n, 2, None);
                        push("flags", Value::UInt(t[2] as u64), start + n + 2, 1, (id == ID_SIMPLE_BLOCK && t[2] & 0x80 != 0).then(|| "quadro-chave".into()));
                    }
                }
            }
            Tipo::UInt if size <= 8 => push("value", Value::UInt(be(b)), start, size, None),
            Tipo::Int if size <= 8 => {
                let shift = 64 - 8 * size as u32;
                let v = if size == 0 { 0 } else { ((be(b) << shift) as i64) >> shift };
                push("value", Value::Int(v), start, size, None);
            }
            Tipo::Float if matches!(size, 0 | 4 | 8) => {
                let v = match size {
                    4 => f32::from_bits(be(b) as u32) as f64,
                    8 => f64::from_bits(be(b)),
                    _ => 0.0,
                };
                push("value", Value::Float(v), start, size, None);
            }
            Tipo::Date if size == 8 => {
                let ns = be(b) as i64;
                let desde_1904 = EPOCA_2001_DESDE_1904 + ns.div_euclid(1_000_000_000);
                let note = (desde_1904 > 0).then(|| mac_time(desde_1904 as u64));
                push("value", Value::Int(ns), start, size, note);
            }
            Tipo::Str | Tipo::Utf8 => {
                let t = &b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())];
                push("value", Value::Text(String::from_utf8_lossy(t).chars().take(4096).collect()), start, size, None);
            }
            _ => {
                if size > 0 {
                    push("value", bytes(b), start, size, None);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Elemento com tamanho codificado em 1 byte (conteúdo < 127) ou 8 bytes.
    fn el(id: u32, payload: &[u8]) -> Vec<u8> {
        let idb = id.to_be_bytes();
        let mut v = idb[idb.iter().position(|b| *b != 0).unwrap()..].to_vec();
        if payload.len() < 127 {
            v.push(0x80 | payload.len() as u8);
        } else {
            v.push(0x01);
            v.extend_from_slice(&(payload.len() as u64).to_be_bytes()[1..]);
        }
        v.extend_from_slice(payload);
        v
    }

    fn mkv(cabecalho_com_crc: bool) -> Vec<u8> {
        let corpo = [el(0x4286, &[1]), el(0x4282, b"matroska")].concat();
        let cab = if cabecalho_com_crc { [el(0xBF, &crc32(&corpo).to_le_bytes()), corpo].concat() } else { corpo };
        let info = el(0x1549A966, &[el(0x2AD7B1, &[0x0F, 0x42, 0x40]), el(0x4D80, b"Lavf62.12.101"), el(0x5741, b"Lavf62.12.101"), el(0x4461, &0i64.to_be_bytes())].concat());
        let tracks = el(0x1654AE6B, &el(0xAE, &[el(0xD7, &[1]), el(0x86, b"V_MPEG4/ISO/AVC")].concat()));
        let cluster = el(0x1F43B675, &[el(0xE7, &[0]), el(0xA3, &[0x81, 0x00, 0x21, 0x80, 9, 9, 9]), el(0xEC, &[0; 130])].concat());
        [el(ID_EBML, &cab), el(0x18538067, &[info, tracks, cluster].concat())].concat()
    }

    fn valor(f: &ParsedFile, path: &str) -> String {
        f.find(path).unwrap_or_else(|| panic!("{path} ausente")).field("value").unwrap().value.to_string()
    }

    #[test]
    fn arvore_e_campos() {
        let data = mkv(false);
        let f = crate::parse(&data);
        assert_eq!(f.format, "Matroska");
        assert_eq!(f.diagnostics, vec![]);
        assert_eq!(f.root.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["EBML", "Segment"]);
        assert_eq!(valor(&f, "EBML/DocType"), "matroska");
        assert_eq!(valor(&f, "Segment/Info/TimecodeScale"), "1000000");
        assert_eq!(valor(&f, "Segment/Info/WritingApp"), "Lavf62.12.101");
        assert_eq!(f.find("Segment/Info/DateUTC").unwrap().field("value").unwrap().note.as_deref(), Some("2001-01-01T00:00:00Z"));
        assert_eq!(valor(&f, "Segment/Tracks/TrackEntry/CodecID"), "V_MPEG4/ISO/AVC");
        let bloco = f.find("Segment/Cluster/SimpleBlock").unwrap();
        assert_eq!(bloco.field("track_number").unwrap().value, Value::UInt(1));
        assert_eq!(bloco.field("timecode").unwrap().value, Value::Int(0x21));
        assert_eq!(bloco.field("flags").unwrap().note.as_deref(), Some("quadro-chave"));
        let void = f.find("Segment/Cluster/Void").unwrap();
        assert_eq!((void.header_size, void.size), (9, 139)); // tamanho em 8 bytes
        let seg = f.find("Segment").unwrap();
        assert_eq!(seg.offset + seg.size, data.len() as u64);
        let app = f.find("Segment/Info/MuxingApp").unwrap().field("value").unwrap();
        assert_eq!(&data[app.offset as usize..(app.offset + app.size) as usize], b"Lavf62.12.101");
    }

    #[test]
    fn crc_do_cabecalho() {
        let data = mkv(true);
        let f = crate::parse(&data);
        assert_eq!(f.diagnostics, vec![]);
        assert!(f.find("EBML/CRC-32").unwrap().fields[0].note.as_deref().unwrap().ends_with("válido"));
        // Altera um byte coberto pelo CRC ("matroska" -> "matroskb").
        let mut alterado = data.clone();
        let i = alterado.windows(8).position(|w| w == b"matroska").unwrap() + 7;
        alterado[i] = b'b';
        let f = crate::parse(&alterado);
        assert_eq!(f.diagnostics.iter().map(|d| d.code.as_str()).collect::<Vec<_>>(), ["EBML-CRC-INVALIDO"]);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn truncado_lixo_e_tamanho_desconhecido() {
        let data = mkv(false);
        let f = crate::parse(&data[..data.len() - 50]);
        let codes: Vec<_> = f.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(codes, ["EBML-ELEMENTO-TRUNCADO"; 3]); // Segment, Cluster, Void

        let mut lixo = data.clone();
        let fim = lixo.len() as u64;
        lixo.extend_from_slice(&[0x00, 0x11, 0x22, 0x33, 0x44]);
        let f = crate::parse(&lixo);
        assert_eq!((f.diagnostics[0].code.as_str(), f.diagnostics[0].offset, f.diagnostics[0].severity), ("EBML-DADOS-NAO-RECONHECIDOS", fim, Severity::Error));
        assert_eq!(f.root.len(), 2);

        // Segment e Cluster de tamanho desconhecido (transmissão ao vivo): o
        // segundo Cluster encerra o primeiro.
        let cluster = |t: u8| [vec![0x1F, 0x43, 0xB6, 0x75, 0xFF], el(0xE7, &[t]), el(0xA3, &[0x81, 0, 0, 0x80, 1])].concat();
        let vivo = [el(ID_EBML, &el(0x4282, b"webm")), vec![0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF], cluster(0), cluster(5)].concat();
        let f = crate::parse(&vivo);
        assert_eq!(f.diagnostics, vec![]);
        assert_eq!(valor(&f, "Segment/Cluster[1]/Timecode"), "0");
        assert_eq!(valor(&f, "Segment/Cluster[2]/Timecode"), "5");
        let c1 = f.find("Segment/Cluster[1]").unwrap();
        assert_eq!(c1.offset + c1.size, f.find("Segment/Cluster[2]").unwrap().offset);

        // Elemento fora do lugar e elemento desconhecido.
        let f = crate::parse(&[el(ID_EBML, &el(0x86, b"x")), el(0x18538067, &el(0x7E7E, &[1]))].concat());
        let codes: Vec<_> = f.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(codes, ["EBML-PAI-INVALIDO", "EBML-ELEMENTO-DESCONHECIDO"]);
        assert!(f.find("Segment/0x7E7E").is_some());
    }

    #[test]
    fn nenhum_prefixo_ou_byte_corrompido_causa_panico() {
        let data = mkv(true);
        for n in 0..=data.len() {
            let _ = crate::parse(&data[..n]);
        }
        for i in 0..data.len() {
            for x in [0xFF, 0x01, 0x80] {
                let mut d = data.clone();
                d[i] ^= x;
                let _ = crate::parse(&d);
            }
        }
    }
}
