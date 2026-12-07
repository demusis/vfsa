//! Vídeo H.264/H.265 fora de um contêiner conhecido.
//!
//! Dois casos:
//! - fluxo elementar (`.264`, `.h264`, `.265`, `.hevc`): o arquivo é só a
//!   sequência de unidades NAL separadas por códigos de início;
//! - formato não reconhecido (em geral, proprietário de gravador) que traz o
//!   vídeo com códigos de início no meio dos seus próprios cabeçalhos. As
//!   unidades são localizadas, mas o que há entre elas não é interpretado:
//!   os bytes de cabeçalho do contêiner ficam contados no fim da unidade
//!   anterior.

use crate::model::{Diagnostic, Node, ParsedFile, Severity};
use crate::nal::{self, Codec};

/// Limite de unidades detalhadas por arquivo (memória).
const MAX_UNIDADES: usize = 600_000;
/// Até onde procurar o primeiro conjunto de parâmetros em formato desconhecido.
const JANELA_DE_BUSCA: u64 = 4 << 20;
/// Mínimo de unidades para aceitar que há mesmo um fluxo embutido.
const MINIMO_EMBUTIDO: usize = 8;

fn nome(c: Codec) -> &'static str {
    match c {
        Codec::H264 => "H.264",
        Codec::H265 => "H.265",
    }
}

/// Codec indicado pelo primeiro conjunto de parâmetros (SPS do H.264 ou VPS
/// do H.265) na janela inicial do arquivo.
fn codec_na_janela(data: &[u8]) -> Option<Codec> {
    let janela = &data[..(data.len() as u64).min(JANELA_DE_BUSCA) as usize];
    janela.windows(4).find_map(|w| match w {
        [0, 0, 1, b] if b & 0x9F == 0x07 => Some(Codec::H264),
        [0, 0, 1, 0x40] => Some(Codec::H265),
        _ => None,
    })
}

/// O arquivo começa por um código de início e traz parâmetros do codec logo
/// adiante (antes deles pode haver um delimitador ou um SEI).
pub fn detect(data: &[u8]) -> bool {
    (data.starts_with(&[0, 0, 0, 1]) || data.starts_with(&[0, 0, 1])) && codec_na_janela(data).is_some()
}

pub fn parse(data: &[u8]) -> ParsedFile {
    let len = data.len() as u64;
    let codec = codec_na_janela(data).unwrap_or(Codec::H264);
    let root = nal::annex_b_ate(data, 0, len, codec, MAX_UNIDADES);
    let mut diags = Vec::new();
    limite(&root, &mut diags);
    let mut file = ParsedFile { format: format!("{} (fluxo elementar)", nome(codec)), size: len, root, diagnostics: diags };
    file.finalize();
    file
}

fn limite(root: &[Node], diags: &mut Vec<Diagnostic>) {
    if root.len() >= MAX_UNIDADES {
        diags.push(Diagnostic {
            severity: Severity::Info,
            code: "NAL-ANALISE-LIMITADA".into(),
            message: format!("Só as primeiras {MAX_UNIDADES} unidades NAL foram detalhadas."),
            offset: root.last().map_or(0, |n| n.offset),
        });
    }
}

/// Procura um fluxo H.264/H.265 com códigos de início dentro de um arquivo de
/// formato não reconhecido. Exige parâmetros (SPS e PPS) e quadros, para não
/// tomar coincidências de bytes por vídeo.
pub fn embutido(data: &[u8]) -> Option<ParsedFile> {
    let len = data.len() as u64;
    let codec = codec_na_janela(data)?;
    let root = nal::annex_b_ate(data, 0, len, codec, MAX_UNIDADES);
    let tem = |nomes: &[&str]| root.iter().any(|n| nomes.contains(&n.name.as_str()) || n.name.starts_with("slice") && nomes.contains(&"slice"));
    if root.len() < MINIMO_EMBUTIDO || !tem(&["SPS"]) || !tem(&["PPS"]) || !tem(&["IDR", "CRA", "slice"]) {
        return None;
    }
    let primeiro = root[0].offset;
    let mut diags = vec![Diagnostic {
        severity: Severity::Info,
        code: "FLUXO-EMBUTIDO".into(),
        message: format!(
            "Formato de contêiner não reconhecido. Foram localizadas {} unidades NAL de {} por códigos de início, a primeira em 0x{primeiro:X}. Os cabeçalhos do contêiner entre elas não foram interpretados e estão contados no fim da unidade anterior.",
            root.len(),
            nome(codec)
        ),
        offset: primeiro,
    }];
    limite(&root, &mut diags);
    let mut file = ParsedFile { format: format!("{} embutido (contêiner não reconhecido)", nome(codec)), size: len, root, diagnostics: diags };
    file.finalize();
    Some(file)
}

/// Formatos conhecidos pela assinatura inicial, sem leitor estrutural no VFSA.
pub fn assinatura(data: &[u8]) -> Option<&'static str> {
    let ini = |s: &[u8]| data.starts_with(s);
    Some(match () {
        _ if ini(&[0x89, b'P', b'N', b'G']) => "imagem PNG",
        _ if ini(b"GIF8") => "imagem GIF",
        _ if ini(b"II*\0") || ini(b"MM\0*") => "imagem TIFF (ou formato RAW de câmera baseado em TIFF)",
        _ if ini(b"BM") && data.len() > 14 => "imagem BMP",
        _ if ini(b"fLaC") => "áudio FLAC",
        _ if ini(b"#!AMR") => "áudio AMR",
        _ if ini(&[0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11]) => "ASF (WMV/WMA)",
        _ if ini(b"FLV\x01") => "vídeo Flash (FLV)",
        _ if ini(b".RMF") => "RealMedia",
        _ if ini(&[0, 0, 1, 0xB3]) => "fluxo elementar de vídeo MPEG-1/2",
        _ if ini(&[0x0B, 0x77]) => "áudio AC-3",
        _ if data.len() > 2 && data[0] == 0xFF && data[1] & 0xF6 == 0xF0 => "áudio AAC (ADTS)",
        _ if ini(b"MThd") => "MIDI",
        _ if ini(b"PK\x03\x04") => "arquivo ZIP (ou documento baseado em ZIP)",
        _ if ini(b"Rar!") => "arquivo RAR",
        _ if ini(&[b'7', b'z', 0xBC, 0xAF]) => "arquivo 7-Zip",
        _ if ini(b"%PDF") => "documento PDF",
        _ if ini(b"MZ") => "executável do Windows",
        _ if ini(b"SQLite format 3") => "banco de dados SQLite",
        _ if ini(b"HKMI") || ini(b"4HKH") => "gravação Hikvision (variante sem leitor)",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fluxo(n: usize) -> Vec<u8> {
        let mut v = [&[0, 0, 0, 1, 0x67, 66, 0, 30][..], &[0, 0, 0, 1, 0x68, 1], &[0, 0, 0, 1, 0x65, 0x88, 0x80, 7]].concat();
        for _ in 0..n {
            v.extend([0, 0, 0, 1, 0x41, 0x98, 0x12, 0x34]);
        }
        v
    }

    #[test]
    fn fluxo_elementar() {
        let data = fluxo(3);
        let f = crate::parse(&data);
        assert_eq!(f.format, "H.264 (fluxo elementar)");
        assert_eq!(f.diagnostics, vec![]);
        assert_eq!(f.root.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["SPS", "PPS", "IDR", "slice_P", "slice_P", "slice_P"]);
        let ultimo = f.root.last().unwrap();
        assert_eq!(ultimo.offset + ultimo.size, data.len() as u64);
    }

    #[test]
    fn video_embutido_em_formato_desconhecido() {
        // Cabeçalho proprietário antes do fluxo e entre os quadros.
        let mut data = b"DVRX\x01\x02\x03\x04cabecalho proprietario".to_vec();
        let inicio = data.len() as u64;
        data.extend(fluxo(8));
        let f = crate::parse(&data);
        assert_eq!(f.format, "H.264 embutido (contêiner não reconhecido)");
        assert_eq!((f.diagnostics[0].code.as_str(), f.diagnostics[0].offset), ("FLUXO-EMBUTIDO", inicio));
        assert_eq!(f.root.len(), 11);
        assert_eq!(f.root[0].name, "SPS");
        // Poucas unidades, ou sem parâmetros, não bastam.
        let mut pouco = b"DVRX....".to_vec();
        pouco.extend(fluxo(1));
        assert_eq!(crate::parse(&pouco).format, "desconhecido");
        let so_fatias: Vec<u8> = b"DVRX....".iter().copied().chain((0..20).flat_map(|_| [0, 0, 0, 1, 0x41, 0x98, 0x12])).collect();
        assert_eq!(crate::parse(&so_fatias).format, "desconhecido");
    }

    #[test]
    fn formato_identificado_pela_assinatura() {
        let f = crate::parse(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
        assert_eq!(f.format, "desconhecido");
        assert_eq!(f.diagnostics[0].code, "FORMATO-IDENTIFICADO");
        assert!(f.diagnostics[0].message.contains("imagem PNG"));
        assert_eq!(crate::parse(b"qualquer coisa").diagnostics[0].code, "FORMATO-NAO-RECONHECIDO");
        assert_eq!(assinatura(b"fLaC\0\0\0\x22"), Some("áudio FLAC"));
        assert_eq!(assinatura(b""), None);
    }
}
