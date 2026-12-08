//! Amostras (quadros de vídeo, blocos de áudio) dentro do `mdat`.
//!
//! As tabelas do `stbl` (stsz, stsc, stco/co64, stts, stss) dizem onde está
//! cada amostra. Com elas, cada amostra vira um nó filho do `mdat`
//! (`quadro` para vídeo, `audio` para áudio, `amostra` para o resto) e, no
//! vídeo H.264/H.265, cada unidade NAL vira um nó filho da amostra.
//!
//! Também aponta os trechos do `mdat` que nenhuma amostra referencia: são
//! dados que o índice ignora, como os que sobram quando um programa corta o
//! vídeo reescrevendo só o índice.
//!
//! Em arquivos fragmentados, as amostras vêm dos fragmentos (`moof`/`traf`/`trun`).

use crate::model::{Diagnostic, Field, Node, Severity, Value};
use crate::nal::{self, Codec};

/// Limite de amostras detalhadas por arquivo (memória).
const MAX_AMOSTRAS: usize = 300_000;
/// Limite de amostras lidas das tabelas antes de escolher as detalhadas.
const MAX_LIDAS: usize = 3_000_000;
const MAX_LACUNAS: usize = 10;
/// Trechos não referenciados menores que isto são alinhamento, não achado.
const LACUNA_MINIMA: u64 = 16;
/// Trechos não referenciados a partir deste tamanho não são folga de alinhamento.
const FOLGA_MAXIMA: u64 = 4096;

struct Amostra {
    off: u64,
    size: u64,
    track: u64,
    dts: u64,
    escala: u64,
    /// `Some(true)` = quadro-chave segundo o `stss`; `None` = trilha sem `stss`.
    sync: Option<bool>,
    nome: &'static str,
    video: Option<(Codec, u64)>,
}

fn filho<'a>(n: &'a Node, caminho: &[&str]) -> Option<&'a Node> {
    caminho.iter().try_fold(n, |n, nome| n.children.iter().find(|c| c.name == *nome))
}

fn uint(n: &Node, campo: &str) -> Option<u64> {
    match n.field(campo).map(|f| &f.value) {
        Some(Value::UInt(v)) => Some(*v),
        _ => None,
    }
}

fn be(b: &[u8]) -> u64 {
    b.iter().fold(0u64, |a, x| (a << 8) | *x as u64)
}

/// Conteúdo de uma caixa de tabela, depois de versão/flags (4 bytes).
fn corpo<'a>(data: &'a [u8], n: &Node) -> &'a [u8] {
    let ini = (n.offset + n.header_size + 4).min(data.len() as u64) as usize;
    let fim = (n.offset + n.size).min(data.len() as u64) as usize;
    &data[ini.min(fim)..fim]
}

/// Entradas de `largura` bytes após o contador de 32 bits no início de `b`.
fn entradas(b: &[u8], largura: usize) -> impl Iterator<Item = &[u8]> {
    let n = b.get(..4).map_or(0, be) as usize;
    b.get(4..).unwrap_or(&[]).chunks_exact(largura).take(n)
}

/// O que as amostras de uma trilha têm em comum.
#[derive(Clone, Copy)]
struct Trilha {
    track: u64,
    escala: u64,
    nome: &'static str,
    video: Option<(Codec, u64)>,
}

fn trilha(data: &[u8], trak: &Node) -> Trilha {
    let track = filho(trak, &["tkhd"]).and_then(|n| uint(n, "track_ID")).unwrap_or(0);
    let escala = filho(trak, &["mdia", "mdhd"]).and_then(|n| uint(n, "timescale")).unwrap_or(0);
    let handler = filho(trak, &["mdia", "hdlr"]).and_then(|n| n.field("handler_type")).map(|f| f.value.to_string()).unwrap_or_default();
    let nome = match handler.as_str() {
        "vide" => "quadro",
        "soun" => "audio",
        _ => "amostra",
    };
    // Codec e tamanho do prefixo das unidades NAL, da primeira descrição de amostra.
    let video = filho(trak, &["mdia", "minf", "stbl", "stsd"]).and_then(|s| s.children.first()).and_then(|e| {
        let (codec, caixa, pos) = match e.name.as_str() {
            "avc1" | "avc3" => (Codec::H264, "avcC", 4),
            "hvc1" | "hev1" => (Codec::H265, "hvcC", 21),
            _ => return None,
        };
        let c = e.children.iter().find(|c| c.name == caixa)?;
        let b = *data.get((c.offset + c.header_size + pos) as usize)?;
        Some((codec, (b & 3) as u64 + 1))
    });
    Trilha { track, escala, nome, video }
}

/// Razão (bytes, amostras) de uma trilha de áudio cujo `stsz` declara tamanho 1.
///
/// Na descrição de som do QuickTime, a versão 1 traz amostras por pacote e
/// bytes por quadro (o que cobre também áudio comprimido de taxa fixa, como
/// ima4), e a versão 2 traz bytes e quadros por pacote. Na versão 0, só os
/// formatos sem compressão têm tamanho dedutível. Quando a descrição não
/// permite deduzir, vale o que o `stsz` diz: 1 byte por amostra.
fn razao_audio(e: &Node) -> (u64, u64) {
    let ext: &[u8] = match e.field("qt_extension").map(|f| &f.value) {
        Some(Value::Bytes(b)) => b,
        _ => &[],
    };
    let par = |a: std::ops::Range<usize>, b: std::ops::Range<usize>| match (ext.get(a).map(be), ext.get(b).map(be)) {
        (Some(x), Some(y)) if x > 0 && y > 0 => Some((x, y)),
        _ => None,
    };
    let da_extensao = match uint(e, "version") {
        // samplesPerPacket em 0..4, bytesPerFrame em 8..12.
        Some(1) => par(8..12, 0..4),
        // constBytesPerAudioPacket em 28..32, constLPCMFramesPerAudioPacket em 32..36.
        Some(2) => return par(28..32, 32..36).unwrap_or((1, 1)),
        _ => None,
    };
    if let Some(r) = da_extensao {
        return r;
    }
    let canais = uint(e, "channelcount").unwrap_or(1).max(1);
    let por_canal = match e.name.as_str() {
        "raw " | "twos" | "sowt" | "NONE" | "lpcm" => uint(e, "samplesize").unwrap_or(8).div_ceil(8).max(1),
        "in24" => 3,
        "in32" | "fl32" => 4,
        "fl64" => 8,
        "ulaw" | "alaw" => 1,
        _ => return (1, 1),
    };
    (canais * por_canal, 1)
}

/// Lê as amostras de uma trilha. `Err` descreve a incoerência encontrada.
fn da_trilha(data: &[u8], trak: &Node, out: &mut Vec<Amostra>) -> Result<(), String> {
    let Some(stbl) = filho(trak, &["mdia", "minf", "stbl"]) else { return Ok(()) };
    let Trilha { track, escala, nome, video } = trilha(data, trak);

    let tabela = |nome: &str| stbl.children.iter().find(|c| c.name == nome).map(|n| corpo(data, n));
    let Some(stsz) = tabela("stsz") else { return Ok(()) };
    let (tam_fixo, n_amostras) = (stsz.get(..4).map_or(0, be), stsz.get(4..8).map_or(0, be) as usize);
    // Áudio do QuickTime declara tamanho 1 por amostra; o tamanho real em
    // bytes vem da descrição da amostra, como a razão bytes/amostras.
    let razao = match filho(stbl, &["stsd"]).and_then(|s| s.children.first()) {
        Some(e) if tam_fixo == 1 && nome == "audio" => razao_audio(e),
        _ => (tam_fixo, 1),
    };
    let tamanhos: Vec<u64> = if tam_fixo == 0 { stsz.get(8..).unwrap_or(&[]).chunks_exact(4).take(n_amostras).map(be).collect() } else { Vec::new() };
    if tam_fixo == 0 && tamanhos.len() < n_amostras {
        return Err(format!("trilha {track}: stsz declara {n_amostras} amostras, mas só contém {}", tamanhos.len()));
    }
    let chunks: Vec<u64> = match (tabela("stco"), tabela("co64")) {
        (Some(b), _) => entradas(b, 4).map(be).collect(),
        (None, Some(b)) => entradas(b, 8).map(be).collect(),
        _ => return Ok(()),
    };
    // stsc: (primeiro chunk, amostras por chunk), em corridas.
    let stsc: Vec<(u64, u64)> = tabela("stsc").map_or(Vec::new(), |b| entradas(b, 12).map(|e| (be(&e[..4]), be(&e[4..8]))).collect());
    if stsc.is_empty() {
        return if n_amostras > 0 { Err(format!("trilha {track}: sem tabela stsc")) } else { Ok(()) };
    }
    let stts: Vec<(u64, u64)> = tabela("stts").map_or(Vec::new(), |b| entradas(b, 8).map(|e| (be(&e[..4]), be(&e[4..]))).collect());
    let stss: Option<Vec<u64>> = tabela("stss").map(|b| entradas(b, 4).map(be).collect());

    let (mut i, mut dts) = (0usize, 0u64);
    let (mut corrida_stts, mut resto_stts) = (0usize, stts.first().map_or(0, |e| e.0));
    let mut corrida = 0usize;
    'chunks: for (c, off_chunk) in chunks.iter().enumerate() {
        while corrida + 1 < stsc.len() && stsc[corrida + 1].0 <= c as u64 + 1 {
            corrida += 1;
        }
        let mut off = *off_chunk;
        if tam_fixo != 0 && nome == "audio" {
            // Áudio de tamanho fixo por amostra: um nó por bloco, não por amostra.
            let n = (stsc[corrida].1 as usize).min(n_amostras - i);
            if n > 0 && out.len() < MAX_LIDAS {
                let size = (n as u128 * razao.0 as u128 / razao.1 as u128).min(u64::MAX as u128) as u64;
                out.push(Amostra { off, size, track, dts, escala, sync: None, nome, video: None });
            }
            let mut faltam = n as u64;
            while faltam > 0 {
                while resto_stts == 0 && corrida_stts + 1 < stts.len() {
                    corrida_stts += 1;
                    resto_stts = stts[corrida_stts].0;
                }
                if resto_stts == 0 {
                    break;
                }
                let k = faltam.min(resto_stts);
                dts = dts.saturating_add(k.saturating_mul(stts[corrida_stts].1));
                resto_stts -= k;
                faltam -= k;
            }
            i += n;
            continue;
        }
        for _ in 0..stsc[corrida].1 {
            if i >= n_amostras {
                break 'chunks;
            }
            let size = if tam_fixo != 0 { tam_fixo } else { tamanhos[i] };
            if out.len() < MAX_LIDAS {
                out.push(Amostra { off, size, track, dts, escala, sync: stss.as_ref().map(|s| s.binary_search(&(i as u64 + 1)).is_ok()), nome, video });
            }
            off = off.saturating_add(size);
            // Avança o tempo conforme o stts.
            while resto_stts == 0 && corrida_stts + 1 < stts.len() {
                corrida_stts += 1;
                resto_stts = stts[corrida_stts].0;
            }
            if resto_stts > 0 {
                dts = dts.saturating_add(stts[corrida_stts].1);
                resto_stts -= 1;
            }
            i += 1;
        }
    }
    if i < n_amostras {
        return Err(format!("trilha {track}: as tabelas stsc/stco só localizam {i} das {n_amostras} amostras declaradas"));
    }
    Ok(())
}

/// Lê as amostras descritas nos fragmentos (`moof`).
fn dos_fragmentos(data: &[u8], root: &[Node], moov: &Node, out: &mut Vec<Amostra>) {
    let trilhas: Vec<Trilha> = moov.children.iter().filter(|n| n.name == "trak").map(|t| trilha(data, t)).collect();
    // Padrões por trilha declarados em moov/mvex/trex: (duração, tamanho, flags).
    let padroes: Vec<(u64, u64, u64, u64)> = filho(moov, &["mvex"])
        .map(|m| {
            m.children
                .iter()
                .filter(|n| n.name == "trex")
                .map(|t| {
                    let v = |c: &str| uint(t, c).unwrap_or(0);
                    (v("track_ID"), v("default_sample_duration"), v("default_sample_size"), v("default_sample_flags"))
                })
                .collect()
        })
        .unwrap_or_default();

    for moof in root.iter().filter(|n| n.name == "moof") {
        for traf in moof.children.iter().filter(|n| n.name == "traf") {
            let Some(tfhd) = traf.children.iter().find(|n| n.name == "tfhd") else { continue };
            let (track, tf_flags) = (uint(tfhd, "track_ID").unwrap_or(0), uint(tfhd, "flags").unwrap_or(0));
            let Some(tr) = trilhas.iter().find(|t| t.track == track) else { continue };
            let (_, mut dur, mut tam, mut flg) = padroes.iter().find(|p| p.0 == track).copied().unwrap_or((track, 0, 0, 0));
            // Campos opcionais do tfhd, depois de versão/flags e track_ID.
            let b = corpo(data, tfhd);
            let mut i = 4usize;
            let mut ler = |n: usize, presente: bool| -> Option<u64> {
                if !presente {
                    return None;
                }
                let v = b.get(i..i + n).map(be);
                i += n;
                v
            };
            let base = ler(8, tf_flags & 0x01 != 0).unwrap_or(moof.offset);
            ler(4, tf_flags & 0x02 != 0);
            dur = ler(4, tf_flags & 0x08 != 0).unwrap_or(dur);
            tam = ler(4, tf_flags & 0x10 != 0).unwrap_or(tam);
            let tem_flags = tf_flags & 0x20 != 0 || padroes.iter().any(|p| p.0 == track);
            flg = ler(4, tf_flags & 0x20 != 0).unwrap_or(flg);

            let mut dts = traf.children.iter().find(|n| n.name == "tfdt").and_then(|n| uint(n, "baseMediaDecodeTime")).unwrap_or(0);
            let mut prox: Option<u64> = None;
            for trun in traf.children.iter().filter(|n| n.name == "trun") {
                let tr_flags = uint(trun, "flags").unwrap_or(0);
                let b = corpo(data, trun);
                let n = b.get(..4).map_or(0, be) as usize;
                let mut i = 4usize;
                let mut off = prox.unwrap_or(base);
                if tr_flags & 0x01 != 0 {
                    let d = b.get(i..i + 4).map_or(0, be) as u32 as i32 as i64;
                    off = (base as i64).saturating_add(d).max(0) as u64;
                    i += 4;
                }
                let primeira = if tr_flags & 0x04 != 0 {
                    let v = b.get(i..i + 4).map(be);
                    i += 4;
                    v
                } else {
                    None
                };
                let por_amostra = [0x100u64, 0x200, 0x400, 0x800].iter().filter(|f| tr_flags & **f != 0).count() * 4;
                for k in 0..n {
                    let e = if por_amostra == 0 { Some(&b[..0]) } else { b.get(i + k * por_amostra..i + (k + 1) * por_amostra) };
                    let Some(e) = e else { break };
                    let mut j = 0usize;
                    let mut campo = |presente: bool| -> Option<u64> {
                        if !presente {
                            return None;
                        }
                        let v = be(&e[j..j + 4]);
                        j += 4;
                        Some(v)
                    };
                    let d = campo(tr_flags & 0x100 != 0).unwrap_or(dur);
                    let size = campo(tr_flags & 0x200 != 0).unwrap_or(tam);
                    let f = campo(tr_flags & 0x400 != 0);
                    let flags = match (k, primeira, f) {
                        (0, Some(p), _) => Some(p),
                        (_, _, Some(f)) => Some(f),
                        _ => tem_flags.then_some(flg),
                    };
                    if out.len() < MAX_LIDAS {
                        // Bit 16 das flags: a amostra depende de outras (não é quadro-chave).
                        out.push(Amostra { off, size, track, dts, escala: tr.escala, sync: flags.map(|f| f & 0x1_0000 == 0), nome: tr.nome, video: tr.video });
                    }
                    off = off.saturating_add(size);
                    dts = dts.saturating_add(d);
                }
                prox = Some(off);
            }
        }
    }
}

pub(super) fn inserir(data: &[u8], root: &mut [Node], diags: &mut Vec<Diagnostic>) {
    let Some(moov) = root.iter().find(|n| n.name == "moov") else { return };
    let mut amostras = Vec::new();
    for trak in moov.children.iter().filter(|n| n.name == "trak") {
        if let Err(e) = da_trilha(data, trak, &mut amostras) {
            diags.push(Diagnostic { severity: Severity::Warning, code: "ISO-TABELAS-INCOERENTES".into(), message: format!("Tabelas de amostras incoerentes: {e}."), offset: trak.offset });
        }
    }
    dos_fragmentos(data, root, moov, &mut amostras);
    if amostras.is_empty() {
        return;
    }
    amostras.sort_by_key(|a| a.off);
    let total = amostras.len();
    let completo = total <= MAX_AMOSTRAS;
    if !completo {
        amostras.truncate(MAX_AMOSTRAS);
        diags.push(Diagnostic {
            severity: Severity::Info,
            code: "ISO-AMOSTRAS-LIMITADAS".into(),
            message: format!("O arquivo tem ao menos {total} amostras; só as primeiras {MAX_AMOSTRAS} foram detalhadas, e a análise de dados não referenciados não foi feita."),
            offset: amostras.last().map_or(0, |a| a.off),
        });
    }

    // Contexto de cada trilha de vídeo, com os PPS da configuração (hvcC).
    let mut contextos: std::collections::HashMap<u64, nal::Contexto> = std::collections::HashMap::new();
    for trak in moov.children.iter().filter(|n| n.name == "trak") {
        let t = trilha(data, trak);
        let Some((codec, _)) = t.video else { continue };
        let caixa = if codec == Codec::H264 { "avcC" } else { "hvcC" };
        let cfg = filho(trak, &["mdia", "minf", "stbl", "stsd"]).and_then(|s| s.children.first()).and_then(|e| e.children.iter().find(|c| c.name == caixa));
        if let Some(c) = cfg {
            let (ini, fim) = ((c.offset + c.header_size).min(data.len() as u64), (c.offset + c.size).min(data.len() as u64));
            contextos.insert(t.track, nal::Contexto::da_configuracao(codec, &data[ini as usize..fim.max(ini) as usize]));
        }
    }

    let itens_completos = !diags.iter().any(|d| d.code == "ISO-ITENS-LIMITADOS");
    let (mut fora, mut primeiro_fora) = (0usize, 0u64);
    let mut usadas = vec![false; amostras.len()];
    for mdat in root.iter_mut().filter(|n| n.name == "mdat") {
        let (ini, fim) = (mdat.offset + mdat.header_size, mdat.offset + mdat.size);
        let a = amostras.partition_point(|x| x.off < ini);
        let b = amostras.partition_point(|x| x.off < fim);
        let mut cursor = ini;
        let (mut sobra, mut lacunas) = (0u64, Vec::new());
        let lacuna = |de: u64, ate: u64, sobra: &mut u64, lacunas: &mut Vec<(u64, u64)>| {
            if ate > de && ate - de >= LACUNA_MINIMA {
                *sobra += ate - de;
                lacunas.push((de, ate - de));
            }
        };
        for (k, x) in amostras[a..b].iter().enumerate() {
            // Amostra que passa do fim do mdat ou se sobrepõe à anterior não vira nó.
            if x.size == 0 || x.off < cursor || x.off.checked_add(x.size).is_none_or(|f| f > fim) {
                continue;
            }
            usadas[a + k] = true;
            cursor = x.off + x.size;
            let segundos = if x.escala > 0 { Some(format!("{:.3} s", x.dts as f64 / x.escala as f64)) } else { None };
            let mut fields = vec![
                Field { name: "track".into(), value: Value::UInt(x.track), offset: x.off, size: 0, note: None },
                Field { name: "dts".into(), value: Value::UInt(x.dts), offset: x.off, size: 0, note: segundos },
            ];
            if x.sync == Some(true) {
                fields.push(Field { name: "sync".into(), value: Value::UInt(1), offset: x.off, size: 0, note: Some("quadro-chave segundo o índice".into()) });
            }
            let children = match x.video {
                Some((codec, len)) => nal::length_prefixed_com(data, x.off, x.off + x.size, len, codec, contextos.entry(x.track).or_default()),
                None => Vec::new(),
            };
            mdat.children.push(Node { id: 0, name: x.nome.into(), path: String::new(), offset: x.off, size: x.size, header_size: 0, fields, children });
        }
        // Os nós já no mdat são amostras e trechos de itens HEIF: ambos referenciados.
        mdat.children.sort_by_key(|c| c.offset);
        if completo && itens_completos {
            let mut cursor = ini;
            for c in &mdat.children {
                lacuna(cursor, c.offset.min(fim), &mut sobra, &mut lacunas);
                cursor = cursor.max(c.offset.saturating_add(c.size));
            }
            lacuna(cursor, fim, &mut sobra, &mut lacunas);
            let carga = fim - ini;
            // Só é achado quando a sobra é relevante: um trecho de mais de 64 KiB,
            // mais de 1% do mdat, ou mais de 64 KiB somados em trechos que não são
            // folga de alinhamento. Câmeras deixam pequenas folgas entre blocos,
            // que somadas podem ser grandes sem que haja dado órfão.
            lacunas.sort_by_key(|l| std::cmp::Reverse(l.1));
            let (maior_off, maior) = lacunas.first().copied().unwrap_or((0, 0));
            let nao_folga: u64 = lacunas.iter().map(|l| l.1).filter(|n| *n >= FOLGA_MAXIMA).sum();
            if maior > 64 * 1024 || nao_folga > 64 * 1024 || (carga > 0 && sobra * 100 > carga) {
                diags.push(Diagnostic {
                    severity: Severity::Warning,
                    code: "ISO-MDAT-NAO-REFERENCIADO".into(),
                    message: format!("{sobra} bytes do mdat ({:.1}%) não pertencem a nenhuma amostra do índice, em {} trecho(s); o maior tem {maior} bytes.", sobra as f64 * 100.0 / carga as f64, lacunas.len()),
                    offset: maior_off,
                });
                for (off, n) in lacunas.iter().take(MAX_LACUNAS) {
                    diags.push(Diagnostic { severity: Severity::Info, code: "ISO-MDAT-LACUNA".into(), message: format!("{n} bytes do mdat sem referência no índice."), offset: *off });
                }
            }
        }
    }
    for (x, usada) in amostras.iter().zip(&usadas) {
        if !usada {
            if fora == 0 {
                primeiro_fora = x.off;
            }
            fora += 1;
        }
    }
    if fora > 0 {
        diags.push(Diagnostic {
            severity: Severity::Error,
            code: "ISO-AMOSTRA-FORA-DO-MDAT".into(),
            message: format!("{fora} amostra(s) do índice apontam para fora dos dados de mídia, passam do fim deles ou se sobrepõem: índice e dados não correspondem."),
            offset: primeiro_fora,
        });
    }
    diags.sort_by_key(|d| d.offset);
}
