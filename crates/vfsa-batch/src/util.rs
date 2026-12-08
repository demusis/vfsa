//! Hashes, data/hora e CSV.

use md5::Md5;
use sha2::{Digest, Sha256, Sha512};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

pub fn sha512_hex(data: &[u8]) -> String {
    hex(&Sha512::digest(data))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hashes {
    pub sha512: String,
    pub sha256: String,
    pub md5: String,
}

/// SHA-512, SHA-256 e MD5 em uma única passada, em blocos (o arquivo pode ter vários GB).
pub fn hashes(data: &[u8]) -> Hashes {
    hashes_cancelavel(data, None).expect("sem sinal de cancelamento")
}

/// Como `hashes`, conferindo `cancelar` a cada bloco; `None` se cancelado.
pub fn hashes_cancelavel(data: &[u8], cancelar: Option<&AtomicBool>) -> Option<Hashes> {
    let (mut s5, mut s2, mut m) = (Sha512::new(), Sha256::new(), Md5::new());
    for bloco in data.chunks(BLOCO_HASH) {
        if cancelar.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return None;
        }
        s5.update(bloco);
        s2.update(bloco);
        m.update(bloco);
    }
    Some(Hashes { sha512: hex(&s5.finalize()), sha256: hex(&s2.finalize()), md5: hex(&m.finalize()) })
}

/// Tamanho do bloco entre verificações de cancelamento no cálculo dos hashes.
pub const BLOCO_HASH: usize = 8 << 20;

/// SHA-256 do arquivo inteiro, aberto somente para leitura.
pub fn sha256_arquivo(caminho: &Path) -> std::io::Result<String> {
    Ok(sha256_hex(vfsa_core::Evidence::open(caminho)?.bytes()))
}

/// Segundos desde 1970-01-01 UTC para ISO 8601 (`2026-12-07T14:03:09Z`).
pub fn iso_utc(unix: i64) -> String {
    let (dias, resto) = (unix.div_euclid(86_400), unix.rem_euclid(86_400));
    // Algoritmo civil_from_days (Howard Hinnant).
    let z = dias + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", resto / 3600, resto % 3600 / 60, resto % 60)
}

pub fn agora_utc() -> String {
    iso_utc(agora_unix())
}

pub fn agora_unix() -> i64 {
    unix(SystemTime::now())
}

/// Segundos desde 1970-01-01 UTC (negativos antes disso).
pub fn unix(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    }
}

/// Uma linha de CSV com separador `;`. Campos com `;`, aspas ou quebra de
/// linha vão entre aspas. Campos que começam com `=`, `+`, `-` ou `@` recebem
/// um apóstrofo, para que planilhas não os interpretem como fórmulas (nomes de
/// arquivo e metadados vêm de material não confiável).
pub fn linha_csv(campos: &[String]) -> String {
    let mut out = String::new();
    for (i, c) in campos.iter().enumerate() {
        if i > 0 {
            out.push(';');
        }
        let c = if c.starts_with(['=', '+', '-', '@']) { format!("'{c}") } else { c.clone() };
        if c.contains([';', '"', '\n', '\r']) {
            out.push('"');
            out.push_str(&c.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(&c);
        }
    }
    out.push_str("\r\n");
    out
}
