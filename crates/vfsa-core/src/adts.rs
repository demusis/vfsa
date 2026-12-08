//! Parser estrutural de AAC bruto em quadros ADTS (arquivos `.aac`).
//!
//! O arquivo é uma sequência de quadros, cada um com cabeçalho de 7 bytes (9
//! ou mais com CRC) que traz o perfil, a taxa de amostragem, a configuração de canais
//! e o tamanho do quadro. Pode haver etiqueta ID3v2 no início e ID3v1 no fim.
//! Como o sincronismo (12 bits em 1) é curto, a detecção exige três quadros
//! consecutivos e coerentes entre si.

use crate::model::{Diagnostic, Field, Node, ParsedFile, Severity, Value};

const MAX_QUADROS: usize = 300_000;
const MAX_POR_TIPO: usize = 50;
const TAXAS: [u32; 13] = [96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000, 7_350];

fn field(name: &str, value: Value, offset: u64, size: u64, note: Option<String>) -> Field {
    Field { name: name.into(), value, offset, size, note }
}

#[derive(Clone, Copy)]
struct Cab {
    mpeg2: bool,
    protegido: bool,
    perfil: u8,
    sf: u8,
    canais: u8,
    tamanho: u64,
    hlen: u64,
}

impl Cab {
    /// Parâmetros que não mudam dentro de um fluxo coerente.
    fn chave(&self) -> (bool, u8, u8, u8) {
        (self.mpeg2, self.perfil, self.sf, self.canais)
    }

    fn descricao(&self) -> String {
        format!("{} Hz, {} canal(is) (config. {}), {}", TAXAS[self.sf as usize], canais_n(self.canais), self.canais, nome_perfil(self.perfil))
    }
}

fn canais_n(cfg: u8) -> String {
    match cfg {
        0 => "definido no fluxo".into(),
        6 => "5.1".into(),
        7 => "7.1".into(),
        n => n.to_string(),
    }
}

fn nome_perfil(p: u8) -> &'static str {
    ["AAC Main", "AAC LC", "AAC SSR", "AAC LTP"][(p & 3) as usize]
}

/// Cabeçalho ADTS em `p`, se válido: sincronismo, camada 0, índice de taxa
/// definido e tamanho de quadro de ao menos o cabeçalho.
fn cabecalho(d: &[u8], p: u64) -> Option<Cab> {
    let s = d.get(usize::try_from(p).ok()?..)?;
    if s.len() < 7 || s[0] != 0xFF || s[1] & 0xF6 != 0xF0 {
        return None;
    }
    let protegido = s[1] & 1 == 0;
    // Com CRC (adts_header_error_check, ISO/IEC 13818-7): uma posição de 16 bits
    // por bloco além do primeiro (raw_data_block_position) e o CRC de 16 bits.
    let hlen = if protegido { 9 + 2 * (s[6] & 3) as u64 } else { 7 };
    let sf = (s[2] >> 2) & 0xF;
    let tamanho = (((s[3] & 3) as u64) << 11) | ((s[4] as u64) << 3) | (s[5] >> 5) as u64;
    if sf as usize >= TAXAS.len() || tamanho < hlen || (s.len() as u64) < hlen {
        return None;
    }
    Some(Cab { mpeg2: s[1] & 8 != 0, protegido, perfil: s[2] >> 6, sf, canais: ((s[2] & 1) << 2) | (s[3] >> 6), tamanho, hlen })
}

fn synchsafe(b: &[u8]) -> u64 {
    b.iter().fold(0u64, |a, x| (a << 7) | (*x & 0x7F) as u64)
}

/// Fim da etiqueta ID3v2 inicial (0 se não houver).
fn pos_inicial(data: &[u8]) -> u64 {
    if data.starts_with(b"ID3") && data.len() >= 10 && data[3] < 0xFF && data[6..10].iter().all(|b| *b < 0x80) {
        return 10 + synchsafe(&data[6..10]) + if data[5] & 0x10 != 0 { 10 } else { 0 };
    }
    0
}

pub fn detect(data: &[u8]) -> bool {
    let (mut p, mut chave) = (pos_inicial(data), None);
    for _ in 0..3 {
        let Some(c) = cabecalho(data, p) else { return false };
        if chave.is_some_and(|k| k != c.chave()) {
            return false;
        }
        chave = Some(c.chave());
        p += c.tamanho;
    }
    true
}

struct Limitado {
    itens: Vec<(u64, String)>,
    total: usize,
}

impl Limitado {
    fn add(&mut self, offset: u64, msg: String) {
        self.total += 1;
        if self.itens.len() < MAX_POR_TIPO {
            self.itens.push((offset, msg));
        }
    }
    fn emitir(self, code: &str, diags: &mut Vec<Diagnostic>) {
        let (mostrados, ultimo) = (self.itens.len(), self.itens.last().map_or(0, |i| i.0));
        for (offset, message) in self.itens {
            diags.push(Diagnostic { severity: Severity::Warning, code: code.into(), message, offset });
        }
        if self.total > mostrados {
            diags.push(Diagnostic { severity: Severity::Warning, code: code.into(), message: format!("… e mais {} ocorrências do mesmo tipo adiante.", self.total - mostrados), offset: ultimo });
        }
    }
}

pub fn parse(data: &[u8]) -> ParsedFile {
    let len = data.len() as u64;
    let mut diags: Vec<Diagnostic> = Vec::new();
    let mut root: Vec<Node> = Vec::new();
    let mut pos = pos_inicial(data).min(len);
    if pos > 0 {
        root.push(Node {
            id: 0,
            name: "ID3v2".into(),
            path: String::new(),
            offset: 0,
            size: pos,
            header_size: 10,
            fields: vec![field("version", Value::Text(format!("2.{}.{}", data[3], data[4])), 3, 2, None), field("size", Value::UInt(pos - 10), 6, 4, None)],
            children: Vec::new(),
        });
    }
    let (mut perdas, mut mudancas) = (Limitado { itens: Vec::new(), total: 0 }, Limitado { itens: Vec::new(), total: 0 });
    let (mut base, mut n_quadros, mut limite_em) = (None::<Cab>, 0u64, None::<u64>);

    while pos < len {
        if len - pos == 128 && data[pos as usize..].starts_with(b"TAG") {
            root.push(Node { id: 0, name: "ID3v1".into(), path: String::new(), offset: pos, size: 128, header_size: 3, fields: Vec::new(), children: Vec::new() });
            break;
        }
        let Some(h) = cabecalho(data, pos) else {
            let proximo = (pos + 1..len).find(|q| cabecalho(data, *q).is_some_and(|c| q + c.tamanho >= len || cabecalho(data, q + c.tamanho).is_some()));
            let fim = proximo.unwrap_or(len);
            let n = fim - pos;
            if data[pos as usize..fim as usize].iter().any(|b| *b != 0) || proximo.is_some() {
                perdas.add(
                    pos,
                    match proximo {
                        Some(_) => format!("{n} bytes a partir de 0x{pos:X} não pertencem a nenhum quadro ADTS: sincronismo perdido, dados estranhos ou quadros removidos."),
                        None => format!("{n} bytes no fim do arquivo, a partir de 0x{pos:X}, não formam quadro ADTS."),
                    },
                );
            }
            pos = fim;
            continue;
        };
        let truncado = pos + h.tamanho > len;
        let size = if truncado { len - pos } else { h.tamanho };
        if truncado {
            diags.push(Diagnostic {
                severity: Severity::Error,
                code: "ADTS-QUADRO-TRUNCADO".into(),
                message: format!("O último quadro declara {} bytes, mas só há {size} disponíveis: arquivo cortado ou incompleto.", h.tamanho),
                offset: pos,
            });
        }
        match &base {
            None => {}
            Some(b) if b.chave() != h.chave() => mudancas.add(pos, format!("O quadro {} muda de [{}] para [{}]: trechos de codificações diferentes no mesmo arquivo.", n_quadros + 1, b.descricao(), h.descricao())),
            Some(_) => {}
        }
        if base.as_ref().is_none_or(|b| b.chave() != h.chave()) {
            base = Some(h);
        }
        n_quadros += 1;
        if root.len() < MAX_QUADROS {
            let s = &data[pos as usize..];
            let fullness = (((s[5] & 0x1F) as u64) << 6) | (s[6] >> 2) as u64;
            let mut fields = vec![
                field("mpeg_version", Value::UInt(h.mpeg2 as u64), pos + 1, 1, Some(if h.mpeg2 { "MPEG-2" } else { "MPEG-4" }.into())),
                field("layer", Value::UInt(0), pos + 1, 1, None),
                field("protection_absent", Value::UInt(!h.protegido as u64), pos + 1, 1, Some(if h.protegido { "com CRC" } else { "sem CRC" }.into())),
                field("profile", Value::UInt(h.perfil as u64), pos + 2, 1, Some(nome_perfil(h.perfil).into())),
                field("sampling_frequency_index", Value::UInt(h.sf as u64), pos + 2, 1, None),
                field("sample_rate", Value::UInt(TAXAS[h.sf as usize] as u64), pos + 2, 1, Some("Hz".into())),
                field("private_bit", Value::UInt(((s[2] >> 1) & 1) as u64), pos + 2, 1, None),
                field("channel_configuration", Value::UInt(h.canais as u64), pos + 2, 2, Some(canais_n(h.canais))),
                field("original_copy", Value::UInt(((s[3] >> 5) & 1) as u64), pos + 3, 1, None),
                field("home", Value::UInt(((s[3] >> 4) & 1) as u64), pos + 3, 1, None),
                field("copyright_id_bit", Value::UInt(((s[3] >> 3) & 1) as u64), pos + 3, 1, None),
                field("copyright_id_start", Value::UInt(((s[3] >> 2) & 1) as u64), pos + 3, 1, None),
                field("frame_length", Value::UInt(h.tamanho), pos + 3, 3, None),
                field("buffer_fullness", Value::UInt(fullness), pos + 5, 2, (fullness == 0x7FF).then(|| "taxa de bits variável".into())),
                field("raw_data_blocks", Value::UInt((s[6] & 3) as u64 + 1), pos + 6, 1, None),
            ];
            if h.protegido {
                let mut p = 7;
                for k in 1..=s[6] & 3 {
                    fields.push(field(&format!("raw_data_block_position[{k}]"), Value::UInt(u16::from_be_bytes([s[p], s[p + 1]]) as u64), pos + p as u64, 2, None));
                    p += 2;
                }
                fields.push(field("crc", Value::UInt(u16::from_be_bytes([s[p], s[p + 1]]) as u64), pos + p as u64, 2, None));
            }
            root.push(Node { id: 0, name: "frame".into(), path: String::new(), offset: pos, size, header_size: h.hlen, fields, children: Vec::new() });
        } else if limite_em.is_none() {
            limite_em = Some(pos);
        }
        pos += size;
    }

    if let Some(o) = limite_em {
        diags.push(Diagnostic { severity: Severity::Info, code: "ADTS-ANALISE-LIMITADA".into(), message: format!("Só os primeiros {MAX_QUADROS} quadros foram detalhados; o restante foi percorrido para as conferências, sem nós."), offset: o });
    }
    perdas.emitir("ADTS-SINCRONISMO-PERDIDO", &mut diags);
    mudancas.emitir("ADTS-PARAMETROS-MUDAM", &mut diags);
    diags.sort_by_key(|d| d.offset);
    let mut file = ParsedFile { format: "AAC (ADTS)".into(), size: len, root, diagnostics: diags };
    file.finalize();
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Quadro MPEG-4, sem CRC, perfil LC, com a taxa (índice) e canais dados.
    fn quadro(sf: u8, canais: u8, tam: usize) -> Vec<u8> {
        let mut v = vec![0xFF, 0xF1, (1 << 6) | (sf << 2) | (canais >> 2), ((canais & 3) << 6) | (tam >> 11) as u8, (tam >> 3) as u8, (((tam & 7) << 5) | 0x1F) as u8, 0xFC];
        v.resize(tam, 0x21);
        v
    }

    fn aac(n: usize) -> Vec<u8> {
        (0..n).flat_map(|_| quadro(4, 2, 200)).collect()
    }

    fn mp3_quadro() -> Vec<u8> {
        let mut v = vec![0xFF, 0xFB, 0x90, 0x00];
        v.resize(417, 0x11);
        v
    }

    #[test]
    fn quadros_e_campos() {
        let data = aac(5);
        let f = crate::parse(&data);
        assert_eq!(f.format, "AAC (ADTS)");
        assert_eq!(f.diagnostics, vec![]);
        assert_eq!(f.root.len(), 5);
        let q = f.find("frame[2]").unwrap();
        assert_eq!((q.offset, q.size, q.header_size), (200, 200, 7));
        let t = |c: &str| q.field(c).unwrap().value.to_string();
        assert_eq!((t("sample_rate"), t("frame_length"), t("buffer_fullness"), t("raw_data_blocks")), ("44100".into(), "200".into(), "2047".into(), "1".into()));
        assert_eq!(q.field("profile").unwrap().note.as_deref(), Some("AAC LC"));
        assert_eq!(q.field("channel_configuration").unwrap().value, Value::UInt(2));
        // Com ID3v2 no início.
        let com_id3 = [b"ID3\x04\x00\x00\x00\x00\x00\x04abcd".to_vec(), aac(3)].concat();
        let f = crate::parse(&com_id3);
        assert_eq!((f.format.as_str(), f.root[0].name.as_str(), f.root.len(), f.diagnostics.len()), ("AAC (ADTS)", "ID3v2", 4, 0));
    }

    #[test]
    fn mp3_continua_sendo_mp3_e_poucos_quadros_nao_bastam() {
        let mp3 = [mp3_quadro(), mp3_quadro(), mp3_quadro()].concat();
        assert!(!detect(&mp3));
        assert_eq!(crate::parse(&mp3).format, "MP3");
        let com_id3 = [b"ID3\x03\x00\x00\x00\x00\x00\x04abcd".to_vec(), mp3].concat();
        assert!(!detect(&com_id3));
        assert_eq!(crate::parse(&com_id3).format, "MP3");
        // Dois quadros ADTS não bastam; incoerentes também não.
        assert!(!detect(&aac(2)));
        assert!(!detect(&[quadro(4, 2, 100), quadro(4, 2, 100), quadro(3, 2, 100)].concat()));
        assert!(detect(&aac(3)));
    }

    #[test]
    fn defeitos() {
        // Lixo entre quadros: perda de sincronismo com offset.
        let d = [aac(3), vec![0x12; 9], aac(3)].concat();
        let f = crate::parse(&d);
        assert_eq!(f.diagnostics.iter().map(|x| (x.code.as_str(), x.offset)).collect::<Vec<_>>(), [("ADTS-SINCRONISMO-PERDIDO", 600)]);
        assert_eq!(f.root.len(), 6);
        // Quadro truncado no fim.
        let d = aac(4);
        let f = crate::parse(&d[..d.len() - 30]);
        assert_eq!(f.diagnostics.iter().map(|x| (x.code.as_str(), x.offset)).collect::<Vec<_>>(), [("ADTS-QUADRO-TRUNCADO", 600)]);
        // Mudança de taxa no meio do arquivo.
        let d = [aac(3), (0..3).flat_map(|_| quadro(3, 2, 200)).collect()].concat();
        let f = crate::parse(&d);
        assert_eq!(f.diagnostics.iter().map(|x| (x.code.as_str(), x.offset)).collect::<Vec<_>>(), [("ADTS-PARAMETROS-MUDAM", 600)]);
        assert!(f.diagnostics[0].message.contains("44100 Hz") && f.diagnostics[0].message.contains("48000 Hz"));
    }

    #[test]
    fn cabecalho_com_crc_e_varios_blocos() {
        // protection_absent = 0 e 3 blocos (2 posições + CRC): cabeçalho de 13 bytes.
        let com_crc = |tam: usize| {
            let mut v = quadro(4, 2, tam);
            v[1] = 0xF0;
            v[6] = 0xFC | 2;
            v[7..13].copy_from_slice(&[0x00, 0x40, 0x00, 0x80, 0xAB, 0xCD]);
            v
        };
        let data: Vec<u8> = (0..3).flat_map(|_| com_crc(200)).collect();
        let f = crate::parse(&data);
        assert_eq!((f.format.as_str(), f.diagnostics.len()), ("AAC (ADTS)", 0));
        let q = f.find("frame[1]").unwrap();
        assert_eq!((q.header_size, q.size), (13, 200));
        let crc = q.field("crc").unwrap();
        assert_eq!((crc.value.to_string(), crc.offset, crc.size), ("43981".into(), 11, 2));
        assert_eq!(q.field("raw_data_block_position[2]").unwrap().value, Value::UInt(0x80));
        // Quadro menor que o próprio cabeçalho não é aceito.
        let mut curto = com_crc(200);
        curto[4] = 12 >> 3;
        curto[5] = ((12 & 7) << 5) | 0x1F;
        assert!(cabecalho(&curto, 0).is_none());
    }

    #[test]
    fn nenhum_prefixo_ou_byte_corrompido_causa_panico() {
        let data = aac(4);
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
