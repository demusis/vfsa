//! Unidades NAL de H.264 (AVC) e H.265 (HEVC).
//!
//! Serve aos contêineres que guardam o vídeo com prefixo de tamanho (MP4,
//! MOV, Matroska) e aos que usam códigos de início `00 00 01` (DAV, fluxos
//! elementares). Cada unidade vira um nó cujo nome diz o que ela é (`SPS`,
//! `PPS`, `SEI`, `IDR`, `slice_P`…). Para manter a árvore leve, só recebem
//! campos as unidades que trazem informação de identificação: SPS (perfil e
//! nível) e SEI (texto deixado pelo codificador), e as fatias que não são a
//! primeira do quadro (`first_mb_in_slice` / `first_slice_segment_in_pic_flag`),
//! para que o agrupamento em quadros (`gop`) saiba onde cada quadro começa.
//!
//! O tipo da fatia do H.265 depende do PPS a que ela se refere; por isso as
//! funções `*_com` recebem um `Contexto` que guarda os PPS vistos no fluxo
//! (e os da configuração `hvcC`). Sem o PPS, o tipo não é informado.

use crate::model::{Field, Node, Value};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    H264,
    H265,
}

/// Máximo de unidades por amostra; acima disso o conteúdo não é H.264/H.265 válido.
pub(crate) const MAX_POR_AMOSTRA: usize = 256;
/// Bytes do início do corpo lidos, sem prevenção de emulação, para os cabeçalhos.
const RBSP: usize = 32;

fn field(name: &str, value: Value, offset: u64, size: u64, note: Option<String>) -> Field {
    Field { name: name.into(), value, offset, size, note }
}

/// Estado de um fluxo de vídeo que atravessa as unidades NAL.
#[derive(Debug, Clone, Default)]
pub struct Contexto {
    /// PPS do H.265 -> `num_extra_slice_header_bits`, que antecede
    /// `slice_type` na primeira fatia do quadro. (`dependent_slice_segments_enabled_flag`
    /// só importaria para as fatias seguintes, cujo tipo não é lido.)
    pps: HashMap<u64, u8>,
}

impl Contexto {
    /// Contexto já com os conjuntos de parâmetros da configuração do
    /// decodificador (`avcC`/`hvcC`, ou o CodecPrivate do Matroska).
    pub fn da_configuracao(codec: Codec, cfg: &[u8]) -> Self {
        let mut c = Self::default();
        if let Some(conf) = configuracao(codec, cfg) {
            for n in conf.unidades {
                c.observar(codec, n);
            }
        }
        c
    }

    /// Registra um PPS do H.265 (as demais unidades são ignoradas).
    fn observar(&mut self, codec: Codec, corpo: &[u8]) {
        if codec != Codec::H265 || corpo.len() < 3 || (corpo[0] >> 1) & 0x3F != 34 {
            return;
        }
        let (r, n) = rbsp(&corpo[2..]);
        let r = &r[..n];
        let mut bit = 0;
        let lido = (|| {
            let id = ue(r, &mut bit)?;
            ue(r, &mut bit)?; // pps_seq_parameter_set_id
            bits(r, &mut bit, 2)?; // dependent_slice_segments_enabled_flag, output_flag_present_flag
            Some((id, bits(r, &mut bit, 3)? as u8))
        })();
        if let Some((id, p)) = lido.filter(|(id, _)| *id < 64) {
            self.pps.insert(id, p);
        }
    }
}

/// Até `RBSP` bytes do início de `b`, sem os bytes de prevenção de emulação
/// (o `03` de cada sequência `00 00 03`).
fn rbsp(b: &[u8]) -> ([u8; RBSP], usize) {
    let (mut out, mut n, mut zeros) = ([0u8; RBSP], 0usize, 0u8);
    for &x in b {
        if n == RBSP {
            break;
        }
        if zeros >= 2 && x == 3 {
            zeros = 0;
            continue;
        }
        zeros = if x == 0 { zeros.saturating_add(1) } else { 0 };
        out[n] = x;
        n += 1;
    }
    (out, n)
}

/// Lê `n` bits (n ≤ 32) a partir de `*bit`.
fn bits(b: &[u8], bit: &mut usize, n: usize) -> Option<u64> {
    let mut v = 0u64;
    for _ in 0..n {
        let x = (b.get(*bit / 8)? >> (7 - *bit % 8)) & 1;
        v = (v << 1) | x as u64;
        *bit += 1;
    }
    Some(v)
}

/// Lê um inteiro Exp-Golomb sem sinal a partir de `*bit` em `b`.
fn ue(b: &[u8], bit: &mut usize) -> Option<u64> {
    let ler = |i: usize| b.get(i / 8).map(|x| (x >> (7 - i % 8)) & 1);
    let mut zeros = 0;
    while ler(*bit)? == 0 {
        zeros += 1;
        *bit += 1;
        if zeros > 32 {
            return None;
        }
    }
    *bit += 1;
    let mut v = 0u64;
    for _ in 0..zeros {
        v = (v << 1) | ler(*bit)? as u64;
        *bit += 1;
    }
    Some((1u64 << zeros) - 1 + v)
}

/// Começo do cabeçalho de uma fatia: o tipo (letra), quando legível, e se a
/// fatia não é a primeira do quadro (com o valor do campo que o indica).
struct Fatia {
    letra: Option<&'static str>,
    continuacao: Option<u64>,
}

fn fatia(codec: Codec, corpo: &[u8], ctx: &Contexto) -> Fatia {
    let cab = if codec == Codec::H264 { 1 } else { 2 };
    let (r, n) = rbsp(corpo.get(cab..).unwrap_or(&[]));
    let r = &r[..n];
    let mut bit = 0;
    match codec {
        Codec::H264 => {
            // first_mb_in_slice e slice_type, dois Exp-Golomb seguidos.
            let primeiro = ue(r, &mut bit);
            let letra = ue(r, &mut bit).map(|t| match t % 5 {
                0 => "P",
                1 => "B",
                2 => "I",
                3 => "SP",
                _ => "SI",
            });
            Fatia { letra, continuacao: primeiro.filter(|v| *v > 0) }
        }
        Codec::H265 => {
            let tipo = (corpo[0] >> 1) & 0x3F;
            let Some(primeira) = bits(r, &mut bit, 1) else { return Fatia { letra: None, continuacao: None } };
            if primeira == 0 {
                // Segmento seguinte do quadro: o tipo seria lido depois de
                // slice_segment_address, cujo tamanho depende do SPS.
                return Fatia { letra: None, continuacao: Some(0) };
            }
            let letra = (|| {
                if (16..=23).contains(&tipo) {
                    bits(r, &mut bit, 1)?; // no_output_of_prior_pics_flag
                }
                let extras = *ctx.pps.get(&ue(r, &mut bit)?)?;
                bits(r, &mut bit, extras as usize)?;
                match ue(r, &mut bit)? {
                    0 => Some("B"),
                    1 => Some("P"),
                    2 => Some("I"),
                    _ => None,
                }
            })();
            Fatia { letra, continuacao: None }
        }
    }
}

/// Unidade de fatia (VCL) com tipo identificável pelo nome do nó.
fn e_fatia(codec: Codec, b0: u8) -> bool {
    match codec {
        Codec::H264 => matches!(b0 & 0x1F, 1 | 5),
        Codec::H265 => matches!((b0 >> 1) & 0x3F, 0..=9 | 16..=21),
    }
}

fn nome(codec: Codec, corpo: &[u8], f: Option<&Fatia>) -> String {
    let Some(&b0) = corpo.first() else { return "NAL".into() };
    match codec {
        Codec::H264 => match b0 & 0x1F {
            5 => "IDR".into(),
            1 => format!("slice_{}", f.and_then(|f| f.letra).unwrap_or("?")),
            6 => "SEI".into(),
            7 => "SPS".into(),
            8 => "PPS".into(),
            9 => "AUD".into(),
            10 => "fim_de_sequencia".into(),
            11 => "fim_de_fluxo".into(),
            12 => "preenchimento".into(),
            t => format!("NAL{t}"),
        },
        Codec::H265 => match (b0 >> 1) & 0x3F {
            0..=9 => match f.and_then(|f| f.letra) {
                Some(l) => format!("slice_{l}"),
                None => "slice".into(),
            },
            16..=18 => "BLA".into(),
            19 | 20 => "IDR".into(),
            21 => "CRA".into(),
            32 => "VPS".into(),
            33 => "SPS".into(),
            34 => "PPS".into(),
            35 => "AUD".into(),
            38 => "preenchimento".into(),
            39 => "SEI".into(),
            40 => "SEI_sufixo".into(),
            t => format!("NAL{t}"),
        },
    }
}

/// Mensagens de um SEI: tipos presentes e, se houver, o texto de
/// `user_data_unregistered` (onde x264, x265 e outros gravam nome e opções).
fn sei(corpo: &[u8], base: u64, cab: usize, fields: &mut Vec<Field>) {
    let mut i = cab;
    let mut tipos = Vec::new();
    while i + 2 <= corpo.len() && corpo[i] != 0x80 && tipos.len() < 32 {
        let (mut tipo, mut tam) = (0usize, 0usize);
        while corpo.get(i) == Some(&0xFF) {
            tipo += 255;
            i += 1;
        }
        tipo += *corpo.get(i).unwrap_or(&0) as usize;
        i += 1;
        while corpo.get(i) == Some(&0xFF) {
            tam += 255;
            i += 1;
        }
        tam += *corpo.get(i).unwrap_or(&0) as usize;
        i += 1;
        let Some(p) = corpo.get(i..i + tam) else { break };
        tipos.push(tipo.to_string());
        if tipo == 5 && p.len() > 16 {
            let t = &p[16..];
            let imprimiveis = t.iter().filter(|c| (0x20..0x7F).contains(*c)).count();
            if imprimiveis * 10 >= t.len() * 9 {
                let texto: String = t.iter().filter(|c| (0x20..0x7F).contains(*c)).take(4096).map(|c| *c as char).collect();
                fields.push(field("user_data", Value::Text(texto.trim().to_string()), base + (i + 16) as u64, t.len() as u64, None));
            }
        }
        i += tam;
    }
    if !tipos.is_empty() {
        fields.push(field("payload_types", Value::Text(tipos.join(" ")), base + cab as u64, 1, None));
    }
}

/// Nó de uma unidade NAL. `inicio`: onde começa o prefixo (tamanho ou código
/// de início); `corpo_ini..fim`: a unidade em si.
fn no(data: &[u8], inicio: u64, corpo_ini: u64, fim: u64, codec: Codec, ctx: &mut Contexto) -> Node {
    let corpo = &data[corpo_ini as usize..fim as usize];
    no_de(corpo, corpo, inicio, corpo_ini, fim, codec, ctx)
}

/// Nó de uma unidade cujo corpo pode estar repartido no arquivo (MPEG-TS).
/// `cabeca`: o início do corpo, já reunido; `contiguo`: os bytes do corpo
/// presentes a partir de `corpo_ini` até `fim`, dos quais saem os campos
/// (que precisam de offset real).
pub(crate) fn no_de(cabeca: &[u8], contiguo: &[u8], inicio: u64, corpo_ini: u64, fim: u64, codec: Codec, ctx: &mut Contexto) -> Node {
    ctx.observar(codec, cabeca);
    let f = cabeca.first().filter(|b| e_fatia(codec, **b)).map(|_| fatia(codec, cabeca, ctx));
    let nome = nome(codec, cabeca, f.as_ref());
    let cab = if codec == Codec::H264 { 1 } else { 2 };
    let mut fields = Vec::new();
    match nome.as_str() {
        "SPS" if codec == Codec::H264 && contiguo.len() >= 4 => {
            fields.push(field("profile_idc", Value::UInt(contiguo[1] as u64), corpo_ini + 1, 1, None));
            fields.push(field("level_idc", Value::UInt(contiguo[3] as u64), corpo_ini + 3, 1, None));
        }
        "SEI" | "SEI_sufixo" => sei(contiguo, corpo_ini, cab, &mut fields),
        _ => {}
    }
    if let Some(v) = f.and_then(|f| f.continuacao).filter(|_| contiguo.len() > cab) {
        let nome = if codec == Codec::H264 { "first_mb_in_slice" } else { "first_slice_segment_in_pic_flag" };
        fields.push(field(nome, Value::UInt(v), corpo_ini + cab as u64, 1, Some("fatia seguinte do mesmo quadro".into())));
    }
    let size = fim - inicio;
    Node { id: 0, name: nome, path: String::new(), offset: inicio, size, header_size: (corpo_ini - inicio + cab as u64).min(size), fields, children: Vec::new() }
}

/// Unidades precedidas do próprio tamanho em `len_size` bytes (MP4, Matroska).
/// Para na primeira incoerência e devolve o que leu até ali.
pub fn length_prefixed(data: &[u8], start: u64, end: u64, len_size: u64, codec: Codec) -> Vec<Node> {
    length_prefixed_com(data, start, end, len_size, codec, &mut Contexto::default())
}

/// Como `length_prefixed`, com o contexto do fluxo (PPS já vistos).
pub fn length_prefixed_com(data: &[u8], start: u64, end: u64, len_size: u64, codec: Codec, ctx: &mut Contexto) -> Vec<Node> {
    let end = end.min(data.len() as u64);
    let mut out = Vec::new();
    let mut pos = start;
    while pos.saturating_add(len_size) < end && out.len() < MAX_POR_AMOSTRA {
        let n = data[pos as usize..(pos + len_size) as usize].iter().fold(0u64, |a, b| (a << 8) | *b as u64);
        let corpo = pos + len_size;
        if n == 0 || n > end - corpo {
            break;
        }
        out.push(no(data, pos, corpo, corpo + n, codec, ctx));
        pos = corpo + n;
    }
    out
}

/// Unidades separadas por códigos de início `00 00 01` (ou `00 00 00 01`),
/// até o limite por amostra.
pub fn annex_b(data: &[u8], start: u64, end: u64, codec: Codec) -> Vec<Node> {
    annex_b_com(data, start, end, codec, MAX_POR_AMOSTRA, &mut Contexto::default())
}

/// Como `annex_b`, com o número máximo de unidades dado (fluxos inteiros).
pub fn annex_b_ate(data: &[u8], start: u64, end: u64, codec: Codec, max: usize) -> Vec<Node> {
    annex_b_com(data, start, end, codec, max, &mut Contexto::default())
}

/// Como `annex_b_ate`, com o contexto do fluxo (PPS já vistos).
pub fn annex_b_com(data: &[u8], start: u64, end: u64, codec: Codec, max: usize, ctx: &mut Contexto) -> Vec<Node> {
    let end = end.min(data.len() as u64) as usize;
    let d = &data[..end];
    // Posições logo após cada código de início.
    let mut inicios: Vec<(usize, usize)> = Vec::new(); // (início do código, início do corpo)
    let mut i = start as usize;
    while i + 3 <= end && inicios.len() < max {
        if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            let codigo = if i > start as usize && d[i - 1] == 0 { i - 1 } else { i };
            inicios.push((codigo, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::new();
    for (k, (codigo, corpo)) in inicios.iter().enumerate() {
        let fim = inicios.get(k + 1).map_or(end, |n| n.0);
        if fim > *corpo {
            out.push(no(data, *codigo as u64, *corpo as u64, fim as u64, codec, ctx));
        }
    }
    out
}

/// Identifica o codec pela primeira unidade de parâmetros após um código de
/// início: SPS do H.264 (0x67) ou VPS do H.265 (0x40).
pub fn detectar_annex_b(data: &[u8], start: u64, end: u64) -> Option<Codec> {
    let d = data.get(start as usize..(end as usize).min(data.len()))?;
    d.windows(4).take(4096).find_map(|w| match w {
        [0, 0, 1, b] if b & 0x9F == 0x07 => Some(Codec::H264),
        [0, 0, 1, 0x40] => Some(Codec::H265),
        _ => None,
    })
}

/// Nome que o nó de uma unidade com este corpo receberia (ex.: `slice_P`),
/// registrando no contexto o PPS, se for um.
pub fn nome_da_unidade(codec: Codec, corpo: &[u8], ctx: &mut Contexto) -> String {
    ctx.observar(codec, corpo);
    let f = corpo.first().filter(|b| e_fatia(codec, **b)).map(|_| fatia(codec, corpo, ctx));
    nome(codec, corpo, f.as_ref())
}

/// Configuração do decodificador (`avcC` ou `hvcC`): bytes do prefixo de
/// tamanho das unidades e os conjuntos de parâmetros, na ordem do arquivo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Configuracao<'a> {
    pub tamanho_prefixo: u8,
    pub unidades: Vec<&'a [u8]>,
}

/// Lê o conteúdo de `avcC`/`hvcC` (sem o cabeçalho da caixa). `None` se não
/// chega ao campo do tamanho do prefixo; listas truncadas valem até onde há bytes.
pub fn configuracao(codec: Codec, cfg: &[u8]) -> Option<Configuracao<'_>> {
    let (pos, mut i) = if codec == Codec::H264 { (4, 5) } else { (21, 22) };
    let tamanho_prefixo = (cfg.get(pos)? & 3) + 1;
    let mut unidades = Vec::new();
    let unidade = |i: &mut usize| -> Option<&[u8]> {
        let n = cfg.get(*i..*i + 2).map(|b| (b[0] as usize) << 8 | b[1] as usize)?;
        let u = cfg.get(*i + 2..*i + 2 + n)?;
        *i += 2 + n;
        Some(u)
    };
    // Grupos de unidades: H.264 tem SPS (contagem em 5 bits) e PPS; H.265, uma lista de arranjos.
    let grupos = if codec == Codec::H264 { 2 } else { cfg.get(i).map_or(0, |n| *n as usize) };
    if codec == Codec::H265 {
        i += 1;
    }
    'grupos: for g in 0..grupos {
        let n = match codec {
            Codec::H264 => {
                let Some(b) = cfg.get(i) else { break };
                i += 1;
                if g == 0 { (b & 0x1F) as usize } else { *b as usize }
            }
            Codec::H265 => {
                let Some(b) = cfg.get(i + 1..i + 3) else { break };
                i += 3;
                (b[0] as usize) << 8 | b[1] as usize
            }
        };
        for _ in 0..n {
            match unidade(&mut i) {
                Some(u) if !u.is_empty() => unidades.push(u),
                Some(_) => {}
                None => break 'grupos,
            }
        }
    }
    Some(Configuracao { tamanho_prefixo, unidades })
}

/// Cabeçalho de unidade NAL plausível: bit proibido zerado e tipo definido
/// pela norma (no H.264, com `nal_ref_idc` coerente com o tipo; no H.265,
/// camada 0 e `temporal_id_plus1` não nulo).
pub fn cabecalho_plausivel(codec: Codec, corpo: &[u8]) -> bool {
    let Some(&b0) = corpo.first() else { return false };
    if b0 & 0x80 != 0 {
        return false;
    }
    match codec {
        Codec::H264 => {
            let (r, t) = (b0 >> 5, b0 & 0x1F);
            match t {
                5 | 7 | 8 => r != 0,
                6 | 9..=12 => r == 0,
                1..=4 | 13..=15 | 19..=21 => true,
                _ => false,
            }
        }
        Codec::H265 => corpo.get(1).is_some_and(|b1| b0 & 1 == 0 && b1 >> 3 == 0 && b1 & 7 != 0 && matches!((b0 >> 1) & 0x3F, 0..=9 | 16..=21 | 32..=40)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn com_tamanho(nals: &[&[u8]]) -> Vec<u8> {
        nals.iter().flat_map(|n| [&(n.len() as u32).to_be_bytes()[..], n].concat()).collect()
    }

    #[test]
    fn h264_com_prefixo_de_tamanho() {
        let sei_x264 = [&[0x06, 0x05, 16 + 12][..], &[0xAA; 16], b"x264 - core ", &[0x80]].concat();
        // Fatias: first_mb=0 ("1"), slice_type ue: 7 = I ("0001000"), 5 = P ("00110"), 6 = B ("00111").
        let dados = com_tamanho(&[&[0x09, 0xF0], &[0x67, 100, 0, 40, 0xAC], &[0x68, 0xEE], &sei_x264, &[0x65, 0b1000_1000, 0], &[0x41, 0b1001_1000], &[0x01, 0b1001_1100]]);
        let n = length_prefixed(&dados, 0, dados.len() as u64, 4, Codec::H264);
        assert_eq!(n.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["AUD", "SPS", "PPS", "SEI", "IDR", "slice_P", "slice_B"]);
        assert_eq!(n[1].field("profile_idc").unwrap().value, Value::UInt(100));
        assert_eq!(n[1].field("level_idc").unwrap().value, Value::UInt(40));
        assert_eq!(n[3].field("user_data").unwrap().value, Value::Text("x264 - core".into()));
        assert_eq!(n[3].field("payload_types").unwrap().value, Value::Text("5".into()));
        assert_eq!((n[0].offset, n[0].size, n[0].header_size), (0, 6, 5));
        assert_eq!(n[6].offset + n[6].size, dados.len() as u64);
        // Tamanho incoerente: lê até onde dá, sem pânico.
        let mut ruim = dados.clone();
        ruim[6] = 0xFF;
        assert_eq!(length_prefixed(&ruim, 0, ruim.len() as u64, 4, Codec::H264).len(), 1);
        assert!(length_prefixed(&dados, 0, 3, 4, Codec::H264).is_empty());
    }

    #[test]
    fn annex_b_e_deteccao() {
        let h264 = [&[0, 0, 0, 1, 0x67, 66, 0, 30][..], &[0, 0, 1, 0x68, 1], &[0, 0, 0, 1, 0x65, 0x88, 0x80, 7, 7]].concat();
        let n = annex_b(&h264, 0, h264.len() as u64, Codec::H264);
        assert_eq!(n.iter().map(|x| (x.name.as_str(), x.offset, x.size)).collect::<Vec<_>>(), [("SPS", 0, 8), ("PPS", 8, 5), ("IDR", 13, 9)]);
        assert_eq!(detectar_annex_b(&h264, 0, h264.len() as u64), Some(Codec::H264));
        let h265 = [&[0, 0, 0, 1, 0x40, 1, 9][..], &[0, 0, 1, 0x42, 1, 9], &[0, 0, 1, 0x44, 1], &[0, 0, 1, 0x26, 1, 0xAF], &[0, 0, 1, 0x02, 1, 0xD0]].concat();
        assert_eq!(detectar_annex_b(&h265, 0, h265.len() as u64), Some(Codec::H265));
        let n = annex_b(&h265, 0, h265.len() as u64, Codec::H265);
        assert_eq!(n.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["VPS", "SPS", "PPS", "IDR", "slice"]);
        assert_eq!(detectar_annex_b(&[1, 2, 3, 4, 5], 0, 5), None);
        assert!(annex_b(&[9; 40], 0, 40, Codec::H264).is_empty());
        for n in 0..h264.len() {
            let _ = annex_b(&h264, 0, n as u64, Codec::H264);
            let _ = length_prefixed(&h264, 0, n as u64, 2, Codec::H265);
        }
    }

    /// Escritor de bits para montar cabeçalhos.
    #[derive(Default)]
    struct Bits(Vec<bool>);

    impl Bits {
        fn u(mut self, n: usize, v: u64) -> Self {
            self.0.extend((0..n).rev().map(|i| (v >> i) & 1 == 1));
            self
        }
        fn ue(self, v: u64) -> Self {
            let n = 64 - (v + 1).leading_zeros() as usize;
            self.u(n - 1, 0).u(n, v + 1)
        }
        /// Unidade com o cabeçalho dado, bit de parada e prevenção de emulação.
        fn nal(mut self, cab: &[u8]) -> Vec<u8> {
            self.0.push(true);
            while self.0.len() % 8 != 0 {
                self.0.push(false);
            }
            let mut out = cab.to_vec();
            let mut zeros = 0;
            for b in self.0.chunks(8).map(|c| c.iter().fold(0u8, |a, b| (a << 1) | *b as u8)) {
                if zeros >= 2 && b <= 3 {
                    out.push(3);
                    zeros = 0;
                }
                out.push(b);
                zeros = if b == 0 { zeros + 1 } else { 0 };
            }
            out
        }
    }

    /// PPS 3 do H.265 com 2 bits extras no cabeçalho da fatia.
    fn pps_hevc() -> Vec<u8> {
        Bits::default().ue(3).ue(0).u(1, 1).u(1, 0).u(3, 2).u(16, 0).nal(&[34 << 1, 1])
    }

    /// Fatia H.265 do tipo de unidade e `slice_type` dados; `cauda` zeros depois do cabeçalho.
    fn fatia_hevc(tipo_nal: u8, primeira: bool, pps: u64, tipo: u64, cauda: usize) -> Vec<u8> {
        let mut b = Bits::default().u(1, primeira as u64);
        if (16..=23).contains(&tipo_nal) {
            b = b.u(1, 0);
        }
        b.ue(pps).u(2, 0b01).ue(tipo).u(cauda, 0).nal(&[tipo_nal << 1, 1])
    }

    fn nomes(n: &[Node]) -> Vec<&str> {
        n.iter().map(|x| x.name.as_str()).collect()
    }

    #[test]
    fn h265_tipo_de_fatia() {
        let fatias = [fatia_hevc(19, true, 3, 2, 0), fatia_hevc(1, true, 3, 2, 0), fatia_hevc(1, true, 3, 1, 0), fatia_hevc(0, true, 3, 0, 0), fatia_hevc(1, false, 3, 1, 0), fatia_hevc(1, true, 3, 1, 40), fatia_hevc(21, true, 3, 2, 0), fatia_hevc(1, true, 7, 1, 0)];
        // Bytes de prevenção de emulação na fatia com cauda de zeros.
        assert!(fatias[5].windows(3).any(|w| w == [0, 0, 3]));
        let mut todas: Vec<&[u8]> = vec![&[0x40, 1, 0xC0]];
        let pps = pps_hevc();
        todas.push(&pps);
        todas.extend(fatias.iter().map(|f| f.as_slice()));
        let dados = com_tamanho(&todas);
        let n = length_prefixed(&dados, 0, dados.len() as u64, 4, Codec::H265);
        assert_eq!(nomes(&n), ["VPS", "PPS", "IDR", "slice_I", "slice_P", "slice_B", "slice", "slice_P", "CRA", "slice"]);
        // Segmento seguinte do quadro: marcado, sem tipo.
        assert_eq!(n[6].field("first_slice_segment_in_pic_flag").unwrap().value, Value::UInt(0));
        assert!(n[3].field("first_slice_segment_in_pic_flag").is_none());
        // Sem PPS visto, o tipo não é informado.
        let sem_pps = com_tamanho(&fatias.iter().map(|f| f.as_slice()).collect::<Vec<_>>());
        let n = length_prefixed(&sem_pps, 0, sem_pps.len() as u64, 4, Codec::H265);
        assert_eq!(nomes(&n), ["IDR", "slice", "slice", "slice", "slice", "slice", "CRA", "slice"]);
        // Com o PPS vindo da configuração (hvcC), como no MP4.
        let mut hvcc = vec![0u8; 21];
        hvcc.extend([0xFF, 1, 0x80 | 34, 0, 1, 0, pps.len() as u8]);
        hvcc.extend(&pps);
        let conf = configuracao(Codec::H265, &hvcc).unwrap();
        assert_eq!((conf.tamanho_prefixo, conf.unidades.len()), (4, 1));
        let mut ctx = Contexto::da_configuracao(Codec::H265, &hvcc);
        let n = length_prefixed_com(&sem_pps, 0, sem_pps.len() as u64, 4, Codec::H265, &mut ctx);
        assert_eq!(nomes(&n)[..5], ["IDR", "slice_I", "slice_P", "slice_B", "slice"]);
        // Configuração malformada não derruba.
        for k in 0..hvcc.len() {
            let _ = Contexto::da_configuracao(Codec::H265, &hvcc[..k]);
            let _ = configuracao(Codec::H264, &hvcc[..k]);
        }
    }

    #[test]
    fn h264_fatia_com_prevencao_de_emulacao() {
        // first_mb_in_slice com 22 zeros à esquerda: o codificador insere 03.
        let f = Bits::default().ue((1 << 22) - 1).ue(5).nal(&[0x41]);
        assert_eq!(&f[1..4], [0, 0, 3]);
        let dados = com_tamanho(&[&f]);
        let n = length_prefixed(&dados, 0, dados.len() as u64, 4, Codec::H264);
        assert_eq!(n[0].name, "slice_P");
        assert_eq!(n[0].field("first_mb_in_slice").unwrap().value, Value::UInt((1 << 22) - 1));
    }

    #[test]
    fn plausibilidade_e_avcc() {
        assert!(cabecalho_plausivel(Codec::H264, &[0x65]));
        assert!(!cabecalho_plausivel(Codec::H264, &[0x05])); // IDR com nal_ref_idc 0
        assert!(!cabecalho_plausivel(Codec::H264, &[0xE5]));
        assert!(!cabecalho_plausivel(Codec::H264, &[0x18]));
        assert!(cabecalho_plausivel(Codec::H265, &[0x26, 1]));
        assert!(!cabecalho_plausivel(Codec::H265, &[0x26, 0]));
        assert!(!cabecalho_plausivel(Codec::H265, &[0x60, 1])); // tipo 48
        let avcc = [1, 100, 0, 40, 0xFF, 0xE1, 0, 2, 0x67, 100, 1, 0, 1, 0x68];
        let c = configuracao(Codec::H264, &avcc).unwrap();
        assert_eq!((c.tamanho_prefixo, c.unidades), (4, vec![&[0x67, 100][..], &[0x68][..]]));
        // Lista truncada: vale o que há.
        assert_eq!(configuracao(Codec::H264, &avcc[..12]).unwrap().unidades.len(), 1);
        assert!(configuracao(Codec::H264, &avcc[..4]).is_none());
    }
}
