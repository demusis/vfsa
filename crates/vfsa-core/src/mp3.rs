//! Parser estrutural de áudio MPEG (MP3, MP2, MP1) com etiquetas ID3.
//!
//! O arquivo é: etiqueta ID3v2 opcional, uma sequência de quadros de áudio
//! (cada um com cabeçalho de 4 bytes do qual se deduz o tamanho) e etiquetas
//! finais opcionais (APEv2, ID3v1). O primeiro quadro pode trazer o cabeçalho
//! Xing/Info/LAME, com o número de quadros declarado pelo codificador.

use crate::model::{Diagnostic, Field, Node, ParsedFile, Severity, Value, BYTES_PREVIEW};

const MAX_POR_TIPO: usize = 50;

fn field(name: &str, value: Value, offset: u64, size: u64, note: Option<String>) -> Field {
    Field { name: name.into(), value, offset, size, note }
}

fn be(b: &[u8]) -> u64 {
    b.iter().fold(0u64, |a, x| (a << 8) | *x as u64)
}

fn synchsafe(b: &[u8]) -> u64 {
    b.iter().fold(0u64, |a, x| (a << 7) | (*x & 0x7F) as u64)
}

/// Cabeçalho de quadro decodificado.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Quadro {
    /// 1, 2 ou 25 (MPEG 2.5).
    versao: u8,
    camada: u8,
    kbps: u32,
    hz: u32,
    padding: bool,
    modo: u8,
    tamanho: u64,
}

fn cabecalho(b: &[u8]) -> Option<Quadro> {
    if b.len() < 4 || b[0] != 0xFF || b[1] & 0xE0 != 0xE0 {
        return None;
    }
    let versao = match (b[1] >> 3) & 3 {
        0 => 25,
        2 => 2,
        3 => 1,
        _ => return None,
    };
    let camada = match (b[1] >> 1) & 3 {
        1 => 3,
        2 => 2,
        3 => 1,
        _ => return None,
    };
    let (ibr, isr) = ((b[2] >> 4) as usize, ((b[2] >> 2) & 3) as usize);
    if ibr == 0 || ibr == 15 || isr == 3 {
        return None;
    }
    const BR: [[u32; 15]; 5] = [
        [0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448],
        [0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384],
        [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320],
        [0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256],
        [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
    ];
    let kbps = BR[match (versao, camada) {
        (1, 1) => 0,
        (1, 2) => 1,
        (1, _) => 2,
        (_, 1) => 3,
        _ => 4,
    }][ibr];
    let hz = [44_100u32, 48_000, 32_000][isr] / match versao {
        1 => 1,
        2 => 2,
        _ => 4,
    };
    let padding = b[2] & 2 != 0;
    let pad = padding as u64;
    let (bps, hz64) = (kbps as u64 * 1000, hz as u64);
    let tamanho = match (camada, versao) {
        (1, _) => (12 * bps / hz64 + pad) * 4,
        (3, 2 | 25) => 72 * bps / hz64 + pad,
        _ => 144 * bps / hz64 + pad,
    };
    Some(Quadro { versao, camada, kbps, hz, padding, modo: b[3] >> 6, tamanho })
}

pub fn detect(data: &[u8]) -> bool {
    if data.starts_with(b"ID3") && data.len() >= 10 && data[3] < 0xFF && data[6..10].iter().all(|b| *b < 0x80) {
        return true;
    }
    // Sem ID3: exige dois quadros válidos em sequência.
    match cabecalho(data) {
        Some(q) => data.get(q.tamanho as usize..).is_some_and(|r| cabecalho(r).is_some()),
        None => false,
    }
}

/// Texto de quadro ID3 conforme o byte de codificação.
fn texto_id3(enc: u8, b: &[u8]) -> String {
    let s: String = match enc {
        1 | 2 => {
            let (b, le) = match b {
                [0xFF, 0xFE, r @ ..] => (r, true),
                [0xFE, 0xFF, r @ ..] => (r, false),
                _ => (b, enc == 1),
            };
            let u: Vec<u16> = b.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
            String::from_utf16_lossy(&u)
        }
        3 => String::from_utf8_lossy(b).into_owned(),
        _ => b.iter().map(|c| *c as char).collect(),
    };
    s.trim_end_matches('\0').replace('\0', " / ").chars().take(4096).collect()
}

/// Etiqueta ID3v2 em `pos`. Devolve o nó e o tamanho total.
fn id3v2(data: &[u8], pos: u64, diags: &mut Vec<Diagnostic>) -> (Node, u64) {
    let b = &data[pos as usize..];
    let (maior, flags) = (b[3], b[5]);
    let declarado = 10 + synchsafe(&b[6..10]) + if flags & 0x10 != 0 { 10 } else { 0 };
    let total = declarado.min(b.len() as u64);
    if declarado > total {
        diags.push(Diagnostic { severity: Severity::Error, code: "MP3-ETIQUETA-TRUNCADA".into(), message: format!("Etiqueta ID3v2 declara {declarado} bytes, mas só há {total} disponíveis."), offset: pos });
    }
    let mut node = Node {
        id: 0,
        name: "ID3v2".into(),
        path: String::new(),
        offset: pos,
        size: total,
        header_size: 10,
        fields: vec![
            field("version", Value::Text(format!("2.{maior}.{}", b[4])), pos + 3, 2, None),
            field("flags", Value::UInt(flags as u64), pos + 5, 1, None),
            field("size", Value::UInt(declarado - 10), pos + 6, 4, None),
        ],
        children: Vec::new(),
    };
    let (id_len, cab) = if maior == 2 { (3usize, 6usize) } else { (4, 10) };
    let fim = total as usize;
    let mut i = 10usize;
    while i + cab <= fim {
        let id = &b[i..i + id_len];
        if !id.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) {
            break; // preenchimento
        }
        let tam = match maior {
            2 => be(&b[i + 3..i + 6]),
            4 => synchsafe(&b[i + 4..i + 8]),
            _ => be(&b[i + 4..i + 8]),
        } as usize;
        let corpo = i + cab;
        let corpo_fim = (corpo + tam).min(fim);
        let c = &b[corpo..corpo_fim];
        let off = pos + corpo as u64;
        let nome = String::from_utf8_lossy(id).into_owned();
        let mut fields = Vec::new();
        if !c.is_empty() {
            let valor = if nome.starts_with('T') {
                Value::Text(texto_id3(c[0], &c[1..]))
            } else if matches!(nome.as_str(), "COMM" | "COM" | "USLT" | "ULT") && c.len() > 4 {
                Value::Text(texto_id3(c[0], &c[4..]))
            } else if nome.starts_with('W') {
                Value::Text(texto_id3(0, c))
            } else {
                Value::Bytes(c[..c.len().min(BYTES_PREVIEW)].to_vec())
            };
            fields.push(field("value", valor, off, c.len() as u64, None));
        }
        node.children.push(Node { id: 0, name: nome, path: String::new(), offset: pos + i as u64, size: (corpo_fim - i) as u64, header_size: cab as u64, fields, children: Vec::new() });
        i = corpo_fim;
    }
    (node, total)
}

pub(crate) fn id3v1(data: &[u8], pos: u64) -> Node {
    let b = &data[pos as usize..];
    let txt = |r: std::ops::Range<usize>| Value::Text(b[r].iter().take_while(|c| **c != 0).map(|c| *c as char).collect::<String>().trim_end().to_string());
    Node {
        id: 0,
        name: "ID3v1".into(),
        path: String::new(),
        offset: pos,
        size: 128,
        header_size: 3,
        fields: vec![
            field("title", txt(3..33), pos + 3, 30, None),
            field("artist", txt(33..63), pos + 33, 30, None),
            field("album", txt(63..93), pos + 63, 30, None),
            field("year", txt(93..97), pos + 93, 4, None),
            field("comment", txt(97..127), pos + 97, 30, None),
            field("genre", Value::UInt(b[127] as u64), pos + 127, 1, None),
        ],
        children: Vec::new(),
    }
}

/// Cabeçalho Xing/Info (e LAME) dentro do primeiro quadro, se houver.
fn xing(data: &[u8], pos: u64, q: &Quadro) -> Option<(Node, Option<u64>)> {
    let lateral = match (q.versao, q.modo == 3) {
        (1, false) => 32,
        (1, true) | (_, false) => 17,
        _ => 9,
    };
    let ini = pos + 4 + lateral;
    let fim = pos + q.tamanho;
    let b = data.get(ini as usize..(fim as usize).min(data.len()))?;
    if b.len() < 8 || !(b.starts_with(b"Xing") || b.starts_with(b"Info")) {
        return None;
    }
    let flags = be(&b[4..8]);
    let mut fields = vec![field("flags", Value::UInt(flags), ini + 4, 4, None)];
    let mut i = 8usize;
    let mut quadros = None;
    if flags & 1 != 0 && b.len() >= i + 4 {
        quadros = Some(be(&b[i..i + 4]));
        fields.push(field("frames", Value::UInt(quadros.unwrap()), ini + i as u64, 4, None));
        i += 4;
    }
    if flags & 2 != 0 && b.len() >= i + 4 {
        fields.push(field("bytes", Value::UInt(be(&b[i..i + 4])), ini + i as u64, 4, None));
        i += 4;
    }
    if flags & 4 != 0 {
        i += 100;
    }
    if flags & 8 != 0 && b.len() >= i + 4 {
        fields.push(field("quality", Value::UInt(be(&b[i..i + 4])), ini + i as u64, 4, None));
        i += 4;
    }
    // Etiqueta do codificador (LAME e compatíveis): 9 caracteres após o cabeçalho.
    if let Some(e) = b.get(i..i + 9) {
        if e.iter().all(|c| (0x20..0x7F).contains(c)) {
            fields.push(field("encoder", Value::Text(String::from_utf8_lossy(e).trim_end().to_string()), ini + i as u64, 9, None));
        }
    }
    let nome = String::from_utf8_lossy(&b[..4]).into_owned();
    let note = if nome == "Info" { "taxa de bits constante" } else { "taxa de bits variável" };
    fields.insert(0, field("tag", Value::Text(nome.clone()), ini, 4, Some(note.into())));
    Some((Node { id: 0, name: nome, path: String::new(), offset: ini, size: fim.min(data.len() as u64) - ini, header_size: 8, fields, children: Vec::new() }, quadros))
}

pub fn parse(data: &[u8]) -> ParsedFile {
    let len = data.len() as u64;
    let mut diags = Vec::new();
    let mut root = Vec::new();
    let mut pos = 0u64;
    let mut primeiro: Option<Quadro> = None;
    let (mut n_quadros, mut declarados, mut tem_xing) = (0u64, None, false);
    let (mut estranhos, mut mudancas): (Vec<(u64, String)>, Vec<(u64, String)>) = (Vec::new(), Vec::new());
    let (mut n_estranhos, mut n_mudancas) = (0usize, 0usize);

    while pos < len {
        let r = &data[pos as usize..];
        if r.starts_with(b"ID3") && r.len() >= 10 && r[6..10].iter().all(|b| *b < 0x80) {
            let (node, total) = id3v2(data, pos, &mut diags);
            if pos > 0 {
                diags.push(Diagnostic { severity: Severity::Warning, code: "MP3-ETIQUETA-NO-MEIO".into(), message: "Etiqueta ID3v2 fora do início do arquivo: pode marcar a junção de dois arquivos.".into(), offset: pos });
            }
            root.push(node);
            pos += total.max(10);
            continue;
        }
        if r.starts_with(b"TAG") && r.len() == 128 {
            root.push(id3v1(data, pos));
            break;
        }
        if r.starts_with(b"APETAGEX") {
            let fim = if len - pos > 128 && &data[(len - 128) as usize..(len - 125) as usize] == b"TAG" { len - 128 } else { len };
            root.push(Node { id: 0, name: "APEv2".into(), path: String::new(), offset: pos, size: fim - pos, header_size: 32.min(fim - pos), fields: Vec::new(), children: Vec::new() });
            pos = fim;
            continue;
        }
        if let Some(q) = cabecalho(r) {
            let size = q.tamanho.min(len - pos);
            if size < q.tamanho {
                diags.push(Diagnostic { severity: Severity::Error, code: "MP3-QUADRO-TRUNCADO".into(), message: format!("Último quadro declara {} bytes, mas só há {size} disponíveis.", q.tamanho), offset: pos });
            }
            let versao = match q.versao {
                25 => "MPEG 2.5",
                2 => "MPEG 2",
                _ => "MPEG 1",
            };
            let modo = ["estéreo", "estéreo conjunto", "dois canais", "mono"][q.modo as usize];
            let mut node = Node {
                id: 0,
                name: "frame".into(),
                path: String::new(),
                offset: pos,
                size,
                header_size: 4,
                fields: vec![
                    field("version", Value::Text(versao.into()), pos + 1, 1, None),
                    field("layer", Value::UInt(q.camada as u64), pos + 1, 1, None),
                    field("bitrate_kbps", Value::UInt(q.kbps as u64), pos + 2, 1, None),
                    field("sample_rate", Value::UInt(q.hz as u64), pos + 2, 1, None),
                    field("padding", Value::UInt(q.padding as u64), pos + 2, 1, None),
                    field("channel_mode", Value::UInt(q.modo as u64), pos + 3, 1, Some(modo.into())),
                ],
                children: Vec::new(),
            };
            match &primeiro {
                None => {
                    primeiro = Some(q);
                    if let Some((x, n)) = xing(data, pos, &q) {
                        node.children.push(x);
                        declarados = n;
                        tem_xing = true;
                    }
                }
                Some(p) => {
                    if (p.versao, p.camada, p.hz) != (q.versao, q.camada, q.hz) {
                        n_mudancas += 1;
                        if mudancas.len() < MAX_POR_TIPO {
                            mudancas.push((pos, format!("Quadro {} muda de {} Hz / camada {} para {} Hz / camada {}: trechos de codificações diferentes no mesmo arquivo.", n_quadros + 1, p.hz, p.camada, q.hz, q.camada)));
                        }
                        primeiro = Some(q);
                    }
                }
            }
            n_quadros += 1;
            root.push(node);
            pos += size;
            continue;
        }
        // Fora de sincronismo: procura o próximo quadro seguido de outro válido (ou do fim).
        let next = (1..r.len()).find(|i| {
            let s = &r[*i..];
            s.starts_with(b"TAG") && s.len() == 128
                || s.starts_with(b"APETAGEX")
                || cabecalho(s).is_some_and(|q| s.len() as u64 <= q.tamanho || cabecalho(&s[q.tamanho as usize..]).is_some() || s[q.tamanho as usize..].starts_with(b"TAG"))
        });
        let n = next.unwrap_or(r.len());
        if r[..n].iter().all(|b| *b == 0) {
            diags.push(Diagnostic { severity: Severity::Info, code: "MP3-PREENCHIMENTO-ZEROS".into(), message: format!("{n} bytes zerados fora dos quadros."), offset: pos });
        } else {
            n_estranhos += 1;
            if estranhos.len() < MAX_POR_TIPO {
                estranhos.push((pos, format!("{n} bytes não pertencem a nenhum quadro de áudio nem a etiqueta conhecida.")));
            }
        }
        pos += n as u64;
    }

    for (lista, total, code) in [(estranhos, n_estranhos, "MP3-DADOS-NAO-RECONHECIDOS"), (mudancas, n_mudancas, "MP3-PARAMETROS-MUDAM")] {
        let (mostrados, ultimo) = (lista.len(), lista.last().map_or(0, |i| i.0));
        for (offset, message) in lista {
            diags.push(Diagnostic { severity: Severity::Warning, code: code.into(), message, offset });
        }
        if total > mostrados {
            diags.push(Diagnostic { severity: Severity::Warning, code: code.into(), message: format!("… e mais {} ocorrências do mesmo tipo adiante.", total - mostrados), offset: ultimo });
        }
    }
    // O codificador declara quantos quadros gravou. Conforme o programa, a
    // contagem inclui ou não o próprio quadro do cabeçalho Xing/Info.
    if let Some(d) = declarados {
        if tem_xing && d != n_quadros && d + 1 != n_quadros {
            let offset = root.iter().find(|n| n.name == "frame").map_or(0, |n| n.offset);
            diags.push(Diagnostic {
                severity: Severity::Warning,
                code: "MP3-CONTAGEM-DIVERGENTE".into(),
                message: format!("O cabeçalho do codificador declara {d} quadros, mas o arquivo tem {n_quadros}: o áudio foi cortado, estendido ou reunido depois de codificado, ou o arquivo está incompleto."),
                offset,
            });
        }
    }
    diags.sort_by_key(|d| d.offset);
    let mut file = ParsedFile { format: "MP3".into(), size: len, root, diagnostics: diags };
    file.finalize();
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Quadro MPEG-1 camada III, 128 kbit/s, 44,1 kHz, estéreo: 417 bytes.
    fn quadro(conteudo: u8) -> Vec<u8> {
        let mut v = vec![0xFF, 0xFB, 0x90, 0x00];
        v.resize(417, conteudo);
        v
    }

    fn quadro_xing(quadros: u32) -> Vec<u8> {
        let mut v = quadro(0);
        let x = [&b"Xing"[..], &[0, 0, 0, 0x0F], &quadros.to_be_bytes(), &[0, 0, 0x10, 0], &[0u8; 100][..], &[0, 0, 0, 80], b"LAME3.100"].concat();
        v[36..36 + x.len()].copy_from_slice(&x);
        v
    }

    fn id3(quadros: &[(&str, &[u8])]) -> Vec<u8> {
        let corpo: Vec<u8> = quadros.iter().flat_map(|(id, c)| [id.as_bytes(), &(c.len() as u32).to_be_bytes(), &[0, 0], c].concat()).collect();
        let n = corpo.len() + 20; // com preenchimento
        let mut v = [&b"ID3"[..], &[3, 0, 0], &[(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F]].concat();
        v.extend(corpo);
        v.resize(10 + n, 0);
        v
    }

    fn mp3(n: u32, declarados: u32) -> Vec<u8> {
        let tsse = [&[0][..], b"Lavf62.12.101"].concat();
        let tit = [&[1, 0xFF, 0xFE][..], &"Olá".encode_utf16().flat_map(|u| u.to_le_bytes()).collect::<Vec<u8>>()].concat();
        let mut v = id3(&[("TSSE", &tsse), ("TIT2", &tit)]);
        v.extend(quadro_xing(declarados));
        for i in 0..n {
            v.extend(quadro(i as u8 + 1));
        }
        let mut tag = b"TAG".to_vec();
        tag.extend_from_slice(b"Titulo");
        tag.resize(128, 0);
        v.extend(tag);
        v
    }

    fn codigos(f: &ParsedFile) -> Vec<&str> {
        f.diagnostics.iter().map(|d| d.code.as_str()).collect()
    }

    #[test]
    fn etiquetas_quadros_e_xing() {
        let data = mp3(5, 5);
        let f = crate::parse(&data);
        assert_eq!(f.format, "MP3");
        assert_eq!(f.diagnostics, vec![]);
        assert_eq!(f.root.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["ID3v2", "frame", "frame", "frame", "frame", "frame", "frame", "ID3v1"]);
        let t = |p: &str, c: &str| f.find(p).unwrap().field(c).unwrap().value.to_string();
        assert_eq!(t("ID3v2", "version"), "2.3.0");
        assert_eq!(t("ID3v2/TSSE", "value"), "Lavf62.12.101");
        assert_eq!(t("ID3v2/TIT2", "value"), "Olá");
        assert_eq!(t("frame[1]", "bitrate_kbps"), "128");
        assert_eq!(t("frame[1]", "sample_rate"), "44100");
        assert_eq!(t("frame[1]/Xing", "frames"), "5");
        assert_eq!(t("frame[1]/Xing", "encoder"), "LAME3.100");
        assert_eq!(f.find("frame[2]").unwrap().size, 417);
        assert_eq!(t("ID3v1", "title"), "Titulo");
        let fim = f.find("ID3v1").unwrap();
        assert_eq!(fim.offset + fim.size, data.len() as u64);
        // Sem ID3: detectado pelos dois primeiros quadros.
        assert_eq!(crate::parse(&[quadro(1), quadro(2)].concat()).format, "MP3");
        assert_eq!(crate::parse(&quadro(1)[..100]).format, "desconhecido");
    }

    #[test]
    fn cortes_e_juncoes() {
        // O codificador declarou 9 quadros, mas restam 5: áudio cortado depois de codificado.
        let f = crate::parse(&mp3(5, 9));
        assert_eq!(codigos(&f), ["MP3-CONTAGEM-DIVERGENTE"]);
        assert!(f.diagnostics[0].message.contains("declara 9 quadros, mas o arquivo tem 6"));
        // A contagem pode incluir ou não o quadro do cabeçalho: nenhuma das duas é divergência.
        assert_eq!(crate::parse(&mp3(5, 6)).diagnostics, vec![]);

        // Dois arquivos reunidos: segunda etiqueta ID3 no meio, e taxa de amostragem diferente.
        let mut q48 = vec![0xFF, 0xFB, 0x94, 0x00];
        q48.resize(384, 7);
        let junto = [quadro(1), quadro(2), id3(&[("TSSE", b"\0x")]), q48.clone(), q48].concat();
        let f = crate::parse(&junto);
        assert_eq!(codigos(&f), ["MP3-ETIQUETA-NO-MEIO", "MP3-PARAMETROS-MUDAM"]);

        // Lixo entre quadros e quadro final truncado.
        let lixo = [quadro(1), quadro(1), vec![0x12; 9], quadro(2), quadro(3)[..200].to_vec()].concat();
        let f = crate::parse(&lixo);
        assert_eq!(f.diagnostics.iter().map(|d| (d.code.as_str(), d.offset)).collect::<Vec<_>>(), [("MP3-DADOS-NAO-RECONHECIDOS", 834), ("MP3-QUADRO-TRUNCADO", 1260)]);
        assert_eq!(f.root.len(), 4);
    }

    #[test]
    fn nenhum_prefixo_ou_byte_corrompido_causa_panico() {
        let data = mp3(2, 2);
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
