//! Parser estrutural de áudio FLAC nativo.
//!
//! Estrutura: etiqueta ID3v2 opcional, marca "fLaC", blocos de metadados
//! (STREAMINFO primeiro) e quadros de áudio. Cada quadro tem cabeçalho com
//! CRC-8 e rodapé com CRC-16; os quadros são localizados pelo sincronismo
//! 0xFFF8/0xFFF9 validado pelo CRC-8 do cabeçalho, e o fim de cada um é o
//! ponto em que o CRC-16 fecha e começa o quadro seguinte (o sincronismo pode
//! ocorrer por acaso dentro do áudio). Etiquetas ID3v1, APEv2 e ID3v2 anexadas
//! ao fim, fora da norma mas comuns, viram nós próprios.

use crate::model::{Diagnostic, Field, Node, ParsedFile, Severity, Value};
use crate::reader::Cur;

/// Limite de quadros detalhados como nós; a varredura continua além dele.
const MAX_QUADROS: usize = 300_000;
const MAX_POR_TIPO: usize = 50;
const MAX_COMENTARIOS: u64 = 256;
const MAX_PONTOS: u64 = 5;
const MAX_TEXTO: usize = 4096;

fn field(name: impl Into<String>, value: Value, offset: u64, size: u64, note: Option<String>) -> Field {
    Field { name: name.into(), value, offset, size, note }
}

fn synchsafe(b: &[u8]) -> u64 {
    b.iter().fold(0u64, |a, x| (a << 7) | (*x & 0x7F) as u64)
}

/// Offset da marca "fLaC": no início, ou logo após uma etiqueta ID3v2.
fn inicio(data: &[u8]) -> Option<u64> {
    if data.starts_with(b"fLaC") {
        return Some(0);
    }
    if data.starts_with(b"ID3") && data.len() >= 10 && data[3] < 0xFF && data[6..10].iter().all(|b| *b < 0x80) {
        let n = 10 + synchsafe(&data[6..10]) + if data[5] & 0x10 != 0 { 10 } else { 0 };
        if data.get(n as usize..).is_some_and(|r| r.starts_with(b"fLaC")) {
            return Some(n);
        }
    }
    None
}

pub fn detect(data: &[u8]) -> bool {
    inicio(data).is_some()
}

const fn tabela_crc16() -> [u16; 256] {
    let mut t = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut r = (i as u16) << 8;
        let mut k = 0;
        while k < 8 {
            r = if r & 0x8000 != 0 { (r << 1) ^ 0x8005 } else { r << 1 };
            k += 1;
        }
        t[i] = r;
        i += 1;
    }
    t
}
static CRC16: [u16; 256] = tabela_crc16();

fn crc16_passo(crc: u16, b: u8) -> u16 {
    (crc << 8) ^ CRC16[((crc >> 8) as u8 ^ b) as usize]
}

/// CRC-8 do cabeçalho do quadro: polinômio 0x07, inicial zero.
fn crc8(b: &[u8]) -> u8 {
    b.iter().fold(0u8, |mut c, x| {
        c ^= x;
        for _ in 0..8 {
            c = if c & 0x80 != 0 { (c << 1) ^ 0x07 } else { c << 1 };
        }
        c
    })
}

#[derive(Default, Clone, Copy)]
struct Info {
    taxa: u64,
    bits: u64,
    total: u64,
    canais: u64,
    max_bloco: u64,
    /// Tamanho máximo de quadro declarado; 0 se desconhecido.
    max_quadro: u64,
}

struct Cab {
    len: u64,
    variavel: bool,
    numero: u64,
    num_len: u64,
    bloco: u64,
    taxa: Option<u64>,
    canais: u64,
    atribuicao: u8,
    bits: Option<u64>,
}

/// Cabeçalho de quadro em `p`, só se todos os campos forem válidos e o CRC-8 conferir.
fn cabecalho(d: &[u8], p: usize) -> Option<Cab> {
    let s = d.get(p..)?;
    if s.len() < 6 || s[0] != 0xFF || s[1] & 0xFE != 0xF8 {
        return None;
    }
    let (bs, sr, ch, ss) = (s[2] >> 4, s[2] & 0xF, s[3] >> 4, (s[3] >> 1) & 7);
    if bs == 0 || sr == 15 || ch > 10 || ss == 3 || s[3] & 1 != 0 {
        return None;
    }
    let b0 = s[4];
    let (extra, mut v) = match b0 {
        0x00..=0x7F => (0usize, b0 as u64),
        _ if b0 & 0xE0 == 0xC0 => (1, (b0 & 0x1F) as u64),
        _ if b0 & 0xF0 == 0xE0 => (2, (b0 & 0x0F) as u64),
        _ if b0 & 0xF8 == 0xF0 => (3, (b0 & 0x07) as u64),
        _ if b0 & 0xFC == 0xF8 => (4, (b0 & 0x03) as u64),
        _ if b0 & 0xFE == 0xFC => (5, (b0 & 0x01) as u64),
        0xFE => (6, 0),
        _ => return None,
    };
    for k in 0..extra {
        let c = *s.get(5 + k)?;
        if c & 0xC0 != 0x80 {
            return None;
        }
        v = (v << 6) | (c & 0x3F) as u64;
    }
    let mut i = 5 + extra;
    let bloco = match bs {
        1 => 192,
        2..=5 => 576u64 << (bs - 2),
        6 => {
            i += 1;
            *s.get(i - 1)? as u64 + 1
        }
        7 => {
            i += 2;
            u16::from_be_bytes([*s.get(i - 2)?, *s.get(i - 1)?]) as u64 + 1
        }
        _ => 256u64 << (bs - 8),
    };
    let taxa = match sr {
        0 => None,
        1 => Some(88_200),
        2 => Some(176_400),
        3 => Some(192_000),
        4 => Some(8_000),
        5 => Some(16_000),
        6 => Some(22_050),
        7 => Some(24_000),
        8 => Some(32_000),
        9 => Some(44_100),
        10 => Some(48_000),
        11 => Some(96_000),
        12 => {
            i += 1;
            Some(*s.get(i - 1)? as u64 * 1000)
        }
        _ => {
            i += 2;
            let n = u16::from_be_bytes([*s.get(i - 2)?, *s.get(i - 1)?]) as u64;
            Some(if sr == 14 { n * 10 } else { n })
        }
    };
    if *s.get(i)? != crc8(&s[..i]) {
        return None;
    }
    let bits = match ss {
        0 => None,
        1 => Some(8),
        2 => Some(12),
        4 => Some(16),
        5 => Some(20),
        6 => Some(24),
        _ => Some(32),
    };
    Some(Cab { len: i as u64 + 1, variavel: s[1] & 1 != 0, numero: v, num_len: extra as u64 + 1, bloco, taxa, canais: if ch < 8 { ch as u64 + 1 } else { 2 }, atribuicao: ch, bits })
}

fn proximo_sincronismo(d: &[u8], de: u64) -> Option<u64> {
    let mut i = usize::try_from(de).ok()?;
    while i + 1 < d.len() {
        if d[i] == 0xFF && d[i + 1] & 0xFE == 0xF8 && cabecalho(d, i).is_some() {
            return Some(i as u64);
        }
        i += 1;
    }
    None
}

/// Sincronismos válidos examinados além de um ponto sem fechamento do CRC-16
/// antes de desistir: limita o custo em trechos corrompidos.
const MAX_CANDIDATOS: usize = 8;

/// Delimitação de um quadro.
struct Fim {
    fim: u64,
    /// Início do quadro seguinte; `None` no último.
    prox: Option<u64>,
    crc_ok: bool,
    /// Último quadro com mais de um ponto em que o CRC-16 confere.
    incerto: bool,
}

/// O quadro `c` pode seguir `h`: numeração em sequência e parâmetros compatíveis com o STREAMINFO.
fn coerente(h: &Cab, c: &Cab, info: Option<Info>) -> bool {
    let esperado = if h.variavel { h.numero + h.bloco } else { h.numero + 1 };
    c.variavel == h.variavel
        && c.numero == esperado
        && info.is_none_or(|i| c.taxa.is_none_or(|t| t == i.taxa) && c.bits.is_none_or(|b| b == i.bits) && c.canais == i.canais && (i.max_bloco == 0 || c.bloco <= i.max_bloco))
}

/// Tamanho máximo plausível do quadro: o declarado no STREAMINFO ou, sem ele,
/// o de um quadro sem compressão (com folga para cabeçalhos e canal lateral).
fn teto_quadro(h: &Cab, info: Option<Info>) -> u64 {
    match info {
        Some(i) if i.max_quadro > 0 => i.max_quadro,
        _ => {
            let bits = h.bits.or(info.map(|i| i.bits)).unwrap_or(32);
            h.bloco * h.canais * (bits + 1) / 8 + 1024
        }
    }
}

/// CRC-16 acumulado desde o início do quadro. Sobre o quadro inteiro, rodapé
/// incluído, ele zera exatamente no fim. Bytes nulos após um zero mantêm o
/// zero: cada sequência de zeros conta como um ponto, o do seu início.
struct Varredura {
    min: usize,
    j: usize,
    crc: u16,
    zero_aqui: bool,
    zeros: usize,
    ultimo_zero: Option<usize>,
}

impl Varredura {
    fn avancar(&mut self, d: &[u8]) {
        self.crc = crc16_passo(self.crc, d[self.j]);
        self.j += 1;
        let zero = self.j >= self.min && self.crc == 0;
        if zero && !self.zero_aqui {
            self.zeros += 1;
            self.ultimo_zero = Some(self.j);
        }
        self.zero_aqui = zero;
    }
}

/// Delimita o quadro com cabeçalho `h` em `pos`; `d` termina onde termina o áudio.
/// Um fim só é aceito onde o CRC-16 zera e começa um quadro coerente (ou
/// termina o áudio): um sincronismo com CRC-8 válido dentro do áudio é ignorado.
/// A busca vai até o tamanho plausível do quadro e no máximo `MAX_CANDIDATOS`
/// sincronismos; sem fim exato, o quadro vai até o primeiro sincronismo válido.
fn delimitar(d: &[u8], pos: usize, h: &Cab, info: Option<Info>) -> Fim {
    let len = d.len();
    let min = pos + h.len as usize + 3;
    let limite = pos.saturating_add(teto_quadro(h, info) as usize).max(min).min(len);
    let mut v = Varredura { min, j: pos, crc: 0, zero_aqui: false, zeros: 0, ultimo_zero: None };
    // Primeiro sincronismo válido (de preferência coerente) e o último zero antes dele.
    let (mut s1, mut sc, mut incoerente, mut candidatos) = (None::<(usize, Option<usize>)>, None::<(usize, Option<usize>)>, None::<usize>, 0usize);
    let aceito = |p: usize| Fim { fim: p as u64, prox: Some(p as u64), crc_ok: true, incerto: false };
    loop {
        if v.j >= min {
            if v.j == len {
                break;
            }
            if d[v.j] == 0xFF {
                if let Some(c) = cabecalho(d, v.j) {
                    let ok = coerente(h, &c, info);
                    if v.zero_aqui {
                        if ok {
                            return aceito(v.j);
                        }
                        incoerente.get_or_insert(v.j);
                    }
                    s1.get_or_insert((v.j, v.ultimo_zero));
                    if ok {
                        sc.get_or_insert((v.j, v.ultimo_zero));
                    }
                    candidatos += 1;
                    if candidatos > MAX_CANDIDATOS {
                        break;
                    }
                }
            }
        }
        if v.j >= limite {
            break;
        }
        v.avancar(d);
    }
    // O CRC fecha antes de um quadro fora de sequência: quadros ausentes ou repetidos.
    if let Some(p) = incoerente {
        return aceito(p);
    }
    if v.j == len && v.zero_aqui && v.ultimo_zero == Some(len) {
        return Fim { fim: len as u64, prox: None, crc_ok: true, incerto: false };
    }
    let visto = sc.or(s1);
    match visto.map(|x| x.0).or_else(|| proximo_sincronismo(d, v.j as u64).map(|p| p as usize)) {
        Some(s) => {
            let zs = if let Some((_, z)) = visto {
                z
            } else {
                // Quadro maior que o plausível: o CRC segue até o sincronismo.
                while v.j < s {
                    v.avancar(d);
                }
                if v.zero_aqui {
                    return aceito(s);
                }
                v.ultimo_zero
            };
            Fim { fim: zs.unwrap_or(s) as u64, prox: Some(s as u64), crc_ok: zs.is_some(), incerto: false }
        }
        // Último quadro sem fechamento exato no fim do áudio.
        None => match v.ultimo_zero {
            Some(z) => Fim { fim: z as u64, prox: None, crc_ok: true, incerto: v.zeros > 1 },
            None => Fim { fim: len as u64, prox: None, crc_ok: false, incerto: false },
        },
    }
}

/// Etiquetas conhecidas anexadas ao fim do arquivo (ID3v1, APEv2, ID3v2 com
/// rodapé), lidas de trás para a frente sem invadir `min`. Devolve os nós em
/// ordem de arquivo e o início da primeira (o fim do áudio).
fn rodapes(data: &[u8], min: u64) -> (Vec<Node>, u64) {
    let mut fim = data.len() as u64;
    let mut nos = Vec::new();
    for _ in 0..4 {
        let d = &data[..fim as usize];
        let ini = if fim >= min + 128 && d[fim as usize - 128..].starts_with(b"TAG") {
            nos.push(crate::mp3::id3v1(data, fim - 128));
            fim - 128
        } else if fim >= min + 32 && d[fim as usize - 32..].starts_with(b"APETAGEX") {
            let le = |a: u64| u32::from_le_bytes(d[(fim - 32 + a) as usize..(fim - 28 + a) as usize].try_into().unwrap_or([0; 4])) as u64;
            let (tam, flags) = (le(12), le(20));
            let cab = if flags & 0x8000_0000 != 0 { 32 } else { 0 };
            if tam < 32 || tam + cab > fim - min {
                break;
            }
            let ini = fim - tam - cab;
            let fields = vec![
                field("version", Value::UInt(le(8)), fim - 24, 4, None),
                field("tag_size", Value::UInt(tam), fim - 20, 4, None),
                field("item_count", Value::UInt(le(16)), fim - 16, 4, None),
                field("flags", Value::UInt(flags), fim - 12, 4, None),
            ];
            nos.push(Node { id: 0, name: "APEv2".into(), path: String::new(), offset: ini, size: tam + cab, header_size: cab, fields, children: Vec::new() });
            ini
        } else if fim >= min + 20 && d[fim as usize - 10..].starts_with(b"3DI") && d[fim as usize - 4..].iter().all(|b| *b < 0x80) {
            let total = synchsafe(&d[fim as usize - 4..]) + 20;
            if total > fim - min || !data[(fim - total) as usize..].starts_with(b"ID3") {
                break;
            }
            let ini = fim - total;
            let fields = vec![field("version", Value::Text(format!("2.{}.{}", data[ini as usize + 3], data[ini as usize + 4])), ini + 3, 2, None), field("size", Value::UInt(total - 20), ini + 6, 4, Some("etiqueta anexada ao fim, com rodapé".into()))];
            nos.push(Node { id: 0, name: "ID3v2".into(), path: String::new(), offset: ini, size: total, header_size: 10, fields, children: Vec::new() });
            ini
        } else {
            break;
        };
        fim = ini;
    }
    nos.reverse();
    (nos, fim)
}

fn texto(b: &[u8]) -> String {
    String::from_utf8_lossy(b).chars().take(MAX_TEXTO).collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn nome_bloco(tipo: u8) -> String {
    match tipo {
        0 => "STREAMINFO".into(),
        1 => "PADDING".into(),
        2 => "APPLICATION".into(),
        3 => "SEEKTABLE".into(),
        4 => "VORBIS_COMMENT".into(),
        5 => "CUESHEET".into(),
        6 => "PICTURE".into(),
        n => format!("RESERVADO_{n}"),
    }
}

const TIPOS_IMAGEM: [&str; 21] = [
    "outros",
    "ícone 32x32",
    "outro ícone",
    "capa frontal",
    "capa traseira",
    "encarte",
    "mídia",
    "artista principal",
    "artista",
    "maestro",
    "banda",
    "compositor",
    "letrista",
    "local de gravação",
    "durante a gravação",
    "durante a apresentação",
    "captura de vídeo",
    "peixe colorido",
    "ilustração",
    "logotipo da banda",
    "logotipo do editor",
];

/// Campos de um bloco de metadados; `ini..fim` delimita o corpo. Devolve também o STREAMINFO.
fn detalhar(tipo: u8, data: &[u8], ini: u64, fim: u64) -> (Vec<Field>, Option<Info>) {
    let mut f = Vec::new();
    let mut info = None;
    let b = &data[ini as usize..fim as usize];
    match tipo {
        0 if b.len() >= 34 => {
            let be = |r: std::ops::Range<usize>| b[r].iter().fold(0u64, |a, x| (a << 8) | *x as u64);
            let taxa = (be(10..13)) >> 4;
            let canais = ((b[12] >> 1) & 7) as u64 + 1;
            let bits = ((((b[12] & 1) as u64) << 4) | (b[13] >> 4) as u64) + 1;
            let total = (((b[13] & 0x0F) as u64) << 32) | be(14..18);
            f.push(field("min_block_size", Value::UInt(be(0..2)), ini, 2, None));
            f.push(field("max_block_size", Value::UInt(be(2..4)), ini + 2, 2, None));
            f.push(field("min_frame_size", Value::UInt(be(4..7)), ini + 4, 3, (be(4..7) == 0).then(|| "desconhecido".into())));
            f.push(field("max_frame_size", Value::UInt(be(7..10)), ini + 7, 3, (be(7..10) == 0).then(|| "desconhecido".into())));
            f.push(field("sample_rate", Value::UInt(taxa), ini + 10, 3, Some("Hz".into())));
            f.push(field("channels", Value::UInt(canais), ini + 12, 1, None));
            f.push(field("bits_per_sample", Value::UInt(bits), ini + 12, 2, None));
            f.push(field("total_samples", Value::UInt(total), ini + 13, 5, (total == 0).then(|| "desconhecido".into())));
            f.push(field("md5_signature", Value::Text(hex(&b[18..34])), ini + 18, 16, Some("MD5 dos dados de áudio decodificados; 0 se não calculado".into())));
            info = Some(Info { taxa, bits, total, canais, max_bloco: be(2..4), max_quadro: be(7..10) });
        }
        2 if b.len() >= 4 => {
            f.push(field("application_id", Value::Text(texto(&b[..4])), ini, 4, None));
            f.push(field("data_size", Value::UInt(b.len() as u64 - 4), ini + 4, b.len() as u64 - 4, None));
        }
        3 => {
            let n = b.len() as u64 / 18;
            f.push(field("point_count", Value::UInt(n), ini, b.len() as u64, None));
            for i in 0..n.min(MAX_PONTOS) as usize {
                let p = &b[i * 18..i * 18 + 18];
                let amostra = u64::from_be_bytes(p[0..8].try_into().unwrap_or([0; 8]));
                let desloc = u64::from_be_bytes(p[8..16].try_into().unwrap_or([0; 8]));
                let n_am = u16::from_be_bytes([p[16], p[17]]);
                let texto = if amostra == u64::MAX { "ponto reservado (placeholder)".to_string() } else { format!("amostra {amostra}, deslocamento {desloc}, {n_am} amostras") };
                f.push(field(format!("point_{}", i + 1), Value::Text(texto), ini + i as u64 * 18, 18, None));
            }
        }
        4 => {
            let mut cur = Cur::new(data, ini, fim);
            let string = |cur: &mut Cur| -> Option<(String, u64, u64)> {
                let off = cur.pos;
                let n = cur.uint_le(4)?;
                let s = cur.take(n)?;
                Some((texto(s), off, 4 + n))
            };
            let _ = (|| {
                let (vendor, off, size) = string(&mut cur)?;
                f.push(field("vendor", Value::Text(vendor), off, size, None));
                let off = cur.pos;
                let count = cur.uint_le(4)?;
                f.push(field("comment_count", Value::UInt(count), off, 4, None));
                for _ in 0..count.min(MAX_COMENTARIOS) {
                    let (t, off, size) = string(&mut cur)?;
                    let (nome, valor) = match t.split_once('=') {
                        Some((k, v)) if !k.is_empty() => (k.to_uppercase(), v.to_string()),
                        _ => ("comment".to_string(), t),
                    };
                    f.push(field(nome, Value::Text(valor), off, size, None));
                }
                Some(())
            })();
        }
        5 if b.len() >= 396 => {
            f.push(field("media_catalog_number", Value::Text(texto(&b[..128]).trim_end_matches('\0').to_string()), ini, 128, None));
            f.push(field("lead_in_samples", Value::UInt(u64::from_be_bytes(b[128..136].try_into().unwrap_or([0; 8]))), ini + 128, 8, None));
            f.push(field("is_cd", Value::UInt((b[136] >> 7) as u64), ini + 136, 1, None));
            f.push(field("track_count", Value::UInt(b[395] as u64), ini + 395, 1, Some("faixas não detalhadas".into())));
        }
        6 => {
            let mut cur = Cur::new(data, ini, fim);
            let _ = (|| {
                let off = cur.pos;
                let t = cur.uint_be(4)?;
                f.push(field("picture_type", Value::UInt(t), off, 4, TIPOS_IMAGEM.get(t as usize).map(|s| s.to_string())));
                let off = cur.pos;
                let n = cur.uint_be(4)?;
                f.push(field("mime_type", Value::Text(texto(cur.take(n)?)), off, 4 + n, None));
                let off = cur.pos;
                let n = cur.uint_be(4)?;
                f.push(field("description", Value::Text(texto(cur.take(n)?)), off, 4 + n, None));
                for nome in ["width", "height", "color_depth", "colors_used"] {
                    let off = cur.pos;
                    f.push(field(nome, Value::UInt(cur.uint_be(4)?), off, 4, None));
                }
                let off = cur.pos;
                let n = cur.uint_be(4)?;
                f.push(field("data_size", Value::UInt(n), off, 4, Some(format!("dados da imagem a partir de 0x{:X}{}", cur.pos, if cur.left() < n { "; truncados" } else { "" }))));
                Some(())
            })();
        }
        _ => {}
    }
    (f, info)
}

/// Lista de diagnósticos de um mesmo tipo, limitada, com resumo do excedente.
struct Limitado {
    itens: Vec<(u64, String)>,
    total: usize,
}

impl Limitado {
    fn new() -> Self {
        Limitado { itens: Vec::new(), total: 0 }
    }
    fn add(&mut self, offset: u64, msg: String) {
        self.total += 1;
        if self.itens.len() < MAX_POR_TIPO {
            self.itens.push((offset, msg));
        }
    }
    fn emitir(self, severity: Severity, code: &str, diags: &mut Vec<Diagnostic>) {
        let (mostrados, ultimo) = (self.itens.len(), self.itens.last().map_or(0, |i| i.0));
        for (offset, message) in self.itens {
            diags.push(Diagnostic { severity, code: code.into(), message, offset });
        }
        if self.total > mostrados {
            diags.push(Diagnostic { severity, code: code.into(), message: format!("… e mais {} ocorrências do mesmo tipo adiante.", self.total - mostrados), offset: ultimo });
        }
    }
}

pub fn parse(data: &[u8]) -> ParsedFile {
    let len = data.len() as u64;
    let mut diags: Vec<Diagnostic> = Vec::new();
    let mut root: Vec<Node> = Vec::new();
    let base = inicio(data).unwrap_or(0);
    if base > 0 {
        root.push(Node {
            id: 0,
            name: "ID3v2".into(),
            path: String::new(),
            offset: 0,
            size: base,
            header_size: 10,
            fields: vec![field("version", Value::Text(format!("2.{}.{}", data[3], data[4])), 3, 2, None), field("size", Value::UInt(base - 10), 6, 4, None)],
            children: Vec::new(),
        });
    }
    root.push(Node { id: 0, name: "fLaC".into(), path: String::new(), offset: base, size: 4, header_size: 4, fields: Vec::new(), children: Vec::new() });

    // Blocos de metadados.
    let mut pos = base + 4;
    let (mut info, mut ultimo, mut primeiro) = (None::<Info>, false, true);
    let mut streaminfo_primeiro = false;
    while !ultimo {
        if len - pos < 4 {
            diags.push(Diagnostic { severity: Severity::Error, code: "FLAC-BLOCO-TRUNCADO".into(), message: "O arquivo termina sem um bloco de metadados marcado como último (cabeçalho de bloco incompleto).".into(), offset: pos });
            break;
        }
        let b0 = data[pos as usize];
        ultimo = b0 & 0x80 != 0;
        let tipo = b0 & 0x7F;
        let tam = data[pos as usize + 1..pos as usize + 4].iter().fold(0u64, |a, x| (a << 8) | *x as u64);
        if tipo == 127 {
            diags.push(Diagnostic { severity: Severity::Error, code: "FLAC-BLOCO-TIPO-INVALIDO".into(), message: "Bloco de metadados com tipo 127, inválido pela norma: estrutura corrompida.".into(), offset: pos });
            break;
        }
        let nome = nome_bloco(tipo);
        let total = 4 + tam;
        let truncado = pos + total > len;
        let size = if truncado { len - pos } else { total };
        if truncado {
            diags.push(Diagnostic { severity: Severity::Error, code: "FLAC-BLOCO-TRUNCADO".into(), message: format!("O bloco {nome} declara {total} bytes, mas só há {size} disponíveis."), offset: pos });
        }
        if primeiro {
            streaminfo_primeiro = tipo == 0;
            primeiro = false;
        }
        let (mut fields, si) = detalhar(tipo, data, pos + 4, pos + size);
        if si.is_some() && info.is_none() {
            info = si;
        }
        fields.insert(0, field("last_block", Value::UInt(ultimo as u64), pos, 1, None));
        fields.insert(1, field("length", Value::UInt(tam), pos + 1, 3, None));
        root.push(Node { id: 0, name: nome, path: String::new(), offset: pos, size, header_size: 4, fields, children: Vec::new() });
        pos += size;
        if truncado {
            break;
        }
    }
    if !streaminfo_primeiro || info.is_none() {
        diags.push(Diagnostic {
            severity: Severity::Error,
            code: "FLAC-STREAMINFO-AUSENTE".into(),
            message: "O bloco STREAMINFO está ausente, incompleto ou não é o primeiro bloco de metadados, como a norma exige.".into(),
            offset: base + 4,
        });
    }

    // Quadros de áudio.
    let (mut n_quadros, mut total_amostras, mut n_nos) = (0u64, 0u64, 0usize);
    let (mut lacunas, mut crcs, mut saltos) = (Limitado::new(), Limitado::new(), Limitado::new());
    let mut anterior: Option<(bool, u64, u64)> = None; // (variável, número, tamanho do bloco)
    let (mut primeiro_quadro, mut limite_em) = (None::<u64>, None::<u64>);
    let quadros_ini = pos;
    // Etiquetas reconhecidas no fim viram nós próprios; o áudio termina antes delas.
    let (rodapes, alen) = rodapes(data, pos);
    let audio = &data[..alen as usize];
    while pos < alen {
        let Some(h) = cabecalho(audio, pos as usize) else {
            let fim = proximo_sincronismo(audio, pos + 1);
            let n = fim.unwrap_or(alen) - pos;
            let msg = match fim {
                Some(_) => format!("{n} bytes sem sincronismo de quadro FLAC, a partir de 0x{pos:X}."),
                None => format!("{n} bytes no fim do arquivo, a partir de 0x{pos:X}, sem nenhum quadro FLAC reconhecível."),
            };
            lacunas.add(pos, msg);
            match fim {
                Some(p) => pos = p,
                None => break,
            }
            continue;
        };
        primeiro_quadro.get_or_insert(pos);
        let Fim { fim, prox, crc_ok, incerto } = delimitar(audio, pos as usize, &h, info);
        let size = fim - pos;
        if !crc_ok {
            crcs.add(pos, format!("O CRC-16 do quadro em 0x{pos:X} não confere: o quadro foi alterado, está corrompido ou o arquivo foi cortado nesse ponto."));
        }
        match prox {
            Some(p) if fim < p => lacunas.add(fim, format!("{} bytes entre quadros, a partir de 0x{fim:X}, sem sincronismo de quadro FLAC: dados estranhos ou quadro danificado.", p - fim)),
            None if fim < alen => diags.push(Diagnostic {
                severity: Severity::Warning,
                code: "FLAC-DADOS-APOS-ULTIMO-QUADRO".into(),
                message: if incerto {
                    format!("Ao menos {} bytes após o último quadro, a partir de 0x{fim:X}; a fronteira é incerta, pois o CRC-16 do quadro confere em mais de um ponto (foi usado o último). Conteúdo anexado, etiqueta estranha ao formato ou sobra de outra gravação.", alen - fim)
                } else {
                    format!("{} bytes após o último quadro, a partir de 0x{fim:X}: conteúdo anexado, etiqueta estranha ao formato ou sobra de outra gravação.", alen - fim)
                },
                offset: fim,
            }),
            _ => {}
        }
        if let Some((var, num, bloco)) = anterior {
            let esperado = if var { num + bloco } else { num + 1 };
            if h.variavel == var && h.numero != esperado {
                saltos.add(pos, format!("O quadro em 0x{pos:X} tem {} {}, mas o esperado era {esperado}: quadros ausentes, repetidos ou fora de ordem.", if var { "amostra inicial" } else { "número" }, h.numero));
            }
        }
        anterior = Some((h.variavel, h.numero, h.bloco));
        n_quadros += 1;
        total_amostras += h.bloco;
        if n_nos < MAX_QUADROS {
            n_nos += 1;
            let taxa = h.taxa.or(info.map(|i| i.taxa)).filter(|t| *t > 0);
            let bits = h.bits.or(info.map(|i| i.bits)).filter(|t| *t > 0);
            let atrib = ["independentes", "esquerdo/lateral", "direito/lateral", "central/lateral"][if h.atribuicao < 8 { 0 } else { h.atribuicao as usize - 7 }];
            let mut fields = vec![
                field(if h.variavel { "sample_number" } else { "frame_number" }, Value::UInt(h.numero), pos + 4, h.num_len, None),
                field("block_size", Value::UInt(h.bloco), pos + 2, 1, None),
                field("sample_rate", Value::UInt(taxa.unwrap_or(0)), pos + 2, 1, Some(if h.taxa.is_none() { "do STREAMINFO".to_string() } else { "Hz".into() })),
                field("channels", Value::UInt(h.canais), pos + 3, 1, Some(atrib.into())),
                field("bits_per_sample", Value::UInt(bits.unwrap_or(0)), pos + 3, 1, (h.bits.is_none()).then(|| "do STREAMINFO".into())),
                field("header_crc", Value::UInt(data[(pos + h.len - 1) as usize] as u64), pos + h.len - 1, 1, Some("CRC-8, válido".into())),
            ];
            if size >= h.len + 2 {
                let c = u16::from_be_bytes([data[(fim - 2) as usize], data[(fim - 1) as usize]]);
                fields.push(field("checksum", Value::UInt(c as u64), fim - 2, 2, Some(if crc_ok { format!("0x{c:04X}, válido") } else { format!("0x{c:04X}, INVÁLIDO") })));
            }
            root.push(Node { id: 0, name: "frame".into(), path: String::new(), offset: pos, size, header_size: h.len, fields, children: Vec::new() });
        } else if limite_em.is_none() {
            limite_em = Some(pos);
        }
        pos = prox.unwrap_or(alen);
    }
    root.extend(rodapes);
    if let Some(o) = limite_em {
        diags.push(Diagnostic { severity: Severity::Info, code: "FLAC-ANALISE-LIMITADA".into(), message: format!("Só os primeiros {MAX_QUADROS} quadros foram detalhados; o restante foi percorrido para as conferências, sem nós."), offset: o });
    }
    lacunas.emitir(Severity::Warning, "FLAC-DADOS-SEM-SINCRONISMO", &mut diags);
    crcs.emitir(Severity::Error, "FLAC-CRC-QUADRO-INVALIDO", &mut diags);
    saltos.emitir(Severity::Warning, "FLAC-NUMERACAO-DESCONTINUA", &mut diags);
    if let Some(i) = info {
        if i.total != 0 && i.total != total_amostras {
            diags.push(Diagnostic {
                severity: Severity::Warning,
                code: "FLAC-AMOSTRAS-DIVERGENTES".into(),
                message: format!(
                    "O STREAMINFO declara {} amostras por canal, mas os {n_quadros} quadros localizados somam {total_amostras}: o áudio foi cortado, estendido ou reunido depois de codificado, ou o arquivo está incompleto.",
                    i.total
                ),
                offset: primeiro_quadro.unwrap_or(quadros_ini),
            });
        }
    }
    diags.sort_by_key(|d| d.offset);
    let mut file = ParsedFile { format: "FLAC".into(), size: len, root, diagnostics: diags };
    file.finalize();
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    fn streaminfo(total: u64) -> Vec<u8> {
        let mut b = vec![0x10, 0x00, 0x10, 0x00, 0, 0, 20, 0, 0, 80];
        // 44100 Hz (20 bits), 2 canais (3), 16 bits (5), total (36)
        let w: u64 = (44100u64 << 44) | (1u64 << 41) | (15u64 << 36) | total;
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&[0xAB; 16]);
        b
    }

    fn bloco(tipo: u8, ultimo: bool, corpo: &[u8]) -> Vec<u8> {
        let n = corpo.len() as u32;
        let mut v = vec![tipo | if ultimo { 0x80 } else { 0 }, (n >> 16) as u8, (n >> 8) as u8, n as u8];
        v.extend_from_slice(corpo);
        v
    }

    fn quadro(numero: u8, tam: usize) -> Vec<u8> {
        let mut v = vec![0xFF, 0xF8, 0xC9, 0x18, numero];
        v.push(crc8(&v));
        v.extend((0..tam).map(|i| 0x11 + (i as u8 % 40)));
        let crc = v.iter().fold(0u16, |c, b| crc16_passo(c, *b));
        v.extend_from_slice(&crc.to_be_bytes());
        v
    }

    fn comentarios() -> Vec<u8> {
        let s = |t: &str| [(t.len() as u32).to_le_bytes().to_vec(), t.as_bytes().to_vec()].concat();
        [s("reference libFLAC 1.4.3 20230623"), 2u32.to_le_bytes().to_vec(), s("TITLE=Teste"), s("ENCODER=Lavf62")].concat()
    }

    fn figura() -> Vec<u8> {
        let mut b = vec![];
        b.extend(3u32.to_be_bytes());
        b.extend(9u32.to_be_bytes());
        b.extend(b"image/png");
        b.extend(4u32.to_be_bytes());
        b.extend(b"capa");
        for n in [10u32, 20, 24, 0, 3] {
            b.extend(n.to_be_bytes());
        }
        b.extend([1, 2, 3]);
        b
    }

    fn flac(n: u8, total: u64) -> Vec<u8> {
        let mut v = b"fLaC".to_vec();
        v.extend(bloco(0, false, &streaminfo(total)));
        v.extend(bloco(4, false, &comentarios()));
        v.extend(bloco(6, false, &figura()));
        let mut seek = vec![];
        seek.extend(0u64.to_be_bytes());
        seek.extend(0u64.to_be_bytes());
        seek.extend(4096u16.to_be_bytes());
        v.extend(bloco(3, false, &seek));
        v.extend(bloco(1, true, &[0; 8]));
        for i in 0..n {
            v.extend(quadro(i, 60));
        }
        v
    }

    fn codigos(f: &ParsedFile) -> Vec<&str> {
        f.diagnostics.iter().map(|d| d.code.as_str()).collect()
    }

    fn t(f: &ParsedFile, p: &str, c: &str) -> String {
        f.find(p).unwrap().field(c).unwrap().value.to_string()
    }

    #[test]
    fn metadados_e_quadros() {
        let data = flac(3, 3 * 4096);
        let f = crate::parse(&data);
        assert_eq!(f.format, "FLAC");
        assert_eq!(f.diagnostics, vec![]);
        assert_eq!(t(&f, "STREAMINFO", "sample_rate"), "44100");
        assert_eq!(t(&f, "STREAMINFO", "channels"), "2");
        assert_eq!(t(&f, "STREAMINFO", "bits_per_sample"), "16");
        assert_eq!(t(&f, "STREAMINFO", "total_samples"), "12288");
        assert_eq!(t(&f, "STREAMINFO", "md5_signature"), "ab".repeat(16));
        assert_eq!(t(&f, "VORBIS_COMMENT", "vendor"), "reference libFLAC 1.4.3 20230623");
        assert_eq!(t(&f, "VORBIS_COMMENT", "TITLE"), "Teste");
        assert_eq!(t(&f, "PICTURE", "mime_type"), "image/png");
        assert_eq!(t(&f, "PICTURE", "width"), "10");
        assert_eq!(f.find("PICTURE").unwrap().field("picture_type").unwrap().note.as_deref(), Some("capa frontal"));
        assert_eq!(t(&f, "SEEKTABLE", "point_count"), "1");
        assert_eq!(f.root.iter().filter(|n| n.name == "frame").count(), 3);
        assert_eq!(t(&f, "frame[2]", "frame_number"), "1");
        assert_eq!(t(&f, "frame[1]", "block_size"), "4096");
        assert_eq!(t(&f, "frame[1]", "sample_rate"), "44100");
        let ult = f.root.last().unwrap();
        assert_eq!(ult.offset + ult.size, data.len() as u64);
        // Etiqueta ID3v2 antes da marca.
        let mut com_id3 = b"ID3\x03\x00\x00\x00\x00\x00\x04abcd".to_vec();
        com_id3.extend(&data);
        let f = crate::parse(&com_id3);
        assert_eq!((f.format.as_str(), f.root[0].name.as_str(), f.diagnostics.len()), ("FLAC", "ID3v2", 0));
    }

    #[test]
    fn erros_nos_quadros() {
        let data = flac(3, 3 * 4096);
        let q = quadro(0, 60).len();
        let ini = data.len() - 3 * q;
        // Byte do áudio alterado: CRC-16 do quadro 2.
        let mut d = data.clone();
        d[ini + q + 20] ^= 0x01;
        let f = crate::parse(&d);
        assert_eq!(codigos(&f), ["FLAC-CRC-QUADRO-INVALIDO"]);
        assert_eq!(f.diagnostics[0].offset, (ini + q) as u64);
        // Lixo entre quadros.
        let mut d = data[..ini + 2 * q].to_vec();
        d.extend([0x55; 5]);
        d.extend(&data[ini + 2 * q..]);
        let f = crate::parse(&d);
        assert_eq!(f.diagnostics.iter().map(|x| (x.code.as_str(), x.offset)).collect::<Vec<_>>(), [("FLAC-DADOS-SEM-SINCRONISMO", (ini + 2 * q) as u64)]);
        assert_eq!(f.root.iter().filter(|n| n.name == "frame").count(), 3);
        // Dados após o último quadro.
        let mut d = data.clone();
        d.extend([0x55; 7]);
        let f = crate::parse(&d);
        assert_eq!(f.diagnostics.iter().map(|x| (x.code.as_str(), x.offset)).collect::<Vec<_>>(), [("FLAC-DADOS-APOS-ULTIMO-QUADRO", data.len() as u64)]);
        // Total de amostras divergente; quadro removido do meio (numeração).
        let f = crate::parse(&flac(3, 9 * 4096));
        assert_eq!(codigos(&f), ["FLAC-AMOSTRAS-DIVERGENTES"]);
        let mut d = data[..ini + q].to_vec();
        d.extend(&data[ini + 2 * q..]);
        let f = crate::parse(&d);
        assert_eq!(codigos(&f), ["FLAC-AMOSTRAS-DIVERGENTES", "FLAC-NUMERACAO-DESCONTINUA"]);
    }

    fn cab(numero: u8) -> Vec<u8> {
        let mut v = vec![0xFF, 0xF8, 0xC9, 0x18, numero];
        v.push(crc8(&v));
        v
    }

    fn quadro_com(numero: u8, carga: &[u8]) -> Vec<u8> {
        let mut v = [cab(numero), carga.to_vec()].concat();
        let crc = v.iter().fold(0u16, |c, b| crc16_passo(c, *b));
        v.extend_from_slice(&crc.to_be_bytes());
        v
    }

    fn carga() -> Vec<u8> {
        (0..60).map(|i| 0x11 + (i as u8 % 40)).collect()
    }

    /// FLAC só com STREAMINFO (tamanho máximo de quadro dado) e os quadros.
    fn flac_com(quadros: &[Vec<u8>], max_quadro: u8) -> Vec<u8> {
        let mut si = streaminfo(quadros.len() as u64 * 4096);
        si[9] = max_quadro;
        [b"fLaC".to_vec(), bloco(0, true, &si), quadros.concat()].concat()
    }

    #[test]
    fn sincronismo_falso_dentro_do_audio() {
        // Cabeçalho com CRC-8 válido no meio do áudio do quadro 0.
        let p = carga();
        let q0 = quadro_com(0, &[&p[..20], &cab(5)[..], &p[20..]].concat());
        let quadros = [q0.clone(), quadro_com(1, &p), quadro_com(2, &p)];
        for max in [80, 0] {
            let data = flac_com(&quadros, max);
            let f = crate::parse(&data);
            assert_eq!(f.diagnostics, vec![], "max_frame_size {max}");
            let q: Vec<_> = f.root.iter().filter(|n| n.name == "frame").collect();
            assert_eq!(q.len(), 3);
            assert_eq!(q[0].size, q0.len() as u64);
        }
        // Com o quadro 0 corrompido, o CRC não fecha em lugar algum: só ele é acusado.
        let mut data = flac_com(&quadros, 80);
        let ini = data.len() - 3 * quadros[1].len() - 6;
        data[ini + 50] ^= 1;
        assert_eq!(codigos(&crate::parse(&data)), ["FLAC-CRC-QUADRO-INVALIDO"]);
    }

    #[test]
    fn fim_do_ultimo_quadro_e_etiquetas_anexadas() {
        // O CRC-16 do último quadro zera por acaso no meio dele.
        let p = carga();
        let ate30 = [cab(2), p[..30].to_vec()].concat();
        let crc = ate30.iter().fold(0u16, |c, b| crc16_passo(c, *b));
        let meio = [&p[..30], &crc.to_be_bytes()[..], &p[30..]].concat();
        let q2 = quadro_com(2, &meio);
        let data = flac_com(&[quadro_com(0, &p), quadro_com(1, &p), q2.clone()], 80);
        let mut id3v1 = b"TAG".to_vec();
        id3v1.extend(b"Titulo");
        id3v1.resize(128, 0);
        let f = crate::parse(&[data.clone(), id3v1.clone()].concat());
        assert_eq!(f.diagnostics, vec![]);
        let ult = f.root.iter().rfind(|n| n.name == "frame").unwrap();
        assert_eq!((ult.offset + ult.size, ult.size), (data.len() as u64, q2.len() as u64));
        let tag = f.root.last().unwrap();
        assert_eq!((tag.name.as_str(), tag.offset, tag.size), ("ID3v1", data.len() as u64, 128));
        assert_eq!(tag.field("title").unwrap().value.to_string(), "Titulo");
        // APEv2 (com cabeçalho) seguida de ID3v1.
        let item = [&4u32.to_le_bytes()[..], &[0; 4], b"Title\0", b"Nome"].concat();
        let ape = |e: u32| [&b"APETAGEX"[..], &2000u32.to_le_bytes(), &(item.len() as u32 + 32).to_le_bytes(), &1u32.to_le_bytes(), &(0x8000_0000u32 | e).to_le_bytes(), &[0; 8]].concat();
        let ape = [ape(0x2000_0000), item.clone(), ape(0)].concat();
        let f = crate::parse(&[data.clone(), ape.clone(), id3v1].concat());
        assert_eq!(f.diagnostics, vec![]);
        let nomes: Vec<_> = f.root.iter().rev().take(3).map(|n| (n.name.as_str(), n.size)).collect();
        assert_eq!(nomes, [("ID3v1", 128), ("APEv2", ape.len() as u64), ("frame", q2.len() as u64)]);
        // Bytes estranhos após o último quadro: dois pontos possíveis de fim, fronteira incerta.
        let f = crate::parse(&[data.clone(), vec![0x55; 7]].concat());
        assert_eq!(codigos(&f), ["FLAC-DADOS-APOS-ULTIMO-QUADRO"]);
        assert_eq!(f.diagnostics[0].offset, data.len() as u64);
        assert!(f.diagnostics[0].message.contains("incerta"));
        // Zeros de preenchimento após o quadro: o CRC continua zerado, mas o fim é o início deles.
        let f = crate::parse(&[data.clone(), vec![0; 40]].concat());
        assert_eq!(codigos(&f), ["FLAC-DADOS-APOS-ULTIMO-QUADRO"]);
        assert_eq!(f.diagnostics[0].offset, data.len() as u64);
    }

    #[test]
    fn metadados_truncados_e_sem_streaminfo() {
        let data = flac(1, 4096);
        let f = crate::parse(&data[..30]);
        assert!(codigos(&f).contains(&"FLAC-BLOCO-TRUNCADO"));
        let mut v = b"fLaC".to_vec();
        v.extend(bloco(1, true, &[0; 4]));
        let f = crate::parse(&v);
        assert_eq!(codigos(&f), ["FLAC-STREAMINFO-AUSENTE"]);
    }

    #[test]
    fn nenhum_prefixo_ou_byte_corrompido_causa_panico() {
        let data = flac(2, 2 * 4096);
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
