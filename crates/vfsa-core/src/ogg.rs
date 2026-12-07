//! Parser estrutural do contêiner Ogg (Vorbis, Opus, FLAC-em-Ogg, Theora…).
//!
//! O arquivo é uma sequência de páginas `OggS`. Cada página vira um nó, com
//! os campos do cabeçalho e a verificação do CRC. Nas páginas iniciais, os
//! pacotes de identificação e de comentários (onde ficam o nome do
//! codificador e as etiquetas) viram nós filhos.

use crate::model::{Diagnostic, Field, Node, ParsedFile, Severity, Value};
use crate::reader::Cur;
use std::collections::HashMap;

const MAX_COMMENTS: u64 = 256;

pub fn detect(data: &[u8]) -> bool {
    data.starts_with(b"OggS")
}

fn field(name: impl Into<String>, value: Value, offset: u64, size: u64, note: Option<String>) -> Field {
    Field { name: name.into(), value, offset, size, note }
}

/// CRC-32 do Ogg: polinômio 0x04C11DB7, sem reflexão, valor inicial zero.
fn crc_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    for (i, e) in t.iter_mut().enumerate() {
        let mut r = (i as u32) << 24;
        for _ in 0..8 {
            r = if r & 0x8000_0000 != 0 { (r << 1) ^ 0x04C1_1DB7 } else { r << 1 };
        }
        *e = r;
    }
    t
}

/// CRC da página, com os 4 bytes do campo de CRC (posição 22) tratados como zero.
fn page_crc(table: &[u32; 256], page: &[u8]) -> u32 {
    page.iter().enumerate().fold(0u32, |crc, (i, b)| {
        let b = if (22..26).contains(&i) { 0 } else { *b };
        (crc << 8) ^ table[((crc >> 24) as u8 ^ b) as usize]
    })
}

/// Estado de cada fluxo lógico (número de série).
#[derive(Default)]
struct Stream {
    last_seq: Option<u64>,
    /// A próxima página deve começar com o pacote de comentários.
    expect_comments: bool,
}

pub fn parse(data: &[u8]) -> ParsedFile {
    let len = data.len() as u64;
    let table = crc_table();
    let mut diags: Vec<Diagnostic> = Vec::new();
    let mut diag = |severity, code: &str, offset, message: String| diags.push(Diagnostic { severity, code: code.into(), message, offset });
    let mut root = Vec::new();
    let mut streams: HashMap<u64, Stream> = HashMap::new();
    let mut pos = 0u64;

    while pos < len {
        let rest = &data[pos as usize..];
        if !rest.starts_with(b"OggS") {
            // Fora de sincronismo: procura a próxima página.
            let next = rest.windows(4).skip(1).position(|w| w == b"OggS").map(|i| pos + 1 + i as u64);
            let n = next.unwrap_or(len) - pos;
            let msg = match next {
                Some(_) => format!("{n} bytes entre páginas não pertencem a nenhuma página Ogg."),
                None => format!("{n} bytes após a última página não pertencem a nenhuma página Ogg."),
            };
            diag(Severity::Error, "OGG-DADOS-NAO-RECONHECIDOS", pos, msg);
            match next {
                Some(p) => pos = p,
                None => break,
            }
            continue;
        }
        if rest.len() < 27 || rest.len() < 27 + rest[26] as usize {
            diag(Severity::Error, "OGG-PAGINA-TRUNCADA", pos, "Cabeçalho de página incompleto no fim do arquivo.".into());
            break;
        }
        let nseg = rest[26] as u64;
        let lacing = &rest[27..27 + nseg as usize];
        let header_size = 27 + nseg;
        let body_size: u64 = lacing.iter().map(|b| *b as u64).sum();
        let mut size = header_size + body_size;
        let truncated = pos + size > len;
        if truncated {
            diag(Severity::Error, "OGG-PAGINA-TRUNCADA", pos, format!("Página declara {size} bytes, mas só há {} disponíveis.", len - pos));
            size = len - pos;
        }

        let mut cur = Cur::new(data, pos + 4, pos + size);
        let mut fields = Vec::new();
        let version = cur.uint_le(1).unwrap_or(0);
        let flags = cur.uint_le(1).unwrap_or(0);
        let granule = cur.uint_le(8).unwrap_or(0) as i64;
        let serial = cur.uint_le(4).unwrap_or(0);
        let seq = cur.uint_le(4).unwrap_or(0);
        let crc = cur.uint_le(4).unwrap_or(0);
        let flag_names: Vec<&str> =
            [(1, "continuação de pacote"), (2, "início de fluxo"), (4, "fim de fluxo")].iter().filter(|(b, _)| flags & b != 0).map(|(_, n)| *n).collect();
        fields.push(field("version", Value::UInt(version), pos + 4, 1, None));
        fields.push(field("header_type", Value::UInt(flags), pos + 5, 1, (!flag_names.is_empty()).then(|| flag_names.join(", "))));
        fields.push(field("granule_position", Value::Int(granule), pos + 6, 8, (granule == -1).then(|| "nenhum pacote termina nesta página".into())));
        fields.push(field("serial_number", Value::UInt(serial), pos + 14, 4, Some(format!("0x{serial:08X}"))));
        fields.push(field("page_sequence", Value::UInt(seq), pos + 18, 4, None));
        let crc_note = if truncated {
            "não verificado (página truncada)".to_string()
        } else {
            let calc = page_crc(&table, &rest[..size as usize]);
            if calc == crc as u32 {
                format!("0x{crc:08X}, válido")
            } else {
                diag(Severity::Error, "OGG-CRC-INVALIDO", pos, format!("CRC da página {seq} é 0x{crc:08X}, mas o conteúdo dá 0x{calc:08X}: a página foi alterada ou está corrompida."));
                format!("0x{crc:08X}, INVÁLIDO (calculado 0x{calc:08X})")
            }
        };
        fields.push(field("checksum", Value::UInt(crc), pos + 22, 4, Some(crc_note)));
        fields.push(field("segment_count", Value::UInt(nseg), pos + 26, 1, None));
        fields.push(field("payload_size", Value::UInt(body_size), pos + 27, nseg, Some("soma da tabela de segmentos".into())));

        // Continuidade da numeração dentro do fluxo.
        let st = streams.entry(serial).or_default();
        if let Some(last) = st.last_seq {
            if seq != last + 1 {
                diag(Severity::Warning, "OGG-SEQUENCIA-DESCONTINUA", pos, format!("Página {seq} do fluxo 0x{serial:08X} vem depois da página {last}: páginas ausentes, repetidas ou fora de ordem."));
            }
        }
        st.last_seq = Some(seq);

        // Primeiro pacote da página (até o primeiro segmento menor que 255).
        let first_len: u64 = lacing.iter().scan(false, |done, b| if *done { None } else { *done = *b < 255; Some(*b as u64) }).sum();
        let body_start = pos + header_size;
        let packet_end = (body_start + first_len).min(pos + size);
        let mut children = Vec::new();
        if flags & 1 == 0 && first_len > 0 {
            if flags & 2 != 0 {
                children.extend(identification(data, body_start, packet_end));
                st.expect_comments = true;
            } else if std::mem::take(&mut st.expect_comments) {
                children.extend(comments(data, body_start, packet_end));
            }
        }

        root.push(Node { id: 0, name: "OggS".into(), path: String::new(), offset: pos, size, header_size, fields, children });
        pos += size;
    }

    let mut file = ParsedFile { format: "Ogg".into(), size: len, root, diagnostics: diags };
    file.finalize();
    file
}

fn packet_node(name: &str, start: u64, end: u64, fields: Vec<Field>) -> Node {
    Node { id: 0, name: name.into(), path: String::new(), offset: start, size: end - start, header_size: 0, fields, children: Vec::new() }
}

/// Pacote de identificação do codec, na página de início de fluxo.
fn identification(data: &[u8], start: u64, end: u64) -> Option<Node> {
    let p = &data[start as usize..end as usize];
    let mut cur = Cur::new(data, start, end);
    let mut f = Vec::new();
    let put = |f: &mut Vec<Field>, cur: &mut Cur, name: &str, n: u64, signed: bool| -> Option<()> {
        let off = cur.pos;
        let v = cur.uint_le(n)?;
        let value = if signed {
            let shift = 64 - 8 * n as u32;
            Value::Int(((v << shift) as i64) >> shift)
        } else {
            Value::UInt(v)
        };
        f.push(field(name, value, off, n, None));
        Some(())
    };
    let codec = if p.starts_with(b"\x01vorbis") {
        cur.take(7);
        let _ = (|| {
            put(&mut f, &mut cur, "vorbis_version", 4, false)?;
            put(&mut f, &mut cur, "audio_channels", 1, false)?;
            put(&mut f, &mut cur, "audio_sample_rate", 4, false)?;
            put(&mut f, &mut cur, "bitrate_maximum", 4, true)?;
            put(&mut f, &mut cur, "bitrate_nominal", 4, true)?;
            put(&mut f, &mut cur, "bitrate_minimum", 4, true)
        })();
        "Vorbis"
    } else if p.starts_with(b"OpusHead") {
        cur.take(8);
        let _ = (|| {
            put(&mut f, &mut cur, "version", 1, false)?;
            put(&mut f, &mut cur, "channel_count", 1, false)?;
            put(&mut f, &mut cur, "pre_skip", 2, false)?;
            put(&mut f, &mut cur, "input_sample_rate", 4, false)?;
            put(&mut f, &mut cur, "output_gain", 2, true)?;
            put(&mut f, &mut cur, "channel_mapping_family", 1, false)
        })();
        "Opus"
    } else if p.starts_with(b"\x7fFLAC") {
        "FLAC"
    } else if p.starts_with(b"\x80theora") {
        "Theora"
    } else if p.starts_with(b"Speex   ") {
        "Speex"
    } else if p.starts_with(b"fishead\0") {
        "Skeleton"
    } else {
        return None;
    };
    f.insert(0, field("codec", Value::Text(codec.into()), start, 0, None));
    Some(packet_node("identification", start, end, f))
}

/// Pacote de comentários (Vorbis comment / OpusTags): fornecedor e etiquetas
/// `CHAVE=valor`. Cada etiqueta vira um campo com o nome da chave em maiúsculas.
fn comments(data: &[u8], start: u64, end: u64) -> Option<Node> {
    let p = &data[start as usize..end as usize];
    let magic = if p.starts_with(b"\x03vorbis") {
        7
    } else if p.starts_with(b"OpusTags") {
        8
    } else {
        return None;
    };
    let mut cur = Cur::new(data, start + magic, end);
    let mut f = Vec::new();
    let string = |cur: &mut Cur| -> Option<(String, u64, u64)> {
        let off = cur.pos;
        let n = cur.uint_le(4)?;
        let b = cur.take(n)?;
        Some((String::from_utf8_lossy(b).chars().take(4096).collect(), off, 4 + n))
    };
    let _ = (|| {
        let (vendor, off, size) = string(&mut cur)?;
        f.push(field("vendor", Value::Text(vendor), off, size, None));
        let off = cur.pos;
        let count = cur.uint_le(4)?;
        f.push(field("comment_count", Value::UInt(count), off, 4, None));
        for _ in 0..count.min(MAX_COMMENTS) {
            let (text, off, size) = string(&mut cur)?;
            let (name, value) = match text.split_once('=') {
                Some((k, v)) if !k.is_empty() => (k.to_uppercase(), v.to_string()),
                _ => ("comment".to_string(), text),
            };
            f.push(field(name, Value::Text(value), off, size, None));
        }
        Some(())
    })();
    Some(packet_node("comments", start, end, f))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Monta uma página com um único pacote (menor que 255 bytes) e CRC correto.
    fn page(flags: u8, serial: u32, seq: u32, packet: &[u8]) -> Vec<u8> {
        assert!(packet.len() < 255);
        let mut p = b"OggS".to_vec();
        p.push(0);
        p.push(flags);
        p.extend_from_slice(&0i64.to_le_bytes());
        p.extend_from_slice(&serial.to_le_bytes());
        p.extend_from_slice(&seq.to_le_bytes());
        p.extend_from_slice(&[0; 4]);
        p.push(1);
        p.push(packet.len() as u8);
        p.extend_from_slice(packet);
        let crc = page_crc(&crc_table(), &p);
        p[22..26].copy_from_slice(&crc.to_le_bytes());
        p
    }

    fn opus() -> Vec<u8> {
        let head = [b"OpusHead".to_vec(), vec![1, 2], 312u16.to_le_bytes().to_vec(), 48000u32.to_le_bytes().to_vec(), vec![0, 0, 0]].concat();
        let s = |t: &str| [(t.len() as u32).to_le_bytes().to_vec(), t.as_bytes().to_vec()].concat();
        let tags = [b"OpusTags".to_vec(), s("libopus 1.4"), 2u32.to_le_bytes().to_vec(), s("encoder=Lavc62.28.101 libopus"), s("TITLE=Teste")].concat();
        [page(2, 7, 0, &head), page(0, 7, 1, &tags), page(0, 7, 2, &[1, 2, 3]), page(4, 7, 3, &[4, 5])].concat()
    }

    fn text_of(n: &Node, name: &str) -> String {
        n.field(name).unwrap().value.to_string()
    }

    #[test]
    fn paginas_identificacao_e_comentarios() {
        let data = opus();
        let f = crate::parse(&data);
        assert_eq!(f.format, "Ogg");
        assert_eq!(f.diagnostics, vec![]);
        assert_eq!(f.root.len(), 4);
        let p1 = f.find("OggS[1]").unwrap();
        assert_eq!(p1.field("header_type").unwrap().note.as_deref(), Some("início de fluxo"));
        assert!(p1.field("checksum").unwrap().note.as_deref().unwrap().ends_with("válido"));
        let id = f.find("OggS[1]/identification").unwrap();
        assert_eq!(text_of(id, "codec"), "Opus");
        assert_eq!(text_of(id, "input_sample_rate"), "48000");
        assert_eq!(text_of(id, "pre_skip"), "312");
        let c = f.find("OggS[2]/comments").unwrap();
        assert_eq!(text_of(c, "vendor"), "libopus 1.4");
        assert_eq!(text_of(c, "ENCODER"), "Lavc62.28.101 libopus");
        assert_eq!(text_of(c, "TITLE"), "Teste");
        let last = f.find("OggS[4]").unwrap();
        assert_eq!(last.offset + last.size, data.len() as u64);
    }

    #[test]
    fn crc_sequencia_e_dados_estranhos() {
        // Um byte do conteúdo alterado: CRC inválido só naquela página.
        let mut data = opus();
        let n = data.len();
        data[n - 1] ^= 0x01;
        let f = crate::parse(&data);
        assert_eq!(f.diagnostics.len(), 1);
        assert_eq!(f.diagnostics[0].code, "OGG-CRC-INVALIDO");
        assert_eq!(f.diagnostics[0].offset, f.find("OggS[4]").unwrap().offset);

        // Página removida do meio: sequência descontínua.
        let head = page(2, 7, 0, b"\x01vorbis\0\0\0\0\x02\x44\xAC\0\0");
        let data = [head, page(0, 7, 1, &[1]), page(0, 7, 3, &[2])].concat();
        let f = crate::parse(&data);
        assert_eq!(f.diagnostics.iter().map(|d| d.code.as_str()).collect::<Vec<_>>(), ["OGG-SEQUENCIA-DESCONTINUA"]);
        assert_eq!(f.find("OggS[1]/identification").unwrap().field("audio_sample_rate").unwrap().value, Value::UInt(44100));

        // Lixo entre páginas e no fim; página truncada.
        let (a, b) = (page(2, 1, 0, &[9]), page(4, 1, 1, &[9]));
        let data = [a.clone(), vec![0xAA; 5], b.clone(), vec![0xBB; 3]].concat();
        let f = crate::parse(&data);
        let d: Vec<_> = f.diagnostics.iter().map(|d| (d.code.as_str(), d.offset)).collect();
        assert_eq!(d, [("OGG-DADOS-NAO-RECONHECIDOS", a.len() as u64), ("OGG-DADOS-NAO-RECONHECIDOS", (a.len() + 5 + b.len()) as u64)]);
        assert_eq!(f.root.len(), 2);
        let f = crate::parse(&[a.clone(), b[..b.len() - 1].to_vec()].concat());
        assert_eq!(f.diagnostics[0].code, "OGG-PAGINA-TRUNCADA");
    }

    #[test]
    fn nenhum_prefixo_ou_byte_corrompido_causa_panico() {
        let data = opus();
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
