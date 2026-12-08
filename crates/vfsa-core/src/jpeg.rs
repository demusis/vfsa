//! Parser estrutural de JPEG (JFIF/Exif).
//!
//! O arquivo é uma sequência de segmentos: marcador `FF xx` e, na maioria
//! deles, um tamanho de 16 bits. Depois do segmento SOS vêm os dados
//! comprimidos, até o próximo marcador. Os metadados Exif (segmento APP1)
//! são um arquivo TIFF embutido, cujos diretórios viram nós filhos com um
//! campo por etiqueta.

use crate::model::{Diagnostic, Field, Node, ParsedFile, Severity, Value, BYTES_PREVIEW};
use crate::reader::as_text;

const MAX_ENTRADAS_IFD: u64 = 512;

pub fn detect(data: &[u8]) -> bool {
    data.starts_with(&[0xFF, 0xD8, 0xFF])
}

fn field(name: impl Into<String>, value: Value, offset: u64, size: u64, note: Option<String>) -> Field {
    Field { name: name.into(), value, offset, size, note }
}

fn be(b: &[u8]) -> u64 {
    b.iter().fold(0u64, |a, x| (a << 8) | *x as u64)
}

/// Texto de um valor ASCII do Exif. O NUL separa partes (o Copyright tem
/// duas) e termina o valor; o que vier depois de um NUL continua visível,
/// separado por `␀`, porque pode ser texto deixado ali de propósito. Quebras
/// de linha e tabulações viram espaço; outros caracteres de controle, `�`.
fn texto_ascii(v: &[u8]) -> String {
    let limpo: String = String::from_utf8_lossy(v)
        .chars()
        .take(4096)
        .map(|c| match c {
            '\0' => '\0',
            '\n' | '\r' | '\t' => ' ',
            c if c.is_control() => '\u{FFFD}',
            c => c,
        })
        .collect();
    limpo.split('\0').map(str::trim).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ␀ ")
}

fn bytes(b: &[u8]) -> Value {
    Value::Bytes(b[..b.len().min(BYTES_PREVIEW)].to_vec())
}

fn nome_marcador(m: u8) -> String {
    match m {
        0xD8 => "SOI".into(),
        0xD9 => "EOI".into(),
        0xC4 => "DHT".into(),
        0xDB => "DQT".into(),
        0xDD => "DRI".into(),
        0xDA => "SOS".into(),
        0xFE => "COM".into(),
        0xC0..=0xCF => format!("SOF{}", m - 0xC0),
        0xE0..=0xEF => format!("APP{}", m - 0xE0),
        0xD0..=0xD7 => format!("RST{}", m - 0xD0),
        _ => format!("0xFF{m:02X}"),
    }
}

pub fn parse(data: &[u8]) -> ParsedFile {
    let len = data.len() as u64;
    let mut diags: Vec<Diagnostic> = Vec::new();
    let mut root = Vec::new();
    let mut pos = 0u64;
    let mut terminou = false;

    while pos < len {
        let r = &data[pos as usize..];
        if r[0] != 0xFF || r.len() < 2 {
            diags.push(Diagnostic { severity: Severity::Error, code: "JPEG-MARCADOR-INVALIDO".into(), message: format!("Esperado um marcador (0xFF), encontrado 0x{:02X}; análise interrompida.", r[0]), offset: pos });
            break;
        }
        // Bytes 0xFF de preenchimento antes do marcador.
        let fill = r.iter().take_while(|b| **b == 0xFF).count() - 1;
        let Some(&m) = r.get(fill + 1) else { break };
        let ini = pos + fill as u64;
        let nome = nome_marcador(m);
        let mut node = Node { id: 0, name: nome.clone(), path: String::new(), offset: ini, size: 2, header_size: 2, fields: Vec::new(), children: Vec::new() };
        if matches!(m, 0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7) {
            root.push(node);
            pos = ini + 2;
            if m == 0xD9 {
                terminou = true;
                break;
            }
            continue;
        }
        if ini + 4 > len {
            diags.push(Diagnostic { severity: Severity::Error, code: "JPEG-SEGMENTO-TRUNCADO".into(), message: format!("Segmento {nome} sem o campo de tamanho."), offset: ini });
            node.size = len - ini;
            root.push(node);
            pos = len;
            break;
        }
        let declarado = be(&data[(ini + 2) as usize..(ini + 4) as usize]);
        if declarado < 2 {
            diags.push(Diagnostic { severity: Severity::Error, code: "JPEG-MARCADOR-INVALIDO".into(), message: format!("Segmento {nome} declara tamanho {declarado}, menor que o mínimo; análise interrompida."), offset: ini });
            break;
        }
        let mut fim = ini + 2 + declarado;
        if fim > len {
            diags.push(Diagnostic { severity: Severity::Error, code: "JPEG-SEGMENTO-TRUNCADO".into(), message: format!("Segmento {nome} declara {declarado} bytes, mas só há {} disponíveis.", len - ini - 2), offset: ini });
            fim = len;
        }
        node.header_size = 4;
        let corpo = &data[(ini + 4) as usize..fim as usize];
        let base = ini + 4;
        segmento(&mut node, m, corpo, base, &mut diags);
        if m == 0xDA {
            // Dados comprimidos: até o próximo marcador que não seja FF00 nem RSTn.
            let resto = &data[fim as usize..];
            let n = resto.windows(2).position(|w| w[0] == 0xFF && !matches!(w[1], 0x00 | 0xD0..=0xD7 | 0xFF)).unwrap_or(resto.len());
            node.fields.push(field("scan_data_size", Value::UInt(n as u64), fim, n as u64, None));
            fim += n as u64;
        }
        node.size = fim - ini;
        root.push(node);
        pos = fim;
    }

    if !terminou {
        diags.push(Diagnostic { severity: Severity::Error, code: "JPEG-SEM-EOI".into(), message: "A imagem não termina com o marcador de fim (EOI): arquivo incompleto ou corrompido.".into(), offset: pos.min(len) });
    } else if pos < len {
        let r = &data[pos as usize..];
        let n = r.len();
        if r.iter().all(|b| *b == 0) {
            diags.push(Diagnostic { severity: Severity::Info, code: "JPEG-PREENCHIMENTO-ZEROS".into(), message: format!("{n} bytes zerados após o fim da imagem."), offset: pos });
        } else {
            let oque = if r.starts_with(&[0xFF, 0xD8, 0xFF]) {
                "começam com outra imagem JPEG (miniatura, imagem múltipla ou imagem anexada)"
            } else if r.len() > 8 && &r[4..8] == b"ftyp" {
                "começam com um vídeo MP4 (foto com movimento ou vídeo anexado)"
            } else {
                "de conteúdo não identificado"
            };
            diags.push(Diagnostic { severity: Severity::Warning, code: "JPEG-DADOS-APOS-EOI".into(), message: format!("{n} bytes após o fim da imagem, {oque}."), offset: pos });
        }
        root.push(Node { id: 0, name: "dados-apos-EOI".into(), path: String::new(), offset: pos, size: n as u64, header_size: 0, fields: vec![field("content", bytes(r), pos, n as u64, None)], children: Vec::new() });
    }

    jumbf_app11(data, &mut root, &mut diags);
    let mut file = ParsedFile { format: "JPEG".into(), size: len, root, diagnostics: diags };
    file.finalize();
    file
}

/// Metadados XMP: o texto e, se declarado, o programa que os gravou
/// (CreatorTool). `base` é o offset absoluto de `x`.
pub(crate) fn xmp(node: &mut Node, x: &[u8], base: u64) {
    let texto = String::from_utf8_lossy(x);
    for chave in ["CreatorTool"] {
        if let Some(i) = texto.find(chave) {
            let resto = &texto[i + chave.len()..];
            let v: String = resto.trim_start_matches(['>', '=', '"', '\'']).chars().take_while(|ch| !matches!(ch, '<' | '"' | '\'')).take(200).collect();
            if !v.is_empty() {
                node.fields.push(field(chave, Value::Text(v), base + i as u64, chave.len() as u64, None));
            }
        }
    }
    node.fields.push(field("xmp", Value::Text(texto.chars().take(4096).collect()), base, x.len() as u64, None));
}

/// Tabelas de quantização do Anexo K da ITU-T T.81, em ordem natural.
const LUMINANCIA: [u32; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103,
    121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];
const CROMINANCIA: [u32; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];
/// Posição na ordem natural do k-ésimo valor em ordem zigue-zague.
const ZIGUEZAGUE: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53,
    60, 61, 54, 47, 55, 62, 63,
];

/// Tabela que a libjpeg (`jpeg_set_quality`) gera da tabela-base para a qualidade `q`.
fn tabela_ijg(base: &[u32; 64], q: u32, max: u32) -> [u32; 64] {
    let escala = if q < 50 { 5000 / q } else { 200 - 2 * q };
    base.map(|b| ((b * escala + 50) / 100).clamp(1, max))
}

/// Qualidade IJG que melhor reproduz `zz` (valores em ordem zigue-zague):
/// (qualidade, exata, nome da tabela-base).
fn qualidade_ijg(zz: &[u32], max: u32) -> (u32, bool, &'static str) {
    let mut natural = [0u32; 64];
    for (k, v) in zz.iter().take(64).enumerate() {
        natural[ZIGUEZAGUE[k]] = *v;
    }
    let mut melhor = (u64::MAX, 50, "luminância");
    for (base, nome) in [(&LUMINANCIA, "luminância"), (&CROMINANCIA, "crominância")] {
        for q in 1..=100 {
            let erro: u64 = tabela_ijg(base, q, max).iter().zip(&natural).map(|(a, b)| a.abs_diff(*b) as u64).sum();
            if erro < melhor.0 {
                melhor = (erro, q, nome);
            }
        }
    }
    (melhor.1, melhor.0 == 0, melhor.2)
}

/// Conteúdo JUMBF (credenciais C2PA) em segmentos APP11 "JP" (ISO/IEC 19566-5):
/// cada segmento traz CI, En (instância da caixa), Z (ordem do segmento) e
/// repete o cabeçalho LBox/TBox da caixa; o conteúdo dos segmentos com o mesmo
/// En e TBox, na ordem de Z, forma a caixa inteira. O nó remontado fica como
/// filho do primeiro segmento, com offsets traduzidos para cada segmento.
fn jumbf_app11(data: &[u8], root: &mut [Node], diags: &mut Vec<Diagnostic>) {
    // (índice do nó, En, Z, TBox, início do conteúdo, fim)
    let mut segs: Vec<(usize, u64, u64, u64, usize, usize)> = Vec::new();
    for (k, n) in root.iter().enumerate() {
        let (ini, fim) = ((n.offset + 4) as usize, (n.offset + n.size) as usize);
        let Some(c) = data.get(ini..fim) else { continue };
        if n.name == "APP11" && c.starts_with(b"JP") && c.len() >= 16 {
            segs.push((k, be(&c[2..4]), be(&c[4..8]), be(&c[12..16]), ini, fim));
        }
    }
    let mut grupos: Vec<(u64, u64)> = segs.iter().map(|s| (s.1, s.3)).collect();
    grupos.sort();
    grupos.dedup();
    for (en, tbox) in grupos {
        let mut g: Vec<_> = segs.iter().filter(|s| s.1 == en && s.3 == tbox).collect();
        g.sort_by_key(|s| s.2);
        let (mut dados, mut partes) = (Vec::new(), Vec::new());
        let lbox = be(&data[g[0].4 + 8..g[0].4 + 12]);
        let declarado = match lbox {
            1 => data.get(g[0].4 + 16..g[0].4 + 24).map(be),
            0 => None,
            n => Some(n),
        };
        for (i, s) in g.iter().enumerate() {
            // Do segundo em diante, pula o cabeçalho repetido da caixa.
            let pulo = if i == 0 { 8 } else if lbox == 1 { 24 } else { 16 };
            if s.4 + pulo < s.5 {
                dados.extend_from_slice(&data[s.4 + pulo..s.5]);
                partes.push(((s.4 + pulo) as u64, (s.5 - s.4 - pulo) as u64));
            }
        }
        let sequencia = g.iter().enumerate().all(|(i, s)| s.2 == i as u64 + 1);
        if !sequencia || declarado.is_some_and(|d| d != dados.len() as u64) {
            diags.push(Diagnostic {
                severity: Severity::Warning,
                code: "JUMBF-INCOMPLETO".into(),
                message: format!(
                    "O conteúdo JUMBF dos segmentos APP11 (instância {en}) soma {} bytes em {} segmento(s){}{}.",
                    dados.len(),
                    g.len(),
                    declarado.map(|d| format!(", mas a caixa declara {d}")).unwrap_or_default(),
                    if sequencia { "" } else { "; a numeração dos segmentos tem falhas ou repetições" }
                ),
                offset: root[g[0].0].offset,
            });
        }
        let no = crate::c2pa::ler(&dados, &partes, diags);
        root[g[0].0].children.push(no);
    }
}

fn segmento(node: &mut Node, m: u8, c: &[u8], base: u64, diags: &mut Vec<Diagnostic>) {
    let f = &mut node.fields;
    match m {
        0xEB if c.starts_with(b"JP") && c.len() >= 16 => {
            f.push(field("identifier", Value::Text("JP".into()), base, 2, Some("JPEG XT: caixa JUMBF".into())));
            f.push(field("box_instance", Value::UInt(be(&c[2..4])), base + 2, 2, None));
            f.push(field("sequence", Value::UInt(be(&c[4..8])), base + 4, 4, None));
            f.push(field("LBox", Value::UInt(be(&c[8..12])), base + 8, 4, None));
            f.push(field("TBox", Value::Text(crate::isobmff::fourcc_str(&c[12..16])), base + 12, 4, None));
        }
        0xE0..=0xEF => {
            let id_len = c.iter().take(40).position(|b| *b == 0).unwrap_or(0);
            let id = String::from_utf8_lossy(&c[..id_len]).into_owned();
            if !id.is_empty() {
                f.push(field("identifier", Value::Text(id.clone()), base, id_len as u64, None));
            }
            match (m, id.as_str()) {
                (0xE0, "JFIF") if c.len() >= 14 => {
                    f.push(field("version", Value::Text(format!("{}.{:02}", c[5], c[6])), base + 5, 2, None));
                    f.push(field("density_units", Value::UInt(c[7] as u64), base + 7, 1, None));
                    f.push(field("x_density", Value::UInt(be(&c[8..10])), base + 8, 2, None));
                    f.push(field("y_density", Value::UInt(be(&c[10..12])), base + 10, 2, None));
                    f.push(field("thumbnail", Value::Text(format!("{}x{}", c[12], c[13])), base + 12, 2, None));
                }
                (0xE1, "Exif") if c.len() > 6 => exif(node, &c[6..], base + 6, diags),
                (0xE1, "http://ns.adobe.com/xap/1.0/") => xmp(node, &c[id_len + 1..], base + id_len as u64 + 1),
                (0xEE, "Adobe") if c.len() >= 12 => {
                    f.push(field("version", Value::UInt(be(&c[5..7])), base + 5, 2, None));
                    f.push(field("color_transform", Value::UInt(c[11] as u64), base + 11, 1, None));
                }
                _ => {}
            }
        }
        0xDB => {
            let mut i = 0usize;
            while i < c.len() {
                let (pq, tq) = (c[i] >> 4, c[i] & 0x0F);
                let n = if pq == 0 { 64 } else { 128 };
                let Some(t) = c.get(i + 1..i + 1 + n) else { break };
                let off = base + i as u64 + 1;
                f.push(field(format!("table[{tq}]"), bytes(t), off, n as u64, Some(format!("{} bits por valor, em ordem zigue-zague", if pq == 0 { 8 } else { 16 }))));
                // Campos calculados: apontam para a própria tabela.
                let (valores, max): (Vec<u32>, u32) = if pq == 0 { (t.iter().map(|v| *v as u32).collect(), 255) } else { (t.chunks_exact(2).map(|v| be(v) as u32).collect(), 32767) };
                let (q, exata, nome) = qualidade_ijg(&valores, max);
                let nota = if exata { format!("tabela {tq}: exata, tabela padrão de {nome} do Anexo K escalada pela libjpeg") } else { format!("tabela {tq}: aproximada (menor diferença), a tabela não é a padrão escalada") };
                f.push(field("qualidade_IJG", Value::UInt(q as u64), off, n as u64, Some(nota)));
                f.push(field("tabela_padrao", Value::Text(if exata { "sim" } else { "não" }.into()), off, n as u64, Some(format!("tabela {tq}"))));
                i += 1 + n;
            }
        }
        0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF if c.len() >= 6 => {
            f.push(field("precision", Value::UInt(c[0] as u64), base, 1, None));
            f.push(field("height", Value::UInt(be(&c[1..3])), base + 1, 2, None));
            f.push(field("width", Value::UInt(be(&c[3..5])), base + 3, 2, None));
            f.push(field("components", Value::UInt(c[5] as u64), base + 5, 1, None));
            for (k, comp) in c[6..].chunks_exact(3).take(c[5] as usize).enumerate() {
                f.push(field(format!("component[{k}]"), Value::Text(format!("id={} amostragem={}x{} tabela={}", comp[0], comp[1] >> 4, comp[1] & 0x0F, comp[2])), base + 6 + 3 * k as u64, 3, None));
            }
        }
        0xC4 => {
            let mut i = 0usize;
            let mut k = 0;
            while i + 17 <= c.len() {
                let total: usize = c[i + 1..i + 17].iter().map(|b| *b as usize).sum();
                let classe = if c[i] >> 4 == 0 { "DC" } else { "AC" };
                // Contagens maiores que o segmento: o campo cobre só o que existe.
                let cabe = (17 + total).min(c.len() - i);
                let nota = (cabe < 17 + total).then(|| "tabela truncada: as contagens declaram mais códigos do que o segmento contém".to_string());
                f.push(field(format!("table[{k}]"), Value::Text(format!("{classe} {} ({total} códigos)", c[i] & 0x0F)), base + i as u64, cabe as u64, nota));
                i += 17 + total;
                k += 1;
            }
        }
        0xDD if c.len() >= 2 => f.push(field("restart_interval", Value::UInt(be(&c[..2])), base, 2, None)),
        0xDA if !c.is_empty() => f.push(field("components", Value::UInt(c[0] as u64), base, 1, None)),
        0xFE => {
            let v = match as_text(c) {
                Some(t) => Value::Text(t),
                None => bytes(c),
            };
            f.push(field("comment", v, base, c.len() as u64, None));
        }
        _ => {}
    }
}

fn nome_etiqueta(ifd: &str, tag: u64) -> String {
    let n = match (ifd, tag) {
        ("GPS", 0) => "GPSVersionID",
        ("GPS", 1) => "GPSLatitudeRef",
        ("GPS", 2) => "GPSLatitude",
        ("GPS", 3) => "GPSLongitudeRef",
        ("GPS", 4) => "GPSLongitude",
        ("GPS", 5) => "GPSAltitudeRef",
        ("GPS", 6) => "GPSAltitude",
        ("GPS", 7) => "GPSTimeStamp",
        ("GPS", 0x1B) => "GPSProcessingMethod",
        ("GPS", 0x1D) => "GPSDateStamp",
        ("GPS", _) => "",
        (_, 0x0100) => "ImageWidth",
        (_, 0x0101) => "ImageLength",
        (_, 0x0103) => "Compression",
        (_, 0x010E) => "ImageDescription",
        (_, 0x010F) => "Make",
        (_, 0x0110) => "Model",
        (_, 0x0112) => "Orientation",
        (_, 0x011A) => "XResolution",
        (_, 0x011B) => "YResolution",
        (_, 0x0128) => "ResolutionUnit",
        (_, 0x0131) => "Software",
        (_, 0x0132) => "DateTime",
        (_, 0x013B) => "Artist",
        (_, 0x0201) => "JPEGInterchangeFormat",
        (_, 0x0202) => "JPEGInterchangeFormatLength",
        (_, 0x0213) => "YCbCrPositioning",
        (_, 0x8298) => "Copyright",
        (_, 0x8769) => "ExifIFD",
        (_, 0x8825) => "GPSInfo",
        (_, 0x829A) => "ExposureTime",
        (_, 0x829D) => "FNumber",
        (_, 0x8822) => "ExposureProgram",
        (_, 0x8827) => "ISOSpeedRatings",
        (_, 0x9000) => "ExifVersion",
        (_, 0x9003) => "DateTimeOriginal",
        (_, 0x9004) => "DateTimeDigitized",
        (_, 0x9010) => "OffsetTime",
        (_, 0x9011) => "OffsetTimeOriginal",
        (_, 0x9201) => "ShutterSpeedValue",
        (_, 0x9202) => "ApertureValue",
        (_, 0x9204) => "ExposureBiasValue",
        (_, 0x9207) => "MeteringMode",
        (_, 0x9209) => "Flash",
        (_, 0x920A) => "FocalLength",
        (_, 0x927C) => "MakerNote",
        (_, 0x9286) => "UserComment",
        (_, 0x9290) => "SubSecTime",
        (_, 0x9291) => "SubSecTimeOriginal",
        (_, 0xA001) => "ColorSpace",
        (_, 0xA002) => "PixelXDimension",
        (_, 0xA003) => "PixelYDimension",
        (_, 0xA005) => "InteropIFD",
        (_, 0xA402) => "ExposureMode",
        (_, 0xA403) => "WhiteBalance",
        (_, 0xA404) => "DigitalZoomRatio",
        (_, 0xA405) => "FocalLengthIn35mmFilm",
        (_, 0xA406) => "SceneCaptureType",
        (_, 0xA420) => "ImageUniqueID",
        (_, 0xA431) => "BodySerialNumber",
        (_, 0xA433) => "LensMake",
        (_, 0xA434) => "LensModel",
        _ => "",
    };
    if n.is_empty() {
        format!("0x{tag:04X}")
    } else {
        n.to_string()
    }
}

/// Lê o TIFF embutido no segmento Exif. `base` é o offset absoluto do TIFF.
pub(crate) fn exif(node: &mut Node, t: &[u8], base: u64, diags: &mut Vec<Diagnostic>) {
    let invalido = |diags: &mut Vec<Diagnostic>, m: &str| diags.push(Diagnostic { severity: Severity::Warning, code: "EXIF-INVALIDO".into(), message: m.into(), offset: base });
    let le = match t.get(..4) {
        Some([b'I', b'I', 0x2A, 0x00]) => true,
        Some([b'M', b'M', 0x00, 0x2A]) => false,
        _ => return invalido(diags, "Cabeçalho TIFF dos metadados Exif inválido."),
    };
    let num = |b: &[u8]| -> u64 {
        if le {
            b.iter().rev().fold(0u64, |a, x| (a << 8) | *x as u64)
        } else {
            be(b)
        }
    };
    node.fields.push(field("byte_order", Value::Text(if le { "II (little-endian)" } else { "MM (big-endian)" }.into()), base, 2, None));
    let Some(primeiro) = t.get(4..8).map(num) else { return };
    // (offset do diretório, nome)
    let mut fila = vec![(primeiro, "IFD0".to_string())];
    let mut vistos: Vec<u64> = Vec::new();
    let mut problemas = 0;
    while let Some((off, nome)) = fila.pop() {
        if off == 0 || vistos.contains(&off) || vistos.len() >= 8 {
            continue;
        }
        vistos.push(off);
        let Some(n) = t.get(off as usize..off as usize + 2).map(num) else {
            problemas += 1;
            continue;
        };
        let n = n.min(MAX_ENTRADAS_IFD);
        let tabela_fim = off + 2 + 12 * n;
        let mut ifd = Node { id: 0, name: nome.clone(), path: String::new(), offset: base + off, size: (tabela_fim + 4).min(t.len() as u64).saturating_sub(off), header_size: 2, fields: Vec::new(), children: Vec::new() };
        for i in 0..n {
            let e = (off + 2 + 12 * i) as usize;
            let Some(ent) = t.get(e..e + 12) else {
                problemas += 1;
                break;
            };
            let (tag, tipo, count) = (num(&ent[0..2]), num(&ent[2..4]), num(&ent[4..8]));
            let unidade = match tipo {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 => 4,
                5 | 10 | 12 => 8,
                _ => {
                    problemas += 1;
                    continue;
                }
            };
            let tam = unidade * count;
            let (voff, v) = if tam <= 4 {
                (e as u64 + 8, &ent[8..8 + tam as usize])
            } else {
                let o = num(&ent[8..12]);
                match t.get(o as usize..(o + tam) as usize) {
                    Some(v) => (o, v),
                    None => {
                        problemas += 1;
                        continue;
                    }
                }
            };
            let etiqueta = nome_etiqueta(&nome, tag);
            match tag {
                0x8769 => fila.push((num(v), "ExifIFD".into())),
                0x8825 => fila.push((num(v), "GPS".into())),
                _ => {}
            }
            let itens = |k: usize| -> Vec<&[u8]> { v.chunks_exact(unidade as usize).take(k).collect() };
            let valor = match tipo {
                2 => Value::Text(texto_ascii(v)),
                3 | 4 if count == 1 => Value::UInt(num(v)),
                3 | 4 if count <= 8 => Value::Text(itens(8).iter().map(|x| num(x).to_string()).collect::<Vec<_>>().join(" ")),
                9 if count == 1 => Value::Int(num(v) as u32 as i32 as i64),
                5 | 10 if count <= 4 => Value::Text(
                    itens(4)
                        .iter()
                        .map(|x| {
                            let (a, b) = (num(&x[..4]), num(&x[4..]));
                            if tipo == 10 {
                                format!("{}/{}", a as u32 as i32, b as u32 as i32)
                            } else {
                                format!("{a}/{b}")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
                7 => match as_text(v).filter(|s| s.len() == v.len()) {
                    Some(s) => Value::Text(s),
                    None => bytes(v),
                },
                _ => bytes(v),
            };
            ifd.fields.push(field(etiqueta, valor, base + voff, tam, None));
        }
        // O diretório seguinte ao IFD0 é o da miniatura (IFD1).
        if nome == "IFD0" {
            if let Some(prox) = t.get(tabela_fim as usize..tabela_fim as usize + 4).map(num) {
                fila.push((prox, "IFD1".into()));
            }
        }
        node.children.push(ifd);
    }
    node.children.sort_by_key(|n| n.offset);
    if problemas > 0 {
        invalido(diags, &format!("{problemas} entrada(s) dos metadados Exif apontam para fora do segmento ou têm tipo inválido."));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(m: u8, corpo: &[u8]) -> Vec<u8> {
        [&[0xFF, m][..], &((corpo.len() + 2) as u16).to_be_bytes(), corpo].concat()
    }

    /// TIFF little-endian com IFD0 (Make, Software, ExifIFD) e ExifIFD (DateTimeOriginal).
    fn tiff() -> Vec<u8> {
        let ent = |tag: u16, tipo: u16, count: u32, valor: u32| [&tag.to_le_bytes()[..], &tipo.to_le_bytes(), &count.to_le_bytes(), &valor.to_le_bytes()].concat();
        let mut t = [&b"II\x2A\x00"[..], &8u32.to_le_bytes()].concat();
        // IFD0 em 8: 3 entradas (2 + 36 + 4 = 42 bytes) -> dados a partir de 50.
        t.extend(3u16.to_le_bytes());
        t.extend(ent(0x010F, 2, 6, 50)); // Make "Canon\0"
        t.extend(ent(0x0131, 2, 20, 56)); // Software
        t.extend(ent(0x8769, 4, 1, 76)); // ExifIFD
        t.extend(0u32.to_le_bytes());
        t.extend(b"Canon\0");
        t.extend(b"Adobe Photoshop 25.0");
        // ExifIFD em 76: 2 entradas (2 + 24 + 4 = 30) -> dados em 106.
        t.extend(2u16.to_le_bytes());
        t.extend(ent(0x9003, 2, 20, 106));
        t.extend(ent(0x8827, 3, 1, 400));
        t.extend(0u32.to_le_bytes());
        t.extend(b"2026:12:07 14:17:05\0");
        t
    }

    fn jpeg() -> Vec<u8> {
        let app0 = seg(0xE0, &[&b"JFIF\0"[..], &[1, 2, 1, 0, 72, 0, 72, 0, 0]].concat());
        let app1 = seg(0xE1, &[&b"Exif\0\0"[..], &tiff()].concat());
        let dqt = seg(0xDB, &[&[0u8][..], &[16u8; 64]].concat());
        let sof = seg(0xC0, &[8, 0x04, 0x38, 0x07, 0x80, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        let sos = [seg(0xDA, &[3, 1, 0, 2, 0x11, 3, 0x11, 0, 63, 0]), vec![0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD0, 0x56]].concat();
        [vec![0xFF, 0xD8], app0, app1, dqt, sof, sos, vec![0xFF, 0xD9]].concat()
    }

    fn txt(f: &ParsedFile, p: &str, c: &str) -> String {
        f.find(p).unwrap_or_else(|| panic!("{p} ausente")).field(c).unwrap_or_else(|| panic!("{c} ausente")).value.to_string()
    }

    #[test]
    fn segmentos_e_exif() {
        let data = jpeg();
        let f = crate::parse(&data);
        assert_eq!(f.format, "JPEG");
        assert_eq!(f.diagnostics, vec![]);
        assert_eq!(f.root.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["SOI", "APP0", "APP1", "DQT", "SOF0", "SOS", "EOI"]);
        assert_eq!(txt(&f, "APP0", "version"), "1.02");
        assert_eq!(txt(&f, "APP1", "identifier"), "Exif");
        assert_eq!(txt(&f, "APP1/IFD0", "Make"), "Canon");
        assert_eq!(txt(&f, "APP1/IFD0", "Software"), "Adobe Photoshop 25.0");
        assert_eq!(txt(&f, "APP1/ExifIFD", "DateTimeOriginal"), "2026:12:07 14:17:05");
        assert_eq!(txt(&f, "APP1/ExifIFD", "ISOSpeedRatings"), "400");
        let soft = f.find("APP1/IFD0").unwrap().field("Software").unwrap();
        assert_eq!(&data[soft.offset as usize..(soft.offset + soft.size) as usize], b"Adobe Photoshop 25.0");
        assert_eq!(txt(&f, "SOF0", "width"), "1920");
        assert_eq!(txt(&f, "SOF0", "height"), "1080");
        assert_eq!(txt(&f, "SOF0", "component[0]"), "id=1 amostragem=2x2 tabela=0");
        assert_eq!(f.find("DQT").unwrap().field("table[0]").unwrap().size, 64);
        assert_eq!(txt(&f, "SOS", "scan_data_size"), "7");
        let eoi = f.find("EOI").unwrap();
        assert_eq!(eoi.offset + eoi.size, data.len() as u64);
    }

    #[test]
    fn texto_exif_depois_do_nul_continua_visivel() {
        assert_eq!(texto_ascii(b"Canon\0"), "Canon");
        assert_eq!(texto_ascii(b"Canon\0\0\0  "), "Canon");
        assert_eq!(texto_ascii(b"Fulano\0Editora\0"), "Fulano \u{2400} Editora");
        assert_eq!(texto_ascii(b"Camera\0Photoshop"), "Camera \u{2400} Photoshop");
        assert_eq!(texto_ascii(b"linha1\nlinha2\x01\0"), "linha1 linha2\u{FFFD}");
    }

    #[test]
    fn truncado_e_dados_anexados() {
        let data = jpeg();
        let f = crate::parse(&data[..data.len() - 2]);
        assert_eq!(f.diagnostics.iter().map(|d| d.code.as_str()).collect::<Vec<_>>(), ["JPEG-SEM-EOI"]);
        let f = crate::parse(&data[..30]);
        assert_eq!(f.diagnostics.iter().map(|d| d.code.as_str()).collect::<Vec<_>>(), ["JPEG-SEGMENTO-TRUNCADO", "JPEG-SEM-EOI"]);

        let fim = data.len() as u64;
        let f = crate::parse(&[data.clone(), jpeg()].concat());
        assert_eq!((f.diagnostics[0].code.as_str(), f.diagnostics[0].offset), ("JPEG-DADOS-APOS-EOI", fim));
        assert!(f.diagnostics[0].message.contains("outra imagem JPEG"));
        assert_eq!(f.find("dados-apos-EOI").unwrap().size, fim);
        let f = crate::parse(&[data.clone(), b"\0\0\0\x18ftypmp42".to_vec()].concat());
        assert!(f.diagnostics[0].message.contains("vídeo MP4"));
        let f = crate::parse(&[data, vec![0; 5]].concat());
        assert_eq!(f.diagnostics[0].code, "JPEG-PREENCHIMENTO-ZEROS");
    }

    #[test]
    fn xmp_e_exif_invalido() {
        let xmp = seg(0xE1, b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta><xmp:CreatorTool>Adobe Photoshop 25.0 (Windows)</xmp:CreatorTool></x:xmpmeta>");
        let f = crate::parse(&[vec![0xFF, 0xD8], xmp, vec![0xFF, 0xD9]].concat());
        assert_eq!(f.diagnostics, vec![]);
        assert_eq!(txt(&f, "APP1", "CreatorTool"), "Adobe Photoshop 25.0 (Windows)");
        let ruim = seg(0xE1, b"Exif\0\0XX\x2A\x00\x08\0\0\0");
        let f = crate::parse(&[vec![0xFF, 0xD8], ruim, vec![0xFF, 0xD9]].concat());
        assert_eq!(f.diagnostics.iter().map(|d| d.code.as_str()).collect::<Vec<_>>(), ["EXIF-INVALIDO"]);
    }

    /// DQT com a tabela-base `b` escalada pela libjpeg para `q`, em zigue-zague.
    fn dqt_ijg(tq: u8, b: &[u32; 64], q: u32) -> Vec<u8> {
        let nat = tabela_ijg(b, q, 255);
        [vec![tq], (0..64).map(|k| nat[ZIGUEZAGUE[k]] as u8).collect()].concat()
    }

    #[test]
    fn qualidade_das_tabelas_de_quantizacao() {
        let dqt = seg(0xDB, &[dqt_ijg(0, &LUMINANCIA, 75), dqt_ijg(1, &CROMINANCIA, 90)].concat());
        let f = crate::parse(&[vec![0xFF, 0xD8], dqt, vec![0xFF, 0xD9]].concat());
        assert_eq!(f.diagnostics, vec![]);
        let d = f.find("DQT").unwrap();
        let v = |c: &str| d.fields.iter().filter(|f| f.name == c).map(|f| f.value.to_string()).collect::<Vec<_>>();
        assert_eq!(v("qualidade_IJG"), ["75", "90"]);
        assert_eq!(v("tabela_padrao"), ["sim", "sim"]);
        let q = d.fields.iter().find(|f| f.name == "qualidade_IJG").unwrap();
        assert_eq!((q.offset, q.size), (d.field("table[0]").unwrap().offset, 64));
        assert!(q.note.as_deref().unwrap().contains("luminância"));
        // Tabela de luminância com qualidade 50 como aparece nos arquivos (zigue-zague).
        let zz = [
            16, 11, 12, 14, 12, 10, 16, 14, 13, 14, 18, 17, 16, 19, 24, 40, 26, 24, 22, 22, 24, 49, 35, 37, 29, 40, 58, 51, 61, 60, 57, 51, 56, 55, 64, 72, 92, 78, 64, 68, 87, 69, 55, 56, 80, 109, 81, 87, 95, 98, 103, 104,
            103, 62, 77, 113, 121, 112, 100, 120, 92, 101, 103, 99,
        ];
        assert_eq!(qualidade_ijg(&zz, 255), (50, true, "luminância"));
        // Tabela não padronizada (todos os valores 16): qualidade aproximada.
        let f = crate::parse(&jpeg());
        let d = f.find("DQT").unwrap();
        assert_eq!(d.field("tabela_padrao").unwrap().value.to_string(), "não");
        assert!(d.field("qualidade_IJG").unwrap().note.as_deref().unwrap().contains("aproximada"));
    }

    #[test]
    fn credenciais_c2pa_em_dois_segmentos_app11() {
        let a = crate::c2pa::tests::armazem();
        let corte = 40;
        let cab = |z: u32| [&b"JP"[..], &[0, 1], &z.to_be_bytes()].concat();
        let s1 = seg(0xEB, &[cab(1), a[..corte].to_vec()].concat());
        let s2 = seg(0xEB, &[cab(2), a[..8].to_vec(), a[corte..].to_vec()].concat());
        let data = [vec![0xFF, 0xD8], s1, s2, vec![0xFF, 0xD9]].concat();
        let f = crate::parse(&data);
        // O armazém de teste não é assinado: só a validação C2PA reclama.
        assert!(f.diagnostics.iter().all(|d| d.code.starts_with("C2PA-")), "{:?}", f.diagnostics);
        assert_eq!(txt(&f, "APP11[2]", "sequence"), "2");
        assert_eq!(txt(&f, "APP11[1]", "TBox"), "jumb");
        let c = f.find("APP11[1]/C2PA").expect("C2PA");
        assert_eq!(c.offset, 2 + 4 + 8);
        let g = c.field("claim_generator").unwrap();
        assert_eq!(g.value.to_string(), "Adobe Photoshop 26.0");
        // O texto está no segundo segmento; o offset aponta para ele no arquivo.
        assert_eq!(&data[g.offset as usize..(g.offset + g.size) as usize], b"Adobe Photoshop 26.0");
        // Sem o segundo segmento, o conteúdo fica incompleto.
        let s1 = seg(0xEB, &[cab(1), a[..corte].to_vec()].concat());
        let f = crate::parse(&[vec![0xFF, 0xD8], s1, vec![0xFF, 0xD9]].concat());
        assert!(f.diagnostics.iter().any(|d| d.code == "JUMBF-INCOMPLETO"), "{:?}", f.diagnostics);
    }

    #[test]
    fn nenhum_prefixo_ou_byte_corrompido_causa_panico() {
        let data = jpeg();
        for n in 0..=data.len() {
            let _ = crate::parse(&data[..n]);
        }
        for i in 0..data.len() {
            for x in [0xFF, 0x01, 0x80] {
                let mut d = data.clone();
                d[i] ^= x;
                let _ = crate::parse(&d);
            }
        }
    }
}
