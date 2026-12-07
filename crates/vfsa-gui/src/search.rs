//! Busca: nomes de nó, valores de campo (sobre a árvore) e bytes brutos
//! (texto ou hex). A lógica é pura; a execução roda em thread de fundo e pode
//! ser cancelada, e o número de ocorrências é limitado.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use crate::document::{field_at, node_at_offset, Loaded};

/// Teto de ocorrências guardadas (evita explodir memória em arquivos enormes).
pub const MAX_OCORRENCIAS: usize = 50_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchMode {
    NomeNo,
    ValorCampo,
    TextoBytes,
    HexBytes,
}

impl SearchMode {
    pub const TODOS: [SearchMode; 4] =
        [SearchMode::NomeNo, SearchMode::ValorCampo, SearchMode::TextoBytes, SearchMode::HexBytes];

    pub fn rotulo(self) -> &'static str {
        match self {
            SearchMode::NomeNo => "Nome de nó",
            SearchMode::ValorCampo => "Valor de campo",
            SearchMode::TextoBytes => "Texto nos bytes",
            SearchMode::HexBytes => "Bytes em hex",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchKey {
    pub mode: SearchMode,
    pub query: String,
}

/// Ocorrência: intervalo de bytes e, quando houver, o nó/campo associados.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub start: u64,
    pub len: u64,
    pub node: Option<u32>,
    pub field: Option<u32>,
}

/// Chave de ordenação/navegação: (offset, nó, campo).
pub type HitKey = (u64, u32, i64);

impl Hit {
    pub fn key(&self) -> HitKey {
        key_of(self.start, self.node, self.field)
    }
}

pub fn key_of(start: u64, node: Option<u32>, field: Option<u32>) -> HitKey {
    (start, node.unwrap_or(u32::MAX), field.map_or(-1, |f| f as i64))
}

#[derive(Clone, Debug)]
pub struct SearchResults {
    pub key: SearchKey,
    pub hits: Vec<Hit>,
    /// A lista foi cortada em `MAX_OCORRENCIAS`.
    pub truncated: bool,
}

pub struct SearchJob {
    pub key: SearchKey,
    cancel: Arc<AtomicBool>,
    pub rx: Receiver<SearchResults>,
}

impl SearchJob {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for SearchJob {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Dispara a busca em thread de fundo. `acordar` é chamado ao terminar.
pub fn spawn(loaded: Arc<Loaded>, key: SearchKey, acordar: impl Fn() + Send + 'static) -> SearchJob {
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let c = cancel.clone();
    let k = key.clone();
    std::thread::spawn(move || {
        let res = execute(&loaded, &k, &c);
        if !c.load(Ordering::Relaxed) {
            let _ = tx.send(res);
            acordar();
        }
    });
    SearchJob { key, cancel, rx }
}

/// Valida a consulta antes de disparar (erro de hex vira mensagem inline).
pub fn validate(key: &SearchKey) -> Result<(), String> {
    if key.mode == SearchMode::HexBytes {
        parse_hex_input(&key.query).map(|_| ())
    } else {
        Ok(())
    }
}

pub fn execute(loaded: &Loaded, key: &SearchKey, cancel: &AtomicBool) -> SearchResults {
    let mut hits = Vec::new();
    let mut truncated = false;
    match key.mode {
        SearchMode::NomeNo | SearchMode::ValorCampo => {
            search_tree(loaded, key, cancel, &mut hits, &mut truncated);
        }
        SearchMode::TextoBytes | SearchMode::HexBytes => {
            let pat = if key.mode == SearchMode::HexBytes {
                parse_hex_input(&key.query).unwrap_or_default()
            } else {
                key.query.as_bytes().to_vec()
            };
            let (pos, t) = find_all(loaded.bytes(), &pat, MAX_OCORRENCIAS, cancel);
            truncated = t;
            for p in pos {
                let node = node_at_offset(&loaded.parsed.root, p);
                let field = node.and_then(|n| field_at(n, p)).map(|f| f as u32);
                hits.push(Hit { start: p, len: pat.len() as u64, node: node.map(|n| n.id), field });
            }
        }
    }
    hits.sort_by_key(|h| h.key());
    SearchResults { key: key.clone(), hits, truncated }
}

fn search_tree(loaded: &Loaded, key: &SearchKey, cancel: &AtomicBool, hits: &mut Vec<Hit>, truncated: &mut bool) {
    let q = key.query.to_lowercase();
    let por_nome = key.mode == SearchMode::NomeNo;
    let mut n_visitados = 0u32;
    for root in &loaded.parsed.root {
        root.walk(&mut |n, _| {
            if *truncated {
                return;
            }
            n_visitados += 1;
            if n_visitados % 4096 == 0 && cancel.load(Ordering::Relaxed) {
                *truncated = true; // resultado descartado de qualquer forma
                return;
            }
            if por_nome {
                if n.name.to_lowercase().contains(&q) {
                    hits.push(Hit { start: n.offset, len: n.size, node: Some(n.id), field: None });
                }
            } else {
                for (i, f) in n.fields.iter().enumerate() {
                    if valor_casa(&f.value.to_string(), f.note.as_deref(), &q) {
                        hits.push(Hit { start: f.offset, len: f.size, node: Some(n.id), field: Some(i as u32) });
                    }
                }
            }
            if hits.len() >= MAX_OCORRENCIAS {
                *truncated = true;
            }
        });
    }
}

/// Casa a consulta (já em minúsculas) com o valor exibido ou a nota.
pub fn valor_casa(valor: &str, nota: Option<&str>, q_minusculo: &str) -> bool {
    valor.to_lowercase().contains(q_minusculo) || nota.is_some_and(|n| n.to_lowercase().contains(q_minusculo))
}

/// Todas as posições (com sobreposição) de `pat` em `data`, no máximo `max`.
/// Verifica `cancel` a cada bloco de 8 MiB. O booleano indica corte por `max`.
pub fn find_all(data: &[u8], pat: &[u8], max: usize, cancel: &AtomicBool) -> (Vec<u64>, bool) {
    let mut out = Vec::new();
    if pat.is_empty() || pat.len() > data.len() {
        return (out, false);
    }
    let first = pat[0];
    let last_start = data.len() - pat.len() + 1; // exclusivo
    let mut i = 0usize;
    while i < last_start {
        let block_end = (i + (8 << 20)).min(last_start);
        while i < block_end {
            match data[i..block_end].iter().position(|&b| b == first) {
                None => {
                    i = block_end;
                }
                Some(p) => {
                    i += p;
                    if &data[i..i + pat.len()] == pat {
                        out.push(i as u64);
                        if out.len() >= max {
                            return (out, true);
                        }
                    }
                    i += 1;
                }
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return (out, false);
        }
    }
    (out, false)
}

/// Converte entrada em hex (`66 74 79 70`, `66747970`, `0x6674`, `66:74`) em bytes.
pub fn parse_hex_input(s: &str) -> Result<Vec<u8>, String> {
    let t = s.trim();
    let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    let mut digitos = Vec::new();
    for (i, c) in t.chars().enumerate() {
        if c.is_whitespace() || matches!(c, ',' | ':' | '-' | '_') {
            continue;
        }
        match c.to_digit(16) {
            Some(d) => digitos.push(d as u8),
            None => return Err(format!("Caractere inválido '{c}' na posição {} (use 0-9 e A-F).", i + 1)),
        }
    }
    if digitos.is_empty() {
        return Err("Informe bytes em hexadecimal.".into());
    }
    if digitos.len() % 2 != 0 {
        return Err("Quantidade ímpar de dígitos hexadecimais.".into());
    }
    Ok(digitos.chunks(2).map(|p| p[0] << 4 | p[1]).collect())
}

/// Converte "ir para offset": decimal, `0x…`, sufixo `h` ou hex puro (se tiver A-F).
pub fn parse_offset(s: &str) -> Result<u64, String> {
    let t: String = s.trim().chars().filter(|c| *c != '_' && *c != ' ').collect();
    if t.is_empty() {
        return Err("Informe um offset.".into());
    }
    let (digitos, base) = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        (h.to_string(), 16)
    } else if let Some(h) = t.strip_suffix('h').or_else(|| t.strip_suffix('H')) {
        (h.to_string(), 16)
    } else if t.chars().all(|c| c.is_ascii_digit()) {
        (t.clone(), 10)
    } else {
        (t.clone(), 16)
    };
    u64::from_str_radix(&digitos, base).map_err(|_| format!("Offset inválido: '{}'.", s.trim()))
}

/// Índice da primeira ocorrência estritamente depois de `atual` (com volta ao início).
pub fn proxima(hits: &[Hit], atual: HitKey) -> Option<usize> {
    if hits.is_empty() {
        return None;
    }
    let p = hits.partition_point(|h| h.key() <= atual);
    Some(if p >= hits.len() { 0 } else { p })
}

/// Índice da última ocorrência estritamente antes de `atual` (com volta ao fim).
pub fn anterior(hits: &[Hit], atual: HitKey) -> Option<usize> {
    if hits.is_empty() {
        return None;
    }
    let p = hits.partition_point(|h| h.key() < atual);
    Some(if p == 0 { hits.len() - 1 } else { p - 1 })
}

/// Posição (base 0) da ocorrência exatamente igual a `atual`, se houver.
pub fn posicao_exata(hits: &[Hit], atual: HitKey) -> Option<usize> {
    let p = hits.partition_point(|h| h.key() < atual);
    (hits.get(p)?.key() == atual).then_some(p)
}

#[cfg(test)]
mod testes {
    use super::*;

    fn nao_cancelado() -> AtomicBool {
        AtomicBool::new(false)
    }

    #[test]
    fn hex_aceita_varios_formatos() {
        assert_eq!(parse_hex_input("66 74 79 70").unwrap(), b"ftyp");
        assert_eq!(parse_hex_input("66747970").unwrap(), b"ftyp");
        assert_eq!(parse_hex_input("0x66:74-79,70").unwrap(), b"ftyp");
        assert_eq!(parse_hex_input("  aB Cd ").unwrap(), vec![0xAB, 0xCD]);
    }

    #[test]
    fn hex_invalido_vira_erro_e_nao_panico() {
        assert!(parse_hex_input("").is_err());
        assert!(parse_hex_input("   ").is_err());
        assert!(parse_hex_input("123").unwrap_err().contains("ímpar"));
        assert!(parse_hex_input("6g").unwrap_err().contains("inválido"));
        assert!(parse_hex_input("ç€").is_err());
    }

    #[test]
    fn offset_decimal_hex_e_sufixo() {
        assert_eq!(parse_offset("1234").unwrap(), 1234);
        assert_eq!(parse_offset("0x10").unwrap(), 16);
        assert_eq!(parse_offset("10h").unwrap(), 16);
        assert_eq!(parse_offset("1F").unwrap(), 31);
        assert_eq!(parse_offset("1_000").unwrap(), 1000);
        assert!(parse_offset("").is_err());
        assert!(parse_offset("xyz").is_err());
        assert!(parse_offset("99999999999999999999999").is_err());
    }

    #[test]
    fn busca_de_bytes_com_sobreposicao_e_limite() {
        let c = nao_cancelado();
        let (v, t) = find_all(b"aaaa", b"aa", 100, &c);
        assert_eq!(v, vec![0, 1, 2]);
        assert!(!t);
        let (v, t) = find_all(b"abcabcabc", b"abc", 2, &c);
        assert_eq!(v, vec![0, 3]);
        assert!(t);
        assert_eq!(find_all(b"abc", b"abcd", 10, &c).0, Vec::<u64>::new());
        assert_eq!(find_all(b"abc", b"", 10, &c).0, Vec::<u64>::new());
        assert_eq!(find_all(b"xxabc", b"abc", 10, &c).0, vec![2]); // no fim do buffer
    }

    #[test]
    fn busca_cancelada_para() {
        let c = AtomicBool::new(true);
        let dados = vec![0u8; 20 << 20];
        let (v, _) = find_all(&dados, &[0, 1], 10, &c);
        assert!(v.is_empty());
    }

    #[test]
    fn valor_casa_ignora_maiusculas_e_olha_nota() {
        assert!(valor_casa("ISOM", None, "isom"));
        assert!(valor_casa("0", Some("Não definido"), "definido"));
        assert!(!valor_casa("abc", Some("def"), "x"));
    }

    fn h(start: u64, node: u32) -> Hit {
        Hit { start, len: 1, node: Some(node), field: None }
    }

    #[test]
    fn navegacao_proxima_e_anterior_com_volta() {
        let hits = vec![h(10, 1), h(20, 2), h(30, 3)];
        assert_eq!(proxima(&hits, key_of(0, None, None)), Some(0));
        assert_eq!(proxima(&hits, hits[0].key()), Some(1));
        assert_eq!(proxima(&hits, key_of(25, Some(2), None)), Some(2));
        assert_eq!(proxima(&hits, hits[2].key()), Some(0)); // volta
        assert_eq!(anterior(&hits, hits[2].key()), Some(1));
        assert_eq!(anterior(&hits, hits[0].key()), Some(2)); // volta
        assert_eq!(anterior(&hits, key_of(100, None, None)), Some(2));
        assert_eq!(proxima(&[], hits[0].key()), None);
        assert_eq!(posicao_exata(&hits, hits[1].key()), Some(1));
        assert_eq!(posicao_exata(&hits, key_of(11, Some(1), None)), None);
    }
}
