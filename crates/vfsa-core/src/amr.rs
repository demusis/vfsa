//! Parser estrutural de áudio AMR (narrowband e wideband) em arquivo `.amr`.
//!
//! O arquivo é uma marca de texto ("#!AMR\n" ou "#!AMR-WB\n") seguida de
//! quadros no formato de armazenamento da RFC 4867: um byte de cabeçalho
//! (P, FT de 4 bits, Q, P, P) e os bytes de fala, cujo número depende só do
//! tipo de quadro (FT). As variantes multicanal só são reconhecidas.

use crate::model::{Diagnostic, Field, Node, ParsedFile, Severity, Value};

const MAX_QUADROS: usize = 300_000;
const MAX_POR_TIPO: usize = 50;

const NB: &[u8] = b"#!AMR\n";
const WB: &[u8] = b"#!AMR-WB\n";
const NB_MC: &[u8] = b"#!AMR_MC1.0\n";
const WB_MC: &[u8] = b"#!AMR-WB_MC1.0\n";

/// Bytes de fala por FT (sem o byte de cabeçalho); `None` = FT reservado.
const BYTES_NB: [Option<u8>; 16] =
    [Some(12), Some(13), Some(15), Some(17), Some(19), Some(20), Some(26), Some(31), Some(5), None, None, None, None, None, None, Some(0)];
const BYTES_WB: [Option<u8>; 16] =
    [Some(17), Some(23), Some(32), Some(36), Some(40), Some(46), Some(50), Some(58), Some(60), Some(5), None, None, None, None, Some(0), Some(0)];
const KBPS_NB: [&str; 8] = ["4,75", "5,15", "5,90", "6,70", "7,40", "7,95", "10,2", "12,2"];
const KBPS_WB: [&str; 9] = ["6,60", "8,85", "12,65", "14,25", "15,85", "18,25", "19,85", "23,05", "23,85"];

pub fn detect(data: &[u8]) -> bool {
    [NB, WB, NB_MC, WB_MC].iter().any(|m| data.starts_with(m))
}

fn field(name: impl Into<String>, value: Value, offset: u64, size: u64, note: Option<String>) -> Field {
    Field { name: name.into(), value, offset, size, note }
}

fn modo(wb: bool, ft: u8) -> String {
    let (kbps, sid): (&[&str], u8) = if wb { (&KBPS_WB, 9) } else { (&KBPS_NB, 8) };
    match ft {
        15 => "sem dados".into(),
        14 if wb => "quadro de fala perdido".into(),
        f if f == sid => "SID (ruído de conforto)".into(),
        f if (f as usize) < kbps.len() => format!("{} kbit/s", kbps[f as usize]),
        _ => "reservado".into(),
    }
}

pub fn parse(data: &[u8]) -> ParsedFile {
    let len = data.len() as u64;
    let mut diags: Vec<Diagnostic> = Vec::new();
    let (magic, wb, multicanal) = if data.starts_with(WB_MC) {
        (WB_MC, true, true)
    } else if data.starts_with(NB_MC) {
        (NB_MC, false, true)
    } else if data.starts_with(WB) {
        (WB, true, false)
    } else {
        (NB, false, false)
    };
    let mut pos = magic.len() as u64;
    let variante = format!("{}{}", if wb { "AMR-WB" } else { "AMR-NB" }, if multicanal { " multicanal" } else { "" });
    let mut root = vec![Node {
        id: 0,
        name: "cabecalho".into(),
        path: String::new(),
        offset: 0,
        size: pos,
        header_size: pos,
        fields: vec![field("magic", Value::Text(String::from_utf8_lossy(magic).trim_end().to_string()), 0, pos, None), field("variant", Value::Text(variante), 0, pos, None)],
        children: Vec::new(),
    }];

    if multicanal {
        diags.push(Diagnostic {
            severity: Severity::Info,
            code: "AMR-MULTICANAL-NAO-DETALHADO".into(),
            message: "Arquivo AMR multicanal: o formato foi reconhecido, mas os quadros não são detalhados pelo VFSA.".into(),
            offset: pos,
        });
        let mut file = ParsedFile { format: "AMR".into(), size: len, root, diagnostics: diags };
        file.finalize();
        return file;
    }

    let tabela = if wb { &BYTES_WB } else { &BYTES_NB };
    let mut contagem = [0u64; 16];
    let (mut n_quadros, mut ultimo_modo, mut mudancas, mut primeira_mudanca) = (0u64, None::<u8>, 0u64, 0u64);
    let (mut preench, mut n_preench) = (Vec::<(u64, String)>::new(), 0usize);
    let mut limite_em = None::<u64>;
    while pos < len {
        let b = data[pos as usize];
        let (ft, q, pad) = ((b >> 3) & 0xF, (b >> 2) & 1, b & 0x83);
        let Some(dados) = tabela[ft as usize] else {
            diags.push(Diagnostic {
                severity: Severity::Error,
                code: "AMR-MODO-RESERVADO".into(),
                message: format!("O byte 0x{b:02X} em 0x{pos:X} indica o tipo de quadro {ft}, reservado: sincronismo perdido ou dados que não são AMR. Os {} bytes restantes não foram interpretados.", len - pos),
                offset: pos,
            });
            break;
        };
        let total = 1 + dados as u64;
        let truncado = pos + total > len;
        let size = if truncado { len - pos } else { total };
        if truncado {
            diags.push(Diagnostic {
                severity: Severity::Error,
                code: "AMR-QUADRO-TRUNCADO".into(),
                message: format!("O quadro em 0x{pos:X} (FT {ft}) deveria ter {total} bytes, mas só há {size} disponíveis."),
                offset: pos,
            });
        }
        if pad != 0 {
            n_preench += 1;
            if preench.len() < MAX_POR_TIPO {
                preench.push((pos, format!("Os bits de preenchimento do cabeçalho do quadro em 0x{pos:X} valem 0x{pad:02X}; a norma exige zero. Pode indicar escritor não conforme ou perda de sincronismo.")));
            }
        }
        contagem[ft as usize] += 1;
        // Só os modos de fala: SID e "sem dados" alternam normalmente com eles.
        if ft < if wb { 9 } else { 8 } {
            if ultimo_modo.is_some_and(|a| a != ft) {
                mudancas += 1;
                if primeira_mudanca == 0 {
                    primeira_mudanca = pos;
                }
            }
            ultimo_modo = Some(ft);
        }
        n_quadros += 1;
        if root.len() < MAX_QUADROS {
            root.push(Node {
                id: 0,
                name: "frame".into(),
                path: String::new(),
                offset: pos,
                size,
                header_size: 1,
                fields: vec![
                    field("frame_type", Value::UInt(ft as u64), pos, 1, Some(modo(wb, ft))),
                    field("quality", Value::UInt(q as u64), pos, 1, Some(if q == 1 { "quadro bom" } else { "quadro ruim ou danificado" }.into())),
                    field("padding", Value::UInt(pad as u64), pos, 1, (pad != 0).then(|| "deveria ser zero".into())),
                ],
                children: Vec::new(),
            });
        } else if limite_em.is_none() {
            limite_em = Some(pos);
        }
        pos += size;
    }

    if let Some(o) = limite_em {
        diags.push(Diagnostic { severity: Severity::Info, code: "AMR-ANALISE-LIMITADA".into(), message: format!("Só os primeiros {MAX_QUADROS} quadros foram detalhados; o restante foi contado no resumo."), offset: o });
    }
    let (mostrados, ultimo) = (preench.len(), preench.last().map_or(0, |i| i.0));
    for (offset, message) in preench {
        diags.push(Diagnostic { severity: Severity::Warning, code: "AMR-PREENCHIMENTO-NAO-NULO".into(), message, offset });
    }
    if n_preench > mostrados {
        diags.push(Diagnostic { severity: Severity::Warning, code: "AMR-PREENCHIMENTO-NAO-NULO".into(), message: format!("… e mais {} ocorrências do mesmo tipo adiante.", n_preench - mostrados), offset: ultimo });
    }
    if mudancas > 0 {
        diags.push(Diagnostic {
            severity: Severity::Info,
            code: "AMR-MODO-MUDA".into(),
            message: format!("A taxa de bits muda {mudancas} vez(es) ao longo do arquivo (a primeira em 0x{primeira_mudanca:X}). É normal em codificação adaptativa; trechos de gravações diferentes também produzem esse traço."),
            offset: primeira_mudanca,
        });
    }
    if n_quadros > 0 {
        let mut fields = vec![field("total_frames", Value::UInt(n_quadros), pos, 0, None)];
        for (ft, n) in contagem.iter().enumerate().filter(|(_, n)| **n > 0) {
            fields.push(field(format!("frames_FT{ft}"), Value::UInt(*n), pos, 0, Some(modo(wb, ft as u8))));
        }
        root.push(Node { id: 0, name: "resumo_modos".into(), path: String::new(), offset: pos, size: 0, header_size: 0, fields, children: Vec::new() });
    }
    diags.sort_by_key(|d| d.offset);
    let mut file = ParsedFile { format: "AMR".into(), size: len, root, diagnostics: diags };
    file.finalize();
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Quadro NB: cabeçalho com Q=1 e `dados` bytes de fala.
    fn quadro_nb(ft: u8, dados: usize) -> Vec<u8> {
        let mut v = vec![(ft << 3) | 4];
        v.extend((0..dados).map(|i| 0x20 + i as u8));
        v
    }

    fn amr() -> Vec<u8> {
        [NB.to_vec(), quadro_nb(7, 31), quadro_nb(7, 31), quadro_nb(0, 12), quadro_nb(8, 5), quadro_nb(15, 0)].concat()
    }

    fn codigos(f: &ParsedFile) -> Vec<&str> {
        f.diagnostics.iter().map(|d| d.code.as_str()).collect()
    }

    #[test]
    fn quadros_modos_e_resumo() {
        let data = amr();
        let f = crate::parse(&data);
        assert_eq!(f.format, "AMR");
        assert_eq!(codigos(&f), ["AMR-MODO-MUDA"]);
        assert_eq!(f.root.iter().filter(|n| n.name == "frame").count(), 5);
        let q = f.find("frame[1]").unwrap();
        assert_eq!((q.offset, q.size), (6, 32));
        assert_eq!(q.field("frame_type").unwrap().note.as_deref(), Some("12,2 kbit/s"));
        assert_eq!(f.find("frame[5]").unwrap().size, 1);
        let r = f.find("resumo_modos").unwrap();
        assert_eq!(r.field("total_frames").unwrap().value, Value::UInt(5));
        assert_eq!(r.field("frames_FT7").unwrap().value, Value::UInt(2));
        assert_eq!(r.offset, data.len() as u64);
        // Wideband.
        let wb = [WB.to_vec(), vec![(2 << 3) | 4], vec![1; 32], vec![(9 << 3) | 4], vec![1; 5]].concat();
        let f = crate::parse(&wb);
        assert_eq!((f.format.as_str(), f.diagnostics.len()), ("AMR", 0));
        assert_eq!(f.find("cabecalho").unwrap().field("variant").unwrap().value.to_string(), "AMR-WB");
        assert_eq!(f.find("frame[2]").unwrap().field("frame_type").unwrap().note.as_deref(), Some("SID (ruído de conforto)"));
        // Multicanal: só reconhecido.
        let mc = [NB_MC.to_vec(), vec![0, 0, 0, 2], vec![0x3C; 40]].concat();
        let f = crate::parse(&mc);
        assert_eq!((f.format.as_str(), codigos(&f), f.root.len()), ("AMR", vec!["AMR-MULTICANAL-NAO-DETALHADO"], 1));
    }

    #[test]
    fn defeitos() {
        let data = amr();
        // Truncado no meio de um quadro.
        let f = crate::parse(&data[..data.len() - 5]);
        assert_eq!(f.diagnostics.iter().find(|d| d.code == "AMR-QUADRO-TRUNCADO").map(|d| d.offset), Some(83));
        // Preenchimento não nulo.
        let mut d = data.clone();
        d[6] |= 0x01;
        let f = crate::parse(&d);
        assert_eq!(codigos(&f), ["AMR-PREENCHIMENTO-NAO-NULO", "AMR-MODO-MUDA"]);
        // Modo reservado.
        let mut d = data.clone();
        d[6 + 32] = (10 << 3) | 4;
        let f = crate::parse(&d);
        assert_eq!(f.diagnostics[0].code, "AMR-MODO-RESERVADO");
        assert_eq!(f.diagnostics[0].offset, 38);
        assert_eq!(f.root.iter().filter(|n| n.name == "frame").count(), 1);
    }

    #[test]
    fn nenhum_prefixo_ou_byte_corrompido_causa_panico() {
        let data = amr();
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
