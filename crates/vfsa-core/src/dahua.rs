//! Parser estrutural do formato DAV de gravadores Dahua (e marcas derivadas).
//!
//! ATENÇÃO: formato proprietário, sem especificação pública. A leitura segue
//! o que se conhece por engenharia reversa (é a mesma interpretação do
//! demultiplexador `dhav` do FFmpeg) e foi testada apenas com arquivos
//! sintéticos. Onde a interpretação é incerta, as verificações se calibram
//! pelo próprio arquivo: se "todos" os quadros divergem, a regra é dada como
//! não aplicável àquela variante, em vez de gerar um aviso por quadro.
//!
//! O arquivo é uma sequência de quadros. Cada quadro tem:
//! - cabeçalho de 24 bytes: `DHAV`, tipo, subtipo, canal, subnúmero, número
//!   do quadro, tamanho total, data/hora empacotada, milissegundos, tamanho
//!   da extensão e soma de verificação dos 23 bytes anteriores;
//! - extensão (tamanho variável) com parâmetros de vídeo/áudio;
//! - conteúdo (o quadro codificado);
//! - rodapé de 8 bytes: `dhav` e o tamanho total repetido.
//! Alguns arquivos começam com um cabeçalho `DAHUA` de 0x400 bytes.

use crate::model::{Diagnostic, Field, Node, ParsedFile, Severity, Value, BYTES_PREVIEW};
use crate::nal::{self, Codec};
use std::collections::HashMap;

const CABECALHO_ARQUIVO: u64 = 0x400;
const CABECALHO_QUADRO: u64 = 24;
const RODAPE: u64 = 8;
/// Máximo de diagnósticos de cada tipo; o excedente é resumido em um só.
const MAX_POR_TIPO: usize = 50;
/// Acima desta fração de quadros divergentes, a verificação é considerada
/// inaplicável à variante do formato.
const FRACAO_DE_VARIANTE: f64 = 0.2;
/// Intervalo entre quadros consecutivos de um canal tratado como lacuna.
const LACUNA_SEGUNDOS: i64 = 3;

pub fn detect(data: &[u8]) -> bool {
    data.starts_with(b"DHAV") || data.starts_with(b"DAHUA")
}

fn le(b: &[u8]) -> u64 {
    b.iter().rev().fold(0u64, |a, x| (a << 8) | *x as u64)
}

fn field(name: &str, value: Value, offset: u64, size: u64, note: Option<String>) -> Field {
    Field { name: name.into(), value, offset, size, note }
}

fn tipo_de_quadro(t: u64) -> Option<&'static str> {
    Some(match t {
        0xFD => "vídeo, quadro-chave",
        0xFC => "vídeo, quadro dependente",
        0xFE => "imagem (JPEG)",
        0xF0 => "áudio",
        0xF1 => "dados auxiliares",
        _ => return None,
    })
}

/// Data empacotada em 32 bits: segundo (6 bits), minuto (6), hora (5),
/// dia (5), mês (4), ano desde 2000 (6). Devolve o texto e os segundos
/// contados de forma monotônica (para comparar quadros), se a data for válida.
fn data_hora(v: u64) -> (String, Option<i64>) {
    let (s, mi, h, d, mo, a) = (v & 0x3F, (v >> 6) & 0x3F, (v >> 12) & 0x1F, (v >> 17) & 0x1F, (v >> 22) & 0x0F, ((v >> 26) & 0x3F) + 2000);
    let texto = format!("{a:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02} (relógio do gravador)");
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 59 {
        return (format!("{texto}, data inválida"), None);
    }
    // Dias desde uma origem arbitrária; basta ser monotônico em datas válidas.
    let (y, m) = if mo <= 2 { (a as i64 - 1, mo as i64 + 12) } else { (a as i64, mo as i64) };
    let dias = 365 * y + y / 4 - y / 100 + y / 400 + (153 * (m - 3) + 2) / 5 + d as i64;
    (texto, Some(dias * 86_400 + (h * 3600 + mi * 60 + s) as i64))
}

/// Diagnósticos de um tipo, acumulados para calibração no final.
#[derive(Default)]
struct Coletor {
    itens: Vec<(u64, String)>,
    total: usize,
}

impl Coletor {
    fn add(&mut self, offset: u64, msg: impl FnOnce() -> String) {
        self.total += 1;
        if self.itens.len() < MAX_POR_TIPO {
            self.itens.push((offset, msg()));
        }
    }

    /// Emite os diagnósticos. Se `quadros` é dado e a divergência atinge
    /// grande parte deles, emite um único aviso informativo.
    fn emitir(self, out: &mut Vec<Diagnostic>, severity: Severity, code: &str, quadros: Option<usize>, variante: &str) {
        if self.total == 0 {
            return;
        }
        if let Some(n) = quadros {
            if n >= 10 && self.total as f64 > n as f64 * FRACAO_DE_VARIANTE {
                out.push(Diagnostic {
                    severity: Severity::Info,
                    code: format!("{code}-NAO-APLICAVEL"),
                    message: format!("{} de {n} quadros divergem: {variante}", self.total),
                    offset: self.itens[0].0,
                });
                return;
            }
        }
        let excedente = self.total - self.itens.len();
        let ultimo = self.itens.last().map_or(0, |i| i.0);
        for (offset, message) in self.itens {
            out.push(Diagnostic { severity, code: code.into(), message, offset });
        }
        if excedente > 0 {
            out.push(Diagnostic { severity, code: code.into(), message: format!("… e mais {excedente} ocorrências do mesmo tipo adiante."), offset: ultimo });
        }
    }
}

pub fn parse(data: &[u8]) -> ParsedFile {
    let len = data.len() as u64;
    let mut diags: Vec<Diagnostic> = Vec::new();
    let mut root = Vec::new();
    let mut pos = 0u64;
    let (mut estranhos, mut rodapes, mut somas, mut sequencia, mut regressos, mut lacunas) =
        (Coletor::default(), Coletor::default(), Coletor::default(), Coletor::default(), Coletor::default(), Coletor::default());
    // Por canal: último número de quadro de vídeo e último instante visto.
    let mut ultimo_numero: HashMap<u64, u64> = HashMap::new();
    let mut ultimo_instante: HashMap<u64, (i64, String)> = HashMap::new();
    let (mut quadros, mut quadros_video) = (0usize, 0usize);
    // Codec do vídeo, identificado no primeiro quadro que traz parâmetros (SPS/VPS).
    let mut codec: Option<Codec> = None;
    let mut ctx = nal::Contexto::default();

    if data.starts_with(b"DAHUA") {
        let size = CABECALHO_ARQUIVO.min(len);
        if size < CABECALHO_ARQUIVO {
            diags.push(Diagnostic { severity: Severity::Error, code: "DAV-QUADRO-TRUNCADO".into(), message: "Cabeçalho DAHUA incompleto.".into(), offset: 0 });
        }
        let previa = &data[..(size as usize).min(BYTES_PREVIEW)];
        root.push(Node {
            id: 0,
            name: "cabecalho-DAHUA".into(),
            path: String::new(),
            offset: 0,
            size,
            header_size: 0,
            fields: vec![field("content", Value::Bytes(previa.to_vec()), 0, size, None)],
            children: Vec::new(),
        });
        pos = size;
    }

    while pos < len {
        let rest = &data[pos as usize..];
        let frame_len = if rest.starts_with(b"DHAV") && rest.len() as u64 >= CABECALHO_QUADRO { le(&rest[12..16]) } else { 0 };
        if frame_len < CABECALHO_QUADRO {
            // Não é um quadro válido aqui: procura o próximo.
            let next = rest.windows(4).skip(1).position(|w| w == b"DHAV").map(|i| pos + 1 + i as u64);
            let n = next.unwrap_or(len) - pos;
            let trecho = &rest[..n as usize];
            // Gravadores completam o arquivo até um múltiplo do bloco com zeros ou 0xFF.
            if trecho.iter().all(|b| *b == 0) || trecho.iter().all(|b| *b == 0xFF) {
                diags.push(Diagnostic { severity: Severity::Info, code: "DAV-PREENCHIMENTO".into(), message: format!("{n} bytes de preenchimento (zeros ou 0xFF) fora dos quadros."), offset: pos });
            } else {
                estranhos.add(pos, || match next {
                    Some(_) => format!("{n} bytes entre quadros não pertencem a nenhum quadro DHAV."),
                    None => format!("{n} bytes após o último quadro não pertencem a nenhum quadro DHAV."),
                });
            }
            match next {
                Some(p) => pos = p,
                None => break,
            }
            continue;
        }

        let truncado = frame_len > len - pos;
        let size = frame_len.min(len - pos);
        if truncado {
            diags.push(Diagnostic { severity: Severity::Error, code: "DAV-QUADRO-TRUNCADO".into(), message: format!("Quadro declara {frame_len} bytes, mas só há {size} disponíveis."), offset: pos });
        }
        let h = &rest[..CABECALHO_QUADRO as usize];
        let (tipo, canal, numero, quando, ext_len) = (h[4] as u64, h[6] as u64, le(&h[8..12]), le(&h[16..20]), h[22] as u64);
        let (data_txt, instante) = data_hora(quando);
        let soma = h[..23].iter().fold(0u8, |a, b| a.wrapping_add(*b));
        let soma_ok = soma == h[23];
        if !soma_ok {
            somas.add(pos, || format!("Soma de verificação do cabeçalho é 0x{:02X}, mas os bytes somam 0x{soma:02X}.", h[23]));
        }
        let mut f = vec![
            field("type", Value::UInt(tipo), pos + 4, 1, tipo_de_quadro(tipo).map(str::to_string)),
            field("subtype", Value::UInt(h[5] as u64), pos + 5, 1, None),
            field("channel", Value::UInt(canal), pos + 6, 1, None),
            field("frame_subnumber", Value::UInt(h[7] as u64), pos + 7, 1, None),
            field("frame_number", Value::UInt(numero), pos + 8, 4, None),
            field("frame_length", Value::UInt(frame_len), pos + 12, 4, None),
            field("date", Value::UInt(quando), pos + 16, 4, Some(data_txt.clone())),
            field("timestamp_ms", Value::UInt(le(&h[20..22])), pos + 20, 2, None),
            field("ext_length", Value::UInt(ext_len), pos + 22, 1, None),
            field("checksum", Value::UInt(h[23] as u64), pos + 23, 1, Some(if soma_ok { "válida".into() } else { format!("INVÁLIDA (calculada 0x{soma:02X})") })),
        ];

        // Extensão e conteúdo.
        let ext_start = pos + CABECALHO_QUADRO;
        let ext_end = (ext_start + ext_len).min(pos + size);
        if ext_end > ext_start {
            let ext = &data[ext_start as usize..ext_end as usize];
            f.push(field("ext", Value::Bytes(ext[..ext.len().min(BYTES_PREVIEW)].to_vec()), ext_start, ext_end - ext_start, None));
            extensao(ext, ext_start, &mut f);
        }
        let tem_rodape = !truncado && frame_len >= CABECALHO_QUADRO + ext_len + RODAPE;
        let payload_end = if tem_rodape { pos + size - RODAPE } else { pos + size };
        f.push(field("payload_size", Value::UInt(payload_end.saturating_sub(ext_end)), ext_end, payload_end.saturating_sub(ext_end), None));
        if tem_rodape {
            let t = &data[payload_end as usize..(payload_end + RODAPE) as usize];
            let (marca_ok, tam) = (&t[..4] == b"dhav", le(&t[4..8]));
            f.push(field("tail_length", Value::UInt(tam), payload_end + 4, 4, None));
            if !marca_ok || tam != frame_len {
                rodapes.add(payload_end, || {
                    if marca_ok {
                        format!("Rodapé repete o tamanho {tam}, mas o cabeçalho declara {frame_len}.")
                    } else {
                        "Quadro não termina com a marca 'dhav'.".to_string()
                    }
                });
            }
        } else if !truncado {
            rodapes.add(pos, || "Quadro pequeno demais para conter o rodapé 'dhav'.".to_string());
        }

        // Continuidade, por canal.
        quadros += 1;
        if matches!(tipo, 0xFC | 0xFD) {
            quadros_video += 1;
            if let Some(ant) = ultimo_numero.insert(canal, numero) {
                if numero != ant.wrapping_add(1) & 0xFFFF_FFFF {
                    sequencia.add(pos, || format!("Canal {canal}: quadro de vídeo nº {numero} vem depois do nº {ant}: quadros ausentes, repetidos ou fora de ordem."));
                }
            }
        }
        if let Some(agora) = instante {
            if let Some((ant, ant_txt)) = ultimo_instante.insert(canal, (agora, data_txt.clone())) {
                if agora < ant {
                    regressos.add(pos, || format!("Canal {canal}: a data/hora regride de {ant_txt} para {data_txt}."));
                } else if agora - ant > LACUNA_SEGUNDOS {
                    lacunas.add(pos, || format!("Canal {canal}: intervalo de {} s sem quadros, de {ant_txt} a {data_txt}.", agora - ant));
                }
            }
        }

        // Unidades NAL do quadro de vídeo (H.264/H.265 com códigos de início).
        let mut children = Vec::new();
        if matches!(tipo, 0xFC | 0xFD) && payload_end > ext_end {
            codec = codec.or_else(|| nal::detectar_annex_b(data, ext_end, payload_end));
            if let Some(c) = codec {
                children = nal::annex_b_com(data, ext_end, payload_end, c, nal::MAX_POR_AMOSTRA, &mut ctx);
            }
        }
        root.push(Node { id: 0, name: "DHAV".into(), path: String::new(), offset: pos, size, header_size: CABECALHO_QUADRO, fields: f, children });
        pos += size;
    }

    estranhos.emitir(&mut diags, Severity::Error, "DAV-DADOS-NAO-RECONHECIDOS", None, "");
    rodapes.emitir(&mut diags, Severity::Warning, "DAV-RODAPE-INVALIDO", Some(quadros), "o rodapé desta variante do formato não segue o padrão conhecido; verificação não aplicada.");
    somas.emitir(&mut diags, Severity::Warning, "DAV-CHECKSUM-INVALIDO", Some(quadros), "a soma de verificação desta variante do formato não segue o padrão conhecido; verificação não aplicada.");
    sequencia.emitir(&mut diags, Severity::Warning, "DAV-SEQUENCIA-DESCONTINUA", Some(quadros_video), "a numeração dos quadros desta variante não é sequencial por canal; verificação não aplicada.");
    regressos.emitir(&mut diags, Severity::Warning, "DAV-DATA-REGRIDE", None, "");
    lacunas.emitir(&mut diags, Severity::Info, "DAV-LACUNA-TEMPORAL", None, "");
    diags.sort_by_key(|d| d.offset);

    let mut file = ParsedFile { format: "DAV".into(), size: len, root, diagnostics: diags };
    file.finalize();
    file
}

/// Parâmetros conhecidos da extensão: resolução, codec e taxa de quadros.
/// Blocos de significado desconhecido encerram a leitura; os bytes brutos
/// ficam sempre disponíveis no campo `ext`.
fn extensao(ext: &[u8], base: u64, f: &mut Vec<Field>) {
    let mut i = 0usize;
    while i < ext.len() {
        let resto = &ext[i..];
        let off = base + i as u64;
        let n = match resto[0] {
            0x80 if resto.len() >= 4 => {
                f.push(field("ext_width", Value::UInt(resto[2] as u64 * 8), off + 2, 1, None));
                f.push(field("ext_height", Value::UInt(resto[3] as u64 * 8), off + 3, 1, None));
                4
            }
            0x81 if resto.len() >= 4 => {
                f.push(field("ext_video_codec", Value::UInt(resto[2] as u64), off + 2, 1, None));
                f.push(field("ext_frame_rate", Value::UInt(resto[3] as u64), off + 3, 1, None));
                4
            }
            0x82 if resto.len() >= 8 => {
                f.push(field("ext_width", Value::UInt(le(&resto[4..6])), off + 4, 2, None));
                f.push(field("ext_height", Value::UInt(le(&resto[6..8])), off + 6, 2, None));
                8
            }
            0x83 if resto.len() >= 4 => {
                f.push(field("ext_audio_channels", Value::UInt(resto[1] as u64), off + 1, 1, None));
                f.push(field("ext_audio_codec", Value::UInt(resto[2] as u64), off + 2, 1, None));
                f.push(field("ext_sample_rate_index", Value::UInt(resto[3] as u64), off + 3, 1, None));
                4
            }
            0x88 | 0x91 | 0x92 | 0x93 | 0x95 | 0x9A | 0x9B | 0xB3 if resto.len() >= 8 => 8,
            0x84 | 0x85 | 0x8B | 0x94 | 0x96 | 0xA0 | 0xB2 | 0xB4 if resto.len() >= 4 => 4,
            _ => return,
        };
        i += n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(ano: u64, mes: u64, dia: u64, h: u64, mi: u64, s: u64) -> u32 {
        (((ano - 2000) << 26) | (mes << 22) | (dia << 17) | (h << 12) | (mi << 6) | s) as u32
    }

    /// Quadro com soma e rodapé corretos.
    fn quadro(tipo: u8, canal: u8, numero: u32, quando: u32, ext: &[u8], payload: &[u8]) -> Vec<u8> {
        let total = (24 + ext.len() + payload.len() + 8) as u32;
        let mut v = b"DHAV".to_vec();
        v.extend_from_slice(&[tipo, 0, canal, 0]);
        v.extend_from_slice(&numero.to_le_bytes());
        v.extend_from_slice(&total.to_le_bytes());
        v.extend_from_slice(&quando.to_le_bytes());
        v.extend_from_slice(&[0x10, 0x00, ext.len() as u8]);
        v.push(v.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
        v.extend_from_slice(ext);
        v.extend_from_slice(payload);
        v.extend_from_slice(b"dhav");
        v.extend_from_slice(&total.to_le_bytes());
        v
    }

    fn gravacao(n: u32) -> Vec<u8> {
        let ext = [0x82, 0, 0, 0, 0x80, 0x07, 0x38, 0x04, 0x81, 0, 0x0C, 25];
        (0..n).flat_map(|i| quadro(if i % 5 == 0 { 0xFD } else { 0xFC }, 0, 100 + i, data(2026, 12, 7, 14, 17, i as u64 / 25), &ext, &[i as u8; 20])).collect()
    }

    fn codigos(f: &ParsedFile) -> Vec<&str> {
        f.diagnostics.iter().map(|d| d.code.as_str()).collect()
    }

    #[test]
    fn quadros_e_campos() {
        let dados = gravacao(30);
        let f = crate::parse(&dados);
        assert_eq!(f.format, "DAV");
        assert_eq!(f.diagnostics, vec![]);
        assert_eq!(f.root.len(), 30);
        let q = f.find("DHAV[1]").unwrap();
        assert_eq!((q.offset, q.size, q.header_size), (0, 64, 24));
        assert_eq!(q.field("type").unwrap().note.as_deref(), Some("vídeo, quadro-chave"));
        assert_eq!(q.field("frame_number").unwrap().value, Value::UInt(100));
        assert_eq!(q.field("date").unwrap().note.as_deref(), Some("2026-12-07 14:17:00 (relógio do gravador)"));
        assert_eq!(q.field("checksum").unwrap().note.as_deref(), Some("válida"));
        assert_eq!(q.field("ext_width").unwrap().value, Value::UInt(1920));
        assert_eq!(q.field("ext_height").unwrap().value, Value::UInt(1080));
        assert_eq!(q.field("ext_frame_rate").unwrap().value, Value::UInt(25));
        assert_eq!(q.field("payload_size").unwrap().value, Value::UInt(20));
        assert_eq!(q.field("tail_length").unwrap().value, Value::UInt(64));
        let ultimo = f.find("DHAV[30]").unwrap();
        assert_eq!(ultimo.offset + ultimo.size, dados.len() as u64);

        // Com o cabeçalho DAHUA de 0x400 bytes.
        let mut com_cab = b"DAHUA".to_vec();
        com_cab.resize(0x400, 0);
        com_cab.extend(gravacao(3));
        let f = crate::parse(&com_cab);
        assert_eq!(f.diagnostics, vec![]);
        assert_eq!(f.root.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["cabecalho-DAHUA", "DHAV", "DHAV", "DHAV"]);
        assert_eq!(f.find("DHAV[1]").unwrap().offset, 0x400);
    }

    #[test]
    fn quadros_removidos_e_data_que_regride() {
        let q = |n: u32, seg: u64| quadro(0xFC, 0, n, data(2026, 12, 7, 10, 0, seg), &[], &[1; 8]);
        // Quadros 3..5 removidos, com salto de 20 s.
        let f = crate::parse(&[q(1, 0), q(2, 0), q(6, 20), q(7, 20)].concat());
        assert_eq!(codigos(&f), ["DAV-SEQUENCIA-DESCONTINUA", "DAV-LACUNA-TEMPORAL"]);
        assert_eq!(f.diagnostics[0].offset, f.find("DHAV[3]").unwrap().offset);
        assert!(f.diagnostics[1].message.contains("20 s"));
        // Trecho de outro momento inserido: a data regride.
        let f = crate::parse(&[q(1, 30), q(2, 30), q(3, 10)].concat());
        assert_eq!(codigos(&f), ["DAV-DATA-REGRIDE"]);
        // Canais diferentes têm contagens independentes.
        let c = |canal: u8, n: u32| quadro(0xFC, canal, n, data(2026, 12, 7, 10, 0, 0), &[], &[1; 8]);
        assert_eq!(crate::parse(&[c(0, 1), c(1, 50), c(0, 2), c(1, 51)].concat()).diagnostics, vec![]);
    }

    #[test]
    fn corrupcao_lixo_e_truncamento() {
        let dados = gravacao(30);
        // Um byte do cabeçalho de um quadro alterado: soma inválida só nele.
        let mut alterado = dados.clone();
        alterado[64 * 3 + 7] ^= 0x01;
        let f = crate::parse(&alterado);
        assert_eq!(codigos(&f), ["DAV-CHECKSUM-INVALIDO"]);
        assert_eq!(f.diagnostics[0].offset, 64 * 3);
        // Rodapé alterado.
        let mut rod = dados.clone();
        rod[64 * 2 - 8] = b'x';
        assert_eq!(codigos(&crate::parse(&rod)), ["DAV-RODAPE-INVALIDO"]);
        // Lixo entre quadros e no fim; arquivo truncado.
        let lixo = [&dados[..64], &[0xAA; 7][..], &dados[64..128], &[0xBB; 3][..]].concat();
        let f = crate::parse(&lixo);
        assert_eq!(f.diagnostics.iter().map(|d| (d.code.as_str(), d.offset)).collect::<Vec<_>>(), [("DAV-DADOS-NAO-RECONHECIDOS", 64), ("DAV-DADOS-NAO-RECONHECIDOS", 135)]);
        assert_eq!(f.root.len(), 2);
        let f = crate::parse(&dados[..dados.len() - 10]);
        assert_eq!(codigos(&f), ["DAV-QUADRO-TRUNCADO"]);
        assert_eq!(f.root.len(), 30);
    }

    #[test]
    fn preenchimento_no_fim_nao_e_dado_estranho() {
        // Como nos arquivos reais: o gravador completa o arquivo com 0xFF até o bloco.
        let f = crate::parse(&[gravacao(3), vec![0xFF; 100]].concat());
        assert_eq!(f.diagnostics.iter().map(|d| (d.code.as_str(), d.severity)).collect::<Vec<_>>(), [("DAV-PREENCHIMENTO", Severity::Info)]);
        assert_eq!(f.root.len(), 3);
    }

    #[test]
    fn variante_do_formato_nao_gera_um_aviso_por_quadro() {
        // Todos os quadros com soma "errada" (variante desconhecida): um único aviso informativo.
        let mut dados = gravacao(30);
        for i in 0..30 {
            dados[64 * i + 23] ^= 0x55;
        }
        let f = crate::parse(&dados);
        assert_eq!(codigos(&f), ["DAV-CHECKSUM-INVALIDO-NAO-APLICAVEL"]);
        assert_eq!(f.diagnostics[0].severity, Severity::Info);
    }

    #[test]
    fn nenhum_prefixo_ou_byte_corrompido_causa_panico() {
        let mut dados = b"DAHUA".to_vec();
        dados.resize(0x400, 0);
        dados.extend(gravacao(4));
        for n in (0..0x400).step_by(97).chain(0x400..=dados.len()) {
            let _ = crate::parse(&dados[..n]);
        }
        for i in (0..0x400).step_by(97).chain(0x400..dados.len()) {
            let mut d = dados.clone();
            d[i] ^= 0xFF;
            let _ = crate::parse(&d);
        }
        let so_quadros = gravacao(4);
        for n in 0..=so_quadros.len() {
            let _ = crate::parse(&so_quadros[..n]);
        }
    }
}
