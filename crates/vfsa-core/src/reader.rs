//! Cursor de leitura sobre o arquivo inteiro, com posições absolutas.

pub struct Cur<'a> {
    pub data: &'a [u8],
    pub pos: u64,
    pub end: u64,
}

impl<'a> Cur<'a> {
    /// `end` é limitado ao tamanho de `data`.
    pub fn new(data: &'a [u8], pos: u64, end: u64) -> Self {
        let end = end.min(data.len() as u64);
        Cur { data, pos: pos.min(end), end }
    }

    pub fn left(&self) -> u64 {
        self.end - self.pos
    }

    pub fn take(&mut self, n: u64) -> Option<&'a [u8]> {
        if self.left() < n {
            return None;
        }
        let s = &self.data[self.pos as usize..(self.pos + n) as usize];
        self.pos += n;
        Some(s)
    }

    pub fn rest(&mut self) -> &'a [u8] {
        let n = self.left();
        self.take(n).unwrap_or(&[])
    }

    /// Inteiro big-endian de `n` bytes (n <= 8).
    pub fn uint_be(&mut self, n: u64) -> Option<u64> {
        self.take(n).map(|s| s.iter().fold(0u64, |a, b| (a << 8) | *b as u64))
    }

    /// Inteiro little-endian de `n` bytes (n <= 8).
    pub fn uint_le(&mut self, n: u64) -> Option<u64> {
        self.take(n).map(|s| s.iter().rev().fold(0u64, |a, b| (a << 8) | *b as u64))
    }
}

/// Converte bytes em texto se parecerem texto (UTF-8 válido, sem caracteres de
/// controle além de quebra de linha e tabulação). NULs finais são ignorados.
pub fn as_text(bytes: &[u8]) -> Option<String> {
    let trimmed = match bytes.iter().rposition(|b| *b != 0) {
        Some(i) => &bytes[..=i],
        None => return None,
    };
    let s = std::str::from_utf8(trimmed).ok()?;
    if s.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
        return None;
    }
    Some(s.chars().take(4096).collect())
}
