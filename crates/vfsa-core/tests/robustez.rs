//! Robustez dos leitores: nenhuma entrada, por mais corrompida que seja, pode
//! causar pânico, laço infinito ou árvore incoerente em `vfsa_core::parse`.
//!
//! Por formato, duas propriedades:
//! - `aleatorio_*`: assinatura do formato seguida de bytes quaisquer;
//! - `mutacao_*`: arquivo-semente válido e mínimo com truncamento, troca de
//!   bytes e campos de tamanho forçados a valores extremos.
//!
//! O número de casos é 256 por propriedade; `PROPTEST_CASES` o altera.

use proptest::prelude::*;
use vfsa_core::{parse, Node, ParsedFile};

// ---------------------------------------------------------------- invariantes

/// Confere a coerência da árvore com o arquivo de `len` bytes.
/// Convenção (`model.rs`): `size` de nó é o que está presente no arquivo, logo
/// `offset + size <= len`; campos idem; filhos ficam dentro do pai.
fn invariantes(f: &ParsedFile, len: usize) -> Result<(), String> {
    let len = len as u64;
    if f.size != len {
        return Err(format!("size {} != tamanho da entrada {len}", f.size));
    }
    let mut nos = 0usize;
    let mut campos = 0usize;
    fn no(n: &Node, pai: Option<&Node>, len: u64, nos: &mut usize, campos: &mut usize) -> Result<(), String> {
        *nos += 1;
        let fim = n.offset.checked_add(n.size).ok_or_else(|| format!("{}: offset+size estoura", n.path))?;
        if fim > len {
            return Err(format!("{}: nó além do arquivo (offset {} + tamanho {} > {len})", n.path, n.offset, n.size));
        }
        if n.header_size > n.size {
            return Err(format!("{}: header_size {} > size {}", n.path, n.header_size, n.size));
        }
        if let Some(p) = pai {
            if n.offset < p.offset || fim > p.offset + p.size {
                return Err(format!("{}: filho fora do pai {} ({}+{} em {}+{})", n.path, p.path, n.offset, n.size, p.offset, p.size));
            }
        }
        for c in &n.fields {
            *campos += 1;
            let fim = c.offset.checked_add(c.size).ok_or_else(|| format!("{}.{}: offset+size estoura", n.path, c.name))?;
            if fim > len {
                return Err(format!("{}.{}: campo além do arquivo (offset {} + tamanho {} > {len})", n.path, c.name, c.offset, c.size));
            }
        }
        for c in &n.children {
            no(c, Some(n), len, nos, campos)?;
        }
        Ok(())
    }
    for r in &f.root {
        no(r, None, len, &mut nos, &mut campos)?;
    }
    for d in &f.diagnostics {
        if d.offset > len {
            return Err(format!("diagnóstico {} com offset {} > {len}", d.code, d.offset));
        }
    }
    // Teto generoso: nada de explosão proporcional a números lidos do arquivo.
    let teto = 2 * len as usize + 64;
    if nos > teto {
        return Err(format!("{nos} nós para {len} bytes (teto {teto})"));
    }
    if campos > 16 * teto {
        return Err(format!("{campos} campos para {len} bytes (teto {})", 16 * teto));
    }
    if f.diagnostics.len() > teto {
        return Err(format!("{} diagnósticos para {len} bytes (teto {teto})", f.diagnostics.len()));
    }
    Ok(())
}

/// Falhas de invariante já conhecidas (cobertas por testes `#[ignore]` abaixo, com
/// a entrada mínima). Ficam toleradas aqui para que o restante da propriedade
/// continue valendo; um caso que tenha uma delas não tem as demais conferidas.
const CONHECIDAS: [&str; 0] = [];

fn analisa_estrito(dados: &[u8]) -> Result<(), TestCaseError> {
    let t = std::time::Instant::now();
    let f = parse(dados);
    prop_assert!(t.elapsed().as_secs() < 5, "análise lenta: {:?} para {} bytes", t.elapsed(), dados.len());
    invariantes(&f, dados.len()).map_err(TestCaseError::fail)
}

fn analisa(dados: &[u8]) -> Result<(), TestCaseError> {
    match analisa_estrito(dados) {
        Err(TestCaseError::Fail(m)) if CONHECIDAS.iter().any(|c| m.message().contains(c)) => Ok(()),
        r => r,
    }
}

// ------------------------------------------------------------------ mutações

/// Valores extremos para campos de tamanho.
const EXTREMOS: [u64; 6] = [0, 0xFFFF_FFFF, 0x7FFF_FFFF, 0x8000_0000, u64::MAX, 0x0000_0001_0000_0000];

#[derive(Debug, Clone)]
struct Mutacao {
    trocas: Vec<(usize, u8)>,
    /// (posição, índice em EXTREMOS, 8 bytes?, big-endian?)
    forcados: Vec<(usize, usize, bool, bool)>,
    corte: usize,
}

fn estrategia_mutacao() -> impl Strategy<Value = Mutacao> {
    (
        prop::collection::vec((any::<usize>(), any::<u8>()), 0..8),
        prop::collection::vec((any::<usize>(), 0..EXTREMOS.len(), any::<bool>(), any::<bool>()), 0..4),
        any::<usize>(),
    )
        .prop_map(|(trocas, forcados, corte)| Mutacao { trocas, forcados, corte })
}

fn aplica(semente: &[u8], m: &Mutacao, truncar: bool) -> Vec<u8> {
    let mut d = semente.to_vec();
    let n = d.len();
    for &(p, b) in &m.trocas {
        d[p % n] = b;
    }
    for &(p, i, largo, be) in &m.forcados {
        let v = EXTREMOS[i];
        let bytes: Vec<u8> = match (largo, be) {
            (false, false) => (v as u32).to_le_bytes().to_vec(),
            (false, true) => (v as u32).to_be_bytes().to_vec(),
            (true, false) => v.to_le_bytes().to_vec(),
            (true, true) => v.to_be_bytes().to_vec(),
        };
        let p = p % n;
        let fim = (p + bytes.len()).min(n);
        d[p..fim].copy_from_slice(&bytes[..fim - p]);
    }
    if truncar {
        d.truncate(m.corte % (n + 1));
    }
    d
}

// ------------------------------------------------------------------ sementes

fn caixa(tipo: &[u8; 4], corpo: &[u8]) -> Vec<u8> {
    [&(8 + corpo.len() as u32).to_be_bytes()[..], tipo, corpo].concat()
}

fn semente_iso() -> Vec<u8> {
    let mvhd = caixa(b"mvhd", &[0u8; 100]);
    let tkhd = caixa(b"tkhd", &[0u8; 84]);
    let mdhd = caixa(b"mdhd", &[0u8; 24]);
    let hdlr = caixa(b"hdlr", &[&[0u8; 8][..], b"vide", &[0u8; 13]].concat());
    let mdia = caixa(b"mdia", &[mdhd, hdlr].concat());
    let trak = caixa(b"trak", &[tkhd, mdia].concat());
    let moov = caixa(b"moov", &[mvhd, trak].concat());
    let ftyp = caixa(b"ftyp", &[&b"isom"[..], &[0, 0, 2, 0], b"isomiso2mp41"].concat());
    [ftyp, moov, caixa(b"mdat", &[0xAB; 32])].concat()
}

fn fragmento_riff(id: &[u8; 4], corpo: &[u8]) -> Vec<u8> {
    let mut v = [&id[..], &(corpo.len() as u32).to_le_bytes(), corpo].concat();
    if corpo.len() % 2 == 1 {
        v.push(0);
    }
    v
}

fn lista_riff(tipo: &[u8; 4], filhos: &[u8]) -> Vec<u8> {
    fragmento_riff(b"LIST", &[&tipo[..], filhos].concat())
}

fn semente_wav() -> Vec<u8> {
    let fmt = fragmento_riff(b"fmt ", &[1, 0, 1, 0, 0x44, 0xAC, 0, 0, 0x88, 0x58, 1, 0, 2, 0, 16, 0]);
    let data = fragmento_riff(b"data", &[0x11; 64]);
    fragmento_riff(b"RIFF", &[&b"WAVE"[..], &fmt, &data].concat())
}

fn semente_avi() -> Vec<u8> {
    let avih = fragmento_riff(b"avih", &[0u8; 56]);
    let strh = fragmento_riff(b"strh", &[&b"vidsH264"[..], &[0u8; 48]].concat());
    let strf = fragmento_riff(b"strf", &[&[40, 0, 0, 0][..], &[0u8; 36]].concat());
    let strl = lista_riff(b"strl", &[strh, strf].concat());
    let hdrl = lista_riff(b"hdrl", &[avih, strl].concat());
    let movi = lista_riff(b"movi", &fragmento_riff(b"00dc", &[0x22; 24]));
    let idx1 = fragmento_riff(b"idx1", &[&b"00dc"[..], &[0x10, 0, 0, 0, 4, 0, 0, 0, 24, 0, 0, 0]].concat());
    fragmento_riff(b"RIFF", &[&b"AVI "[..], &hdrl, &movi, &idx1].concat())
}

fn pagina_ogg(tipo: u8, seq: u32, dados: &[u8]) -> Vec<u8> {
    let mut v = b"OggS".to_vec();
    v.extend_from_slice(&[0, tipo]);
    v.extend_from_slice(&0u64.to_le_bytes());
    v.extend_from_slice(&1u32.to_le_bytes());
    v.extend_from_slice(&seq.to_le_bytes());
    v.extend_from_slice(&[0; 4]);
    v.push(1);
    v.push(dados.len() as u8);
    v.extend_from_slice(dados);
    v
}

fn semente_ogg() -> Vec<u8> {
    let cabeca = [&b"OpusHead"[..], &[1, 2, 0x38, 1, 0x80, 0xBB, 0, 0, 0, 0, 0]].concat();
    let tags = [&b"OpusTags"[..], &[6, 0, 0, 0], b"vfsa..", &[0, 0, 0, 0]].concat();
    [pagina_ogg(2, 0, &cabeca), pagina_ogg(0, 1, &tags), pagina_ogg(4, 2, &[0xF8, 1, 2, 3])].concat()
}

fn elemento(id: &[u8], corpo: &[u8]) -> Vec<u8> {
    let n = corpo.len();
    let tam = if n < 127 { vec![0x80 | n as u8] } else { vec![0x40 | (n >> 8) as u8, n as u8] };
    [id, &tam[..], corpo].concat()
}

fn semente_mkv() -> Vec<u8> {
    let cab = elemento(&[0x1A, 0x45, 0xDF, 0xA3], &elemento(&[0x42, 0x82], b"matroska"));
    let info = elemento(&[0x15, 0x49, 0xA9, 0x66], &[elemento(&[0x2A, 0xD7, 0xB1], &[0x0F, 0x42, 0x40]), elemento(&[0x4D, 0x80], b"vfsa")].concat());
    let entrada = elemento(&[0xAE], &[elemento(&[0xD7], &[1]), elemento(&[0x83], &[1]), elemento(&[0x86], b"V_VP8")].concat());
    let trilhas = elemento(&[0x16, 0x54, 0xAE, 0x6B], &entrada);
    let grupo = elemento(&[0x1F, 0x43, 0xB6, 0x75], &[elemento(&[0xE7], &[0]), elemento(&[0xA3], &[0x81, 0, 0, 0x80, 0xAA, 0xBB])].concat());
    let segmento = elemento(&[0x18, 0x53, 0x80, 0x67], &[info, trilhas, grupo].concat());
    [cab, segmento].concat()
}

fn semente_ts() -> Vec<u8> {
    let pacote = |pid: u16, cc: u8, inicio: bool, corpo: &[u8]| {
        let mut p = vec![0x47, (if inicio { 0x40 } else { 0 }) | (pid >> 8) as u8, pid as u8, 0x10 | (cc & 0x0F)];
        p.extend_from_slice(corpo);
        p.resize(188, 0xFF);
        p
    };
    let pat = [&[0u8][..], &[0x00, 0xB0, 0x0D, 0, 1, 0xC1, 0, 0, 0, 1, 0xE1, 0x00], &[0; 4]].concat();
    let pmt = [&[0u8][..], &[0x02, 0xB0, 0x12, 0, 1, 0xC1, 0, 0, 0xE1, 0x01, 0xF0, 0, 0x1B, 0xE1, 0x01, 0xF0, 0], &[0; 4]].concat();
    [
        pacote(0, 0, true, &pat),
        pacote(0x100, 0, true, &pmt),
        pacote(0x101, 0, true, &[0, 0, 1, 0xE0, 0, 0, 0x80, 0x80, 5, 0x21, 0, 1, 0, 1]),
        pacote(0x101, 1, false, &[0x55; 40]),
        pacote(0x101, 2, false, &[0x66; 40]),
    ]
    .concat()
}

fn semente_mp3() -> Vec<u8> {
    let mut v = vec![b'I', b'D', b'3', 3, 0, 0, 0, 0, 0, 10];
    v.extend_from_slice(&[0; 10]);
    for _ in 0..3 {
        let mut q = vec![0xFF, 0xFB, 0x90, 0x00];
        q.resize(417, 0);
        v.extend(q);
    }
    v
}

fn semente_jpeg() -> Vec<u8> {
    let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0];
    v.extend_from_slice(&[0xFF, 0xDB, 0, 67, 0]);
    v.extend_from_slice(&[8; 64]);
    v.extend_from_slice(&[0xFF, 0xC0, 0, 17, 8, 0, 8, 0, 8, 3, 1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]);
    v.extend_from_slice(&[0xFF, 0xDA, 0, 12, 3, 1, 0, 2, 0x11, 3, 0x11, 0, 0x3F, 0]);
    v.extend_from_slice(&[0x12, 0x34, 0xFF, 0x00, 0x56]);
    v.extend_from_slice(&[0xFF, 0xD9]);
    v
}

fn semente_dav() -> Vec<u8> {
    let quadro = |tipo: u8, numero: u32| {
        let ext = [0x82, 0, 0, 0, 0x80, 0x07, 0x38, 0x04, 0x81, 0, 0x0C, 25];
        let payload = [numero as u8; 20];
        let total = (24 + ext.len() + payload.len() + 8) as u32;
        let mut v = b"DHAV".to_vec();
        v.extend_from_slice(&[tipo, 0, 0, 0]);
        v.extend_from_slice(&numero.to_le_bytes());
        v.extend_from_slice(&total.to_le_bytes());
        v.extend_from_slice(&0x1F2B_3C00u32.to_le_bytes());
        v.extend_from_slice(&[0x10, 0x00, ext.len() as u8]);
        v.push(v.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
        v.extend_from_slice(&ext);
        v.extend_from_slice(&payload);
        v.extend_from_slice(b"dhav");
        v.extend_from_slice(&total.to_le_bytes());
        v
    };
    (0..4).flat_map(|i| quadro(if i == 0 { 0xFD } else { 0xFC }, 100 + i)).collect()
}

fn semente_ps() -> Vec<u8> {
    let pack = |scr: u64| {
        let b4 = 0x44 | ((scr >> 27) & 0x38) as u8 | ((scr >> 28) & 0x03) as u8;
        let b6 = 0x04 | ((scr >> 12) & 0xF8) as u8 | ((scr >> 13) & 0x03) as u8;
        vec![0, 0, 1, 0xBA, b4, (scr >> 20) as u8, b6, (scr >> 5) as u8, ((scr << 3) as u8) | 0x04, 0x01, 0x00, 0x00, 0x03, 0xF8]
    };
    let pes = |id: u8, pts: u64, carga: &[u8]| {
        let t = [0x21 | ((pts >> 29) as u8 & 0x0E), (pts >> 22) as u8, 1 | ((pts >> 14) as u8 & 0xFE), (pts >> 7) as u8, 1 | ((pts << 1) as u8)];
        let corpo = [&[0x80, 0x80, 5][..], &t, carga].concat();
        [&[0, 0, 1, id][..], &(corpo.len() as u16).to_be_bytes(), &corpo].concat()
    };
    let nal: &[u8] = &[0, 0, 0, 1, 0x67, 66, 0, 30, 0, 0, 0, 1, 0x68, 1, 0, 0, 0, 1, 0x65, 0x88, 0x80];
    let mut v = [pack(0), vec![0, 0, 1, 0xBB, 0, 6, 0x80, 0, 1, 0, 0x21, 0xFF]].concat();
    for i in 0..3u64 {
        v.extend([pack(i * 3600), pes(0xE0, i * 3600, nal), pes(0xC0, i * 3600, &[0xAA; 10])].concat());
    }
    v.extend([0, 0, 1, 0xB9]);
    v
}

fn semente_h264() -> Vec<u8> {
    [
        &[0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1E, 0x96, 0x54, 0x05, 0x01, 0xED][..],
        &[0, 0, 0, 1, 0x68, 0xCE, 0x38, 0x80],
        &[0, 0, 0, 1, 0x65, 0x88, 0x84, 0x00, 0x10, 0x20, 0x30],
        &[0, 0, 1, 0x41, 0x9A, 0x02, 0x03],
    ]
    .concat()
}


fn crc32(d: &[u8]) -> u32 {
    !d.iter().fold(!0u32, |mut c, b| {
        c ^= *b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
        c
    })
}

fn semente_png() -> Vec<u8> {
    let bloco = |tipo: &[u8; 4], dados: &[u8]| {
        let mut v = (dados.len() as u32).to_be_bytes().to_vec();
        v.extend_from_slice(tipo);
        v.extend_from_slice(dados);
        let c = crc32(&v[4..]);
        v.extend_from_slice(&c.to_be_bytes());
        v
    };
    [
        &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A][..],
        &bloco(b"IHDR", &[0, 0, 0, 4, 0, 0, 0, 3, 8, 2, 0, 0, 0]),
        &bloco(b"PLTE", &[1, 2, 3, 4, 5, 6]),
        &bloco(b"tEXt", &[&b"Software"[..], &[0], b"GIMP 2.10"].concat()),
        &bloco(b"tIME", &[0x07, 0xE8, 12, 25, 10, 30, 59]),
        &bloco(b"IDAT", &[1, 2, 3]),
        &bloco(b"IEND", &[]),
    ]
    .concat()
}

fn semente_flac() -> Vec<u8> {
    let mut info = vec![0x10, 0x00, 0x10, 0x00, 0, 0, 20, 0, 0, 80];
    let w: u64 = (44100u64 << 44) | (1u64 << 41) | (15u64 << 36) | 4096;
    info.extend_from_slice(&w.to_be_bytes());
    info.extend_from_slice(&[0xAB; 16]);
    let mut v = b"fLaC".to_vec();
    v.extend_from_slice(&[0x80, 0, 0, info.len() as u8]);
    v.extend_from_slice(&info);
    for n in 0..3u8 {
        let mut q = vec![0xFF, 0xF8, 0xC9, 0x18, n];
        let c8 = q.iter().fold(0u8, |mut c, b| {
            c ^= b;
            for _ in 0..8 {
                c = if c & 0x80 != 0 { (c << 1) ^ 0x07 } else { c << 1 };
            }
            c
        });
        q.push(c8);
        q.extend((0..30).map(|i| 0x11 + i as u8));
        let c16 = q.iter().fold(0u16, |mut c, b| {
            c ^= (*b as u16) << 8;
            for _ in 0..8 {
                c = if c & 0x8000 != 0 { (c << 1) ^ 0x8005 } else { c << 1 };
            }
            c
        });
        q.extend_from_slice(&c16.to_be_bytes());
        v.extend(q);
    }
    v
}

fn semente_amr() -> Vec<u8> {
    let quadro = |ft: u8, n: usize| [&[(ft << 3) | 4][..], &vec![0x21; n]].concat();
    [&b"#!AMR\n"[..], &quadro(7, 31), &quadro(7, 31), &quadro(0, 12), &quadro(15, 0)].concat()
}

fn semente_adts() -> Vec<u8> {
    let quadro = |tam: usize| {
        let (sf, canais) = (4u8, 2u8);
        let mut v = vec![0xFF, 0xF1, (1 << 6) | (sf << 2) | (canais >> 2), ((canais & 3) << 6) | (tam >> 11) as u8, (tam >> 3) as u8, (((tam & 7) << 5) | 0x1F) as u8, 0xFC];
        v.resize(tam, 0x21);
        v
    };
    (0..4).flat_map(|_| quadro(200)).collect()
}

// ------------------------------------------------------------- casos de teste

/// Gera, por formato, `aleatorio_*` e `mutacao_*`. `$sig`: assinatura que o
/// detector exige; `$semente`: arquivo válido mínimo.
macro_rules! formato {
    ($nome:ident, $sig:expr, $semente:expr) => {
        mod $nome {
            use super::*;

            proptest! {
                #![proptest_config(ProptestConfig { cases: 256, timeout: 20_000, failure_persistence: None, ..ProptestConfig::default() })]

                #[test]
                fn aleatorio(cauda in prop::collection::vec(any::<u8>(), 0..2048)) {
                    let dados = [&$sig[..], &cauda].concat();
                    analisa(&dados)?;
                }

                #[test]
                fn mutacao(m in estrategia_mutacao(), truncar in any::<bool>()) {
                    let dados = aplica(&$semente, &m, truncar);
                    analisa(&dados)?;
                }

                /// Truncamento em qualquer ponto, sem outras mudanças.
                #[test]
                fn truncamento(corte in any::<usize>()) {
                    let s = $semente;
                    analisa(&s[..corte % (s.len() + 1)])?;
                }
            }

            #[test]
            fn semente_valida_e_coerente() {
                let s = $semente;
                let f = parse(&s);
                assert_ne!(f.format, "desconhecido", "a semente não foi reconhecida");
                invariantes(&f, s.len()).unwrap();
            }
        }
    };
}

formato!(iso_bmff, b"\0\0\0\x18ftypisom", semente_iso());
formato!(riff_wav, b"RIFF\0\0\0\0WAVE", semente_wav());
formato!(riff_avi, b"RIFF\0\0\0\0AVI ", semente_avi());
formato!(ogg, b"OggS", semente_ogg());
formato!(matroska, b"\x1A\x45\xDF\xA3", semente_mkv());
formato!(mpeg_ts, [&[0x47u8, 0, 0x11, 0x10][..], &[0xFF; 184], &[0x47, 0x40, 0, 0x10], &[0xFF; 184], &[0x47]].concat(), semente_ts());
formato!(mp3, b"ID3\x03\0\0\0\0\0\0", semente_mp3());
formato!(jpeg, b"\xFF\xD8\xFF\xE0", semente_jpeg());
formato!(dav, b"DHAV", semente_dav());
formato!(mpeg_ps, b"\0\0\x01\xBA", semente_ps());
formato!(h264_bruto, b"\0\0\0\x01\x67\x42\x00\x1E", semente_h264());
formato!(png, b"\x89PNG\r\n\x1a\n", semente_png());
formato!(flac, b"fLaC", semente_flac());
formato!(amr, b"#!AMR\n", semente_amr());
formato!(aac_adts, semente_adts()[..600].to_vec(), semente_adts());

// Entradas degeneradas: vazio e bytes repetidos de qualquer comprimento.
proptest! {
    #![proptest_config(ProptestConfig { cases: 256, timeout: 20_000, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn bytes_quaisquer(dados in prop::collection::vec(any::<u8>(), 0..4096)) {
        analisa(&dados)?;
    }

    #[test]
    fn byte_repetido(b in any::<u8>(), n in 0usize..4096) {
        analisa(&vec![b; n])?;
    }
}

// ------------------------------------------------- regressões já corrigidas

fn de_hex(h: &str) -> Vec<u8> {
    (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect()
}

/// Regressão: a tabela DHT declarava 1 + 16 + soma das contagens sem limitar ao
/// segmento. Aqui a última contagem é 0xD9 (o EOI): 234 bytes em um arquivo de 41.
#[test]
fn jpeg_dht_truncado() {
    let d = de_hex("FFD8FF0000100000000000000000000000000000FFC4004300000000000000000000000000000000D9");
    analisa_estrito(&d).unwrap();
}
