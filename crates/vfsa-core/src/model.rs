use serde::{Serialize, Serializer};
use std::fmt;

/// Quantos bytes de um campo binário são guardados como amostra.
pub const BYTES_PREVIEW: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    UInt(u64),
    Int(i64),
    Float(f64),
    Text(String),
    /// Amostra dos primeiros bytes; o tamanho real está em `Field::size`.
    Bytes(Vec<u8>),
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::UInt(v) => write!(f, "{v}"),
            Value::Int(v) => write!(f, "{v}"),
            Value::Float(v) => write!(f, "{v}"),
            Value::Text(v) => write!(f, "{v}"),
            Value::Bytes(v) => {
                for (i, b) in v.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" ")?;
                    }
                    write!(f, "{b:02X}")?;
                }
                Ok(())
            }
        }
    }
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Value::UInt(v) => s.serialize_u64(*v),
            Value::Int(v) => s.serialize_i64(*v),
            Value::Float(v) => s.serialize_f64(*v),
            Value::Text(v) => s.serialize_str(v),
            Value::Bytes(_) => s.serialize_str(&self.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Field {
    pub name: String,
    pub value: Value,
    /// Offset absoluto no arquivo.
    pub offset: u64,
    pub size: u64,
    /// Interpretação legível do valor bruto (ex.: data decodificada).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Node {
    /// Identificador sequencial em ordem de arquivo, único dentro do `ParsedFile`.
    pub id: u32,
    pub name: String,
    /// Caminho desde a raiz, ex.: `moov/trak[2]/mdia/hdlr`. O índice (base 1)
    /// só aparece quando há irmãos com o mesmo nome.
    pub path: String,
    pub offset: u64,
    /// Tamanho total, cabeçalho incluído. Se o tamanho declarado excede o
    /// espaço disponível, este é o tamanho efetivamente presente.
    pub size: u64,
    pub header_size: u64,
    pub fields: Vec<Field>,
    pub children: Vec<Node>,
}

impl Node {
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// Percorre este nó e todos os descendentes em ordem de arquivo.
    pub fn walk<'a>(&'a self, f: &mut dyn FnMut(&'a Node, usize)) {
        fn rec<'a>(n: &'a Node, depth: usize, f: &mut dyn FnMut(&'a Node, usize)) {
            f(n, depth);
            for c in &n.children {
                rec(c, depth + 1, f);
            }
        }
        rec(self, 0, f);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: String,
    pub message: String,
    pub offset: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ParsedFile {
    pub format: String,
    pub size: u64,
    pub root: Vec<Node>,
    pub diagnostics: Vec<Diagnostic>,
}

impl ParsedFile {
    /// Busca por caminho exato, ex.: `moov/mvhd`.
    pub fn find(&self, path: &str) -> Option<&Node> {
        let mut found = None;
        for n in &self.root {
            n.walk(&mut |n, _| {
                if found.is_none() && n.path == path {
                    found = Some(n);
                }
            });
        }
        found
    }

    /// Atribui `id` e `path` a toda a árvore. Chamado pelos parsers ao final.
    pub fn finalize(&mut self) {
        let mut next = 0;
        finalize_level(&mut self.root, "", &mut next);
    }
}

fn finalize_level(nodes: &mut [Node], prefix: &str, next: &mut u32) {
    let mut totals: std::collections::HashMap<String, u32> = Default::default();
    for n in nodes.iter() {
        *totals.entry(n.name.clone()).or_default() += 1;
    }
    let mut seen: std::collections::HashMap<String, u32> = Default::default();
    for n in nodes.iter_mut() {
        let i = seen.entry(n.name.clone()).or_default();
        *i += 1;
        let sep = if prefix.is_empty() { "" } else { "/" };
        n.path = if totals[&n.name] > 1 {
            format!("{prefix}{sep}{}[{}]", n.name, i)
        } else {
            format!("{prefix}{sep}{}", n.name)
        };
        n.id = *next;
        *next += 1;
        let path = n.path.clone();
        finalize_level(&mut n.children, &path, next);
    }
}
