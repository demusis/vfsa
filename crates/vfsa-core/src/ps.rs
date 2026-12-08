//! Parser estrutural de MPEG Program Stream (.mpg, .vob, .ps) e dos arquivos
//! de gravadores Hikvision, que são um Program Stream precedido de um
//! cabeçalho proprietário `IMKH` de 40 bytes.
//!
//! O fluxo é uma sequência de unidades iniciadas por `00 00 01 xx`:
//! cabeçalho de pacote (`BA`, com o relógio SCR), cabeçalho de sistema
//! (`BB`) e pacotes PES (vídeo `E0`–`EF`, áudio `C0`–`DF`, dados privados).
//! Cada `pack` vira um nó; os PES que o seguem são seus filhos.
//!
//! ATENÇÃO: o cabeçalho `IMKH` não tem especificação pública; ele é mostrado
//! em bruto, sem interpretação dos campos.

use crate::model::{Diagnostic, Field, Node, ParsedFile, Severity, Value, BYTES_PREVIEW};
use crate::nal::{self, Codec};
use std::collections::HashMap;

const IMKH: u64 = 40;
/// Limite de nós detalhados por arquivo (memória).
const MAX_NOS: usize = 600_000;
const MAX_POR_TIPO: usize = 50;
/// 10 segundos em unidades de 90 kHz.
const SALTO: u64 = 900_000;

pub fn detect(data: &[u8]) -> bool {
    let ps = |d: &[u8]| d.starts_with(&[0, 0, 1, 0xBA]);
    ps(data) || (data.starts_with(b"IMKH") && data.get(IMKH as usize..).is_some_and(ps))
}

fn field(name: &str, value: Value, offset: u64, size: u64, note: Option<String>) -> Field {
    Field { name: name.into(), value, offset, size, note }
}

fn be(b: &[u8]) -> u64 {
    b.iter().fold(0u64, |a, x| (a << 8) | *x as u64)
}

fn segundos(v: u64) -> String {
    format!("{:.3} s", v as f64 / 90_000.0)
}

fn nome_do_fluxo(id: u8) -> &'static str {
    match id {
        0xBC => "mapa do programa",
        0xBD => "dados privados 1 (AC-3, legendas ou dados do fabricante)",
        0xBE => "preenchimento",
        0xBF => "dados privados 2",
        0xC0..=0xDF => "áudio",
        0xE0..=0xEF => "vídeo",
        _ => "outro",
    }
}

#[derive(Default)]
struct Coletor {
    itens: Vec<(u64, String)>,
    total: usize,
}

impl Coletor {
    fn add(&mut self, offset: u64, msg: impl FnOnce() -> String) {
        self.total += 1;
        if self.itens.len() < MAX_POR_TIPO {
            self.itens.push((offset, msg()));
        }
    }

    fn emitir(self, out: &mut Vec<Diagnostic>, severity: Severity, code: &str) {
        let (mostrados, ultimo) = (self.itens.len(), self.itens.last().map_or(0, |i| i.0));
        for (offset, message) in self.itens {
            out.push(Diagnostic { severity, code: code.into(), message, offset });
        }
        if self.total > mostrados {
            out.push(Diagnostic { severity, code: code.into(), message: format!("… e mais {} ocorrências do mesmo tipo adiante.", self.total - mostrados), offset: ultimo });
        }
    }
}

/// Posição do próximo código de início de unidade (`00 00 01` seguido de B9..FF) a partir de `de`.
fn proximo_inicio(data: &[u8], de: usize) -> Option<usize> {
    data.get(de..)?.windows(4).position(|w| w[0] == 0 && w[1] == 0 && w[2] == 1 && w[3] >= 0xB9).map(|i| de + i)
}

pub fn parse(data: &[u8]) -> ParsedFile {
    let len = data.len();
    let mut diags: Vec<Diagnostic> = Vec::new();
    let mut root: Vec<Node> = Vec::new();
    let (mut estranhos, mut regressos, mut saltos, mut scr_regride) = (Coletor::default(), Coletor::default(), Coletor::default(), Coletor::default());
    let mut pos = 0usize;
    let mut nos = 0usize;
    let mut ultimo_scr: Option<u64> = None;
    let mut ultimo_tempo: HashMap<u8, u64> = HashMap::new();
    let mut codecs: HashMap<u8, Codec> = HashMap::new();
    let mut contextos: HashMap<u8, nal::Contexto> = HashMap::new();

    if data.starts_with(b"IMKH") {
        let n = (IMKH as usize).min(len);
        root.push(Node {
            id: 0,
            name: "cabecalho-IMKH".into(),
            path: String::new(),
            offset: 0,
            size: n as u64,
            header_size: 4,
            fields: vec![field("content", Value::Bytes(data[..n.min(BYTES_PREVIEW)].to_vec()), 0, n as u64, Some("cabeçalho proprietário Hikvision, sem interpretação".into()))],
            children: Vec::new(),
        });
        pos = n;
    }

    while pos < len {
        let r = &data[pos..];
        if !(r.len() >= 4 && r[0] == 0 && r[1] == 0 && r[2] == 1 && r[3] >= 0xB9) {
            // Fora de uma unidade: procura a próxima.
            let next = proximo_inicio(data, pos + 1);
            let n = next.unwrap_or(len) - pos;
            if r[..n].iter().all(|b| *b == 0) {
                diags.push(Diagnostic { severity: Severity::Info, code: "PS-PREENCHIMENTO-ZEROS".into(), message: format!("{n} bytes zerados fora das unidades do fluxo."), offset: pos as u64 });
            } else {
                estranhos.add(pos as u64, || format!("{n} bytes não pertencem a nenhuma unidade do fluxo (pacote, cabeçalho de sistema ou PES)."));
            }
            match next {
                Some(p) => pos = p,
                None => break,
            }
            continue;
        }
        if nos >= MAX_NOS {
            diags.push(Diagnostic { severity: Severity::Info, code: "PS-ANALISE-LIMITADA".into(), message: format!("Só as primeiras {MAX_NOS} unidades foram detalhadas; o restante do arquivo não foi analisado."), offset: pos as u64 });
            break;
        }
        let off = pos as u64;
        let id = r[3];
        let truncado = |diags: &mut Vec<Diagnostic>, oque: &str| {
            diags.push(Diagnostic { severity: Severity::Error, code: "PS-UNIDADE-TRUNCADA".into(), message: format!("{oque} incompleto no fim do arquivo."), offset: off });
        };
        match id {
            0xB9 => {
                root.push(Node { id: 0, name: "fim".into(), path: String::new(), offset: off, size: 4, header_size: 4, fields: Vec::new(), children: Vec::new() });
                pos += 4;
            }
            0xBA => {
                // MPEG-2: 14 bytes + enchimento; MPEG-1: 12 bytes.
                let (size, scr) = match r.get(4) {
                    Some(b) if b & 0xC0 == 0x40 && r.len() >= 14 => {
                        let scr = ((r[4] as u64 & 0x38) << 27) | ((r[4] as u64 & 0x03) << 28) | ((r[5] as u64) << 20) | ((r[6] as u64 & 0xF8) << 12) | ((r[6] as u64 & 0x03) << 13) | ((r[7] as u64) << 5) | (r[8] as u64 >> 3);
                        (14 + (r[13] & 7) as usize, Some(scr))
                    }
                    Some(b) if b & 0xF0 == 0x20 && r.len() >= 12 => {
                        let scr = ((r[4] as u64 & 0x0E) << 29) | ((r[5] as u64) << 22) | ((r[6] as u64 & 0xFE) << 14) | ((r[7] as u64) << 7) | (r[8] as u64 >> 1);
                        (12, Some(scr))
                    }
                    _ => (r.len().min(14), None),
                };
                if scr.is_none() || size > r.len() {
                    truncado(&mut diags, "Cabeçalho de pacote");
                }
                let size = size.min(r.len());
                let mut fields = Vec::new();
                if let Some(v) = scr {
                    fields.push(field("scr", Value::UInt(v), off + 4, 5, Some(segundos(v))));
                    if let Some(ant) = ultimo_scr {
                        if v < ant {
                            scr_regride.add(off, || format!("O relógio do fluxo (SCR) regride de {} para {}.", segundos(ant), segundos(v)));
                        }
                    }
                    ultimo_scr = Some(v);
                }
                root.push(Node { id: 0, name: "pack".into(), path: String::new(), offset: off, size: size as u64, header_size: size as u64, fields, children: Vec::new() });
                nos += 1;
                pos += size;
            }
            _ => {
                // Cabeçalho de sistema (BB) e PES: tamanho de 16 bits após o código.
                if r.len() < 6 {
                    truncado(&mut diags, "Cabeçalho de unidade");
                    break;
                }
                let declarado = be(&r[4..6]) as usize;
                let mut size = 6 + declarado;
                if declarado == 0 && id >= 0xE0 {
                    // Vídeo de tamanho não declarado: vai até a próxima unidade.
                    size = proximo_inicio(data, pos + 6).unwrap_or(len) - pos;
                }
                if size > r.len() {
                    truncado(&mut diags, "Pacote");
                    size = r.len();
                }
                let (nome, mut fields) = if id == 0xBB {
                    ("system_header", Vec::new())
                } else {
                    ("PES", vec![field("stream_id", Value::UInt(id as u64), off + 3, 1, Some(format!("0x{id:02X}, {}", nome_do_fluxo(id)))), field("pes_packet_length", Value::UInt(declarado as u64), off + 4, 2, None)])
                };
                let mut children = Vec::new();
                let mut header = 6usize;
                let com_cabecalho = id != 0xBB && !matches!(id, 0xBC | 0xBE | 0xBF | 0xF0 | 0xF1 | 0xF2 | 0xF8 | 0xFF);
                if com_cabecalho && size >= 9 && r[6] & 0xC0 == 0x80 {
                    header = (9 + r[8] as usize).min(size);
                    let ts = |b: &[u8]| ((b[0] as u64 >> 1) & 7) << 30 | (b[1] as u64) << 22 | (b[2] as u64 >> 1) << 15 | (b[3] as u64) << 7 | b[4] as u64 >> 1;
                    let (mut pts, mut dts) = (None, None);
                    if r[7] & 0x80 != 0 && size >= 14 {
                        pts = Some(ts(&r[9..14]));
                        if r[7] & 0x40 != 0 && size >= 19 {
                            dts = Some(ts(&r[14..19]));
                        }
                    }
                    if let Some(v) = pts {
                        fields.push(field("pts", Value::UInt(v), off + 9, 5, Some(segundos(v))));
                    }
                    if let Some(v) = dts {
                        fields.push(field("dts", Value::UInt(v), off + 14, 5, Some(segundos(v))));
                    }
                    if let Some(agora) = dts.or(pts) {
                        if let Some(ant) = ultimo_tempo.insert(id, agora) {
                            if agora < ant && ant - agora < 1 << 32 {
                                regressos.add(off, || format!("Fluxo 0x{id:02X}: o tempo regride de {} para {}.", segundos(ant), segundos(agora)));
                            } else if agora > ant && agora - ant > SALTO {
                                saltos.add(off, || format!("Fluxo 0x{id:02X}: o tempo salta de {} para {}.", segundos(ant), segundos(agora)));
                            }
                        }
                    }
                    // Unidades NAL do vídeo H.264/H.265.
                    if (0xE0..=0xEF).contains(&id) && size > header {
                        let (ini, fim) = (off + header as u64, off + size as u64);
                        if let Some(c) = codecs.get(&id).copied().or_else(|| nal::detectar_annex_b(data, ini, fim)) {
                            codecs.insert(id, c);
                            children = nal::annex_b_com(data, ini, fim, c, nal::MAX_POR_AMOSTRA, contextos.entry(id).or_default());
                        }
                    }
                }
                let node = Node { id: 0, name: nome.into(), path: String::new(), offset: off, size: size as u64, header_size: header as u64, fields, children };
                nos += 1 + node.children.len();
                // Filho do pack anterior, se houver; senão fica na raiz.
                match root.last_mut().filter(|p| p.name == "pack") {
                    Some(p) => {
                        p.size = off + size as u64 - p.offset;
                        p.children.push(node);
                    }
                    None => root.push(node),
                }
                pos += size;
            }
        }
    }

    estranhos.emitir(&mut diags, Severity::Error, "PS-DADOS-NAO-RECONHECIDOS");
    scr_regride.emitir(&mut diags, Severity::Warning, "PS-SCR-REGRIDE");
    regressos.emitir(&mut diags, Severity::Warning, "PS-TEMPO-REGRIDE");
    saltos.emitir(&mut diags, Severity::Info, "PS-SALTO-TEMPORAL");
    diags.sort_by_key(|d| d.offset);
    let mut file = ParsedFile { format: "MPEG-PS".into(), size: len as u64, root, diagnostics: diags };
    file.finalize();
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cabeçalho de pacote MPEG-2 com o SCR dado (90 kHz).
    fn pack(scr: u64) -> Vec<u8> {
        let b4 = 0x44 | ((scr >> 27) & 0x38) as u8 | ((scr >> 28) & 0x03) as u8;
        let b6 = 0x04 | ((scr >> 12) & 0xF8) as u8 | ((scr >> 13) & 0x03) as u8;
        vec![0, 0, 1, 0xBA, b4, (scr >> 20) as u8, b6, (scr >> 5) as u8, ((scr << 3) as u8) | 0x04, 0x01, 0x00, 0x00, 0x03, 0xF8]
    }

    fn pes(id: u8, pts: u64, carga: &[u8]) -> Vec<u8> {
        let t = [0x21 | ((pts >> 29) as u8 & 0x0E), (pts >> 22) as u8, 1 | ((pts >> 14) as u8 & 0xFE), (pts >> 7) as u8, 1 | ((pts << 1) as u8)];
        let corpo = [&[0x80, 0x80, 5][..], &t, carga].concat();
        [&[0, 0, 1, id][..], &(corpo.len() as u16).to_be_bytes(), &corpo].concat()
    }

    fn quadro(i: u64, chave: bool) -> Vec<u8> {
        let nal: &[u8] = if chave { &[0, 0, 0, 1, 0x67, 66, 0, 30, 0, 0, 0, 1, 0x68, 1, 0, 0, 0, 1, 0x65, 0x88, 0x80] } else { &[0, 0, 0, 1, 0x41, 0x98, 0x12] };
        [pack(i * 3600), pes(0xE0, i * 3600, nal), pes(0xC0, i * 3600, &[0xAA; 10])].concat()
    }

    fn fluxo(n: u64) -> Vec<u8> {
        let sistema = [&[0, 0, 1, 0xBB, 0, 6][..], &[0x80, 0, 1, 0, 0x21, 0xFF]].concat();
        let mut v = [pack(0), sistema].concat();
        for i in 0..n {
            v.extend(quadro(i, i == 0));
        }
        v.extend([0, 0, 1, 0xB9]);
        v
    }

    fn codigos(f: &ParsedFile) -> Vec<&str> {
        f.diagnostics.iter().map(|d| d.code.as_str()).collect()
    }

    #[test]
    fn pacotes_pes_e_nal() {
        let data = fluxo(3);
        let f = crate::parse(&data);
        assert_eq!(f.format, "MPEG-PS");
        assert_eq!(f.diagnostics, vec![]);
        assert_eq!(f.root.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["pack", "pack", "pack", "pack", "fim"]);
        assert_eq!(f.find("pack[1]").unwrap().children[0].name, "system_header");
        let p2 = f.find("pack[2]").unwrap();
        assert_eq!(p2.field("scr").unwrap().value, Value::UInt(0));
        assert_eq!(p2.children.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["PES", "PES"]);
        let v = f.find("pack[2]/PES[1]").unwrap();
        assert_eq!(v.field("stream_id").unwrap().note.as_deref(), Some("0xE0, vídeo"));
        assert_eq!(v.children.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["SPS", "PPS", "IDR"]);
        let p4 = f.find("pack[4]").unwrap();
        assert_eq!(p4.field("scr").unwrap().note.as_deref(), Some("0.080 s"));
        assert_eq!(f.find("pack[4]/PES[1]").unwrap().field("pts").unwrap().value, Value::UInt(7200));
        assert_eq!(f.find("pack[4]/PES[1]").unwrap().children[0].name, "slice_P");
        let fim = f.find("fim").unwrap();
        assert_eq!(fim.offset + fim.size, data.len() as u64);

        // Com o cabeçalho IMKH dos gravadores Hikvision.
        let mut hik = b"IMKH".to_vec();
        hik.resize(40, 0x11);
        hik.extend(fluxo(2));
        let f = crate::parse(&hik);
        assert_eq!(f.diagnostics, vec![]);
        assert_eq!(f.root[0].name, "cabecalho-IMKH");
        assert_eq!(f.root[1].offset, 40);
    }

    #[test]
    fn cortes_lixo_e_truncamento() {
        // Trecho de outro momento depois: relógio e tempos regridem.
        let junto = [fluxo(0)[..26].to_vec(), quadro(100, true), quadro(101, false), quadro(3, true)].concat();
        let f = crate::parse(&junto);
        assert_eq!(codigos(&f), ["PS-SCR-REGRIDE", "PS-TEMPO-REGRIDE", "PS-TEMPO-REGRIDE"]);
        // Salto grande para a frente: informativo.
        let f = crate::parse(&[quadro(0, true), quadro(900, false)].concat());
        assert_eq!(codigos(&f), ["PS-SALTO-TEMPORAL", "PS-SALTO-TEMPORAL"]);
        // Lixo entre unidades e arquivo truncado.
        let data = fluxo(2);
        let lixo = [&data[..14], &[0x55; 9][..], &data[14..]].concat();
        let f = crate::parse(&lixo);
        assert_eq!((f.diagnostics[0].code.as_str(), f.diagnostics[0].offset), ("PS-DADOS-NAO-RECONHECIDOS", 14));
        let f = crate::parse(&data[..data.len() - 12]);
        assert_eq!(codigos(&f), ["PS-UNIDADE-TRUNCADA"]);
    }

    #[test]
    fn nenhum_prefixo_ou_byte_corrompido_causa_panico() {
        let data = fluxo(2);
        for n in 0..=data.len() {
            let _ = super::parse(&data[..n]);
        }
        for i in 0..data.len() {
            for x in [0xFF, 0x01, 0x80] {
                let mut d = data.clone();
                d[i] ^= x;
                let _ = super::parse(&d);
            }
        }
    }
}
