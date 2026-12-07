//! Unidades NAL de H.264 (AVC) e H.265 (HEVC).
//!
//! Serve aos contêineres que guardam o vídeo com prefixo de tamanho (MP4,
//! MOV, Matroska) e aos que usam códigos de início `00 00 01` (DAV, fluxos
//! elementares). Cada unidade vira um nó cujo nome diz o que ela é (`SPS`,
//! `PPS`, `SEI`, `IDR`, `slice_P`…). Para manter a árvore leve, só recebem
//! campos as unidades que trazem informação de identificação: SPS (perfil e
//! nível) e SEI (texto deixado pelo codificador).

use crate::model::{Field, Node, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    H264,
    H265,
}

/// Máximo de unidades por amostra; acima disso o conteúdo não é H.264/H.265 válido.
const MAX_POR_AMOSTRA: usize = 256;

fn field(name: &str, value: Value, offset: u64, size: u64, note: Option<String>) -> Field {
    Field { name: name.into(), value, offset, size, note }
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

fn nome(codec: Codec, corpo: &[u8]) -> String {
    let Some(&b0) = corpo.first() else { return "NAL".into() };
    match codec {
        Codec::H264 => match b0 & 0x1F {
            1 | 5 => {
                // Tipo da fatia: segundo Exp-Golomb do cabeçalho (o primeiro é first_mb_in_slice).
                let mut bit = 8;
                let tipo = ue(corpo, &mut bit).and_then(|_| ue(corpo, &mut bit));
                let letra = match tipo.map(|t| t % 5) {
                    Some(0) => "P",
                    Some(1) => "B",
                    Some(2) => "I",
                    Some(3) => "SP",
                    Some(4) => "SI",
                    _ => "?",
                };
                if b0 & 0x1F == 5 {
                    "IDR".into()
                } else {
                    format!("slice_{letra}")
                }
            }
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
            0..=9 => "slice".into(),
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
fn no(data: &[u8], inicio: u64, corpo_ini: u64, fim: u64, codec: Codec) -> Node {
    let corpo = &data[corpo_ini as usize..fim as usize];
    let nome = nome(codec, corpo);
    let cab = if codec == Codec::H264 { 1 } else { 2 };
    let mut fields = Vec::new();
    match nome.as_str() {
        "SPS" if codec == Codec::H264 && corpo.len() >= 4 => {
            fields.push(field("profile_idc", Value::UInt(corpo[1] as u64), corpo_ini + 1, 1, None));
            fields.push(field("level_idc", Value::UInt(corpo[3] as u64), corpo_ini + 3, 1, None));
        }
        "SEI" | "SEI_sufixo" => sei(corpo, corpo_ini, cab, &mut fields),
        _ => {}
    }
    Node { id: 0, name: nome, path: String::new(), offset: inicio, size: fim - inicio, header_size: corpo_ini - inicio + cab as u64, fields, children: Vec::new() }
}

/// Unidades precedidas do próprio tamanho em `len_size` bytes (MP4, Matroska).
/// Para na primeira incoerência e devolve o que leu até ali.
pub fn length_prefixed(data: &[u8], start: u64, end: u64, len_size: u64, codec: Codec) -> Vec<Node> {
    let end = end.min(data.len() as u64);
    let mut out = Vec::new();
    let mut pos = start;
    while pos + len_size < end && out.len() < MAX_POR_AMOSTRA {
        let n = data[pos as usize..(pos + len_size) as usize].iter().fold(0u64, |a, b| (a << 8) | *b as u64);
        let corpo = pos + len_size;
        if n == 0 || n > end - corpo {
            break;
        }
        out.push(no(data, pos, corpo, corpo + n, codec));
        pos = corpo + n;
    }
    out
}

/// Unidades separadas por códigos de início `00 00 01` (ou `00 00 00 01`),
/// até o limite por amostra.
pub fn annex_b(data: &[u8], start: u64, end: u64, codec: Codec) -> Vec<Node> {
    annex_b_ate(data, start, end, codec, MAX_POR_AMOSTRA)
}

/// Como `annex_b`, com o número máximo de unidades dado (fluxos inteiros).
pub fn annex_b_ate(data: &[u8], start: u64, end: u64, codec: Codec, max: usize) -> Vec<Node> {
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
            out.push(no(data, *codigo as u64, *corpo as u64, fim as u64, codec));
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
}
