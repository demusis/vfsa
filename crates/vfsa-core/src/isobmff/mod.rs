//! Parser estrutural da família ISO-BMFF / QuickTime (MP4, MOV, 3GP, M4A, HEIC).
//!
//! Este módulo é o molde para os demais formatos: um caminhador genérico que
//! registra offset e tamanho de cada nó, tolera corrupção (gera diagnóstico e
//! segue ou para, nunca entra em pânico) e decodifica campos por tabela.

mod amostras;
pub mod tables;

use crate::model::{Diagnostic, Field, Node, ParsedFile, Severity, Value, BYTES_PREVIEW};
use crate::reader::{as_text, Cur};
use tables::{Spec, F};

const MAX_DEPTH: u32 = 32;
const MAX_ELST_ENTRIES: u64 = 64;
/// Segundos entre 1904-01-01 (época QuickTime/ISO) e 1970-01-01.
const MAC_EPOCH_TO_UNIX: i64 = 2_082_844_800;

pub fn detect(data: &[u8]) -> bool {
    data.len() >= 8
        && matches!(
            &data[4..8],
            b"ftyp" | b"styp" | b"moov" | b"mdat" | b"free" | b"skip" | b"wide" | b"pnot" | b"moof" | b"sidx"
        )
}

pub fn parse(data: &[u8]) -> ParsedFile {
    let mut p = Parser { data, diags: Vec::new(), handler: String::new(), keys: Vec::new() };
    let mut root = p.walk(0, data.len() as u64, "", 0);
    amostras::inserir(data, &mut root, &mut p.diags);
    let mut file = ParsedFile {
        format: "ISO-BMFF".into(),
        size: data.len() as u64,
        root,
        diagnostics: p.diags,
    };
    file.finalize();
    file
}

/// Estado de decodificação de uma caixa.
#[derive(Default)]
struct St {
    version: u8,
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes(b.try_into().unwrap())
}

/// Nome de nó para o item da chave `i`. O nome entra nos caminhos, então os
/// caracteres com significado neles (`/`, `[`, `]`, `@`) e os de controle são
/// trocados; o texto original da chave fica na caixa `keys`.
fn nome_de_chave(chave: &str, i: usize) -> String {
    let nome: String = chave.trim().chars().take(128).map(|c| if c.is_control() || "/[]@*".contains(c) { '_' } else { c }).collect();
    if nome.is_empty() {
        format!("item_{i}")
    } else {
        nome
    }
}

struct Parser<'a> {
    data: &'a [u8],
    diags: Vec<Diagnostic>,
    /// `handler_type` do `mdia/hdlr` mais recente; decide como ler o `stsd`.
    handler: String,
    /// Nomes da caixa `keys` mais recente (metadados QuickTime); os itens do
    /// `ilst` seguinte os referenciam por índice, a partir de 1.
    keys: Vec<String>,
}

impl<'a> Parser<'a> {
    fn diag(&mut self, severity: Severity, code: &str, offset: u64, message: String) {
        self.diags.push(Diagnostic { severity, code: code.into(), message, offset });
    }

    /// Lê a sequência de caixas em `[start, end)`.
    fn walk(&mut self, start: u64, end: u64, parent: &str, depth: u32) -> Vec<Node> {
        let mut out = Vec::new();
        if depth > MAX_DEPTH {
            self.diag(Severity::Error, "ISO-PROFUNDIDADE", start, "Aninhamento de caixas além do limite; conteúdo não analisado.".into());
            return out;
        }
        let mut pos = start;
        while pos < end {
            let left = end - pos;
            let slice = &self.data[pos as usize..end as usize];
            // No ilst de metadados QuickTime o "tipo" do item é o índice da chave.
            // Só vale com índice de chave existente e tamanho que cabe: terminador,
            // preenchimento e lixo continuam tratados como resíduo.
            let item_por_indice = parent == "ilst" && left >= 8 && !is_type(&slice[4..8]) && {
                let (tam, i) = (be32(&slice[0..4]) as u64, be32(&slice[4..8]) as usize);
                (1..=self.keys.len()).contains(&i) && (8..=left).contains(&tam)
            };
            if left < 8 || !(is_type(&slice[4..8]) || item_por_indice) {
                self.residue(pos, slice, depth);
                break;
            }
            let typ: [u8; 4] = slice[4..8].try_into().unwrap();
            let name = if item_por_indice {
                let i = u32::from_be_bytes(typ) as usize;
                nome_de_chave(&self.keys[i - 1], i)
            } else {
                fourcc_str(&typ)
            };
            let size32 = u32::from_be_bytes(slice[0..4].try_into().unwrap()) as u64;
            let (mut size, hdr) = match size32 {
                1 => {
                    if left < 16 {
                        self.diag(Severity::Error, "ISO-CABECALHO-TRUNCADO", pos, format!("Caixa '{name}' usa tamanho de 64 bits, mas o cabeçalho está incompleto."));
                        break;
                    }
                    (u64::from_be_bytes(slice[8..16].try_into().unwrap()), 16)
                }
                0 => (left, 8), // estende-se até o fim
                n => (n, 8),
            };
            if size < hdr {
                self.diag(Severity::Error, "ISO-TAMANHO-INVALIDO", pos, format!("Caixa '{name}' declara tamanho {size}, menor que o próprio cabeçalho; análise deste nível interrompida."));
                break;
            }
            if size > left {
                self.diag(Severity::Error, "ISO-CAIXA-TRUNCADA", pos, format!("Caixa '{name}' declara {size} bytes, mas só há {left} disponíveis."));
                size = left;
            }
            let mut node = Node {
                id: 0,
                name,
                path: String::new(),
                offset: pos,
                size,
                header_size: hdr,
                fields: Vec::new(),
                children: Vec::new(),
            };
            self.body(&mut node, &typ, parent, pos + hdr, pos + size, depth + 1);
            out.push(node);
            pos += size;
        }
        out
    }

    /// Bytes que não formam uma caixa, no fim de um nível.
    fn residue(&mut self, pos: u64, slice: &[u8], depth: u32) {
        let n = slice.len();
        // Terminador QuickTime: uma "caixa" de 8 bytes com tipo zero, no fim de um contêiner.
        if depth > 0 && slice == [0, 0, 0, 8, 0, 0, 0, 0] {
            return;
        }
        if slice.iter().all(|b| *b == 0) {
            // Poucos zeros no fim de um contêiner são terminador comum no QuickTime.
            if depth == 0 || n >= 8 {
                self.diag(Severity::Info, "ISO-PREENCHIMENTO-ZEROS", pos, format!("{n} bytes zerados após a última caixa."));
            }
        } else {
            let sev = if depth == 0 { Severity::Error } else { Severity::Warning };
            let onde = if depth == 0 { "do arquivo" } else { "do contêiner" };
            self.diag(sev, "ISO-DADOS-NAO-RECONHECIDOS", pos, format!("{n} bytes no fim {onde} não formam uma caixa válida."));
        }
    }

    fn body(&mut self, node: &mut Node, typ: &[u8; 4], parent: &str, start: u64, end: u64, depth: u32) {
        let mut cur = Cur::new(self.data, start, end);
        let mut st = St::default();

        // Casos em que o significado depende do pai.
        if parent == "udta" && typ[0] == 0xA9 {
            self.fields(node, &mut cur, &mut st, tables::QT_TEXT);
            return;
        }
        match parent {
            "ilst" => {
                node.children = self.walk(start, end, "ilst-item", depth);
                return;
            }
            "ilst-item" => {
                let spec = match typ {
                    b"data" => Some(tables::ILST_DATA),
                    b"mean" | b"name" => Some(tables::ILST_NAME),
                    _ => None,
                };
                if let Some(spec) = spec {
                    self.fields(node, &mut cur, &mut st, spec);
                }
                return;
            }
            "stsd" => {
                self.sample_entry(node, &mut cur, &mut st, depth);
                return;
            }
            _ => {}
        }

        if tables::is_container(typ) || typ == b"ilst" {
            let name = node.name.clone();
            node.children = self.walk(start, end, &name, depth);
            return;
        }
        match typ {
            b"meta" => {
                // ISO: FullBox. QuickTime: caixas filhas direto, começando por 'hdlr'.
                let quicktime = end - start >= 8 && &self.data[start as usize + 4..start as usize + 8] == b"hdlr";
                if !quicktime {
                    self.fields(node, &mut cur, &mut st, &[("", F::VerFlags)]);
                }
                // As chaves valem só dentro do meta que as declara.
                let de_fora = std::mem::take(&mut self.keys);
                node.children = self.walk(cur.pos, end, "meta", depth);
                self.keys = de_fora;
            }
            b"stsd" | b"dref" => {
                if self.fields(node, &mut cur, &mut st, tables::spec(b"stts").unwrap()) {
                    let name = node.name.clone();
                    node.children = self.walk(cur.pos, end, &name, depth);
                }
            }
            b"keys" => {
                if self.fields(node, &mut cur, &mut st, tables::spec(b"stts").unwrap()) {
                    self.keys.clear();
                    while let (Some(size), Some(ns)) = (cur.uint_be(4), cur.take(4)) {
                        let off = cur.pos;
                        let Some(v) = cur.take(size.saturating_sub(8)) else { break };
                        let nome = String::from_utf8_lossy(v).into_owned();
                        node.fields.push(field(format!("key[{}]", self.keys.len() + 1), Value::Text(nome.clone()), off, v.len() as u64, Some(fourcc_str(ns))));
                        self.keys.push(nome);
                        if self.keys.len() >= 1024 {
                            break;
                        }
                    }
                }
            }
            b"elst" => {
                if self.fields(node, &mut cur, &mut st, tables::spec(typ).unwrap()) {
                    self.elst(node, &mut cur, &st);
                }
            }
            b"colr" => {
                if self.fields(node, &mut cur, &mut st, &[("colour_type", F::FourCC)]) {
                    let kind = node.fields[0].value.to_string();
                    let rest: Spec = match kind.as_str() {
                        "nclx" => &[("colour_primaries", F::U16), ("transfer_characteristics", F::U16), ("matrix_coefficients", F::U16), ("full_range_flag", F::U8)],
                        "nclc" => &[("colour_primaries", F::U16), ("transfer_characteristics", F::U16), ("matrix_coefficients", F::U16)],
                        _ => &[("profile", F::RestAuto)],
                    };
                    self.fields(node, &mut cur, &mut st, rest);
                }
            }
            _ => {
                if let Some(spec) = tables::spec(typ) {
                    self.fields(node, &mut cur, &mut st, spec);
                    if typ == b"hdlr" && parent == "mdia" {
                        self.handler = node.field("handler_type").map(|f| f.value.to_string()).unwrap_or_default();
                    }
                } else if parent == "udta" {
                    // Átomos próprios de fabricantes (Canon: manu, modl…): mostra o conteúdo.
                    self.fields(node, &mut cur, &mut st, &[("content", F::RestAuto)]);
                }
            }
        }
    }

    /// Decodifica `spec`; se os dados acabarem antes, registra aviso e devolve `false`.
    fn fields(&mut self, node: &mut Node, cur: &mut Cur, st: &mut St, spec: Spec) -> bool {
        let ok = decode(cur, st, spec, &mut node.fields);
        if !ok {
            self.diag(Severity::Warning, "ISO-CAMPOS-TRUNCADOS", node.offset, format!("Caixa '{}' é menor que o esperado para seus campos.", node.name));
        }
        ok
    }

    fn elst(&mut self, node: &mut Node, cur: &mut Cur, st: &St) {
        let count = match node.field("entry_count").map(|f| &f.value) {
            Some(Value::UInt(n)) => *n,
            _ => return,
        };
        let w = if st.version == 1 { 8 } else { 4 };
        for i in 0..count.min(MAX_ELST_ENTRIES) {
            let off = cur.pos;
            let (Some(dur), Some(mt), Some(rate)) = (cur.uint_be(w), cur.uint_be(w), cur.uint_be(4)) else {
                self.diag(Severity::Warning, "ISO-CAMPOS-TRUNCADOS", node.offset, "Lista de edição 'elst' incompleta.".into());
                return;
            };
            let media_time = if w == 8 { mt as i64 } else { mt as u32 as i32 as i64 };
            node.fields.push(field(format!("entry[{i}].segment_duration"), Value::UInt(dur), off, w, None));
            node.fields.push(field(
                format!("entry[{i}].media_time"),
                Value::Int(media_time),
                off + w,
                w,
                (media_time == -1).then(|| "edição vazia".to_string()),
            ));
            node.fields.push(field(format!("entry[{i}].media_rate"), Value::Float(rate as f64 / 65536.0), off + 2 * w, 4, None));
        }
    }

    fn sample_entry(&mut self, node: &mut Node, cur: &mut Cur, st: &mut St, depth: u32) {
        if !self.fields(node, cur, st, tables::SAMPLE_ENTRY) {
            return;
        }
        match self.handler.as_str() {
            "vide" => {
                if !self.fields(node, cur, st, tables::VISUAL_ENTRY) {
                    return;
                }
            }
            "soun" => {
                if !self.fields(node, cur, st, tables::AUDIO_ENTRY) {
                    return;
                }
                // Versões 1 e 2 do QuickTime acrescentam campos antes das caixas filhas.
                let extra: Option<Spec> = match node.field("version").map(|f| &f.value) {
                    Some(Value::UInt(1)) => Some(&[("qt_extension", F::Bytes(16))]),
                    Some(Value::UInt(2)) => Some(&[("qt_extension", F::Bytes(36))]),
                    _ => None,
                };
                if let Some(spec) = extra {
                    if !self.fields(node, cur, st, spec) {
                        return;
                    }
                }
            }
            _ => return, // outros tipos de trilha: conteúdo mantido opaco
        }
        node.children = self.walk(cur.pos, cur.end, "sample-entry", depth);
    }
}

fn field(name: impl Into<String>, value: Value, offset: u64, size: u64, note: Option<String>) -> Field {
    Field { name: name.into(), value, offset, size, note }
}

fn decode(cur: &mut Cur, st: &mut St, spec: Spec, out: &mut Vec<Field>) -> bool {
    spec.iter().all(|(name, f)| decode_one(cur, st, name, *f, out).is_some())
}

fn decode_one(cur: &mut Cur, st: &mut St, name: &str, f: F, out: &mut Vec<Field>) -> Option<()> {
    let off = cur.pos;
    let mut note = None;
    let value = match f {
        F::VerFlags => {
            let v = cur.uint_be(1)?;
            let flags = cur.uint_be(3)?;
            st.version = v as u8;
            out.push(field("version", Value::UInt(v), off, 1, None));
            out.push(field("flags", Value::UInt(flags), off + 1, 3, Some(format!("0x{flags:06X}"))));
            return Some(());
        }
        F::U8 => Value::UInt(cur.uint_be(1)?),
        F::U16 => Value::UInt(cur.uint_be(2)?),
        F::U32 => Value::UInt(cur.uint_be(4)?),
        F::I16 => Value::Int(cur.uint_be(2)? as u16 as i16 as i64),
        F::VU => Value::UInt(cur.uint_be(if st.version == 1 { 8 } else { 4 })?),
        F::VTime => {
            let v = cur.uint_be(if st.version == 1 { 8 } else { 4 })?;
            note = Some(mac_time(v));
            Value::UInt(v)
        }
        F::Fx1616 => Value::Float(cur.uint_be(4)? as f64 / 65536.0),
        F::Fx88 => Value::Float(cur.uint_be(2)? as f64 / 256.0),
        F::FourCC => Value::Text(fourcc_str(cur.take(4)?)),
        F::FourCCRest => {
            let mut v = Vec::new();
            while let Some(b) = cur.take(4) {
                v.push(fourcc_str(b));
            }
            Value::Text(v.join(" "))
        }
        F::Lang => {
            let v = cur.uint_be(2)?;
            if (0x400..0x7FFF).contains(&v) {
                let c = |s: u64| (((v >> s) & 0x1F) as u8 + 0x60) as char;
                Value::Text([c(10), c(5), c(0)].iter().collect())
            } else {
                note = Some(if v == 0x7FFF { "não especificado" } else { "código de idioma QuickTime" }.to_string());
                Value::UInt(v)
            }
        }
        F::Bytes(n) => {
            let b = cur.take(n)?;
            Value::Bytes(b[..b.len().min(BYTES_PREVIEW)].to_vec())
        }
        F::Skip(n) => {
            cur.take(n)?;
            return Some(());
        }
        F::PStr(n) => {
            let b = cur.take(n)?;
            let len = (*b.first()? as usize).min(b.len() - 1);
            Value::Text(String::from_utf8_lossy(&b[1..1 + len]).into_owned())
        }
        F::NameRest => {
            let b = cur.rest();
            let pascal = b.len() > 1 && b[0] as usize == b.len() - 1;
            let b = if pascal { &b[1..] } else { b };
            let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
            Value::Text(String::from_utf8_lossy(&b[..end]).into_owned())
        }
        F::RestAuto => {
            let b = cur.rest();
            if b.is_empty() {
                return Some(());
            }
            match as_text(b) {
                Some(t) => Value::Text(t),
                None => Value::Bytes(b[..b.len().min(BYTES_PREVIEW)].to_vec()),
            }
        }
    };
    out.push(field(name, value, off, cur.pos - off, note));
    Some(())
}

/// Um tipo de caixa plausível: ASCII imprimível, ou '©' na primeira posição.
fn is_type(b: &[u8]) -> bool {
    b.iter().enumerate().all(|(i, c)| (0x20..=0x7E).contains(c) || (i == 0 && *c == 0xA9))
}

/// FourCC como texto: Latin-1 para '©', `\xNN` para bytes não imprimíveis,
/// vazio se os quatro bytes forem zero.
pub fn fourcc_str(b: &[u8]) -> String {
    if b.iter().all(|c| *c == 0) {
        return String::new();
    }
    let mut s = String::new();
    for c in b {
        match *c {
            0x20..=0x7E => s.push(*c as char),
            0xA9 => s.push('©'),
            other => s.push_str(&format!("\\x{other:02X}")),
        }
    }
    s
}

/// Segundos desde 1904-01-01 UTC para data ISO 8601.
pub fn mac_time(secs: u64) -> String {
    if secs == 0 {
        return "não definido (0)".into();
    }
    if secs > u32::MAX as u64 * 16 {
        return "fora do intervalo plausível".into();
    }
    let unix = secs as i64 - MAC_EPOCH_TO_UNIX;
    let (days, rem) = (unix.div_euclid(86_400), unix.rem_euclid(86_400));
    // Algoritmo civil_from_days (Howard Hinnant).
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests;
