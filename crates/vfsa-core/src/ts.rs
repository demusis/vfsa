//! Parser estrutural de MPEG Transport Stream (.ts, .m2ts, .mts).
//!
//! Um arquivo de 1 GB tem mais de 5 milhões de pacotes de 188 bytes; criar um
//! nó por pacote não é viável. Todos os pacotes são lidos e conferidos
//! (sincronismo, contador de continuidade, PCR, tempos), mas só viram nós:
//! - as tabelas PAT, PMT e SDT, na primeira ocorrência e a cada mudança;
//! - o primeiro pacote de cada unidade PES (um quadro de vídeo ou um bloco de
//!   áudio), com PTS/DTS.
//! Os nós ficam agrupados em blocos de `PACOTES_POR_BLOCO` pacotes, e um nó
//! `resumo` no início lista os fluxos encontrados.

use crate::model::{Diagnostic, Field, Node, ParsedFile, Severity, Value};
use crate::nal::{self, Codec};
use std::collections::HashMap;

const PACOTES_POR_BLOCO: u64 = 5000;
const MAX_POR_TIPO: usize = 50;
/// 1 segundo em unidades de PCR (27 MHz) e 10 segundos em unidades de PTS (90 kHz).
const PCR_1S: u64 = 27_000_000;
const PTS_10S: u64 = 900_000;
const PID_NULO: u16 = 0x1FFF;

/// (tamanho do pacote, bytes antes do byte de sincronismo).
fn formato(data: &[u8]) -> Option<(usize, usize)> {
    [(188, 0), (192, 4), (204, 0)].into_iter().find(|(t, p)| (0..3).all(|k| data.get(p + k * t) == Some(&0x47)))
}

pub fn detect(data: &[u8]) -> bool {
    formato(data).is_some()
}

fn field(name: impl Into<String>, value: Value, offset: u64, size: u64, note: Option<String>) -> Field {
    Field { name: name.into(), value, offset, size, note }
}

fn be(b: &[u8]) -> u64 {
    b.iter().fold(0u64, |a, x| (a << 8) | *x as u64)
}

/// CRC-32 MPEG-2: polinômio 0x04C11DB7, inicial 0xFFFFFFFF, sem reflexão.
/// Sobre uma seção inteira (com o CRC no fim), o resultado correto é zero.
pub(crate) fn crc_mpeg(data: &[u8]) -> u32 {
    data.iter().fold(0xFFFF_FFFFu32, |mut crc, b| {
        crc ^= (*b as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ 0x04C1_1DB7 } else { crc << 1 };
        }
        crc
    })
}

fn tipo_de_fluxo(t: u8) -> &'static str {
    match t {
        0x01 => "vídeo MPEG-1",
        0x02 => "vídeo MPEG-2",
        0x03 => "áudio MPEG-1",
        0x04 => "áudio MPEG-2",
        0x06 => "dados privados (AC-3, legendas…)",
        0x0F => "áudio AAC",
        0x10 => "vídeo MPEG-4",
        0x11 => "áudio AAC (LATM)",
        0x15 => "metadados",
        0x1B => "vídeo H.264",
        0x24 => "vídeo H.265",
        0x81 => "áudio AC-3",
        0x87 => "áudio E-AC-3",
        _ => "tipo não catalogado",
    }
}

fn tempo_90k(v: u64) -> String {
    format!("{:.3} s", v as f64 / 90_000.0)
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

#[derive(Default)]
struct Fluxo {
    pacotes: u64,
    unidades: u64,
    cc: Option<u8>,
    pcr: Option<u64>,
    tempo: Option<u64>,
    tipo: Option<u8>,
    /// Conteúdo da última seção PSI vista neste PID.
    secao: Vec<u8>,
}

enum Papel {
    Pat,
    Pmt,
    Sdt,
}

pub fn parse(data: &[u8]) -> ParsedFile {
    let len = data.len() as u64;
    let (tam, prefixo) = formato(data).unwrap_or((188, 0));
    let mut diags: Vec<Diagnostic> = Vec::new();
    let (mut sinc, mut cont, mut pcrs, mut regressos, mut saltos, mut erros, mut crcs) =
        (Coletor::default(), Coletor::default(), Coletor::default(), Coletor::default(), Coletor::default(), Coletor::default(), Coletor::default());
    let mut fluxos: HashMap<u16, Fluxo> = HashMap::new();
    let mut pmts: Vec<u16> = Vec::new();
    let mut blocos: Vec<Node> = Vec::new();
    let mut n_pacotes = 0u64;
    let mut pos = 0usize;

    while pos + tam <= data.len() {
        if data[pos + prefixo] != 0x47 {
            // Fora de sincronismo: procura dois pacotes seguidos alinhados.
            let next = (pos + 1..data.len().saturating_sub(tam + prefixo)).find(|p| data[p + prefixo] == 0x47 && data[p + prefixo + tam] == 0x47);
            let n = next.unwrap_or(data.len()) - pos;
            sinc.add(pos as u64, || format!("{n} bytes fora do alinhamento de pacotes: perda de sincronismo."));
            match next {
                Some(p) => pos = p,
                None => {
                    pos = data.len();
                    break;
                }
            }
            continue;
        }
        let off = pos as u64;
        let p = &data[pos + prefixo..pos + prefixo + 188];
        let pid = (((p[1] & 0x1F) as u16) << 8) | p[2] as u16;
        let (tei, pusi, afc, cc) = (p[1] & 0x80 != 0, p[1] & 0x40 != 0, (p[3] >> 4) & 3, p[3] & 0x0F);
        let tem_carga = afc & 1 != 0;
        let (mut descontinuidade, mut acesso, mut pcr) = (false, false, None);
        let mut carga = 4usize;
        if afc & 2 != 0 {
            let n = p[4] as usize;
            carga = (5 + n).min(188);
            if n > 0 {
                descontinuidade = p[5] & 0x80 != 0;
                acesso = p[5] & 0x40 != 0;
                if p[5] & 0x10 != 0 && n >= 7 {
                    let base = be(&p[6..10]) << 1 | (p[10] >> 7) as u64;
                    pcr = Some(base * 300 + (((p[10] & 1) as u64) << 8 | p[11] as u64));
                }
            }
        }
        if tei {
            erros.add(off, || format!("Pacote do PID 0x{pid:04X} marcado com erro de transporte."));
        }
        let fl = fluxos.entry(pid).or_default();
        fl.pacotes += 1;

        // Contador de continuidade (4 bits): avança a cada pacote com carga.
        if pid != PID_NULO {
            if descontinuidade {
                fl.cc = None;
                fl.pcr = None;
                fl.tempo = None;
            }
            if let Some(ant) = fl.cc {
                let esperado = if tem_carga { (ant + 1) & 0x0F } else { ant };
                // Um pacote repetido (mesmo contador) é permitido pela norma.
                if cc != esperado && !(tem_carga && cc == ant) {
                    cont.add(off, || format!("PID 0x{pid:04X}: contador de continuidade {cc} após {ant} (esperado {esperado}): pacotes ausentes ou trecho de outra origem."));
                }
            }
            fl.cc = Some(cc);
        }
        if let Some(v) = pcr {
            if let Some(ant) = fl.pcr {
                if v < ant || v - ant > PCR_1S {
                    pcrs.add(off, || format!("PID 0x{pid:04X}: relógio (PCR) passa de {:.3} s para {:.3} s sem aviso de descontinuidade.", ant as f64 / 27e6, v as f64 / 27e6));
                }
            }
            fl.pcr = Some(v);
        }

        // Conteúdo que vira nó: tabelas e inícios de PES.
        let papel = match pid {
            0 => Some(Papel::Pat),
            0x11 => Some(Papel::Sdt),
            _ if pmts.contains(&pid) => Some(Papel::Pmt),
            _ => None,
        };
        let c = &p[carga..];
        let c_off = off + (prefixo + carga) as u64;
        let mut novo: Option<Node> = None;
        if tem_carga && pusi && !c.is_empty() {
            if let Some(papel) = papel {
                let ini = 1 + c[0] as usize;
                if let Some(s) = c.get(ini..).filter(|s| s.len() >= 3) {
                    let total = 3 + (be(&s[1..3]) & 0x0FFF) as usize;
                    let completa = total <= s.len();
                    let secao = &s[..total.min(s.len())];
                    let fl = fluxos.get_mut(&pid).unwrap();
                    if fl.secao != secao {
                        let mudou = !fl.secao.is_empty();
                        fl.secao = secao.to_vec();
                        let (nome, campos) = match papel {
                            Papel::Pat => ("PAT", pat(secao, c_off + ini as u64, &mut pmts)),
                            Papel::Pmt => ("PMT", pmt(secao, c_off + ini as u64, &mut fluxos)),
                            Papel::Sdt => ("SDT", sdt(secao, c_off + ini as u64)),
                        };
                        let mut campos = campos;
                        if !completa {
                            campos.push(field("note", Value::Text("seção continua em outros pacotes; não decodificada por inteiro".into()), c_off, 0, None));
                        } else if crc_mpeg(secao) != 0 {
                            crcs.add(off, || format!("CRC da tabela {nome} inválido: tabela alterada ou corrompida."));
                        }
                        if mudou {
                            diags.push(Diagnostic { severity: Severity::Info, code: "TS-TABELA-MUDOU".into(), message: format!("O conteúdo da tabela {nome} muda neste ponto: outro programa, outra configuração ou junção de gravações."), offset: off });
                        }
                        campos.insert(0, field("pid", Value::UInt(pid as u64), off + prefixo as u64 + 1, 2, Some(format!("0x{pid:04X}"))));
                        novo = Some(Node { id: 0, name: nome.into(), path: String::new(), offset: off, size: tam as u64, header_size: (prefixo + carga) as u64, fields: campos, children: Vec::new() });
                    }
                }
            } else if c.len() >= 9 && c[..3] == [0, 0, 1] {
                let fl = fluxos.get_mut(&pid).unwrap();
                fl.unidades += 1;
                let tipo = fl.tipo;
                let mut f = vec![
                    field("pid", Value::UInt(pid as u64), off + prefixo as u64 + 1, 2, Some(match tipo {
                        Some(t) => format!("0x{pid:04X}, {}", tipo_de_fluxo(t)),
                        None => format!("0x{pid:04X}"),
                    })),
                    field("continuity_counter", Value::UInt(cc as u64), off + prefixo as u64 + 3, 1, None),
                    field("stream_id", Value::UInt(c[3] as u64), c_off + 3, 1, None),
                    field("pes_packet_length", Value::UInt(be(&c[4..6])), c_off + 4, 2, None),
                ];
                let ts = |b: &[u8]| ((b[0] as u64 >> 1) & 7) << 30 | (b[1] as u64) << 22 | (b[2] as u64 >> 1) << 15 | (b[3] as u64) << 7 | b[4] as u64 >> 1;
                let (mut pts, mut dts) = (None, None);
                if c[6] & 0xC0 == 0x80 && c[7] & 0x80 != 0 && c.len() >= 14 {
                    pts = Some(ts(&c[9..14]));
                    if c[7] & 0x40 != 0 && c.len() >= 19 {
                        dts = Some(ts(&c[14..19]));
                    }
                }
                if let Some(v) = pts {
                    f.push(field("pts", Value::UInt(v), c_off + 9, 5, Some(tempo_90k(v))));
                }
                if let Some(v) = dts {
                    f.push(field("dts", Value::UInt(v), c_off + 14, 5, Some(tempo_90k(v))));
                }
                if acesso {
                    f.push(field("random_access", Value::UInt(1), off + prefixo as u64 + 5, 1, Some("ponto de acesso aleatório (quadro-chave)".into())));
                }
                if let Some(v) = pcr {
                    f.push(field("pcr", Value::UInt(v), off + prefixo as u64 + 6, 6, Some(format!("{:.3} s", v as f64 / 27e6))));
                }
                // Tempo de decodificação: deve crescer dentro de cada fluxo.
                if let Some(agora) = dts.or(pts) {
                    if let Some(ant) = fl.tempo {
                        if agora < ant && ant - agora < 1 << 32 {
                            regressos.add(off, || format!("PID 0x{pid:04X}: o tempo regride de {} para {}.", tempo_90k(ant), tempo_90k(agora)));
                        } else if agora > ant && agora - ant > PTS_10S {
                            saltos.add(off, || format!("PID 0x{pid:04X}: o tempo salta de {} para {} sem aviso de descontinuidade.", tempo_90k(ant), tempo_90k(agora)));
                        }
                    }
                    fl.tempo = Some(agora);
                }
                // Unidades NAL que começam neste primeiro pacote da unidade (as
                // demais continuam em pacotes seguintes, intercalados com outros
                // fluxos). Bastam para identificar o tipo do quadro; a última
                // aparece cortada no fim do pacote.
                let codec = match tipo {
                    Some(0x1B) => Some(Codec::H264),
                    Some(0x24) => Some(Codec::H265),
                    _ => None,
                };
                let es = 9 + c[8] as usize;
                let children = match codec {
                    Some(k) if c[6] & 0xC0 == 0x80 && es < c.len() => nal::annex_b(data, c_off + es as u64, off + (prefixo + 188) as u64, k),
                    _ => Vec::new(),
                };
                novo = Some(Node { id: 0, name: "PES".into(), path: String::new(), offset: off, size: tam as u64, header_size: (prefixo + carga) as u64, fields: f, children });
            }
        }

        if n_pacotes % PACOTES_POR_BLOCO == 0 {
            blocos.push(Node {
                id: 0,
                name: "bloco".into(),
                path: String::new(),
                offset: off,
                size: 0,
                header_size: 0,
                fields: vec![field("first_packet", Value::UInt(n_pacotes), off, 0, None)],
                children: Vec::new(),
            });
        }
        let bloco = blocos.last_mut().unwrap();
        bloco.size = off + tam as u64 - bloco.offset;
        if let Some(n) = novo {
            bloco.children.push(n);
        }
        n_pacotes += 1;
        pos += tam;
    }

    if (pos as u64) < len {
        let n = len - pos as u64;
        diags.push(Diagnostic { severity: Severity::Error, code: "TS-PACOTE-TRUNCADO".into(), message: format!("{n} bytes no fim do arquivo não completam um pacote de {tam} bytes."), offset: pos as u64 });
    }
    sinc.emitir(&mut diags, Severity::Error, "TS-SINCRONISMO-PERDIDO");
    cont.emitir(&mut diags, Severity::Warning, "TS-CONTINUIDADE");
    pcrs.emitir(&mut diags, Severity::Warning, "TS-PCR-DESCONTINUO");
    regressos.emitir(&mut diags, Severity::Warning, "TS-TEMPO-REGRIDE");
    saltos.emitir(&mut diags, Severity::Warning, "TS-SALTO-TEMPORAL");
    erros.emitir(&mut diags, Severity::Warning, "TS-ERRO-DE-TRANSPORTE");
    crcs.emitir(&mut diags, Severity::Error, "TS-CRC-TABELA-INVALIDO");
    diags.sort_by_key(|d| d.offset);

    // Resumo dos fluxos, como nó sem extensão no início.
    let mut resumo = vec![
        field("packet_size", Value::UInt(tam as u64), 0, 0, (tam == 192).then(|| "M2TS/AVCHD: 4 bytes de tempo antes de cada pacote".into())),
        field("packets", Value::UInt(n_pacotes), 0, 0, None),
    ];
    let mut pids: Vec<(&u16, &Fluxo)> = fluxos.iter().collect();
    pids.sort_by_key(|x| *x.0);
    for (pid, fl) in pids {
        let oque = match (*pid, fl.tipo) {
            (0, _) => "PAT".to_string(),
            (0x11, _) => "SDT".to_string(),
            (PID_NULO, _) => "pacotes nulos (preenchimento)".to_string(),
            (p, _) if pmts.contains(&p) => "PMT".to_string(),
            (_, Some(t)) => tipo_de_fluxo(t).to_string(),
            _ => "não descrito nas tabelas".to_string(),
        };
        resumo.push(field(format!("pid[0x{pid:04X}]"), Value::Text(format!("{oque}; {} pacotes; {} unidades PES", fl.pacotes, fl.unidades)), 0, 0, None));
    }
    let mut root = vec![Node { id: 0, name: "resumo".into(), path: String::new(), offset: 0, size: 0, header_size: 0, fields: resumo, children: Vec::new() }];
    root.extend(blocos);

    let mut file = ParsedFile { format: "MPEG-TS".into(), size: len, root, diagnostics: diags };
    file.finalize();
    file
}

fn cabecalho_secao(s: &[u8], off: u64) -> Vec<Field> {
    let mut f = vec![field("table_id", Value::UInt(s[0] as u64), off, 1, None)];
    if s.len() >= 8 {
        f.push(field("id", Value::UInt(be(&s[3..5])), off + 3, 2, None));
        f.push(field("version", Value::UInt(((s[5] >> 1) & 0x1F) as u64), off + 5, 1, None));
    }
    f
}

/// PAT: programas e os PIDs das suas PMTs.
fn pat(s: &[u8], off: u64, pmts: &mut Vec<u16>) -> Vec<Field> {
    let mut f = cabecalho_secao(s, off);
    let fim = s.len().saturating_sub(4);
    for (k, e) in s.get(8..fim).unwrap_or(&[]).chunks_exact(4).enumerate() {
        let (programa, pid) = (be(&e[..2]), (be(&e[2..4]) & 0x1FFF) as u16);
        if programa != 0 && !pmts.contains(&pid) {
            pmts.push(pid);
        }
        f.push(field(format!("program[{k}]"), Value::Text(format!("programa {programa} -> PMT no PID 0x{pid:04X}")), off + 8 + 4 * k as u64, 4, None));
    }
    f
}

/// PMT: PID do relógio e os fluxos do programa.
fn pmt(s: &[u8], off: u64, fluxos: &mut HashMap<u16, Fluxo>) -> Vec<Field> {
    let mut f = cabecalho_secao(s, off);
    if s.len() < 12 {
        return f;
    }
    f.push(field("pcr_pid", Value::UInt(be(&s[8..10]) & 0x1FFF), off + 8, 2, None));
    let mut i = 12 + (be(&s[10..12]) & 0x0FFF) as usize;
    let fim = s.len().saturating_sub(4);
    let mut k = 0;
    while i + 5 <= fim {
        let (tipo, pid) = (s[i], (be(&s[i + 1..i + 3]) & 0x1FFF) as u16);
        fluxos.entry(pid).or_default().tipo = Some(tipo);
        f.push(field(format!("stream[{k}]"), Value::Text(format!("PID 0x{pid:04X}, tipo 0x{tipo:02X} ({})", tipo_de_fluxo(tipo))), off + i as u64, 5, None));
        i += 5 + (be(&s[i + 3..i + 5]) & 0x0FFF) as usize;
        k += 1;
    }
    f
}

/// SDT: nome do serviço e do provedor (descritor 0x48).
fn sdt(s: &[u8], off: u64) -> Vec<Field> {
    let mut f = cabecalho_secao(s, off);
    let fim = s.len().saturating_sub(4);
    let mut i = 11;
    while i + 5 <= fim {
        let d_fim = (i + 5 + (be(&s[i + 3..i + 5]) & 0x0FFF) as usize).min(fim);
        let mut d = i + 5;
        while d + 2 <= d_fim {
            let (tag, n) = (s[d], s[d + 1] as usize);
            if let Some(c) = s.get(d + 2..d + 2 + n).filter(|_| tag == 0x48) {
                let texto = |b: &[u8]| String::from_utf8_lossy(b).trim_matches(|ch: char| ch.is_control()).to_string();
                if let Some(pl) = c.get(1).map(|x| *x as usize) {
                    if let Some(prov) = c.get(2..2 + pl) {
                        f.push(field("service_provider", Value::Text(texto(prov)), off + (d + 4) as u64, pl as u64, None));
                        if let Some(nl) = c.get(2 + pl).map(|x| *x as usize) {
                            if let Some(nome) = c.get(3 + pl..3 + pl + nl) {
                                f.push(field("service_name", Value::Text(texto(nome)), off + (d + 5 + pl) as u64, nl as u64, None));
                            }
                        }
                    }
                }
            }
            d += 2 + n;
        }
        i = d_fim;
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pacote de 188 bytes: cabeçalho, campo de adaptação opcional (com PCR
    /// e/ou aviso de descontinuidade) e carga completada com 0xFF.
    fn pacote(pid: u16, pusi: bool, cc: u8, adaptacao: Option<(bool, Option<u64>)>, carga: &[u8]) -> Vec<u8> {
        let mut p = vec![0x47, ((pusi as u8) << 6) | (pid >> 8) as u8, pid as u8, 0x10 | (cc & 0x0F)];
        if let Some((desc, pcr)) = adaptacao {
            p[3] |= 0x20;
            let mut af = vec![((desc as u8) << 7) | ((pcr.is_some() as u8) << 4)];
            if let Some(v) = pcr {
                let (base, ext) = (v / 300, v % 300);
                af.extend_from_slice(&[(base >> 25) as u8, (base >> 17) as u8, (base >> 9) as u8, (base >> 1) as u8, ((base & 1) as u8) << 7 | 0x7E | (ext >> 8) as u8, ext as u8]);
            }
            p.push(af.len() as u8);
            p.extend(af);
        }
        p.extend_from_slice(carga);
        assert!(p.len() <= 188);
        p.resize(188, 0xFF);
        p
    }

    fn secao(table_id: u8, corpo: &[u8]) -> Vec<u8> {
        let n = 5 + corpo.len() + 4;
        let mut s = vec![table_id, 0xB0 | (n >> 8) as u8, n as u8, 0, 1, 0xC1, 0, 0];
        s.extend_from_slice(corpo);
        let crc = crc_mpeg(&s);
        s.extend_from_slice(&crc.to_be_bytes());
        [vec![0], s].concat() // pointer_field
    }

    fn pes(pts: u64) -> Vec<u8> {
        let t = [0x21 | ((pts >> 29) as u8 & 0x0E), (pts >> 22) as u8, 1 | ((pts >> 14) as u8 & 0xFE), (pts >> 7) as u8, 1 | ((pts << 1) as u8)];
        [&[0, 0, 1, 0xE0, 0, 0, 0x80, 0x80, 5][..], &t, &[0xAA; 20]].concat()
    }

    fn pat_pmt() -> Vec<u8> {
        let pat = secao(0x00, &[0, 1, 0xF0, 0x00]); // programa 1 -> PID 0x1000
        let pmt = secao(0x02, &[0xE1, 0x00, 0xF0, 0x00, 0x1B, 0xE1, 0x00, 0xF0, 0x00, 0x0F, 0xE1, 0x01, 0xF0, 0x00]);
        let sdt = secao(0x42, &[0, 1, 0xFF, 0, 1, 0xFC, 0x80, 0x14, 0x48, 0x12, 1, 6, b'F', b'F', b'm', b'p', b'e', b'g', 9, b'S', b'e', b'r', b'v', b'i', b'c', b'e', b'0', b'1']);
        [pacote(0x11, true, 0, None, &sdt), pacote(0, true, 0, None, &pat), pacote(0x1000, true, 0, None, &pmt)].concat()
    }

    /// `n` quadros de vídeo de 2 pacotes cada, 25 por segundo, a partir de `t0` (90 kHz).
    fn video(cc0: u8, n: u64, t0: u64) -> Vec<u8> {
        (0..n)
            .flat_map(|i| {
                let pts = t0 + i * 3600;
                [pacote(0x100, true, cc0.wrapping_add((2 * i) as u8), Some((false, Some(pts * 300))), &pes(pts)), pacote(0x100, false, cc0.wrapping_add((2 * i + 1) as u8), None, &[0xBB; 100])].concat()
            })
            .collect()
    }

    fn codigos(f: &ParsedFile) -> Vec<&str> {
        f.diagnostics.iter().map(|d| d.code.as_str()).collect()
    }

    #[test]
    fn tabelas_pes_e_resumo() {
        let data = [pat_pmt(), video(0, 5, 90_000)].concat();
        let f = crate::parse(&data);
        assert_eq!(f.format, "MPEG-TS");
        assert_eq!(f.diagnostics, vec![]);
        let t = |p: &str, c: &str| f.find(p).unwrap_or_else(|| panic!("{p}")).field(c).unwrap_or_else(|| panic!("{c}")).value.to_string();
        assert_eq!(t("resumo", "packets"), "13");
        assert_eq!(t("resumo", "pid[0x0100]"), "vídeo H.264; 10 pacotes; 5 unidades PES");
        assert_eq!(t("resumo", "pid[0x1000]"), "PMT; 1 pacotes; 0 unidades PES");
        assert_eq!(t("bloco/PAT", "program[0]"), "programa 1 -> PMT no PID 0x1000");
        assert_eq!(t("bloco/PMT", "pcr_pid"), "256");
        assert_eq!(t("bloco/PMT", "stream[0]"), "PID 0x0100, tipo 0x1B (vídeo H.264)");
        assert_eq!(t("bloco/PMT", "stream[1]"), "PID 0x0101, tipo 0x0F (áudio AAC)");
        assert_eq!(t("bloco/SDT", "service_provider"), "FFmpeg");
        assert_eq!(t("bloco/SDT", "service_name"), "Service01");
        assert_eq!(t("bloco/PES[1]", "pts"), "90000");
        assert_eq!(f.find("bloco/PES[1]").unwrap().field("pts").unwrap().note.as_deref(), Some("1.000 s"));
        assert_eq!(f.find("bloco/PES[1]").unwrap().field("pid").unwrap().note.as_deref(), Some("0x0100, vídeo H.264"));
        assert_eq!(t("bloco/PES[5]", "pts"), (90_000 + 4 * 3600).to_string());
        assert_eq!(f.find("bloco/PES[2]").unwrap().offset, 188 * 5);
        let b = f.find("bloco").unwrap();
        assert_eq!((b.offset, b.size), (0, data.len() as u64));
        // Tabelas repetidas sem mudança não geram novos nós.
        let f = crate::parse(&[pat_pmt(), video(0, 2, 0), pat_pmt().chunks(188).enumerate().flat_map(|(_, p)| { let mut p = p.to_vec(); p[3] = 0x11; p }).collect::<Vec<u8>>()].concat());
        assert_eq!(f.root[1].children.iter().filter(|n| n.name == "PAT").count(), 1);
        assert_eq!(f.diagnostics, vec![]);
    }

    #[test]
    fn cortes_e_juncoes() {
        // Trecho removido do meio: o contador de continuidade e o tempo denunciam.
        let v = video(0, 400, 0);
        let cortado = [pat_pmt(), v[..188 * 20].to_vec(), v[188 * 701..].to_vec()].concat();
        let f = crate::parse(&cortado);
        assert_eq!(codigos(&f), ["TS-CONTINUIDADE", "TS-PCR-DESCONTINUO", "TS-SALTO-TEMPORAL"]);
        assert_eq!(f.diagnostics[0].offset, 188 * 23);
        // Segundo trecho gravado antes do primeiro: o tempo regride.
        let f = crate::parse(&[pat_pmt(), video(0, 3, 900_000), video(6, 3, 90_000)].concat());
        assert_eq!(codigos(&f), ["TS-PCR-DESCONTINUO", "TS-TEMPO-REGRIDE"]);
        // Com o aviso de descontinuidade no primeiro pacote do novo trecho, nada é apontado.
        let mut b = video(9, 3, 90_000);
        b[5] |= 0x80;
        assert_eq!(crate::parse(&[pat_pmt(), video(0, 3, 900_000), b].concat()).diagnostics, vec![]);
        // Tabela de programas diferente no meio: junção de gravações.
        let outra = pacote(0, true, 1, None, &secao(0x00, &[0, 2, 0xF0, 0x00]));
        let f = crate::parse(&[pat_pmt(), video(0, 2, 0), outra].concat());
        assert_eq!(codigos(&f), ["TS-TABELA-MUDOU"]);
    }

    #[test]
    fn corrupcao_e_formato_m2ts() {
        let data = [pat_pmt(), video(0, 3, 0)].concat();
        // Byte de uma tabela alterado: CRC inválido.
        let mut alt = data.clone();
        alt[188 + 14] ^= 0x01;
        assert_eq!(codigos(&crate::parse(&alt)), ["TS-CRC-TABELA-INVALIDO"]);
        // Bytes inseridos entre pacotes e arquivo truncado.
        let ins = [&data[..188 * 4], &[0x00; 7][..], &data[188 * 4..]].concat();
        let f = crate::parse(&ins);
        assert_eq!((f.diagnostics[0].code.as_str(), f.diagnostics[0].offset), ("TS-SINCRONISMO-PERDIDO", 188 * 4));
        assert_eq!(f.find("resumo").unwrap().field("packets").unwrap().value, Value::UInt(9));
        let f = crate::parse(&data[..data.len() - 100]);
        assert_eq!(codigos(&f), ["TS-PACOTE-TRUNCADO"]);
        // M2TS: 4 bytes antes de cada pacote.
        let m2ts: Vec<u8> = data.chunks(188).flat_map(|p| [&[0, 0, 0, 0][..], p].concat()).collect();
        let f = crate::parse(&m2ts);
        assert_eq!(f.diagnostics, vec![]);
        assert_eq!(f.find("resumo").unwrap().field("packet_size").unwrap().value, Value::UInt(192));
        assert_eq!(f.find("bloco/PES[1]").unwrap().offset, 192 * 3);
    }

    #[test]
    fn nenhum_prefixo_ou_byte_corrompido_causa_panico() {
        let data = [pat_pmt(), video(0, 2, 0)].concat();
        for n in (0..=data.len()).step_by(7) {
            let _ = crate::parse(&data[..n]);
            let _ = super::parse(&data[..n]);
        }
        for i in 0..data.len() {
            let mut d = data.clone();
            d[i] ^= 0xFF;
            let _ = super::parse(&d);
        }
    }
}
