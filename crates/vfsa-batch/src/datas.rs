//! Linha do tempo: as datas que o arquivo declara sobre si mesmo, onde estão,
//! em que referência de fuso, e as incoerências entre elas.
//!
//! Só se leem campos que os leitores do `vfsa-core` já expõem. Em hora local
//! sem fuso declarado, o `instante` é o relógio lido como se fosse UTC: só se
//! compara com outras datas com a margem de um fuso (até 14 h).

use crate::caso::db;
use crate::{util, Caso, Erro};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use vfsa_core::{Field, Node, ParsedFile, Value};

/// Segundos Unix de 1904-01-01 (época QuickTime/ISO) e de 2001-01-01 (Matroska).
const EPOCA_1904: i64 = -2_082_844_800;
const EPOCA_2001: i64 = 978_307_200;
/// Diferença tolerada entre datas que deveriam coincidir.
pub const TOLERANCIA: i64 = 10;
/// Maior deslocamento de fuso em uso (UTC+14).
const MAX_FUSO: i64 = 14 * 3600;
const MAX_DATAS: usize = 1000;
const MAX_INCOERENCIAS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fonte {
    /// Declarada dentro do arquivo.
    Estrutura,
    /// Do sistema de arquivos: a menos confiável, muda com cópias e ferramentas.
    SistemaDeArquivos,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fuso {
    Utc,
    /// Hora local, sem fuso declarado.
    Local,
    /// Deslocamento declarado em relação a UTC, em minutos.
    Deslocamento(i32),
}

impl Fuso {
    pub fn rotulo(self) -> String {
        match self {
            Fuso::Utc => "UTC".into(),
            Fuso::Local => "hora local, sem fuso declarado".into(),
            Fuso::Deslocamento(m) => format!("UTC{}{:02}:{:02}", if m < 0 { '-' } else { '+' }, m.abs() / 60, m.abs() % 60),
        }
    }
}

/// O que a data diz marcar; decide com que outras datas ela é confrontada.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Papel {
    Criacao,
    Modificacao,
    /// Captura ou gravação do conteúdo (Exif DateTimeOriginal, ID3 TDRC...).
    Captura,
    Outra,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Precisao {
    /// Texto não reconhecido como data.
    Desconhecida,
    Ano,
    Mes,
    Dia,
    Minuto,
    Segundo,
}

/// Uma data registrada no arquivo (ou no sistema de arquivos).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DataRegistrada {
    /// Nome legível, ex.: "Criação do filme (mvhd)".
    pub rotulo: String,
    pub fonte: Fonte,
    pub papel: Papel,
    /// Datas do mesmo conjunto (mesmo nó ou mesmo bloco de metadados) são
    /// confrontadas entre si: criação contra modificação.
    pub conjunto: String,
    /// Caminho do nó e nome do campo (vazios no sistema de arquivos).
    pub caminho: String,
    pub campo: String,
    pub offset: Option<u64>,
    /// O valor como está no arquivo.
    pub texto: String,
    /// Segundos Unix. Em hora local sem fuso, o relógio lido como UTC.
    pub instante: Option<i64>,
    pub fuso: Fuso,
    pub precisao: Precisao,
    /// Campo presente, mas com valor zero ou vazio.
    pub nao_preenchida: bool,
    /// Como o valor foi lido ou combinado com outros campos.
    #[serde(default)]
    pub nota: String,
}

impl DataRegistrada {
    /// Instante para exibição: ISO 8601 em UTC, ou o relógio sem `Z` se local.
    pub fn instante_texto(&self) -> String {
        match (self.instante, self.fuso) {
            (None, _) => String::new(),
            (Some(s), Fuso::Local) => format!("{} (local)", util::iso_utc(s).trim_end_matches('Z').replace('T', " ")),
            (Some(s), _) => util::iso_utc(s),
        }
    }

    /// Onde está: `caminho@campo`, ou a fonte para o sistema de arquivos.
    pub fn local(&self) -> String {
        match self.fonte {
            Fonte::SistemaDeArquivos => "sistema de arquivos".into(),
            Fonte::Estrutura if self.campo.is_empty() => self.caminho.clone(),
            Fonte::Estrutura => format!("{}@{}", self.caminho, self.campo),
        }
    }

    fn nota(mut self, n: impl AsRef<str>) -> Self {
        if !self.nota.is_empty() {
            self.nota.push_str("; ");
        }
        self.nota.push_str(n.as_ref());
        self
    }

    fn interpretar(self, padrao: Fuso) -> Self {
        let t = self.texto.clone();
        self.ler(&t, padrao)
    }

    /// Interpreta `alvo` (o texto ou uma composição de campos); `padrao` vale
    /// quando o texto não declara fuso.
    fn ler(mut self, alvo: &str, padrao: Fuso) -> Self {
        self.fuso = padrao;
        if vazia(alvo) {
            self.nao_preenchida = true;
            return self;
        }
        match interpretar(alvo) {
            Some(l) => {
                if let Some(f) = l.fuso {
                    self.fuso = f;
                }
                self.precisao = l.precisao;
                self.instante = match l.precisao {
                    Precisao::Dia | Precisao::Minuto | Precisao::Segundo => Some(match self.fuso {
                        Fuso::Deslocamento(m) => l.segs - m as i64 * 60,
                        _ => l.segs,
                    }),
                    _ => None,
                };
                self
            }
            None => self.nota("texto não reconhecido como data"),
        }
    }
}

fn data(rotulo: impl Into<String>, papel: Papel, no: &Node, f: &Field) -> DataRegistrada {
    DataRegistrada {
        rotulo: rotulo.into(),
        fonte: Fonte::Estrutura,
        papel,
        conjunto: no.path.clone(),
        caminho: no.path.clone(),
        campo: f.name.clone(),
        offset: Some(f.offset),
        texto: texto(f),
        instante: None,
        fuso: Fuso::Local,
        precisao: Precisao::Desconhecida,
        nao_preenchida: false,
        nota: String::new(),
    }
}

fn texto(f: &Field) -> String {
    f.value.to_string().trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string()
}

/// Valor que só tem zeros, espaços e separadores: campo não preenchido.
fn vazia(t: &str) -> bool {
    t.chars().all(|c| matches!(c, '0' | ' ' | ':' | '-' | '/' | '.' | 'T' | '\0'))
}

// ---------------------------------------------------------------------------
// Interpretação de textos de data.

struct Lida {
    /// Segundos Unix do relógio lido, sem aplicar fuso.
    segs: i64,
    precisao: Precisao,
    fuso: Option<Fuso>,
}

struct Cur<'a> {
    b: &'a [u8],
    i: usize,
}

impl Cur<'_> {
    fn num(&mut self, n: usize) -> Option<i64> {
        let s = self.b.get(self.i..self.i + n)?;
        if !s.iter().all(u8::is_ascii_digit) {
            return None;
        }
        self.i += n;
        Some(s.iter().fold(0, |a, c| a * 10 + (c - b'0') as i64))
    }

    fn um(&mut self, cs: &[u8]) -> bool {
        let ok = self.b.get(self.i).is_some_and(|c| cs.contains(c));
        self.i += ok as usize;
        ok
    }

    fn fim(&self) -> bool {
        self.i >= self.b.len()
    }
}

/// Dias desde 1970-01-01 (algoritmo days_from_civil, Howard Hinnant).
fn dias_civis(a: i64, m: i64, d: i64) -> i64 {
    let a = if m <= 2 { a - 1 } else { a };
    let era = a.div_euclid(400);
    let yoe = a - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

fn dias_no_mes(a: i64, m: i64) -> i64 {
    match m {
        2 if a % 4 == 0 && (a % 100 != 0 || a % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

#[allow(clippy::too_many_arguments)]
fn lida(a: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64, precisao: Precisao, fuso: Option<Fuso>) -> Option<Lida> {
    if !(1..=9999).contains(&a) || !(1..=12).contains(&mo) || d < 1 || d > dias_no_mes(a, mo) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    Some(Lida { segs: dias_civis(a, mo, d) * 86_400 + h * 3600 + mi * 60 + s.min(59), precisao, fuso })
}

fn deslocamento(c: &mut Cur) -> Option<Fuso> {
    let sinal = match c.b.get(c.i)? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    c.i += 1;
    let h = c.num(2)?;
    c.um(b":");
    let m = c.num(2).unwrap_or(0);
    if h > 14 || m > 59 {
        return None;
    }
    Some(Fuso::Deslocamento((sinal * (h * 60 + m)) as i32))
}

/// Fuso declarado em texto: `Z`, `UTC`, `GMT`, `+hh:mm`, `-hhmm`, `+hh`.
fn fuso_de_texto(t: &str) -> Option<Fuso> {
    let t = t.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if ["Z", "UTC", "GMT"].iter().any(|z| t.eq_ignore_ascii_case(z)) {
        return Some(Fuso::Utc);
    }
    let mut c = Cur { b: t.as_bytes(), i: 0 };
    let f = deslocamento(&mut c)?;
    c.fim().then_some(f)
}

const MESES: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

/// `Wed Dec 07 14:17:05 2026` (ctime, usado no IDIT) e
/// `Sat, 07 Dec 2026 14:17:05 +0000` (RFC 2822).
fn por_extenso(t: &str) -> Option<Lida> {
    let p: Vec<&str> = t.split_whitespace().collect();
    let mes = |s: &str| s.get(..3).and_then(|s| MESES.iter().position(|m| s.eq_ignore_ascii_case(m))).map(|i| i as i64 + 1);
    let n = |s: &str| s.parse::<i64>().ok();
    let hora = |s: &str| -> Option<(i64, i64, i64)> {
        let h: Vec<i64> = s.split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
        match h[..] {
            [h, m, s] => Some((h, m, s)),
            [h, m] => Some((h, m, 0)),
            _ => None,
        }
    };
    if p.len() == 5 && !p[0].ends_with(',') {
        let (h, mi, s) = hora(p[3])?;
        return lida(n(p[4])?, mes(p[1])?, n(p[2])?, h, mi, s, Precisao::Segundo, None);
    }
    if (5..=6).contains(&p.len()) && p[0].ends_with(',') {
        let (h, mi, s) = hora(p[4])?;
        let fuso = match p.get(5) {
            Some(z) => Some(fuso_de_texto(z)?),
            None => None,
        };
        return lida(n(p[3])?, mes(p[2])?, n(p[1])?, h, mi, s, Precisao::Segundo, fuso);
    }
    None
}

/// Datas numéricas: `2026:12:07 14:17:05` (Exif), `2026-12-07T14:17:05-03:00`,
/// `2026-12-07`, `2026`, com fração de segundo e fuso opcionais.
fn interpretar(t: &str) -> Option<Lida> {
    let t = t.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if let Some(l) = por_extenso(t) {
        return Some(l);
    }
    let mut c = Cur { b: t.as_bytes(), i: 0 };
    let ano = c.num(4)?;
    if c.fim() {
        return lida(ano, 1, 1, 0, 0, 0, Precisao::Ano, None);
    }
    if !c.um(b"-:/.") {
        return None;
    }
    let mes = c.num(2)?;
    if c.fim() {
        return lida(ano, mes, 1, 0, 0, 0, Precisao::Mes, None);
    }
    if !c.um(b"-:/.") {
        return None;
    }
    let dia = c.num(2)?;
    if c.fim() {
        return lida(ano, mes, dia, 0, 0, 0, Precisao::Dia, None);
    }
    if !c.um(b"T ") {
        return None;
    }
    while c.um(b" ") {}
    let h = c.num(2)?;
    c.um(b":");
    let mi = c.num(2)?;
    let (s, precisao) = if c.um(b":") {
        (c.num(2)?, Precisao::Segundo)
    } else {
        match c.num(2) {
            Some(s) => (s, Precisao::Segundo),
            None => (0, Precisao::Minuto),
        }
    };
    if c.um(b".,") {
        while c.num(1).is_some() {}
    }
    while c.um(b" ") {}
    let fuso = if c.fim() { None } else { Some(fuso_de_texto(std::str::from_utf8(&c.b[c.i..]).ok()?)?) };
    lida(ano, mes, dia, h, mi, s, precisao, fuso)
}

// ---------------------------------------------------------------------------
// Coleta.

/// Datas do sistema de arquivos, lidas por quem chama (só metadados).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatasDoSistema {
    pub criacao: Option<i64>,
    pub modificacao: Option<i64>,
}

impl DatasDoSistema {
    /// Lê as datas de criação e modificação do arquivo, sem abri-lo.
    pub fn ler(caminho: &Path) -> DatasDoSistema {
        match std::fs::metadata(caminho) {
            Ok(m) => DatasDoSistema { criacao: m.created().ok().map(util::unix), modificacao: m.modified().ok().map(util::unix) },
            Err(_) => DatasDoSistema::default(),
        }
    }

    pub fn datas(&self) -> Vec<DataRegistrada> {
        let mut out = Vec::new();
        for (v, rotulo, papel) in [(self.criacao, "Criação no sistema de arquivos", Papel::Criacao), (self.modificacao, "Modificação no sistema de arquivos", Papel::Modificacao)] {
            if let Some(s) = v {
                out.push(DataRegistrada {
                    rotulo: rotulo.into(),
                    fonte: Fonte::SistemaDeArquivos,
                    papel,
                    conjunto: "sistema de arquivos".into(),
                    caminho: String::new(),
                    campo: String::new(),
                    offset: None,
                    texto: util::iso_utc(s),
                    instante: Some(s),
                    fuso: Fuso::Utc,
                    precisao: Precisao::Segundo,
                    nao_preenchida: false,
                    nota: "sistema de arquivos: a fonte menos confiável; muda com cópias, extração de arquivos compactados e ferramentas".into(),
                });
            }
        }
        out
    }
}

/// Todas as datas declaradas no arquivo, mais as do sistema de arquivos.
pub fn datas_do_arquivo(arquivo: &ParsedFile, sistema: &DatasDoSistema) -> Vec<DataRegistrada> {
    let mut out = datas_internas(arquivo);
    out.extend(sistema.datas());
    out
}

/// Só as datas declaradas dentro do arquivo, em ordem de arquivo.
pub fn datas_internas(arquivo: &ParsedFile) -> Vec<DataRegistrada> {
    let mut out = Vec::new();
    for n in &arquivo.root {
        visitar(n, &arquivo.format, &mut out);
    }
    if arquivo.format == "DAV" {
        dav(arquivo, &mut out);
    }
    repetidas(arquivo, &mut out);
    out.truncate(MAX_DATAS);
    out
}

fn visitar(n: &Node, formato: &str, out: &mut Vec<DataRegistrada>) {
    if out.len() >= MAX_DATAS {
        return;
    }
    match (n.name.as_str(), formato) {
        ("mvhd" | "tkhd" | "mdhd", "ISO-BMFF") => bmff(n, out),
        ("IDIT" | "ICRD" | "bext", "RIFF") => riff(n, out),
        ("DateUTC", "Matroska") => matroska(n, out),
        ("tIME", "PNG") => {
            if let Some(f) = n.field("modification_time") {
                out.push(data("Última modificação da imagem (tIME)", Papel::Modificacao, n, f).interpretar(Fuso::Utc).nota("UTC, conforme a norma PNG"));
            }
        }
        ("ID3v2", _) => id3(n, out),
        ("ID3v1", _) => {
            if let Some(f) = n.field("year") {
                out.push(data("Ano (ID3v1)", Papel::Outra, n, f).interpretar(Fuso::Local));
            }
        }
        ("comments" | "VORBIS_COMMENT", _) => {
            for f in n.fields.iter().filter(|f| matches!(f.name.as_str(), "DATE" | "CREATION_TIME")) {
                let papel = if f.name == "DATE" { Papel::Outra } else { Papel::Criacao };
                out.push(data(format!("Comentário {} (Vorbis)", f.name), papel, n, f).interpretar(Fuso::Local));
            }
        }
        _ => {}
    }
    if formato == "ISO-BMFF" && (n.name == "©day" || n.name.to_ascii_lowercase().contains("date")) {
        item_bmff(n, out);
    }
    if n.children.iter().any(|c| c.name == "IFD0" || c.name == "ExifIFD") {
        exif(n, out);
    }
    for f in &n.fields {
        if let Value::Text(t) = &f.value {
            if f.name == "xmp" || f.name == "XML:com.adobe.xmp" {
                xmp(n, f, t, out);
            } else if f.name == "Creation Time" && formato == "PNG" {
                out.push(data("Criação (texto PNG 'Creation Time')", Papel::Criacao, n, f).interpretar(Fuso::Local));
            }
        }
    }
    for c in &n.children {
        visitar(c, formato, out);
    }
}

/// `mvhd`, `tkhd` e `mdhd`: segundos desde 1904-01-01 UTC; zero é não preenchido.
fn bmff(n: &Node, out: &mut Vec<DataRegistrada>) {
    let de = match n.name.as_str() {
        "mvhd" => "do filme",
        "tkhd" => "da trilha",
        _ => "da mídia",
    };
    for (campo, papel, nome) in [("creation_time", Papel::Criacao, "Criação"), ("modification_time", Papel::Modificacao, "Modificação")] {
        let Some(f) = n.field(campo) else { continue };
        let Value::UInt(v) = f.value else { continue };
        let mut d = data(format!("{nome} {de} ({})", n.name), papel, n, f).nota("segundos desde 1904-01-01 UTC");
        d.fuso = Fuso::Utc;
        if v == 0 {
            d.nao_preenchida = true;
        } else if v > u32::MAX as u64 * 16 {
            d = d.nota("valor fora do intervalo plausível");
        } else {
            d.precisao = Precisao::Segundo;
            d.instante = Some(EPOCA_1904 + v as i64);
        }
        out.push(d);
    }
}

/// Item de metadados com data: `©day` (udta ou ilst) e chaves QuickTime
/// como `com.apple.quicktime.creationdate`.
fn item_bmff(n: &Node, out: &mut Vec<DataRegistrada>) {
    let (dono, f) = match n.field("value") {
        Some(f) => (n, f),
        None => match n.children.iter().find(|c| c.name == "data").and_then(|c| c.field("value").map(|f| (c, f))) {
            Some(x) => x,
            None => return,
        },
    };
    if !matches!(f.value, Value::Text(_)) {
        return;
    }
    let papel = if n.name.to_ascii_lowercase().contains("creationdate") { Papel::Criacao } else { Papel::Outra };
    let mut d = data(format!("Metadado de data ({})", n.name), papel, dono, f);
    d.conjunto = n.path.clone();
    out.push(d.interpretar(Fuso::Local));
}

fn exif(n: &Node, out: &mut Vec<DataRegistrada>) {
    let filho = |nome: &str| n.children.iter().find(|c| c.name == nome);
    let (ifd0, exif, gps) = (filho("IFD0"), filho("ExifIFD"), filho("GPS"));
    // OffsetTime* e SubSecTime* ficam no ExifIFD; o leitor nomeia só parte deles.
    let campo = |nome: &str| [exif, ifd0].into_iter().flatten().find_map(|no| no.field(nome));
    let tabela = [
        (ifd0, "DateTime", "OffsetTime", "SubSecTime", "Última alteração (Exif DateTime)", Papel::Modificacao),
        (exif, "DateTimeOriginal", "OffsetTimeOriginal", "SubSecTimeOriginal", "Captura (Exif DateTimeOriginal)", Papel::Captura),
        (exif, "DateTimeDigitized", "0x9012", "0x9292", "Digitalização (Exif DateTimeDigitized)", Papel::Captura),
    ];
    for (no, nome, nome_fuso, nome_fracao, rotulo, papel) in tabela {
        let Some((no, f)) = no.and_then(|x| x.field(nome).map(|f| (x, f))) else { continue };
        let mut d = data(rotulo, papel, no, f);
        d.conjunto = n.path.clone();
        let mut d = d.interpretar(Fuso::Local);
        if let Some(fo) = campo(nome_fuso) {
            let t = texto(fo);
            let nome_fo = if nome_fuso.starts_with("0x") { "OffsetTimeDigitized" } else { nome_fuso };
            match fuso_de_texto(&t) {
                Some(fuso) => {
                    if let (Some(s), Fuso::Local, false) = (d.instante, d.fuso, d.nao_preenchida) {
                        d.instante = Some(match fuso {
                            Fuso::Deslocamento(m) => s - m as i64 * 60,
                            _ => s,
                        });
                        d.fuso = fuso;
                    }
                    d = d.nota(format!("fuso declarado em {nome_fo} ({t})"));
                }
                None if vazia(&t) => d = d.nota(format!("{nome_fo} não preenchido")),
                None => d = d.nota(format!("{nome_fo} ilegível ({t})")),
            }
        }
        if let Some(fr) = campo(nome_fracao) {
            let nome_fr = if nome_fracao.starts_with("0x") { "SubSecTimeDigitized" } else { nome_fracao };
            d = d.nota(format!("fração de segundo em {nome_fr}: {}", texto(fr)));
        }
        out.push(d);
    }
    if let Some((g, fd)) = gps.and_then(|g| g.field("GPSDateStamp").map(|f| (g, f))) {
        let dia = texto(fd);
        let hora = g.field("GPSTimeStamp").map(texto);
        let mut d = data("Data e hora do GPS (GPSDateStamp/GPSTimeStamp)", Papel::Captura, g, fd);
        d.conjunto = n.path.clone();
        // GPSTimeStamp: três racionais (hora, minuto, segundo).
        let hms: Option<Vec<i64>> = hora.as_deref().and_then(|h| {
            h.split_whitespace()
                .map(|r| {
                    let (a, b) = r.split_once('/')?;
                    let (a, b) = (a.parse::<i64>().ok()?, b.parse::<i64>().ok()?);
                    (b > 0).then(|| a / b)
                })
                .collect()
        });
        d = match (hora, hms.as_deref()) {
            (Some(h), Some([hh, mm, ss])) => {
                d.campo = "GPSDateStamp/GPSTimeStamp".into();
                d.texto = format!("{dia} {h}");
                d.ler(&format!("{dia} {hh:02}:{mm:02}:{ss:02}"), Fuso::Utc)
            }
            _ => d.interpretar(Fuso::Utc),
        };
        out.push(d.nota("UTC, conforme a norma Exif"));
    }
}

const CHAVES_XMP: &[(&str, &str, Papel)] = &[
    ("xmp:CreateDate", "Criação (XMP xmp:CreateDate)", Papel::Criacao),
    ("xmp:ModifyDate", "Modificação (XMP xmp:ModifyDate)", Papel::Modificacao),
    ("xmp:MetadataDate", "Gravação dos metadados (XMP xmp:MetadataDate)", Papel::Outra),
    ("photoshop:DateCreated", "Criação do conteúdo (XMP photoshop:DateCreated)", Papel::Captura),
    ("exif:DateTimeOriginal", "Captura (XMP exif:DateTimeOriginal)", Papel::Captura),
];

/// Datas no texto XMP, como atributo (`chave="valor"`) ou elemento (`<chave>valor<`).
fn xmp(n: &Node, f: &Field, t: &str, out: &mut Vec<DataRegistrada>) {
    for (chave, rotulo, papel) in CHAVES_XMP {
        let mut ini = 0;
        while let Some(p) = t[ini..].find(chave) {
            let pos = ini + p;
            ini = pos + chave.len();
            if t[..pos].chars().last().is_some_and(|c| c.is_alphanumeric() || matches!(c, ':' | '/')) {
                continue;
            }
            let r = t[ini..].trim_start();
            let valor = if let Some(r) = r.strip_prefix('=') {
                let r = r.trim_start();
                let Some(q) = r.chars().next().filter(|q| matches!(q, '"' | '\'')) else { continue };
                let corpo = &r[1..];
                &corpo[..corpo.find(q).unwrap_or(corpo.len())]
            } else if let Some(corpo) = r.strip_prefix('>') {
                &corpo[..corpo.find('<').unwrap_or(corpo.len())]
            } else {
                continue;
            };
            let valor = valor.trim();
            if valor.is_empty() {
                continue;
            }
            // Offset aproximado se o XMP tiver bytes inválidos em UTF-8 antes do valor.
            let idx = valor.as_ptr() as usize - t.as_ptr() as usize;
            let mut d = data(*rotulo, *papel, n, f);
            d.campo = chave.to_string();
            d.offset = Some(f.offset + idx as u64);
            d.texto = valor.to_string();
            d.conjunto = format!("{}@xmp", n.path);
            out.push(d.interpretar(Fuso::Local));
            break;
        }
    }
}

fn riff(n: &Node, out: &mut Vec<DataRegistrada>) {
    match n.name.as_str() {
        "IDIT" => {
            if let Some(f) = n.field("value") {
                out.push(data("Digitalização (IDIT)", Papel::Captura, n, f).interpretar(Fuso::Local));
            }
        }
        "ICRD" => {
            if let Some(f) = n.field("value") {
                out.push(data("Criação (INFO ICRD)", Papel::Criacao, n, f).interpretar(Fuso::Local));
            }
        }
        _ => {
            let Some(fd) = n.field("OriginationDate") else { return };
            let hora = n.field("OriginationTime").map(texto).unwrap_or_default();
            let dia = texto(fd);
            let mut d = data("Origem (bext OriginationDate/OriginationTime)", Papel::Criacao, n, fd);
            d.campo = "OriginationDate/OriginationTime".into();
            d.texto = format!("{dia} {hora}").trim().to_string();
            let alvo = if vazia(&hora) { dia } else { format!("{dia} {}", hora.replace('-', ":")) };
            out.push(d.ler(&alvo, Fuso::Local));
        }
    }
}

/// `DateUTC`: nanossegundos desde 2001-01-01 UTC.
fn matroska(n: &Node, out: &mut Vec<DataRegistrada>) {
    let Some(f) = n.field("value") else { return };
    let Value::Int(ns) = f.value else { return };
    let mut d = data("Criação do segmento (DateUTC)", Papel::Criacao, n, f).nota("nanossegundos desde 2001-01-01 UTC");
    d.fuso = Fuso::Utc;
    if ns == 0 {
        d.nao_preenchida = true;
    } else {
        d.precisao = Precisao::Segundo;
        d.instante = Some(EPOCA_2001 + ns.div_euclid(1_000_000_000));
    }
    out.push(d);
}

fn id3(n: &Node, out: &mut Vec<DataRegistrada>) {
    let quadro = |ids: &[&str]| n.children.iter().find(|c| ids.contains(&c.name.as_str())).and_then(|c| c.field("value").map(|f| (c, f)));
    let tabela: [(&[&str], &str, Papel); 6] = [
        (&["TDRC"], "Gravação (ID3 TDRC)", Papel::Captura),
        (&["TDEN"], "Codificação (ID3 TDEN)", Papel::Criacao),
        (&["TDTG"], "Marcação (ID3 TDTG)", Papel::Outra),
        (&["TDRL"], "Lançamento (ID3 TDRL)", Papel::Outra),
        (&["TDOR"], "Lançamento original (ID3 TDOR)", Papel::Outra),
        (&["TORY", "TOR"], "Ano de lançamento original (ID3 TORY)", Papel::Outra),
    ];
    for (ids, rotulo, papel) in tabela {
        if let Some((c, f)) = quadro(ids) {
            let mut d = data(rotulo, papel, c, f);
            d.conjunto = n.path.clone();
            out.push(d.interpretar(Fuso::Local));
        }
    }
    // ID3v2.3: ano (TYER), dia e mês (TDAT, DDMM) e hora (TIME, HHMM) separados.
    if let Some((c, f)) = quadro(&["TYER", "TYE"]) {
        let quatro = |ids: &[&str]| quadro(ids).map(|(_, f)| texto(f)).filter(|t| t.len() == 4 && t.bytes().all(|b| b.is_ascii_digit()));
        let ano = texto(f);
        let mut d = data("Ano de gravação (ID3 TYER)", Papel::Captura, c, f);
        d.conjunto = n.path.clone();
        d = match (quatro(&["TDAT", "TDA"]), quatro(&["TIME", "TIM"])) {
            (Some(dm), hora) => {
                d.rotulo = "Gravação (ID3 TYER/TDAT/TIME)".into();
                d.texto = format!("{ano} {dm} {}", hora.clone().unwrap_or_default()).trim().to_string();
                let mut alvo = format!("{ano}-{}-{}", &dm[2..], &dm[..2]);
                if let Some(h) = hora {
                    alvo.push_str(&format!(" {}:{}", &h[..2], &h[2..]));
                }
                d.ler(&alvo, Fuso::Local)
            }
            _ => d.interpretar(Fuso::Local),
        };
        out.push(d);
    }
}

/// DAV: data e hora do primeiro e do último quadro, no relógio do gravador.
fn dav(arquivo: &ParsedFile, out: &mut Vec<DataRegistrada>) {
    let quadros: Vec<(&Node, &Field)> = arquivo.root.iter().filter(|n| n.name == "DHAV").filter_map(|n| n.field("date").map(|f| (n, f))).collect();
    let mut escolhidos = vec![(quadros.first(), "Primeiro quadro (DAV)")];
    if quadros.len() > 1 {
        escolhidos.push((quadros.last(), "Último quadro (DAV)"));
    }
    for (q, rotulo) in escolhidos {
        let Some(&(no, f)) = q else { continue };
        // O leitor decodifica o valor empacotado na nota: "AAAA-MM-DD hh:mm:ss (relógio do gravador)".
        let decodificado = f.note.as_deref().unwrap_or("").split(" (").next().unwrap_or("").to_string();
        let d = data(rotulo, Papel::Outra, no, f).ler(&decodificado, Fuso::Local).nota(format!("valor empacotado; relógio do gravador: {decodificado}"));
        out.push(d);
    }
}

/// Primeira e última ocorrência de uma data que se repete no fluxo, e quantas há.
#[derive(Default)]
struct Extremos<'a> {
    primeira: Option<(&'a Node, &'a Field)>,
    ultima: Option<(&'a Node, &'a Field)>,
    n: usize,
}

impl<'a> Extremos<'a> {
    fn ver(&mut self, x: (&'a Node, &'a Field)) {
        self.n += 1;
        let legivel = !texto(x.1).starts_with("inválid") && !texto(x.1).contains("BCD inválido");
        if !legivel {
            return;
        }
        self.primeira.get_or_insert(x);
        self.ultima = Some(x);
    }
}

/// [MDPM do SEI (AVCHD), TDT, TOT].
fn coletar<'a>(nos: &'a [Node], ext: &mut [Extremos<'a>; 3]) {
    for n in nos {
        let k = match n.name.as_str() {
            "SEI" | "SEI_sufixo" => n.field("mdpm_datetime").map(|f| (0, f)),
            "TDT" => n.field("utc_time").map(|f| (1, f)),
            "TOT" => n.field("utc_time").map(|f| (2, f)),
            _ => None,
        };
        if let Some((k, f)) = k {
            ext[k].ver((n, f));
        }
        coletar(&n.children, ext);
    }
}

/// Datas que se repetem ao longo do fluxo de vídeo: a data de gravação das
/// câmeras AVCHD (SEI MDPM, a cada quadro) e a hora da transmissão DVB (TDT e
/// TOT, a cada poucos segundos). Só a primeira e a última ocorrência; a
/// primeira de todas é tomada como captura, as demais só se registram.
const NOTA_TDT: &str = "relógio da emissora: UTC na DVB (Europa), hora local no ISDB (Japão; Brasil, SBTVD); tratado como hora local sem fuso. Numa gravação de transmissão, indica quando foi gravada";

fn repetidas(arquivo: &ParsedFile, out: &mut Vec<DataRegistrada>) {
    let mut ext: [Extremos; 3] = Default::default();
    coletar(&arquivo.root, &mut ext);
    let [mdpm, tdt, tot] = ext;
    let mut captura = true;
    for (e, inicio, fim, padrao, nota) in [
        (mdpm, "Início da gravação (AVCHD MDPM)", "Fim da gravação (AVCHD MDPM)", Fuso::Local, "SEI user_data_unregistered (MDPM)"),
        (tdt, "Hora da transmissão, primeira TDT", "Hora da transmissão, última TDT", Fuso::Local, NOTA_TDT),
        (tot, "Hora da transmissão, primeira TOT", "Hora da transmissão, última TOT", Fuso::Local, NOTA_TDT),
    ] {
        let mut lista = vec![(e.primeira, inicio)];
        let distinta = matches!((e.primeira, e.ultima), (Some((a, _)), Some((b, _))) if !std::ptr::eq(a, b));
        if distinta {
            lista.push((e.ultima, fim));
        }
        for (x, rotulo) in lista {
            let Some((no, f)) = x else { continue };
            let papel = if captura { Papel::Captura } else { Papel::Outra };
            captura = false;
            let mut d = data(rotulo, papel, no, f).interpretar(padrao).nota(nota).nota(format!("{} ocorrência(s) lida(s); em arquivos muito longos o detalhamento é limitado e a última lida pode não ser a última do arquivo", e.n));
            if let Some(n) = f.note.as_deref().filter(|n| no.name.starts_with("SEI") && !n.is_empty()) {
                d = d.nota(n);
            }
            // Deslocamentos locais declarados na TOT (descritor local_time_offset).
            for l in no.fields.iter().filter(|l| l.name.starts_with("local_time_offset")) {
                d = d.nota(format!("deslocamento local declarado: {}", texto(l)));
            }
            out.push(d);
        }
    }
}

// ---------------------------------------------------------------------------
// Incoerências.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TipoIncoerencia {
    /// Criação posterior à modificação no mesmo nó ou bloco.
    CriacaoAposModificacao,
    /// Datas de criação ou captura que deveriam coincidir e não coincidem.
    Divergencia,
    /// Data interna posterior à modificação no sistema de arquivos.
    PosteriorAoSistema,
    NoFuturo,
    NaoPreenchida,
    /// Diferença de horas exatas entre hora local e UTC: provável fuso.
    ProvavelFuso,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Incoerencia {
    pub tipo: TipoIncoerencia,
    /// Só informa (fuso provável, campo não preenchido, cópia no sistema de arquivos).
    pub informativa: bool,
    pub texto: String,
    /// Índices das datas envolvidas.
    pub datas: Vec<usize>,
}

fn duracao(s: i64) -> String {
    let s = s.abs();
    match s {
        0..=119 => format!("{s} s"),
        120..=7199 => format!("{} min {} s", s / 60, s % 60),
        7200..=172_799 => format!("{} h {} min", s / 3600, s % 3600 / 60),
        _ => format!("{} dias", s / 86_400),
    }
}

/// Folga que a incerteza de fuso e de precisão impõe a uma data.
fn margem(d: &DataRegistrada) -> i64 {
    TOLERANCIA + if d.fuso == Fuso::Local { MAX_FUSO } else { 0 } + folga_de_precisao(d)
}

fn folga_de_precisao(d: &DataRegistrada) -> i64 {
    match d.precisao {
        Precisao::Dia => 86_400,
        Precisao::Minuto => 60,
        _ => 0,
    }
}

/// Fusos em uso são múltiplos de 15 minutos (UTC+05:45, UTC+09:30...).
const QUARTO_DE_HORA: i64 = 900;
/// Defasagem tolerada entre a data do GPS e a do relógio do equipamento.
const FOLGA_GPS: i64 = 20;

fn de_gps(d: &DataRegistrada) -> bool {
    d.campo.starts_with("GPSDateStamp")
}

/// Datas de `mvhd`, `tkhd` e `mdhd`, que muitos equipamentos gravam em hora local.
fn de_cabecalho_bmff(d: &DataRegistrada) -> bool {
    d.fonte == Fonte::Estrutura && ["(mvhd)", "(tkhd)", "(mdhd)"].iter().any(|s| d.rotulo.ends_with(s))
}

fn descrever(d: &DataRegistrada) -> String {
    format!("{} ({}, {})", d.rotulo, d.instante_texto(), d.local())
}

/// Incoerências entre as datas. `agora` é o momento da análise (segundos Unix).
/// Os textos descrevem a observação e suas explicações possíveis; não concluem.
pub fn incoerencias(datas: &[DataRegistrada], agora: i64) -> Vec<Incoerencia> {
    let mut out = Vec::new();
    let mut add = |tipo, informativa, texto: String, datas: Vec<usize>| out.push(Incoerencia { tipo, informativa, texto, datas });
    let precisa = |d: &DataRegistrada| d.instante.is_some() && matches!(d.precisao, Precisao::Minuto | Precisao::Segundo);

    for (i, d) in datas.iter().enumerate().filter(|(_, d)| d.nao_preenchida) {
        add(
            TipoIncoerencia::NaoPreenchida,
            true,
            format!("{} ({}) não está preenchida (valor zero ou vazio). Por si, não é indício de alteração: muitos equipamentos e programas não gravam esse campo.", d.rotulo, d.local()),
            vec![i],
        );
    }

    // Criação (ou captura) posterior à modificação no mesmo conjunto.
    for (i, c) in datas.iter().enumerate().filter(|(_, d)| matches!(d.papel, Papel::Criacao | Papel::Captura) && d.instante.is_some()) {
        for (j, m) in datas.iter().enumerate().filter(|(_, d)| d.papel == Papel::Modificacao && d.instante.is_some()) {
            if c.conjunto != m.conjunto || c.fonte != m.fonte {
                continue;
            }
            // Duas datas no mesmo relógio local não têm incerteza de fuso entre si.
            let folga = TOLERANCIA + if (c.fuso == Fuso::Local) != (m.fuso == Fuso::Local) { MAX_FUSO } else { 0 } + folga_de_precisao(c).max(folga_de_precisao(m));
            let (ic, im) = (c.instante.unwrap_or(0), m.instante.unwrap_or(0));
            if ic <= im + folga {
                continue;
            }
            if c.fonte == Fonte::SistemaDeArquivos {
                add(
                    TipoIncoerencia::CriacaoAposModificacao,
                    true,
                    format!("No sistema de arquivos, a criação ({}) é posterior à modificação ({}). É o comum quando o arquivo é copiado: o sistema registra a cópia como criação e preserva a data de modificação. Por si, não indica alteração do conteúdo.", c.instante_texto(), m.instante_texto()),
                    vec![i, j],
                );
            } else {
                add(
                    TipoIncoerencia::CriacaoAposModificacao,
                    false,
                    format!("{} é posterior a {} em {}. Pode decorrer de relógio ajustado entre as gravações ou de regravação dos metadados; convém confrontar com as demais datas.", descrever(c), descrever(m), duracao(ic - im)),
                    vec![i, j],
                );
            }
        }
    }

    // Datas internas de criação/captura que deveriam coincidir: todas contra a primeira.
    let grupo: Vec<usize> = (0..datas.len()).filter(|&i| datas[i].fonte == Fonte::Estrutura && matches!(datas[i].papel, Papel::Criacao | Papel::Captura) && precisa(&datas[i])).collect();
    if let Some((&r, resto)) = grupo.split_first() {
        let a = &datas[r];
        for &i in resto {
            let b = &datas[i];
            let dif = b.instante.unwrap_or(0) - a.instante.unwrap_or(0);
            // O relógio do GPS e o do equipamento costumam se afastar alguns segundos.
            let gps = if de_gps(a) || de_gps(b) { FOLGA_GPS } else { 0 };
            let tol = TOLERANCIA + gps + if a.precisao == Precisao::Minuto || b.precisao == Precisao::Minuto { 60 } else { 0 };
            if dif.abs() <= tol {
                continue;
            }
            let mista = (a.fuso == Fuso::Local) != (b.fuso == Fuso::Local);
            // Duas datas "UTC", uma delas de campo que muitos equipamentos gravam em hora local.
            let cabecalho_local = a.fuso != Fuso::Local && b.fuso != Fuso::Local && (de_cabecalho_bmff(a) || de_cabecalho_bmff(b));
            let resto = dif.abs() % QUARTO_DE_HORA;
            let multiplo = resto <= tol || QUARTO_DE_HORA - resto <= tol;
            if (mista || cabecalho_local) && multiplo && dif.abs() <= MAX_FUSO + tol {
                let quartos = (dif.abs() + QUARTO_DE_HORA / 2) / QUARTO_DE_HORA;
                let (h, min) = (quartos / 4, quartos % 4 * 15);
                let quanto = match (h, min) {
                    (h, 0) => format!("{h} h"),
                    (0, m) => format!("{m} min"),
                    (h, m) => format!("{h} h {m} min"),
                };
                let texto = if mista {
                    format!("{} e {} diferem em {quanto}, múltiplo de 15 minutos, entre uma data em hora local sem fuso declarado e outra com referência a UTC: provável diferença de fuso horário, não incoerência.", descrever(b), descrever(a))
                } else {
                    format!(
                        "{} e {} diferem em {quanto}, múltiplo de 15 minutos. Ambas são lidas como UTC, mas muitas câmeras e celulares gravam as datas de mvhd, tkhd e mdhd em hora local, embora a norma preveja UTC; se for o caso deste equipamento, a diferença corresponde ao fuso horário e não a incoerência. Convém confirmar com as demais datas.",
                        descrever(b),
                        descrever(a)
                    )
                };
                add(TipoIncoerencia::ProvavelFuso, true, texto, vec![r, i]);
            } else {
                add(
                    TipoIncoerencia::Divergencia,
                    false,
                    format!(
                        "{} difere de {} em {}. Datas de criação e de captura do mesmo arquivo costumam coincidir (tolerância de {TOLERANCIA} s){}; a diferença pode ter explicação técnica (relógio do equipamento, defasagem do receptor GPS, trilha acrescentada depois, regravação do contêiner) e convém confrontá-la com as demais datas.",
                        descrever(b),
                        descrever(a),
                        duracao(dif),
                        if mista { "; uma delas está em hora local sem fuso declarado" } else { "" }
                    ),
                    vec![r, i],
                );
            }
        }
    }

    // Data interna posterior à modificação no sistema de arquivos.
    if let Some(s) = datas.iter().position(|d| d.fonte == Fonte::SistemaDeArquivos && d.papel == Papel::Modificacao && d.instante.is_some()) {
        let limite = datas[s].instante.unwrap_or(0);
        for (i, d) in datas.iter().enumerate().filter(|(_, d)| d.fonte == Fonte::Estrutura) {
            if let Some(v) = d.instante.filter(|v| *v > limite + margem(d)) {
                add(
                    TipoIncoerencia::PosteriorAoSistema,
                    false,
                    format!(
                        "{} é posterior, em {}, à modificação do arquivo no sistema de arquivos ({}). Em princípio, o arquivo não declararia data posterior à sua última gravação; explicações possíveis: relógio do equipamento adiantado, fuso mal declarado ou data do sistema de arquivos alterada por cópia ou ferramenta (a fonte menos confiável).",
                        descrever(d),
                        duracao(v - limite),
                        datas[s].instante_texto()
                    ),
                    vec![i, s],
                );
            }
        }
    }

    for (i, d) in datas.iter().enumerate() {
        if let Some(v) = d.instante.filter(|v| *v > agora + margem(d)) {
            add(
                TipoIncoerencia::NoFuturo,
                false,
                format!("{} é posterior, em {}, ao momento da análise ({}). Pode indicar relógio do equipamento desajustado ou valor gravado incorretamente.", descrever(d), duracao(v - agora), util::iso_utc(agora)),
                vec![i],
            );
        }
    }
    out.truncate(MAX_INCOERENCIAS);
    out
}

// ---------------------------------------------------------------------------
// Caso.

/// Uma data da linha do tempo do caso, com o item a que pertence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntradaDaLinha {
    pub caminho: String,
    pub nome: String,
    pub sha256: String,
    pub data: DataRegistrada,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LinhaDoTempo {
    /// Ordenadas por instante; datas sem instante ficam no fim.
    pub entradas: Vec<EntradaDaLinha>,
    /// Itens analisados por versão anterior, sem datas guardadas: reanalisar
    /// (pelo lote) para obtê-las.
    pub sem_datas: Vec<String>,
}

impl Caso {
    /// Grava (substituindo) as datas de itens: (caminho, chave da análise, datas).
    pub(crate) fn gravar_datas(&mut self, itens: &[(String, String, Vec<DataRegistrada>)]) -> Result<(), Erro> {
        let agora = util::agora_utc();
        let tx = self.conn.transaction().map_err(db)?;
        for (caminho, chave, datas) in itens {
            let json = serde_json::to_string(datas).map_err(|e| Erro(e.to_string()))?;
            tx.execute(
                "INSERT INTO datas (caminho, chave_analise, json, gravado_em) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(caminho) DO UPDATE SET chave_analise = excluded.chave_analise, json = excluded.json, gravado_em = excluded.gravado_em",
                params![caminho, chave, json, agora],
            )
            .map_err(db)?;
        }
        tx.commit().map_err(db)
    }

    /// Datas internas já guardadas, por SHA-256 (para reaproveitar no lote).
    pub(crate) fn datas_internas_por_hash(&self) -> Result<HashMap<String, Vec<DataRegistrada>>, Erro> {
        let mut st = self.conn.prepare("SELECT chave_analise, json FROM datas").map_err(db)?;
        let linhas = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(db)?;
        let mut out = HashMap::new();
        for l in linhas {
            let (chave, json) = l.map_err(db)?;
            if let Ok(v) = serde_json::from_str::<Vec<DataRegistrada>>(&json) {
                out.insert(chave, v.into_iter().filter(|d| d.fonte == Fonte::Estrutura).collect());
            }
        }
        Ok(out)
    }

    /// Datas de um item; `None` se o item foi analisado antes de as datas
    /// serem guardadas (reanalisar para obtê-las).
    pub fn datas_do_item(&self, caminho: &str) -> Result<Option<Vec<DataRegistrada>>, Erro> {
        let linha: Option<(String, Option<String>, Option<String>)> = self
            .conn
            .query_row(
                "SELECT i.chave_analise, d.chave_analise, d.json FROM itens i LEFT JOIN datas d ON d.caminho = i.caminho WHERE i.caminho = ?1",
                params![caminho],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(db)?;
        Ok(match linha {
            Some((chave, Some(chave_d), Some(json))) if chave == chave_d => serde_json::from_str(&json).ok(),
            _ => None,
        })
    }

    /// Todas as datas dos itens do caso, ordenadas por instante.
    pub fn linha_do_tempo(&self) -> Result<LinhaDoTempo, Erro> {
        let mut st = self
            .conn
            .prepare("SELECT i.caminho, i.chave_analise, d.chave_analise, d.json FROM itens i LEFT JOIN datas d ON d.caminho = i.caminho ORDER BY i.ordem")
            .map_err(db)?;
        let linhas = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, Option<String>>(3)?))).map_err(db)?;
        let mut out = LinhaDoTempo::default();
        for l in linhas {
            let (caminho, chave, chave_d, json) = l.map_err(db)?;
            let datas = match (chave_d, json) {
                (Some(c), Some(j)) if c == chave => serde_json::from_str::<Vec<DataRegistrada>>(&j).ok(),
                _ => None,
            };
            let Some(datas) = datas else {
                out.sem_datas.push(caminho);
                continue;
            };
            let nome = Path::new(&caminho).file_name().map_or_else(|| caminho.clone(), |n| n.to_string_lossy().into_owned());
            let sha256 = if chave.starts_with("erro:") { String::new() } else { chave };
            out.entradas.extend(datas.into_iter().map(|data| EntradaDaLinha { caminho: caminho.clone(), nome: nome.clone(), sha256: sha256.clone(), data }));
        }
        out.entradas.sort_by_key(|e| (e.data.instante.is_none(), e.data.instante));
        Ok(out)
    }
}

/// Linha do tempo em CSV (separador `;`, UTF-8 com BOM).
pub fn csv(linha: &LinhaDoTempo) -> String {
    let cab = ["Arquivo", "Caminho", "SHA-256", "Data", "Fonte", "Nó", "Campo", "Offset", "Texto no arquivo", "Instante", "Fuso", "Precisão", "Não preenchida", "Observação"];
    let mut out = String::from("\u{FEFF}");
    out.push_str(&util::linha_csv(&cab.map(String::from)));
    for e in &linha.entradas {
        let d = &e.data;
        let fonte = if d.fonte == Fonte::SistemaDeArquivos { "sistema de arquivos" } else { "arquivo" };
        out.push_str(&util::linha_csv(&[
            e.nome.clone(),
            e.caminho.clone(),
            e.sha256.clone(),
            d.rotulo.clone(),
            fonte.into(),
            d.caminho.clone(),
            d.campo.clone(),
            d.offset.map_or(String::new(), |o| o.to_string()),
            d.texto.clone(),
            d.instante_texto(),
            d.fuso.rotulo(),
            format!("{:?}", d.precisao).to_lowercase(),
            if d.nao_preenchida { "sim".into() } else { String::new() },
            d.nota.clone(),
        ]));
    }
    for c in &linha.sem_datas {
        let nome = Path::new(c).file_name().map_or_else(|| c.clone(), |n| n.to_string_lossy().into_owned());
        let mut l = vec![nome, c.clone(), String::new(), "reanalisar para obter datas".into()];
        l.resize(cab.len(), String::new());
        out.push_str(&util::linha_csv(&l));
    }
    out
}

#[cfg(test)]
mod testes {
    use super::*;

    fn le(t: &str) -> Option<(String, Precisao, Option<Fuso>)> {
        interpretar(t).map(|l| (util::iso_utc(l.segs), l.precisao, l.fuso))
    }

    #[test]
    fn textos_de_data() {
        let s = |t: &str| le(t).map(|x| x.0);
        assert_eq!(le("2026:12:07 14:17:05"), Some(("2026-12-07T14:17:05Z".into(), Precisao::Segundo, None)));
        assert_eq!(le("2023-05-01T10:00:00-0300").unwrap().2, Some(Fuso::Deslocamento(-180)));
        assert_eq!(le("2023-05-01T10:00:00.123+05:30").unwrap().2, Some(Fuso::Deslocamento(330)));
        assert_eq!(le("2023-05-01T10:00:00Z").unwrap().2, Some(Fuso::Utc));
        assert_eq!(le("2023-05-01T10:00").unwrap().1, Precisao::Minuto);
        assert_eq!(le("2026").unwrap().1, Precisao::Ano);
        assert_eq!(le("2026-12-07").unwrap().1, Precisao::Dia);
        assert_eq!(s("Wed Dec 07 14:17:05 2026\n"), Some("2026-12-07T14:17:05Z".into()));
        assert_eq!(le("Sat, 07 Dec 2026 14:17:05 +0000"), Some(("2026-12-07T14:17:05Z".into(), Precisao::Segundo, Some(Fuso::Deslocamento(0)))));
        assert_eq!(s("2024-02-29 00:00:00"), Some("2024-02-29T00:00:00Z".into()));
        for invalido in ["2025-02-29", "2026-13-01", "2026-12-07 25:00", "ontem", "2026-12-07 14:17:05 lixo", "12/07/2026"] {
            assert!(interpretar(invalido).is_none(), "{invalido}");
        }
        assert!(vazia("0000:00:00 00:00:00") && vazia("    :  :     ") && !vazia("2026"));
        assert_eq!(dias_civis(1970, 1, 1), 0);
        assert_eq!(Fuso::Deslocamento(-210).rotulo(), "UTC-03:30");
    }

    fn dr(rotulo: &str, campo: &str, fuso: Fuso, instante: i64) -> DataRegistrada {
        DataRegistrada {
            rotulo: rotulo.into(),
            fonte: Fonte::Estrutura,
            papel: Papel::Captura,
            conjunto: rotulo.into(),
            caminho: "x".into(),
            campo: campo.into(),
            offset: None,
            texto: String::new(),
            instante: Some(instante),
            fuso,
            precisao: Precisao::Segundo,
            nao_preenchida: false,
            nota: String::new(),
        }
    }

    fn tipos(datas: &[DataRegistrada]) -> Vec<(TipoIncoerencia, String)> {
        incoerencias(datas, 2_000_000_000).into_iter().map(|i| (i.tipo, i.texto)).collect()
    }

    fn no_com(nome: &str, offset: u64, campos: &[(&str, &str)], filhos: Vec<Node>) -> Node {
        let fields = campos.iter().map(|(n, v)| Field { name: (*n).into(), value: Value::Text((*v).into()), offset, size: 5, note: None }).collect();
        Node { id: 0, name: nome.into(), path: String::new(), offset, size: 188, header_size: 0, fields, children: filhos }
    }

    #[test]
    fn datas_repetidas_no_fluxo() {
        let sei = |o: u64, t: &str| no_com("PES", o, &[], vec![no_com("SEI", o + 20, &[("mdpm_datetime", t)], vec![])]);
        let mut f = ParsedFile {
            format: "MPEG-TS".into(),
            size: 10_000,
            root: vec![no_com("bloco", 0, &[], vec![sei(0, "2016-01-09 07:08:32-05:00"), sei(188, "2016-01-09 07:08:33-05:00"), sei(376, "2016-01-09 07:08:35-05:00")])],
            diagnostics: Vec::new(),
        };
        f.finalize();
        let d = datas_internas(&f);
        assert_eq!(d.iter().map(|d| (d.rotulo.as_str(), d.papel, d.fuso, d.instante.map(util::iso_utc))).collect::<Vec<_>>(), [
            ("Início da gravação (AVCHD MDPM)", Papel::Captura, Fuso::Deslocamento(-300), Some("2016-01-09T12:08:32Z".into())),
            ("Fim da gravação (AVCHD MDPM)", Papel::Outra, Fuso::Deslocamento(-300), Some("2016-01-09T12:08:35Z".into())),
        ]);
        assert_eq!((d[0].campo.as_str(), d[0].offset), ("mdpm_datetime", Some(20)));
        // Início e fim da gravação não são tomados como divergência.
        assert!(incoerencias(&d, 2_000_000_000).is_empty());
        // TDT e TOT: sem fuso presumido (UTC na DVB, local no ISDB); a TOT leva
        // o deslocamento local à nota; a primeira ocorrência ilegível é pulada.
        let mut f = ParsedFile {
            format: "MPEG-TS".into(),
            size: 10_000,
            root: vec![no_com("bloco", 0, &[], vec![
                no_com("TDT", 0, &[("utc_time", "inválida: MJD 65535, hora ff:ff:ff")], vec![]),
                no_com("TDT", 94, &[("utc_time", "2026-12-08 14:30:00")], vec![]),
                no_com("TOT", 188, &[("utc_time", "2026-12-08 14:30:01"), ("local_time_offset[0]", "BRA, região 0: UTC-03:00")], vec![]),
            ])],
            diagnostics: Vec::new(),
        };
        f.finalize();
        let d = datas_internas(&f);
        assert_eq!(d.iter().map(|d| (d.rotulo.as_str(), d.papel, d.fuso, d.offset)).collect::<Vec<_>>(), [
            ("Hora da transmissão, primeira TDT", Papel::Captura, Fuso::Local, Some(94)),
            ("Hora da transmissão, primeira TOT", Papel::Outra, Fuso::Local, Some(188)),
        ]);
        assert!(d.iter().all(|d| d.instante.is_some()));
        assert!(d[1].nota.contains("BRA, região 0: UTC-03:00"));
    }

    #[test]
    fn provavel_fuso_em_quartos_de_hora_e_folga_do_gps() {
        const T: i64 = 1_767_268_800;
        // Hora local sem fuso contra UTC, 5 h 30 min (Índia): fuso, não divergência.
        let v = tipos(&[dr("Criação do filme (mvhd)", "creation_time", Fuso::Utc, T), dr("Metadado", "value", Fuso::Local, T + 5 * 3600 + 1800)]);
        assert_eq!(v.len(), 1);
        assert!(v[0].0 == TipoIncoerencia::ProvavelFuso && v[0].1.contains("5 h 30 min"), "{v:?}");
        // Duas datas "UTC", uma de mvhd, 3 h exatas: explicação da prática, sem afirmar.
        let v = tipos(&[dr("Criação do filme (mvhd)", "creation_time", Fuso::Utc, T + 3 * 3600), dr("Captura (Exif)", "DateTimeOriginal", Fuso::Deslocamento(-180), T)]);
        assert_eq!(v.len(), 1);
        assert!(v[0].0 == TipoIncoerencia::ProvavelFuso && v[0].1.contains("hora local") && v[0].1.contains("se for o caso"), "{v:?}");
        // Sem campo de cabeçalho, duas datas UTC 3 h apart continuam divergência.
        let v = tipos(&[dr("A", "x", Fuso::Utc, T + 3 * 3600), dr("B", "y", Fuso::Utc, T)]);
        assert_eq!(v[0].0, TipoIncoerencia::Divergencia);
        // GPS 15 s atrás do relógio: tolerado.
        assert!(tipos(&[dr("Captura (Exif)", "DateTimeOriginal", Fuso::Deslocamento(-180), T), dr("GPS", "GPSDateStamp/GPSTimeStamp", Fuso::Utc, T - 15)]).is_empty());
        // GPS contra hora local, 3 h e 12 s: fuso, não divergência.
        let v = tipos(&[dr("Captura (Exif)", "DateTimeOriginal", Fuso::Local, T - 3 * 3600 + 12), dr("GPS", "GPSDateStamp/GPSTimeStamp", Fuso::Utc, T)]);
        assert_eq!(v[0].0, TipoIncoerencia::ProvavelFuso);
        // Diferença que não é múltiplo de 15 min.
        let v = tipos(&[dr("Criação do filme (mvhd)", "creation_time", Fuso::Utc, T), dr("Metadado", "value", Fuso::Local, T + 3600 + 7 * 60)]);
        assert_eq!(v[0].0, TipoIncoerencia::Divergencia);
    }
}
