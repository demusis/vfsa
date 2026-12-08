//! Sequência de quadros de vídeo H.264/H.265 e estrutura de GOP.
//!
//! Trabalha só sobre a árvore já montada por qualquer leitor que detalhe as
//! unidades NAL: um quadro é o nó que tem fatias como filhas (amostra do MP4,
//! bloco do Matroska, PES do MPEG-TS/PS, quadro do DAV) ou, em fluxo
//! elementar, a sequência de fatias de um mesmo quadro. O tipo do quadro vem
//! do nome dos nós das fatias (`IDR`, `slice_P`…).
//!
//! GOP é o trecho que vai de um quadro-chave (IDR ou I) até o seguinte. GOP
//! que destoa do padrão predominante do fluxo é apontado como informação:
//! acontece em cortes e emendas sem recodificação integral, mas também em
//! codificadores com detecção de mudança de cena, gravadores de CFTV
//! (eventos, troca de taxa) e transmissões.

use crate::model::{Diagnostic, Node, ParsedFile, Severity, Value};
use serde::Serialize;
use std::collections::HashMap;

/// Desvios apontados como diagnóstico, por fluxo.
const MAX_DESVIOS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum TipoQuadro {
    Idr,
    I,
    P,
    B,
    Desconhecido,
}

impl TipoQuadro {
    /// Letra usada na cadeia de tipos do GOP (IDR também é `I`).
    pub fn letra(self) -> char {
        match self {
            TipoQuadro::Idr | TipoQuadro::I => 'I',
            TipoQuadro::P => 'P',
            TipoQuadro::B => 'B',
            TipoQuadro::Desconhecido => '?',
        }
    }

    pub fn chave(self) -> bool {
        matches!(self, TipoQuadro::Idr | TipoQuadro::I)
    }

    /// Tipo indicado pelo nome do nó de uma unidade NAL; `None` se não é fatia.
    pub fn do_nome(nome: &str) -> Option<Self> {
        Some(match nome {
            "IDR" => TipoQuadro::Idr,
            "CRA" | "BLA" | "slice_I" | "slice_SI" => TipoQuadro::I,
            "slice_P" | "slice_SP" => TipoQuadro::P,
            "slice_B" => TipoQuadro::B,
            "slice" | "slice_?" => TipoQuadro::Desconhecido,
            _ => return None,
        })
    }

    /// Tipo de um quadro (ou par de campos, no vídeo entrelaçado) com fatias
    /// destes tipos, na ordem: IDR prevalece; senão vale a primeira fatia de
    /// tipo conhecido (um par de campos I+P é quadro-chave, como nos decodificadores).
    /// Vale para H.264 e H.265, cujos leitores dão o tipo de todas as fatias.
    fn combinar(self, outro: Self) -> Self {
        match (self, outro) {
            (_, TipoQuadro::Idr) | (TipoQuadro::Desconhecido, _) => outro,
            _ => self,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Quadro {
    pub tipo: TipoQuadro,
    /// Offset e tamanho do nó que representa o quadro. No MPEG-TS esse nó vai
    /// do primeiro pacote da unidade PES ao trecho da sua última unidade NAL,
    /// com os pacotes de outros fluxos intercalados.
    pub offset: u64,
    pub tamanho: u64,
    /// `id` do nó (para a interface selecionar) e o seu caminho na árvore.
    pub no: u32,
    pub caminho: String,
    /// Trilha, PID, canal ou fluxo do quadro (0 quando o formato não distingue).
    pub fluxo: u64,
}

fn fluxo_de(n: &Node) -> Option<u64> {
    ["track", "track_number", "pid", "channel", "stream_id"].iter().find_map(|c| match n.field(c).map(|f| &f.value) {
        Some(Value::UInt(v)) => Some(*v),
        _ => None,
    })
}

/// Fatia que continua um quadro já começado (só presente nesse caso).
fn continua(n: &Node) -> bool {
    n.field("first_mb_in_slice").is_some() || n.field("first_slice_segment_in_pic_flag").is_some()
}

/// Quadros de vídeo na ordem do arquivo.
pub fn quadros(raiz: &[Node]) -> Vec<Quadro> {
    let mut out = Vec::new();
    lista(raiz, 0, &mut out);
    out
}

fn lista(nos: &[Node], fluxo: u64, out: &mut Vec<Quadro>) {
    // Quadro em formação numa sequência de fatias irmãs (fluxo elementar).
    let mut aberto: Option<Quadro> = None;
    for n in nos {
        if let Some(t) = TipoQuadro::do_nome(&n.name) {
            match &mut aberto {
                Some(q) if continua(n) => {
                    q.tamanho = (n.offset + n.size).saturating_sub(q.offset);
                    q.tipo = q.tipo.combinar(t);
                }
                _ => {
                    out.extend(aberto.take());
                    aberto = Some(Quadro { tipo: t, offset: n.offset, tamanho: n.size, no: n.id, caminho: n.path.clone(), fluxo });
                }
            }
            continue;
        }
        let tipo = n.children.iter().filter_map(|c| TipoQuadro::do_nome(&c.name)).reduce(TipoQuadro::combinar);
        if let Some(tipo) = tipo {
            out.extend(aberto.take());
            out.push(Quadro { tipo, offset: n.offset, tamanho: n.size, no: n.id, caminho: n.path.clone(), fluxo: fluxo_de(n).unwrap_or(fluxo) });
        } else if !n.children.is_empty() {
            lista(&n.children, fluxo_de(n).unwrap_or(fluxo), out);
        }
    }
    out.extend(aberto);
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Gop {
    /// Índice do quadro-chave na lista de quadros dada a `resumir`.
    pub quadro: usize,
    pub offset: u64,
    pub comprimento: usize,
    /// Tipos dos quadros, em ordem de arquivo (ex.: `IPPP`).
    pub cadeia: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Padrao {
    pub comprimento: usize,
    /// Cadeia de tipos predominante; `None` quando só o comprimento se repete.
    pub cadeia: Option<String>,
    /// GOPs completos (todos menos o último) que seguem o padrão.
    pub ocorrencias: usize,
    /// Ex.: `IPPPPPPPPPPP… N=30`.
    pub descricao: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Desvio {
    /// Índice em `ResumoGop::gops`.
    pub gop: usize,
    pub offset: u64,
    pub motivo: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResumoGop {
    pub fluxo: u64,
    pub quadros: usize,
    /// Quadros antes do primeiro quadro-chave (gravação iniciada no meio de um GOP).
    pub sem_chave_inicial: usize,
    pub gops: Vec<Gop>,
    /// Padrão predominante: exige ao menos dois GOPs completos e mais da metade deles iguais.
    pub padrao: Option<Padrao>,
    pub desvios: Vec<Desvio>,
    /// O último GOP é mais curto que o padrão, como é natural no fim de uma gravação.
    pub ultimo_curto: bool,
}

fn abreviar(c: &str) -> String {
    if c.chars().count() <= 16 {
        c.to_string()
    } else {
        format!("{}…", c.chars().take(12).collect::<String>())
    }
}

/// Mais frequente e quantas vezes aparece; empate fica com o que apareceu primeiro.
fn moda<T: Eq + std::hash::Hash + Clone>(itens: impl Iterator<Item = T>) -> Option<(T, usize)> {
    let mut contagem: HashMap<T, (usize, usize)> = HashMap::new();
    for (i, x) in itens.enumerate() {
        contagem.entry(x).or_insert((0, i)).0 += 1;
    }
    contagem.into_iter().max_by_key(|(_, (n, primeiro))| (*n, std::cmp::Reverse(*primeiro))).map(|(x, (n, _))| (x, n))
}

/// Estrutura de GOP de cada fluxo, na ordem em que os fluxos aparecem.
pub fn resumir(quadros: &[Quadro]) -> Vec<ResumoGop> {
    let mut fluxos: Vec<u64> = Vec::new();
    for q in quadros {
        if !fluxos.contains(&q.fluxo) {
            fluxos.push(q.fluxo);
        }
    }
    fluxos.into_iter().map(|f| resumir_fluxo(quadros, f)).collect()
}

fn resumir_fluxo(quadros: &[Quadro], fluxo: u64) -> ResumoGop {
    let idx: Vec<usize> = (0..quadros.len()).filter(|i| quadros[*i].fluxo == fluxo).collect();
    let sem_chave_inicial = idx.iter().take_while(|i| !quadros[**i].tipo.chave()).count();
    let mut gops: Vec<Gop> = Vec::new();
    for &i in &idx[sem_chave_inicial..] {
        let q = &quadros[i];
        match gops.last_mut() {
            Some(g) if !q.tipo.chave() => {
                g.comprimento += 1;
                g.cadeia.push(q.tipo.letra());
            }
            _ => gops.push(Gop { quadro: i, offset: q.offset, comprimento: 1, cadeia: q.tipo.letra().to_string() }),
        }
    }
    let completos = gops.len().saturating_sub(1);
    let padrao = (completos >= 2)
        .then(|| {
            let (cadeia, n) = moda(gops[..completos].iter().map(|g| g.cadeia.as_str()))?;
            if n * 2 > completos {
                let comprimento = cadeia.chars().count();
                return Some(Padrao { comprimento, cadeia: Some(cadeia.to_string()), ocorrencias: n, descricao: format!("{} N={comprimento}", abreviar(cadeia)) });
            }
            let (comprimento, n) = moda(gops[..completos].iter().map(|g| g.comprimento))?;
            (n * 2 > completos).then(|| Padrao { comprimento, cadeia: None, ocorrencias: n, descricao: format!("N={comprimento} (tipos variáveis)") })
        })
        .flatten();

    let (mut desvios, mut ultimo_curto) = (Vec::new(), false);
    if let Some(p) = &padrao {
        for (k, g) in gops.iter().enumerate() {
            let ultimo = k + 1 == gops.len();
            let prefixo = p.cadeia.as_ref().is_none_or(|c| c.starts_with(&g.cadeia));
            let motivo = if ultimo && g.comprimento < p.comprimento && prefixo {
                ultimo_curto = true;
                None
            } else if g.comprimento != p.comprimento {
                Some(format!("{} quadros, quando o padrão do fluxo é {}", g.comprimento, p.descricao))
            } else if p.cadeia.as_ref().is_some_and(|c| *c != g.cadeia) {
                Some(format!("cadeia de tipos {} diferente do padrão {}", abreviar(&g.cadeia), p.descricao))
            } else {
                None
            };
            if let Some(motivo) = motivo {
                desvios.push(Desvio { gop: k, offset: g.offset, motivo });
            }
        }
    }
    ResumoGop { fluxo, quadros: idx.len(), sem_chave_inicial, gops, padrao, desvios, ultimo_curto }
}

/// Acrescenta ao arquivo um diagnóstico `GOP-IRREGULAR` (informativo) por GOP
/// que destoa do padrão do seu fluxo.
pub(crate) fn anotar(file: &mut ParsedFile) {
    let resumos = resumir(&quadros(&file.root));
    let varios = resumos.len() > 1;
    let mut novos = Vec::new();
    for r in &resumos {
        let de = if varios { format!(" (fluxo {})", r.fluxo) } else { String::new() };
        for d in r.desvios.iter().take(MAX_DESVIOS) {
            novos.push(Diagnostic { severity: Severity::Info, code: "GOP-IRREGULAR".into(), message: format!("GOP iniciado em 0x{:X}{de}: {}.", d.offset, d.motivo), offset: d.offset });
        }
        if r.desvios.len() > MAX_DESVIOS {
            let ultimo = r.desvios[MAX_DESVIOS - 1].offset;
            novos.push(Diagnostic { severity: Severity::Info, code: "GOP-IRREGULAR".into(), message: format!("… e mais {} GOPs fora do padrão{de}.", r.desvios.len() - MAX_DESVIOS), offset: ultimo });
        }
    }
    if !novos.is_empty() {
        file.diagnostics.extend(novos);
        file.diagnostics.sort_by_key(|d| d.offset);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no(nome: &str, offset: u64, filhos: Vec<Node>) -> Node {
        Node { id: offset as u32, name: nome.into(), path: format!("n{offset}"), offset, size: 10, header_size: 0, fields: Vec::new(), children: filhos }
    }

    /// Amostras de contêiner, uma por letra (`K` = IDR).
    fn arvore(tipos: &str) -> Vec<Node> {
        let filhos = tipos
            .chars()
            .enumerate()
            .map(|(i, t)| {
                let nome = match t {
                    'K' => "IDR",
                    'I' => "slice_I",
                    'P' => "slice_P",
                    'B' => "slice_B",
                    _ => "slice",
                };
                no("quadro", 100 + 10 * i as u64, vec![no("SEI", 0, vec![]), no(nome, 0, vec![])])
            })
            .collect();
        vec![no("mdat", 0, filhos)]
    }

    fn resumo(tipos: &str) -> ResumoGop {
        resumir(&quadros(&arvore(tipos))).remove(0)
    }

    #[test]
    fn gop_regular_e_ultimo_curto() {
        let q = quadros(&arvore("KPPPKPPPKPP"));
        assert_eq!(q.len(), 11);
        assert_eq!((q[0].tipo, q[0].offset, q[0].no, q[0].caminho.as_str()), (TipoQuadro::Idr, 100, 100, "n100"));
        let r = resumo("KPPPKPPPKPPPKP");
        assert_eq!(r.gops.iter().map(|g| g.comprimento).collect::<Vec<_>>(), [4, 4, 4, 2]);
        let p = r.padrao.unwrap();
        assert_eq!((p.descricao.as_str(), p.ocorrencias), ("IPPP N=4", 3));
        assert!(r.desvios.is_empty());
        assert!(r.ultimo_curto);
        // Último GOP completo também não é desvio.
        let r = resumo("KPPPKPPPKPPP");
        assert!(r.desvios.is_empty() && !r.ultimo_curto);
    }

    #[test]
    fn gop_destoante() {
        // Terceiro GOP curto (corte) e quarto com B no lugar de P.
        let r = resumo("PPKPPPKPPPKPKPBPKPPPKPPP");
        assert_eq!(r.sem_chave_inicial, 2);
        assert_eq!(r.desvios.len(), 2);
        assert_eq!(r.desvios[0].gop, 2);
        assert_eq!(r.desvios[0].offset, 100 + 10 * 10);
        assert!(r.desvios[0].motivo.starts_with("2 quadros"), "{}", r.desvios[0].motivo);
        assert!(r.desvios[1].motivo.contains("IPBP"), "{}", r.desvios[1].motivo);
        // Último GOP mais longo que o padrão é desvio.
        let r = resumo("KPPKPPKPPKPPPP");
        assert_eq!((r.desvios.len(), r.desvios[0].gop, r.ultimo_curto), (1, 3, false));
        // Sem padrão predominante, nada é apontado.
        let r = resumo("KPKPPKPPPKPPPPK");
        assert!(r.padrao.is_none() && r.desvios.is_empty());
    }

    #[test]
    fn quadro_com_fatias_de_tipos_diferentes() {
        let q = |nomes: &[&str]| quadros(&[no("quadro", 0, nomes.iter().map(|n| no(n, 0, vec![])).collect())])[0].tipo;
        // Fatia sem tipo legível não decide; IDR prevalece; senão, a primeira de tipo conhecido.
        assert_eq!(q(&["slice", "slice_P", "slice_B"]), TipoQuadro::P);
        assert_eq!(q(&["slice_I", "slice_P"]), TipoQuadro::I);
        assert_eq!(q(&["slice_B", "IDR"]), TipoQuadro::Idr);
        assert_eq!(q(&["slice", "slice"]), TipoQuadro::Desconhecido);
        // Fluxo elementar H.265: segmento seguinte com tipo próprio completa o quadro.
        let mut seg = no("slice_B", 50, vec![]);
        seg.fields.push(crate::Field { name: "first_slice_segment_in_pic_flag".into(), value: Value::UInt(0), offset: 0, size: 1, note: None });
        let v = quadros(&[no("slice", 0, vec![]), seg]);
        assert_eq!((v.len(), v[0].tipo, v[0].tamanho), (1, TipoQuadro::B, 60));
    }

    #[test]
    fn fluxo_elementar_com_varias_fatias_e_diagnostico() {
        // Fatias irmãs: a segunda fatia de cada quadro traz first_mb_in_slice.
        let mut nos = Vec::new();
        for (i, t) in "KPPKPPKPPKP".chars().enumerate() {
            let nome = if t == 'K' { "IDR" } else { "slice_P" };
            nos.push(no(nome, 1000 * i as u64, vec![]));
            let mut seg = no(nome, 1000 * i as u64 + 500, vec![]);
            seg.fields.push(crate::Field { name: "first_mb_in_slice".into(), value: Value::UInt(40), offset: 0, size: 1, note: None });
            nos.push(seg);
        }
        let q = quadros(&nos);
        assert_eq!(q.len(), 11);
        assert_eq!((q[1].offset, q[1].tamanho), (1000, 510));
        let mut f = ParsedFile { format: "x".into(), size: 0, root: nos, diagnostics: Vec::new() };
        anotar(&mut f);
        assert!(f.diagnostics.is_empty());
        // Um GOP a mais no meio: aponta.
        let mut f = ParsedFile { format: "x".into(), size: 0, root: arvore("KPPPKPPPKPKPPPKPPP"), diagnostics: Vec::new() };
        anotar(&mut f);
        assert_eq!(f.diagnostics.iter().map(|d| (d.code.as_str(), d.offset)).collect::<Vec<_>>(), [("GOP-IRREGULAR", 180)]);
    }
}
