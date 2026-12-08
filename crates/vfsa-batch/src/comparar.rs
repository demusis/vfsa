//! Comparação estrutural de dois arquivos: o que um tem e o outro não, e em
//! que campos diferem.
//!
//! Os nós de cada nível são alinhados pela sequência de nomes (maior
//! subsequência comum), de modo que um nó a mais em um dos arquivos não
//! desalinha os seguintes. Em nós pareados, os campos são comparados pelo
//! nome e pela ordem de ocorrência. Níveis repetitivos (quadros, páginas,
//! pacotes, blocos) dependem do conteúdo gravado, não de quem gravou: neles
//! compara-se a contagem por tipo de nó e detalham-se só os primeiros, onde
//! ficam os cabeçalhos do fluxo.

use serde::Serialize;
use std::collections::BTreeMap;
use vfsa_core::{Field, Node, ParsedFile};

/// Níveis com mais filhos que isto, em qualquer dos lados, são resumidos.
const MAX_NIVEL: usize = 400;
pub(crate) const MAX_DIFERENCAS: usize = 5000;
/// Um nível com este tanto de nós de mesmo nome é tratado como repetitivo.
const REPETICAO: usize = 16;
/// Em níveis repetitivos, quantos nós iniciais são comparados par a par.
const INICIAIS: usize = 4;
const MAX_PROFUNDIDADE: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tipo {
    /// Nó presente só no primeiro arquivo.
    SoEmA,
    /// Nó presente só no segundo arquivo.
    SoEmB,
    /// Nó presente nos dois, em posição diferente entre os irmãos (ex.: `moov` antes ou depois de `mdat`).
    PosicaoDiferente,
    /// Campo presente nos dois, com valores diferentes.
    CampoDiferente,
    CampoSoEmA,
    CampoSoEmB,
    /// Nível repetitivo ou grande demais para alinhar: as contagens por tipo de nó diferem.
    ContagemDiferente,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Diferenca {
    pub tipo: Tipo,
    /// Caminho do nó (no arquivo em que existe; no primeiro, se existe nos dois).
    pub caminho: String,
    /// Nome do campo, nas diferenças de campo.
    pub campo: String,
    pub valor_a: String,
    pub valor_b: String,
    /// Intervalo de bytes em cada arquivo, quando existe.
    pub a: Option<(u64, u64)>,
    pub b: Option<(u64, u64)>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Comparacao {
    pub formato_a: String,
    pub formato_b: String,
    pub diferencas: Vec<Diferenca>,
    /// Nós pareados entre os dois arquivos, e quantos deles têm todos os campos iguais.
    pub nos_pareados: usize,
    pub nos_iguais: usize,
    /// A lista de diferenças foi cortada em `MAX_DIFERENCAS`.
    pub limitada: bool,
}

impl Comparacao {
    pub fn contar(&self, tipo: Tipo) -> usize {
        self.diferencas.iter().filter(|d| d.tipo == tipo).count()
    }
}

pub fn comparar(a: &ParsedFile, b: &ParsedFile) -> Comparacao {
    let mut c = Comparacao { formato_a: a.format.clone(), formato_b: b.format.clone(), diferencas: Vec::new(), nos_pareados: 0, nos_iguais: 0, limitada: false };
    nivel(&a.root, &b.root, "", 0, &mut c);
    c
}

fn intervalo(n: &Node) -> Option<(u64, u64)> {
    Some((n.offset, n.size))
}

fn push(c: &mut Comparacao, d: Diferenca) {
    if c.diferencas.len() < MAX_DIFERENCAS {
        c.diferencas.push(d);
    } else {
        c.limitada = true;
    }
}

fn so(c: &mut Comparacao, tipo: Tipo, n: &Node) {
    let i = intervalo(n);
    let (a, b) = if tipo == Tipo::SoEmA { (i, None) } else { (None, i) };
    push(c, Diferenca { tipo, caminho: n.path.clone(), campo: String::new(), valor_a: String::new(), valor_b: String::new(), a, b });
}

/// Pares alinhados de índices (em `a`, em `b`) pela maior subsequência comum de nomes.
fn alinhar(a: &[Node], b: &[Node]) -> Vec<(Option<usize>, Option<usize>)> {
    let (n, m) = (a.len(), b.len());
    // t[i][j] = LCS de a[i..] e b[j..]
    let mut t = vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            t[at(i, j)] = if a[i].name == b[j].name { t[at(i + 1, j + 1)] + 1 } else { t[at(i + 1, j)].max(t[at(i, j + 1)]) };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::with_capacity(n.max(m)));
    while i < n && j < m {
        if a[i].name == b[j].name {
            out.push((Some(i), Some(j)));
            i += 1;
            j += 1;
        } else if t[at(i + 1, j)] >= t[at(i, j + 1)] {
            out.push((Some(i), None));
            i += 1;
        } else {
            out.push((None, Some(j)));
            j += 1;
        }
    }
    out.extend((i..n).map(|i| (Some(i), None)));
    out.extend((j..m).map(|j| (None, Some(j))));
    out
}

fn nivel(a: &[Node], b: &[Node], pai: &str, profundidade: usize, c: &mut Comparacao) {
    if a.is_empty() && b.is_empty() || profundidade > MAX_PROFUNDIDADE || c.limitada {
        return;
    }
    fn repetitivo(nos: &[Node]) -> bool {
        let mut m: BTreeMap<&str, usize> = BTreeMap::new();
        nos.iter().any(|n| {
            let c = m.entry(n.name.as_str()).or_default();
            *c += 1;
            *c >= REPETICAO
        })
    }
    if a.len() > MAX_NIVEL || b.len() > MAX_NIVEL || repetitivo(a) || repetitivo(b) {
        fn contar(nos: &[Node]) -> BTreeMap<&str, usize> {
            let mut m = BTreeMap::new();
            for n in nos {
                *m.entry(n.name.as_str()).or_default() += 1;
            }
            m
        }
        let (ca, cb) = (contar(a), contar(b));
        if ca != cb {
            let texto = |m: &BTreeMap<&str, usize>| m.iter().map(|(k, v)| format!("{v} {k}")).collect::<Vec<_>>().join(", ");
            push(
                c,
                Diferenca {
                    tipo: Tipo::ContagemDiferente,
                    caminho: if pai.is_empty() { "(raiz)".into() } else { pai.to_string() },
                    campo: String::new(),
                    valor_a: texto(&ca),
                    valor_b: texto(&cb),
                    a: a.first().and_then(intervalo),
                    b: b.first().and_then(intervalo),
                },
            );
        }
        // Os primeiros nós trazem os cabeçalhos do fluxo: comparados par a par.
        for (x, y) in a.iter().zip(b).take(INICIAIS).filter(|(x, y)| x.name == y.name) {
            c.nos_pareados += 1;
            let antes = c.diferencas.len();
            campos(x, y, c);
            if c.diferencas.len() == antes && !c.limitada {
                c.nos_iguais += 1;
            }
            nivel(&x.children, &y.children, &x.path, profundidade + 1, c);
        }
        return;
    }
    let pares = alinhar(a, b);
    // Nós sem par no alinhamento, mas com um irmão de mesmo nome sobrando do
    // outro lado, mudaram de posição: são pareados entre si.
    let mut sobra_b: Vec<usize> = pares.iter().filter_map(|p| if p.0.is_none() { p.1 } else { None }).collect();
    for par in pares {
        let (x, y, movido) = match par {
            (Some(i), None) => match sobra_b.iter().position(|j| b[*j].name == a[i].name) {
                Some(k) => (&a[i], &b[sobra_b.remove(k)], true),
                None => {
                    so(c, Tipo::SoEmA, &a[i]);
                    continue;
                }
            },
            (None, Some(j)) => {
                if sobra_b.contains(&j) {
                    so(c, Tipo::SoEmB, &b[j]);
                }
                continue;
            }
            (Some(i), Some(j)) => (&a[i], &b[j], false),
            (None, None) => continue,
        };
        c.nos_pareados += 1;
        let antes = c.diferencas.len();
        if movido {
            push(c, Diferenca { tipo: Tipo::PosicaoDiferente, caminho: x.path.clone(), campo: String::new(), valor_a: String::new(), valor_b: String::new(), a: intervalo(x), b: intervalo(y) });
        }
        campos(x, y, c);
        if c.diferencas.len() == antes && !c.limitada {
            c.nos_iguais += 1;
        }
        nivel(&x.children, &y.children, &x.path, profundidade + 1, c);
    }
}

/// Texto de comparação de um campo: o valor e, para dados binários, também o tamanho.
fn valor(f: &Field) -> String {
    match &f.value {
        vfsa_core::Value::Bytes(_) => format!("{} ({} bytes)", f.value, f.size),
        v => v.to_string(),
    }
}

fn campos(x: &Node, y: &Node, c: &mut Comparacao) {
    let campo = |tipo: Tipo, f: &Field, va: String, vb: String, a: Option<(u64, u64)>, b: Option<(u64, u64)>| Diferenca { tipo, caminho: x.path.clone(), campo: f.name.clone(), valor_a: va, valor_b: vb, a, b };
    let mut usados = vec![false; y.fields.len()];
    for f in &x.fields {
        // A k-ésima ocorrência do nome em x corresponde à k-ésima em y.
        match y.fields.iter().enumerate().find(|(k, g)| !usados[*k] && g.name == f.name) {
            Some((k, g)) => {
                usados[k] = true;
                let (va, vb) = (valor(f), valor(g));
                if va != vb {
                    push(c, campo(Tipo::CampoDiferente, f, va, vb, Some((f.offset, f.size)), Some((g.offset, g.size))));
                }
            }
            None => push(c, campo(Tipo::CampoSoEmA, f, valor(f), String::new(), Some((f.offset, f.size)), None)),
        }
    }
    for (g, _) in y.fields.iter().zip(&usados).filter(|(_, u)| !**u) {
        push(c, Diferenca { tipo: Tipo::CampoSoEmB, caminho: y.path.clone(), campo: g.name.clone(), valor_a: String::new(), valor_b: valor(g), a: None, b: Some((g.offset, g.size)) });
    }
}
