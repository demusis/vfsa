//! Parser estrutural de imagens PNG (e APNG).
//!
//! Depois da assinatura de 8 bytes, o arquivo é uma sequência de chunks:
//! tamanho (4), tipo (4), dados e CRC-32 (4) do tipo mais os dados. Cada chunk
//! vira um nó, com o CRC conferido. Os chunks de dados (IDAT) consecutivos
//! além de um limite são reunidos em um nó-resumo.

use crate::ebml::crc32;
use crate::model::{Diagnostic, Field, Node, ParsedFile, Severity, Value};
use crate::reader::Cur;

const ASSINATURA: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
/// Quantos IDAT consecutivos ganham nó próprio; o resto é resumido.
const MAX_IDAT_DETALHADOS: u64 = 32;
/// Limite de nós por arquivo (memória).
const MAX_NOS: usize = 200_000;
const MAX_TEXTO: usize = 4096;

const CONHECIDOS: &[&[u8; 4]] = &[
    b"IHDR", b"PLTE", b"IDAT", b"IEND", b"tRNS", b"cHRM", b"gAMA", b"iCCP", b"sBIT", b"sRGB", b"cICP", b"mDCV", b"cLLI", b"bKGD", b"hIST",
    b"pHYs", b"sPLT", b"eXIf", b"tIME", b"tEXt", b"zTXt", b"iTXt", b"acTL", b"fcTL", b"fdAT",
];

pub fn detect(data: &[u8]) -> bool {
    data.starts_with(ASSINATURA)
}

fn field(name: impl Into<String>, value: Value, offset: u64, size: u64, note: Option<String>) -> Field {
    Field { name: name.into(), value, offset, size, note }
}

fn latin1(b: &[u8]) -> String {
    b.iter().map(|c| *c as char).take(MAX_TEXTO).collect()
}

fn utf8(b: &[u8]) -> String {
    String::from_utf8_lossy(b).chars().take(MAX_TEXTO).collect()
}

/// Lê um inteiro big-endian de `n` bytes e registra o campo.
fn put(f: &mut Vec<Field>, cur: &mut Cur, name: &str, n: u64, note: impl FnOnce(u64) -> Option<String>) -> Option<u64> {
    let off = cur.pos;
    let v = cur.uint_be(n)?;
    f.push(field(name, Value::UInt(v), off, n, note(v)));
    Some(v)
}

fn sem_nota(_: u64) -> Option<String> {
    None
}

fn centesimos(v: u64) -> Option<String> {
    Some(format!("{}", v as f64 / 100_000.0))
}

/// Campos específicos de cada tipo de chunk. `start..end` delimita os dados.
fn detalhar(tipo: &[u8], data: &[u8], start: u64, end: u64) -> Vec<Field> {
    let mut f = Vec::new();
    let mut cur = Cur::new(data, start, end);
    let _ = (|| -> Option<()> {
        match tipo {
            b"IHDR" => {
                put(&mut f, &mut cur, "width", 4, sem_nota)?;
                put(&mut f, &mut cur, "height", 4, sem_nota)?;
                put(&mut f, &mut cur, "bit_depth", 1, sem_nota)?;
                put(&mut f, &mut cur, "color_type", 1, |v| {
                    Some(match v {
                        0 => "tons de cinza",
                        2 => "RGB",
                        3 => "paleta",
                        4 => "tons de cinza com alfa",
                        6 => "RGBA",
                        _ => "valor não definido pela norma",
                    }
                    .into())
                })?;
                put(&mut f, &mut cur, "compression_method", 1, |v| (v == 0).then(|| "deflate".into()))?;
                put(&mut f, &mut cur, "filter_method", 1, |v| (v == 0).then(|| "adaptativo".into()))?;
                put(&mut f, &mut cur, "interlace_method", 1, |v| Some(if v == 0 { "sem entrelaçamento" } else if v == 1 { "Adam7" } else { "valor não definido pela norma" }.into()))?;
            }
            b"PLTE" => f.push(field("entry_count", Value::UInt((end - start) / 3), start, end - start, None)),
            b"tEXt" => {
                let b = &data[start as usize..end as usize];
                let nul = b.iter().position(|c| *c == 0)?;
                let chave = latin1(&b[..nul]);
                f.push(field("keyword", Value::Text(chave.clone()), start, nul as u64, None));
                f.push(field(chave, Value::Text(latin1(&b[nul + 1..])), start + nul as u64 + 1, (b.len() - nul - 1) as u64, None));
            }
            b"zTXt" => {
                let b = &data[start as usize..end as usize];
                let nul = b.iter().position(|c| *c == 0)?;
                let chave = latin1(&b[..nul]);
                f.push(field("keyword", Value::Text(chave.clone()), start, nul as u64, None));
                let met = *b.get(nul + 1)? as u64;
                f.push(field("compression_method", Value::UInt(met), start + nul as u64 + 1, 1, None));
                let tam = (b.len() - nul - 2) as u64;
                f.push(field(chave, Value::Text(format!("(comprimido, {tam} bytes)")), start + nul as u64 + 2, tam, Some("o VFSA não descomprime o texto".into())));
            }
            b"iTXt" => {
                let b = &data[start as usize..end as usize];
                let nul = b.iter().position(|c| *c == 0)?;
                let chave = utf8(&b[..nul]);
                f.push(field("keyword", Value::Text(chave.clone()), start, nul as u64, None));
                let (flag, met) = (*b.get(nul + 1)?, *b.get(nul + 2)?);
                f.push(field("compression_flag", Value::UInt(flag as u64), start + nul as u64 + 1, 1, Some(if flag == 0 { "texto sem compressão" } else { "texto comprimido" }.into())));
                f.push(field("compression_method", Value::UInt(met as u64), start + nul as u64 + 2, 1, None));
                let resto = &b[nul + 3..];
                let n1 = resto.iter().position(|c| *c == 0)?;
                let resto2 = &resto[n1 + 1..];
                let n2 = resto2.iter().position(|c| *c == 0)?;
                let base = start + nul as u64 + 3;
                f.push(field("language_tag", Value::Text(latin1(&resto[..n1])), base, n1 as u64, None));
                f.push(field("translated_keyword", Value::Text(utf8(&resto2[..n2])), base + n1 as u64 + 1, n2 as u64, None));
                let texto = &resto2[n2 + 1..];
                let off = base + n1 as u64 + 1 + n2 as u64 + 1;
                let valor = if flag == 0 { Value::Text(utf8(texto)) } else { Value::Text(format!("(comprimido, {} bytes)", texto.len())) };
                f.push(field(chave, valor, off, texto.len() as u64, (flag != 0).then(|| "o VFSA não descomprime o texto".into())));
            }
            b"tIME" => {
                let off = cur.pos;
                let ano = cur.uint_be(2)?;
                let r = cur.take(5)?;
                f.push(field("modification_time", Value::Text(format!("{ano:04}-{:02}-{:02} {:02}:{:02}:{:02}", r[0], r[1], r[2], r[3], r[4])), off, 7, Some("UTC, conforme a norma".into())));
            }
            b"pHYs" => {
                put(&mut f, &mut cur, "pixels_per_unit_x", 4, sem_nota)?;
                put(&mut f, &mut cur, "pixels_per_unit_y", 4, sem_nota)?;
                put(&mut f, &mut cur, "unit", 1, |v| Some(if v == 1 { "metro" } else { "desconhecida" }.into()))?;
            }
            b"gAMA" => {
                put(&mut f, &mut cur, "gamma", 4, centesimos)?;
            }
            b"cHRM" => {
                for nome in ["white_x", "white_y", "red_x", "red_y", "green_x", "green_y", "blue_x", "blue_y"] {
                    put(&mut f, &mut cur, nome, 4, centesimos)?;
                }
            }
            b"sRGB" => {
                put(&mut f, &mut cur, "rendering_intent", 1, |v| {
                    Some(["perceptual", "colorimetria relativa", "saturação", "colorimetria absoluta"].get(v as usize).copied().unwrap_or("valor não definido pela norma").into())
                })?;
            }
            b"iCCP" => {
                let b = &data[start as usize..end as usize];
                let nul = b.iter().position(|c| *c == 0)?;
                f.push(field("profile_name", Value::Text(latin1(&b[..nul])), start, nul as u64, None));
                f.push(field("compression_method", Value::UInt(*b.get(nul + 1)? as u64), start + nul as u64 + 1, 1, None));
                f.push(field("compressed_size", Value::UInt((b.len() - nul - 2) as u64), start + nul as u64 + 2, (b.len() - nul - 2) as u64, None));
            }
            b"eXIf" => {
                let n = end - start;
                f.push(field("exif_offset", Value::UInt(start), start, n, Some("bloco TIFF/Exif; o VFSA não o decodifica neste leitor".into())));
                f.push(field("exif_size", Value::UInt(n), start, n, None));
                if let Some(b) = data.get(start as usize..(start + 2).min(end) as usize).filter(|b| b.len() == 2) {
                    f.push(field("byte_order", Value::Text(latin1(b)), start, 2, Some(if b == b"II" { "little-endian" } else if b == b"MM" { "big-endian" } else { "marca não reconhecida" }.into())));
                }
            }
            b"acTL" => {
                put(&mut f, &mut cur, "num_frames", 4, sem_nota)?;
                put(&mut f, &mut cur, "num_plays", 4, |v| (v == 0).then(|| "repetição infinita".into()))?;
            }
            b"fcTL" => {
                for (nome, n) in [("sequence_number", 4), ("width", 4), ("height", 4), ("x_offset", 4), ("y_offset", 4), ("delay_num", 2), ("delay_den", 2)] {
                    put(&mut f, &mut cur, nome, n, sem_nota)?;
                }
                put(&mut f, &mut cur, "dispose_op", 1, |v| Some(["nenhuma", "limpar para transparente", "restaurar o anterior"].get(v as usize).copied().unwrap_or("valor não definido pela norma").into()))?;
                put(&mut f, &mut cur, "blend_op", 1, |v| Some(if v == 0 { "substituir" } else if v == 1 { "compor sobre o anterior" } else { "valor não definido pela norma" }.into()))?;
            }
            b"fdAT" => {
                put(&mut f, &mut cur, "sequence_number", 4, sem_nota)?;
            }
            _ => {}
        }
        Some(())
    })();
    f
}

pub fn parse(data: &[u8]) -> ParsedFile {
    let len = data.len() as u64;
    let mut diags: Vec<Diagnostic> = Vec::new();
    let mut diag = |severity, code: &str, offset, message: String| diags.push(Diagnostic { severity, code: code.into(), message, offset });
    let mut root: Vec<Node> = Vec::new();
    root.push(Node {
        id: 0,
        name: "assinatura".into(),
        path: String::new(),
        offset: 0,
        size: 8,
        header_size: 0,
        fields: vec![field("signature", Value::Bytes(ASSINATURA.to_vec()), 0, 8, Some("\\x89PNG\\r\\n\\x1a\\n".into()))],
        children: Vec::new(),
    });
    let mut pos = 8u64;
    let (mut n_chunk, mut tem_iend, mut idat_visto, mut idat_encerrado) = (0usize, false, false, false);
    let mut idat_seq = 0u64;
    let mut limitado = false;

    while pos < len {
        if len - pos < 8 {
            diag(Severity::Error, "PNG-CHUNK-TRUNCADO", pos, format!("Restam {} bytes no fim do arquivo, menos que o cabeçalho de um chunk (8 bytes).", len - pos));
            break;
        }
        if root.len() >= MAX_NOS {
            diag(Severity::Info, "PNG-ANALISE-LIMITADA", pos, format!("Só os primeiros {MAX_NOS} chunks foram detalhados."));
            limitado = true;
            break;
        }
        let mut cur = Cur::new(data, pos, len);
        let tam = cur.uint_be(4).unwrap_or(0);
        let tipo: [u8; 4] = data[pos as usize + 4..pos as usize + 8].try_into().unwrap_or([0; 4]);
        let nome: String = tipo.iter().map(|c| *c as char).collect();
        if !tipo.iter().all(|c| c.is_ascii_alphabetic()) {
            diag(Severity::Error, "PNG-CHUNK-TIPO-INVALIDO", pos, format!("O tipo do chunk em 0x{pos:X} ({:02X} {:02X} {:02X} {:02X}) não são quatro letras: estrutura perdida ou dados que não são chunks. O restante não foi interpretado.", tipo[0], tipo[1], tipo[2], tipo[3]));
            break;
        }
        let total = 12 + tam; // u64: tam cabe em 32 bits
        let truncado = pos + total > len;
        let size = if truncado { len - pos } else { total };
        if truncado {
            diag(Severity::Error, "PNG-CHUNK-TRUNCADO", pos, format!("O chunk {nome} declara {total} bytes, mas só há {size} disponíveis."));
        }
        let dados_ini = pos + 8;
        let dados_fim = if truncado { pos + size } else { dados_ini + tam };

        // Ordem e consistência.
        if n_chunk == 0 && &tipo != b"IHDR" {
            diag(Severity::Error, "PNG-IHDR-AUSENTE", pos, format!("O primeiro chunk é {nome}; a norma exige IHDR."));
        }
        if &tipo == b"IHDR" && tam != 13 {
            diag(Severity::Error, "PNG-IHDR-TAMANHO", pos, format!("O chunk IHDR declara {tam} bytes de dados; o valor correto é 13."));
        }
        let critico = tipo[0].is_ascii_uppercase();
        if critico && !CONHECIDOS.iter().any(|c| **c == tipo) {
            diag(Severity::Warning, "PNG-CHUNK-CRITICO-DESCONHECIDO", pos, format!("Chunk crítico {nome} não definido pela norma PNG: um decodificador padrão não conseguiria exibir a imagem."));
        }
        if &tipo == b"IDAT" {
            if idat_encerrado {
                diag(Severity::Error, "PNG-IDAT-NAO-CONSECUTIVOS", pos, "Chunk IDAT depois de outro tipo de chunk: os IDAT devem ser consecutivos.".into());
                idat_encerrado = false;
            }
            idat_visto = true;
        } else if idat_visto {
            idat_encerrado = true;
        }

        // CRC sobre tipo e dados.
        let crc_note = if truncado {
            "não verificado (chunk truncado)".to_string()
        } else {
            let lido = u32::from_be_bytes(data[dados_fim as usize..dados_fim as usize + 4].try_into().unwrap_or([0; 4]));
            let calc = crc32(&data[pos as usize + 4..dados_fim as usize]);
            if lido == calc {
                format!("0x{lido:08X}, válido")
            } else {
                diag(Severity::Error, "PNG-CRC-INVALIDO", pos, format!("O CRC do chunk {nome} é 0x{lido:08X}, mas o conteúdo dá 0x{calc:08X}: o chunk foi alterado ou está corrompido."));
                format!("0x{lido:08X}, INVÁLIDO (calculado 0x{calc:08X})")
            }
        };

        // IDAT além do limite: resumo do trecho consecutivo.
        if &tipo == b"IDAT" {
            idat_seq += 1;
            if idat_seq > MAX_IDAT_DETALHADOS {
                match root.last_mut() {
                    Some(g) if g.name == "IDAT_resumo" => {
                        g.size = pos + size - g.offset;
                        for fld in g.fields.iter_mut() {
                            fld.size = g.size;
                            if fld.name == "chunk_count" {
                                fld.value = Value::UInt(idat_seq - MAX_IDAT_DETALHADOS);
                            }
                            if fld.name == "data_size_total" {
                                if let Value::UInt(v) = &mut fld.value {
                                    *v += dados_fim - dados_ini;
                                }
                            }
                        }
                    }
                    _ => root.push(Node {
                        id: 0,
                        name: "IDAT_resumo".into(),
                        path: String::new(),
                        offset: pos,
                        size,
                        header_size: 0,
                        fields: vec![
                            field("chunk_count", Value::UInt(1), pos, size, Some(format!("IDAT consecutivos além dos {MAX_IDAT_DETALHADOS} detalhados; CRC de cada um conferido"))),
                            field("data_size_total", Value::UInt(dados_fim - dados_ini), pos, size, None),
                        ],
                        children: Vec::new(),
                    }),
                }
                n_chunk += 1;
                pos += size;
                continue;
            }
        } else {
            idat_seq = 0;
        }

        let mut fields = vec![
            field("length", Value::UInt(tam), pos, 4, None),
            field("type", Value::Text(nome.clone()), pos + 4, 4, Some(if critico { "crítico" } else { "auxiliar" }.into())),
        ];
        fields.extend(detalhar(&tipo, data, dados_ini, dados_fim));
        if !truncado {
            fields.push(field("checksum", Value::UInt(u32::from_be_bytes(data[dados_fim as usize..dados_fim as usize + 4].try_into().unwrap_or([0; 4])) as u64), dados_fim, 4, Some(crc_note)));
        }
        root.push(Node { id: 0, name: nome, path: String::new(), offset: pos, size, header_size: 8, fields, children: Vec::new() });
        n_chunk += 1;
        pos += size;
        if &tipo == b"IEND" {
            tem_iend = true;
            break;
        }
    }

    if tem_iend && pos < len {
        let n = len - pos;
        diag(Severity::Warning, "PNG-DADOS-APOS-IEND", pos, format!("{n} bytes após o chunk IEND, a partir do offset 0x{pos:X}: conteúdo anexado ou sobra de outra gravação."));
        root.push(Node {
            id: 0,
            name: "apos_IEND".into(),
            path: String::new(),
            offset: pos,
            size: n,
            header_size: 0,
            fields: vec![field("size", Value::UInt(n), pos, n, None)],
            children: Vec::new(),
        });
    } else if !tem_iend && !limitado && n_chunk > 0 {
        diag(Severity::Error, "PNG-IEND-AUSENTE", len, "O arquivo termina sem o chunk IEND: arquivo incompleto ou cortado.".into());
    }
    diags.sort_by_key(|d| d.offset);
    let mut file = ParsedFile { format: "PNG".into(), size: len, root, diagnostics: diags };
    file.finalize();
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(tipo: &[u8; 4], dados: &[u8]) -> Vec<u8> {
        let mut v = (dados.len() as u32).to_be_bytes().to_vec();
        v.extend_from_slice(tipo);
        v.extend_from_slice(dados);
        let crc = crc32(&v[4..]);
        v.extend_from_slice(&crc.to_be_bytes());
        v
    }

    fn ihdr() -> Vec<u8> {
        chunk(b"IHDR", &[0, 0, 0, 4, 0, 0, 0, 3, 8, 2, 0, 0, 0])
    }

    fn png() -> Vec<u8> {
        let texto = chunk(b"tEXt", b"Software\0GIMP 2.10");
        let itxt = chunk(b"iTXt", b"Comment\0\0\0pt\0Coment\xc3\xa1rio\0Ol\xc3\xa1");
        let time = chunk(b"tIME", &[0x07, 0xE8, 12, 25, 10, 30, 59]);
        let phys = chunk(b"pHYs", &[0, 0, 0x0B, 0x13, 0, 0, 0x0B, 0x13, 1]);
        let plte = chunk(b"PLTE", &[1, 2, 3, 4, 5, 6]);
        [ASSINATURA.to_vec(), ihdr(), plte, texto, itxt, time, phys, chunk(b"IDAT", &[1, 2, 3]), chunk(b"IDAT", &[4]), chunk(b"IEND", &[])].concat()
    }

    fn codigos(f: &ParsedFile) -> Vec<&str> {
        f.diagnostics.iter().map(|d| d.code.as_str()).collect()
    }

    fn t(f: &ParsedFile, p: &str, c: &str) -> String {
        f.find(p).unwrap().field(c).unwrap().value.to_string()
    }

    #[test]
    fn chunks_e_detalhes() {
        let data = png();
        let f = crate::parse(&data);
        assert_eq!(f.format, "PNG");
        assert_eq!(f.diagnostics, vec![]);
        assert_eq!(t(&f, "IHDR", "width"), "4");
        assert_eq!(t(&f, "IHDR", "height"), "3");
        assert_eq!(f.find("IHDR").unwrap().field("color_type").unwrap().note.as_deref(), Some("RGB"));
        assert!(f.find("IHDR").unwrap().field("checksum").unwrap().note.as_deref().unwrap().ends_with("válido"));
        assert_eq!(t(&f, "PLTE", "entry_count"), "2");
        assert_eq!(t(&f, "tEXt", "Software"), "GIMP 2.10");
        assert_eq!(t(&f, "iTXt", "Comment"), "Olá");
        assert_eq!(t(&f, "iTXt", "translated_keyword"), "Comentário");
        assert_eq!(t(&f, "tIME", "modification_time"), "2024-12-25 10:30:59");
        assert_eq!(t(&f, "pHYs", "unit"), "1");
        let ultimo = f.root.last().unwrap();
        assert_eq!((ultimo.name.as_str(), ultimo.offset + ultimo.size), ("IEND", data.len() as u64));
    }

    #[test]
    fn crc_ordem_e_dados_apos_iend() {
        // CRC: um byte do IHDR alterado.
        let mut data = png();
        data[16] ^= 1;
        let f = crate::parse(&data);
        assert_eq!(codigos(&f), ["PNG-CRC-INVALIDO"]);
        assert_eq!(f.diagnostics[0].offset, 8);

        // Dados após IEND.
        let mut data = png();
        let fim = data.len() as u64;
        data.extend([0xAA; 7]);
        let f = crate::parse(&data);
        assert_eq!(codigos(&f), ["PNG-DADOS-APOS-IEND"]);
        assert_eq!(f.diagnostics[0].offset, fim);
        assert!(f.diagnostics[0].message.contains("7 bytes"));

        // Sem IHDR primeiro; sem IEND; IDAT separados por outro chunk; chunk crítico desconhecido.
        let data = [ASSINATURA.to_vec(), chunk(b"tEXt", b"a\0b"), ihdr(), chunk(b"IDAT", &[1]), chunk(b"tIME", &[0; 7]), chunk(b"IDAT", &[2]), chunk(b"ZZZZ", &[])].concat();
        let f = crate::parse(&data);
        let c = codigos(&f);
        for esperado in ["PNG-IHDR-AUSENTE", "PNG-IDAT-NAO-CONSECUTIVOS", "PNG-CHUNK-CRITICO-DESCONHECIDO", "PNG-IEND-AUSENTE"] {
            assert!(c.contains(&esperado), "{esperado} em {c:?}");
        }
    }

    #[test]
    fn truncado_e_idat_agrupados() {
        let data = png();
        let f = crate::parse(&data[..data.len() - 10]);
        assert!(codigos(&f).contains(&"PNG-CHUNK-TRUNCADO") || codigos(&f).contains(&"PNG-IEND-AUSENTE"));
        let f = crate::parse(&data[..data.len() - 14]);
        assert_eq!(codigos(&f)[0], "PNG-CHUNK-TRUNCADO");

        let mut v = [ASSINATURA.to_vec(), ihdr()].concat();
        for i in 0..40u8 {
            v.extend(chunk(b"IDAT", &[i; 5]));
        }
        v.extend(chunk(b"IEND", &[]));
        let f = crate::parse(&v);
        assert_eq!(f.diagnostics, vec![]);
        assert_eq!(f.root.iter().filter(|n| n.name == "IDAT").count(), 32);
        let g = f.find("IDAT_resumo").unwrap();
        assert_eq!(t(&f, "IDAT_resumo", "chunk_count"), "8");
        assert_eq!(t(&f, "IDAT_resumo", "data_size_total"), "40");
        assert_eq!(g.size, 8 * 17);
    }

    #[test]
    fn nenhum_prefixo_ou_byte_corrompido_causa_panico() {
        let data = png();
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
