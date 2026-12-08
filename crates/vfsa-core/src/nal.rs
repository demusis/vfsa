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
//! O tipo da fatia do H.265 depende do PPS a que ela se refere (e, nos
//! segmentos que não são o primeiro do quadro, do tamanho da imagem no SPS);
//! por isso as funções `*_com` recebem um `Contexto` que guarda os SPS e PPS
//! vistos no fluxo (e os da configuração `hvcC`). Sem eles, o tipo não é
//! informado. Segmentos dependentes herdam o tipo do segmento anterior.
//!
//! No SEI, além do texto do codificador, lê-se a data de gravação das câmeras
//! AVCHD (`user_data_unregistered` MDPM).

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

/// O que um PPS do H.265 diz sobre o cabeçalho das fatias que o usam.
#[derive(Debug, Clone, Copy)]
struct Pps {
    /// `num_extra_slice_header_bits`, que antecedem `slice_type`.
    extras: u8,
    /// `dependent_slice_segments_enabled_flag`.
    dependentes: bool,
    sps: u64,
}

/// Estado de um fluxo de vídeo que atravessa as unidades NAL.
#[derive(Debug, Clone, Default)]
pub struct Contexto {
    pps: HashMap<u64, Pps>,
    /// SPS do H.265 -> bits de `slice_segment_address` (Ceil(Log2(PicSizeInCtbsY))).
    sps: HashMap<u64, u8>,
    /// Tipo da última fatia independente do H.265, herdado pelas dependentes.
    ultima: Option<&'static str>,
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

    /// Registra um SPS ou PPS do H.265 (as demais unidades são ignoradas).
    fn observar(&mut self, codec: Codec, corpo: &[u8]) {
        if codec != Codec::H265 || corpo.len() < 3 {
            return;
        }
        match (corpo[0] >> 1) & 0x3F {
            33 => {
                if let Some((id, n)) = sps_hevc(corpo) {
                    self.sps.insert(id, n);
                }
            }
            34 => {
                let (r, n) = rbsp::<RBSP>(&corpo[2..]);
                let r = &r[..n];
                let mut bit = 0;
                let lido = (|| {
                    let id = ue(r, &mut bit)?;
                    let sps = ue(r, &mut bit)?;
                    let dependentes = bits(r, &mut bit, 1)? == 1;
                    bits(r, &mut bit, 1)?; // output_flag_present_flag
                    Some((id, Pps { extras: bits(r, &mut bit, 3)? as u8, dependentes, sps }))
                })();
                if let Some((id, p)) = lido.filter(|(id, p)| *id < 64 && p.sps < 16) {
                    self.pps.insert(id, p);
                }
            }
            _ => {}
        }
    }
}

/// SPS do H.265: `sps_seq_parameter_set_id` e o número de bits de
/// `slice_segment_address`, que depende do tamanho da imagem em CTBs.
fn sps_hevc(corpo: &[u8]) -> Option<(u64, u8)> {
    let (r, n) = rbsp::<SPS>(corpo.get(2..)?);
    let r = &r[..n];
    let mut bit = 4; // sps_video_parameter_set_id
    let sub = bits(r, &mut bit, 3)? as usize; // sps_max_sub_layers_minus1
    bit += 1 + 96; // sps_temporal_id_nesting_flag e o general_profile_tier_level
    let mut presentes = Vec::with_capacity(sub);
    for _ in 0..sub {
        presentes.push((bits(r, &mut bit, 1)? == 1, bits(r, &mut bit, 1)? == 1));
    }
    if sub > 0 {
        bit += 2 * (8 - sub);
    }
    for (perfil, nivel) in presentes {
        bit += if perfil { 88 } else { 0 } + if nivel { 8 } else { 0 };
    }
    let id = ue(r, &mut bit)?;
    if ue(r, &mut bit)? == 3 {
        bit += 1; // separate_colour_plane_flag
    }
    let (largura, altura) = (ue(r, &mut bit)?, ue(r, &mut bit)?);
    if bits(r, &mut bit, 1)? == 1 {
        for _ in 0..4 {
            ue(r, &mut bit)?; // conformance_window
        }
    }
    for _ in 0..3 {
        ue(r, &mut bit)?; // profundidades de bits e log2_max_pic_order_cnt_lsb_minus4
    }
    let ordem = bits(r, &mut bit, 1)? == 1;
    for _ in 0..if ordem { sub + 1 } else { 1 } {
        for _ in 0..3 {
            ue(r, &mut bit)?;
        }
    }
    let ctb = 3 + ue(r, &mut bit)? + ue(r, &mut bit)?;
    if id > 15 || !(4..=6).contains(&ctb) || largura == 0 || altura == 0 || largura > 1 << 16 || altura > 1 << 16 {
        return None;
    }
    let lado = 1u64 << ctb;
    let ctbs = largura.div_ceil(lado) * altura.div_ceil(lado);
    // Ceil(Log2(ctbs)).
    Some((id, (64 - (ctbs - 1).leading_zeros()) as u8))
}

/// Bytes do RBSP lidos para o SPS do H.265.
const SPS: usize = 128;

/// Até `N` bytes do início de `b`, sem os bytes de prevenção de emulação
/// (o `03` de cada sequência `00 00 03`).
fn rbsp<const N: usize>(b: &[u8]) -> ([u8; N], usize) {
    let (mut out, mut n, mut zeros) = ([0u8; N], 0usize, 0u8);
    for &x in b {
        if n == N {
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

fn fatia(codec: Codec, corpo: &[u8], ctx: &mut Contexto) -> Fatia {
    let cab = if codec == Codec::H264 { 1 } else { 2 };
    let (r, n) = rbsp::<RBSP>(corpo.get(cab..).unwrap_or(&[]));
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
            let letra = (|| {
                if (16..=23).contains(&tipo) {
                    bits(r, &mut bit, 1)?; // no_output_of_prior_pics_flag
                }
                let pps = *ctx.pps.get(&ue(r, &mut bit)?)?;
                if primeira == 0 {
                    // Segmento seguinte do quadro: o segmento dependente herda o
                    // tipo do anterior; o tamanho do endereço vem do SPS.
                    let dependente = pps.dependentes && bits(r, &mut bit, 1)? == 1;
                    let n = *ctx.sps.get(&pps.sps)?;
                    bits(r, &mut bit, n as usize)?; // slice_segment_address
                    if dependente {
                        return ctx.ultima;
                    }
                }
                bits(r, &mut bit, pps.extras as usize)?;
                let l = match ue(r, &mut bit)? {
                    0 => "B",
                    1 => "P",
                    2 => "I",
                    _ => return None,
                };
                ctx.ultima = Some(l);
                Some(l)
            })();
            if letra.is_none() {
                ctx.ultima = None;
            }
            Fatia { letra, continuacao: (primeira == 0).then_some(0) }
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

/// Bytes de SEI lidos (sem prevenção de emulação).
const MAX_SEI: usize = 64 * 1024;
/// `user_data_unregistered` das câmeras AVCHD (Sony, Panasonic, Canon): UUID e assinatura.
const UUID_MDPM: [u8; 20] = *b"\x17\xee\x8c\x60\xf8\x4d\x11\xd9\x8c\xd6\x08\x00\x20\x0c\x9a\x66MDPM";

/// Offset no arquivo do byte `k` do corpo, que pode estar repartido em
/// trechos `(offset, bytes)` (MPEG-TS); além dos trechos, segue o último.
fn posicao(trechos: &[(u64, usize)], mut k: usize) -> u64 {
    for (i, &(off, n)) in trechos.iter().enumerate() {
        if k < n || i + 1 == trechos.len() {
            return off + k as u64;
        }
        k -= n;
    }
    k as u64
}

/// Byte BCD (dois dígitos decimais).
fn bcd(b: u8) -> Option<u32> {
    (b >> 4 < 10 && b & 0x0F < 10).then(|| (b >> 4) as u32 * 10 + (b & 0x0F) as u32)
}

/// Data e hora de gravação do MDPM (tabela MDPM do ExifTool): a etiqueta 0x18
/// traz fuso, ano (2 bytes) e mês; a 0x19, seguinte, dia, hora, minuto e
/// segundo, tudo em BCD. Fuso: 0x20 sinal negativo, bits 1–4 horas, 0x01
/// meia hora, 0x40 horário de verão. Devolve (posição de 0x18 em `p`, texto, nota).
fn mdpm(p: &[u8]) -> Option<(usize, String, String)> {
    let n = *p.get(20)? as usize;
    let entradas: Vec<&[u8]> = p.get(21..)?.chunks_exact(5).take(n).collect();
    let k = entradas.windows(2).position(|w| w[0][0] == 0x18 && w[1][0] == 0x19)?;
    let b: Vec<u8> = [&entradas[k][1..], &entradas[k + 1][1..]].concat();
    let pos = 21 + 5 * k;
    let lido = (|| {
        let (a, mo, d, h, mi, s) = (bcd(b[1])? * 100 + bcd(b[2])?, bcd(b[3])?, bcd(b[4])?, bcd(b[5])?, bcd(b[6])?, bcd(b[7])?);
        Some(format!("{a:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}"))
    })();
    let Some(mut texto) = lido else {
        let hex: Vec<String> = b.iter().map(|x| format!("{x:02x}")).collect();
        return Some((pos, format!("BCD inválido: {}", hex.join(" ")), "data e hora de gravação (AVCHD/MDPM) ilegível".into()));
    };
    let tz = b[0];
    let horas = (tz >> 1) & 0x0F;
    let mut nota = "data e hora de gravação (AVCHD/MDPM), relógio da câmera".to_string();
    if horas <= 14 {
        let fuso = format!("{}{horas:02}:{}", if tz & 0x20 != 0 { '-' } else { '+' }, if tz & 1 != 0 { "30" } else { "00" });
        texto.push_str(&fuso);
        nota.push_str(&format!("; fuso declarado UTC{fuso}"));
    }
    if tz & 0x40 != 0 {
        nota.push_str("; indicador de horário de verão ligado");
    }
    Some((pos, texto, nota))
}

/// Mensagens de um SEI: tipos presentes e, se houver, o texto de
/// `user_data_unregistered` (onde x264, x265 e outros gravam nome e opções)
/// ou a data de gravação das câmeras AVCHD (`mdpm_datetime`).
fn sei(corpo: &[u8], trechos: &[(u64, usize)], cab: usize, fields: &mut Vec<Field>) {
    // RBSP com a posição de cada byte no corpo.
    let (mut r, mut idx, mut zeros) = (Vec::new(), Vec::new(), 0u8);
    for (k, &x) in corpo.iter().enumerate().skip(cab).take(MAX_SEI) {
        if zeros >= 2 && x == 3 {
            zeros = 0;
            continue;
        }
        zeros = if x == 0 { zeros.saturating_add(1) } else { 0 };
        r.push(x);
        idx.push(k);
    }
    // Offset e tamanho do trecho r[a..b] no arquivo.
    let onde = |a: usize, b: usize| {
        let ini = posicao(trechos, idx[a]);
        (ini, posicao(trechos, idx[b - 1]) + 1 - ini)
    };
    let mut i = 0;
    let mut tipos = Vec::new();
    while i + 2 <= r.len() && r[i] != 0x80 && tipos.len() < 32 {
        let (mut tipo, mut tam) = (0usize, 0usize);
        while r.get(i) == Some(&0xFF) {
            tipo += 255;
            i += 1;
        }
        tipo += *r.get(i).unwrap_or(&0) as usize;
        i += 1;
        while r.get(i) == Some(&0xFF) {
            tam += 255;
            i += 1;
        }
        tam += *r.get(i).unwrap_or(&0) as usize;
        i += 1;
        let Some(p) = r.get(i..i + tam) else { break };
        tipos.push(tipo.to_string());
        if tipo == 5 && p.len() > 20 && p[..20] == UUID_MDPM {
            if let Some((k, texto, nota)) = mdpm(p) {
                let (off, n) = onde(i + k, i + k + 10);
                fields.push(field("mdpm_datetime", Value::Text(texto), off, n, Some(nota)));
            }
        } else if tipo == 5 && p.len() > 16 {
            let t = &p[16..];
            let imprimiveis = t.iter().filter(|c| (0x20..0x7F).contains(*c)).count();
            if imprimiveis * 10 >= t.len() * 9 {
                let texto: String = t.iter().filter(|c| (0x20..0x7F).contains(*c)).take(4096).map(|c| *c as char).collect();
                let (off, n) = onde(i + 16, i + tam);
                fields.push(field("user_data", Value::Text(texto.trim().to_string()), off, n, None));
            }
        }
        i += tam;
    }
    if !tipos.is_empty() {
        fields.push(field("payload_types", Value::Text(tipos.join(" ")), posicao(trechos, cab), 1, None));
    }
}

/// Nó de uma unidade NAL. `inicio`: onde começa o prefixo (tamanho ou código
/// de início); `corpo_ini..fim`: a unidade em si.
fn no(data: &[u8], inicio: u64, corpo_ini: u64, fim: u64, codec: Codec, ctx: &mut Contexto) -> Node {
    let corpo = &data[corpo_ini as usize..fim as usize];
    no_de(corpo, &[(corpo_ini, corpo.len())], inicio, corpo_ini, fim, codec, ctx)
}

/// Nó de uma unidade cujo corpo pode estar repartido no arquivo (MPEG-TS).
/// `cabeca`: o início do corpo, já reunido; `trechos`: onde estão no arquivo
/// os bytes de `cabeca`, como `(offset, bytes)` em ordem (para os offsets
/// reais dos campos); `corpo_ini..fim`: o trecho do nó.
pub(crate) fn no_de(cabeca: &[u8], trechos: &[(u64, usize)], inicio: u64, corpo_ini: u64, fim: u64, codec: Codec, ctx: &mut Contexto) -> Node {
    ctx.observar(codec, cabeca);
    let f = cabeca.first().filter(|b| e_fatia(codec, **b)).map(|_| fatia(codec, cabeca, ctx));
    let nome = nome(codec, cabeca, f.as_ref());
    let cab = if codec == Codec::H264 { 1 } else { 2 };
    let mut fields = Vec::new();
    match nome.as_str() {
        "SPS" if codec == Codec::H264 && cabeca.len() >= 4 => {
            fields.push(field("profile_idc", Value::UInt(cabeca[1] as u64), posicao(trechos, 1), 1, None));
            fields.push(field("level_idc", Value::UInt(cabeca[3] as u64), posicao(trechos, 3), 1, None));
        }
        "SEI" | "SEI_sufixo" => sei(cabeca, trechos, cab, &mut fields),
        _ => {}
    }
    if let Some(v) = f.and_then(|f| f.continuacao).filter(|_| cabeca.len() > cab) {
        let nome = if codec == Codec::H264 { "first_mb_in_slice" } else { "first_slice_segment_in_pic_flag" };
        fields.push(field(nome, Value::UInt(v), posicao(trechos, cab), 1, Some("fatia seguinte do mesmo quadro".into())));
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

    /// SPS 0 do H.265, 1920x1080 em CTBs de 64 (30x17 = 510 CTBs: endereço de 9 bits),
    /// com `sub` subcamadas a mais (com perfil e nível).
    fn sps_hevc_teste(sub: u64) -> Vec<u8> {
        let mut b = Bits::default().u(4, 0).u(3, sub).u(1, 1).u(32, 0).u(32, 0).u(32, 0);
        for _ in 0..sub {
            b = b.u(2, 0b11);
        }
        if sub > 0 {
            b = b.u(2 * (8 - sub as usize), 0);
        }
        for _ in 0..sub {
            b = b.u(32, 0).u(32, 0).u(24, 0).u(8, 0);
        }
        b = b.ue(0).ue(1).ue(1920).ue(1080).u(1, 0).ue(0).ue(0).ue(4).u(1, 1);
        for _ in 0..=sub {
            b = b.ue(0).ue(0).ue(0);
        }
        b.ue(0).ue(3).nal(&[33 << 1, 1])
    }

    /// Segmento seguinte de quadro H.265 (PPS 4, com segmentos dependentes e 2 bits extras).
    fn segmento_hevc(dependente: bool, endereco: u64, tipo: u64) -> Vec<u8> {
        let b = Bits::default().u(1, 0).ue(4).u(1, dependente as u64).u(9, endereco);
        let b = if dependente { b } else { b.u(2, 0).ue(tipo) };
        b.u(8, 0xFF).nal(&[1 << 1, 1])
    }

    #[test]
    fn h265_tipo_de_todas_as_fatias() {
        let pps = Bits::default().ue(4).ue(0).u(1, 1).u(1, 0).u(3, 2).u(16, 0).nal(&[34 << 1, 1]);
        for sub in [0, 2] {
            let sps = sps_hevc_teste(sub);
            assert_eq!(sps_hevc(&sps), Some((0, 9)), "sub {sub}");
            // Quadro: primeira fatia I, segmento P, segmento dependente (herda P);
            // depois primeira fatia B e segmento dependente (herda B).
            let unidades = [sps.clone(), pps.clone(), fatia_hevc(1, true, 4, 2, 0), segmento_hevc(false, 255, 1), segmento_hevc(true, 300, 0), fatia_hevc(1, true, 4, 0, 0), segmento_hevc(true, 509, 0)];
            let dados = com_tamanho(&unidades.iter().map(|u| u.as_slice()).collect::<Vec<_>>());
            let n = length_prefixed(&dados, 0, dados.len() as u64, 4, Codec::H265);
            assert_eq!(nomes(&n), ["SPS", "PPS", "slice_I", "slice_P", "slice_P", "slice_B", "slice_B"]);
            assert!(n[3].field("first_slice_segment_in_pic_flag").is_some() && n[2].field("first_slice_segment_in_pic_flag").is_none());
        }
        // Sem o SPS, o segmento seguinte fica sem tipo.
        let dados = com_tamanho(&[&pps, &fatia_hevc(1, true, 4, 2, 0), &segmento_hevc(false, 3, 1)]);
        assert_eq!(nomes(&length_prefixed(&dados, 0, dados.len() as u64, 4, Codec::H265)), ["PPS", "slice_I", "slice"]);
        // Dependente após fatia de tipo ilegível não herda tipo antigo.
        let dados = com_tamanho(&[&sps_hevc_teste(0), &pps, &fatia_hevc(1, true, 4, 1, 0), &fatia_hevc(1, true, 4, 7, 0), &segmento_hevc(true, 3, 0)]);
        assert_eq!(nomes(&length_prefixed(&dados, 0, dados.len() as u64, 4, Codec::H265)), ["SPS", "PPS", "slice_P", "slice", "slice"]);
        // SPS truncado ou absurdo não derruba.
        let sps = sps_hevc_teste(1);
        for k in 0..sps.len() {
            let _ = sps_hevc(&sps[..k]);
        }
    }

    /// SEI com `user_data_unregistered` MDPM: etiquetas (tag, 4 bytes).
    fn sei_mdpm(etiquetas: &[(u8, [u8; 4])]) -> Vec<u8> {
        let mut p = UUID_MDPM.to_vec();
        p.push(etiquetas.len() as u8);
        for (t, v) in etiquetas {
            p.push(*t);
            p.extend(v);
        }
        let mut b = Bits::default().u(8, 5).u(8, p.len() as u64);
        for x in p {
            b = b.u(8, x as u64);
        }
        b.nal(&[0x06])
    }

    #[test]
    fn data_de_gravacao_avchd() {
        // Etiqueta 0x13 com zeros: prevenção de emulação antes da data.
        let sei = sei_mdpm(&[(0x13, [0, 0, 0, 1]), (0x18, [0x2A, 0x20, 0x16, 0x01]), (0x19, [0x09, 0x07, 0x08, 0x32]), (0x70, [1, 2, 3, 4])]);
        assert!(sei.windows(3).any(|w| w == [0, 0, 3]));
        let dados = com_tamanho(&[&sei]);
        let n = length_prefixed(&dados, 0, dados.len() as u64, 4, Codec::H264);
        let f = n[0].field("mdpm_datetime").unwrap();
        assert_eq!(f.value, Value::Text("2016-01-09 07:08:32-05:00".into()));
        // Offset real da etiqueta 0x18, depois do byte 03 inserido.
        let pos = dados.windows(5).position(|w| w == [0x18, 0x2A, 0x20, 0x16, 0x01]).unwrap() as u64;
        assert_eq!((f.offset, f.size), (pos, 10));
        assert!(f.note.as_deref().unwrap().contains("UTC-05:00"));
        assert_eq!(n[0].field("payload_types").unwrap().value, Value::Text("5".into()));
        // Fuso positivo com meia hora e horário de verão.
        let sei = sei_mdpm(&[(0x18, [0x40 | 0x0B, 0x20, 0x26, 0x12]), (0x19, [0x31, 0x23, 0x59, 0x59])]);
        let n = annex_b(&[&[0, 0, 1][..], &sei].concat(), 0, sei.len() as u64 + 3, Codec::H264);
        let f = n[0].field("mdpm_datetime").unwrap();
        assert_eq!(f.value, Value::Text("2026-12-31 23:59:59+05:30".into()));
        assert!(f.note.as_deref().unwrap().contains("horário de verão"));
        // BCD inválido: valor bruto; 0x19 fora de sequência: ignorado.
        let sei = sei_mdpm(&[(0x18, [0, 0x20, 0x1A, 0x01]), (0x19, [1, 2, 3, 4])]);
        let n = annex_b(&[&[0, 0, 1][..], &sei].concat(), 0, sei.len() as u64 + 3, Codec::H264);
        assert!(n[0].field("mdpm_datetime").unwrap().value.to_string().starts_with("BCD inválido"));
        let sei = sei_mdpm(&[(0x18, [0, 0x20, 0x16, 0x01]), (0x13, [1, 2, 3, 4]), (0x19, [1, 2, 3, 4])]);
        let n = annex_b(&[&[0, 0, 1][..], &sei].concat(), 0, sei.len() as u64 + 3, Codec::H264);
        assert!(n[0].field("mdpm_datetime").is_none());
        for k in 0..sei.len() {
            let _ = annex_b(&[&[0, 0, 1][..], &sei[..k]].concat(), 0, k as u64 + 3, Codec::H264);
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
