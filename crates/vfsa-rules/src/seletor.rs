//! Padrões de caminho de nó e análise dos seletores de alvo.
//!
//! Padrão: segmentos separados por `/`.
//! - `trak` casa com qualquer `trak` (`trak`, `trak[1]`, `trak[2]`…);
//! - `trak[2]` casa só com a segunda; `trak[1]` também casa com um `trak` único;
//! - `*` casa com qualquer nome, `SOF*` com os nomes iniciados por SOF;
//! - `**` casa com zero ou mais segmentos.

use crate::{Alvo, ErroPerfil};
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
enum Seg {
    Qualquer,
    Nome { nome: Option<String>, indice: Option<u32> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Padrao {
    segs: Vec<Seg>,
    texto: String,
}

impl fmt::Display for Padrao {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.texto)
    }
}

/// Separa `nome[n]` em nome e índice; `None` no índice se não houver.
fn nome_indice(seg: &str) -> Option<(&str, Option<&str>)> {
    match seg.strip_suffix(']').and_then(|s| s.rsplit_once('[')) {
        Some((nome, idx)) => Some((nome, Some(idx))),
        None if seg.contains(['[', ']']) => None,
        None => Some((seg, None)),
    }
}

impl Padrao {
    pub fn novo(texto: &str) -> Result<Padrao, ErroPerfil> {
        let erro = |m: &str| ErroPerfil(format!("caminho '{texto}': {m}"));
        if texto.trim().is_empty() {
            return Err(erro("vazio"));
        }
        let mut segs = Vec::new();
        for s in texto.split('/') {
            if s == "**" {
                segs.push(Seg::Qualquer);
                continue;
            }
            let (nome, idx) = nome_indice(s).ok_or_else(|| erro("colchetes mal formados"))?;
            if nome.is_empty() {
                return Err(erro("segmento vazio"));
            }
            let indice = match idx {
                None | Some("*") => None,
                Some(n) => Some(n.parse::<u32>().ok().filter(|n| *n >= 1).ok_or_else(|| erro("índice deve ser um inteiro a partir de 1 ou '*'"))?),
            };
            segs.push(Seg::Nome { nome: (nome != "*").then(|| nome.to_string()), indice });
        }
        Ok(Padrao { segs, texto: texto.to_string() })
    }

    /// `caminho` no formato de `Node::path`.
    pub fn casa(&self, caminho: &str) -> bool {
        let partes: Vec<(&str, u32)> = caminho
            .split('/')
            .map(|s| match nome_indice(s) {
                Some((n, Some(i))) => (n, i.parse().unwrap_or(1)),
                _ => (s, 1),
            })
            .collect();
        casa(&self.segs, &partes)
    }
}

/// Nome de segmento: exato, ou prefixo quando termina em `*` (`SOF*`).
fn nome_casa(padrao: &str, nome: &str) -> bool {
    match padrao.strip_suffix('*') {
        Some(prefixo) => nome.starts_with(prefixo),
        None => padrao == nome,
    }
}

fn casa(segs: &[Seg], partes: &[(&str, u32)]) -> bool {
    match segs.split_first() {
        None => partes.is_empty(),
        Some((Seg::Qualquer, resto)) => (0..=partes.len()).any(|n| casa(resto, &partes[n..])),
        Some((Seg::Nome { nome, indice }, resto)) => match partes.split_first() {
            Some(((n, i), cauda)) => {
                nome.as_deref().map_or(true, |x| nome_casa(x, n)) && indice.map_or(true, |x| x == *i) && casa(resto, cauda)
            }
            None => false,
        },
    }
}

/// `caminho@campo`.
pub fn alvo_campo(s: &str) -> Result<Alvo, ErroPerfil> {
    let (caminho, campo) = s
        .rsplit_once('@')
        .filter(|(_, c)| !c.is_empty())
        .ok_or_else(|| ErroPerfil(format!("'{s}': esperado 'caminho@campo', ex.: moov/mvhd@timescale")))?;
    Ok(Alvo::Campo { caminho: Padrao::novo(caminho)?, campo: campo.to_string() })
}

/// `Trilha.Campo`, `Trilha[n].Campo` ou `Trilha[*].Campo`.
pub fn alvo_mediainfo(s: &str) -> Result<Alvo, ErroPerfil> {
    let erro = || ErroPerfil(format!("'{s}': esperado 'Trilha.Campo' ou 'Trilha[n].Campo', ex.: Video[1].Height"));
    let (trilha, campo) = s.split_once('.').filter(|(t, c)| !t.is_empty() && !c.is_empty()).ok_or_else(erro)?;
    let (trilha, idx) = nome_indice(trilha).ok_or_else(erro)?;
    let ocorrencia = match idx {
        None | Some("*") => None,
        Some(n) => Some(n.parse::<u32>().ok().filter(|n| *n >= 1).ok_or_else(erro)?),
    };
    Ok(Alvo::MediaInfo { trilha: trilha.to_string(), ocorrencia, campo: campo.to_string() })
}
