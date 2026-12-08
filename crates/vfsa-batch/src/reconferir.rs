//! Reconferência dos hashes: recalcula SHA-512, SHA-256 e MD5 de cada item
//! do caso e compara com os guardados na análise. Não altera as análises.

use crate::{util, Analise, Caso, Erro, Progresso};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use vfsa_core::Evidence;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "situacao", rename_all = "snake_case")]
pub enum Situacao {
    Integro,
    Alterado {
        sha256_antigo: String,
        sha256_novo: String,
        tamanho_antigo: u64,
        tamanho_novo: u64,
        /// Data de modificação atual no sistema de arquivos (UTC).
        modificado_em: Option<String>,
        /// Hashes que diferem ("SHA-512", "SHA-256", "MD5").
        hashes_divergentes: Vec<String>,
    },
    /// O caminho não foi encontrado.
    Ausente,
    ErroDeLeitura {
        mensagem: String,
    },
    /// O arquivo não pôde ser lido na análise; não há hash para conferir.
    SemReferencia,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemReconferido {
    pub caminho: String,
    #[serde(flatten)]
    pub situacao: Situacao,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resumo {
    pub integros: usize,
    pub alterados: usize,
    pub ausentes: usize,
    pub erros_de_leitura: usize,
    pub sem_referencia: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reconferencia {
    /// Na ordem dos itens do caso; se cancelada, só os conferidos.
    pub itens: Vec<ItemReconferido>,
    pub cancelada: bool,
    pub iniciada_em: String,
    pub concluida_em: String,
}

impl Reconferencia {
    pub fn resumo(&self) -> Resumo {
        let mut r = Resumo::default();
        for i in &self.itens {
            match i.situacao {
                Situacao::Integro => r.integros += 1,
                Situacao::Alterado { .. } => r.alterados += 1,
                Situacao::Ausente => r.ausentes += 1,
                Situacao::ErroDeLeitura { .. } => r.erros_de_leitura += 1,
                Situacao::SemReferencia => r.sem_referencia += 1,
            }
        }
        r
    }

    pub fn nao_integros(&self) -> impl Iterator<Item = &ItemReconferido> {
        self.itens.iter().filter(|i| i.situacao != Situacao::Integro)
    }
}

/// `None` se `cancelar` for acionado durante a leitura.
fn conferir(a: &Analise, cancelar: &AtomicBool) -> Option<Situacao> {
    if a.sha256.is_empty() {
        return Some(Situacao::SemReferencia);
    }
    let caminho = Path::new(&a.caminho);
    let ev = match Evidence::open(caminho) {
        Ok(ev) => ev,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Situacao::Ausente),
        Err(e) => return Some(Situacao::ErroDeLeitura { mensagem: e.to_string() }),
    };
    let h = util::hashes_cancelavel(ev.bytes(), Some(cancelar))?;
    // Análises de versões antigas não têm SHA-512.
    let divergentes: Vec<String> = [("SHA-512", &a.sha512, &h.sha512), ("SHA-256", &a.sha256, &h.sha256), ("MD5", &a.md5, &h.md5)]
        .into_iter()
        .filter(|(_, antigo, novo)| !antigo.is_empty() && antigo != novo)
        .map(|(n, _, _)| n.to_string())
        .collect();
    if divergentes.is_empty() {
        return Some(Situacao::Integro);
    }
    Some(Situacao::Alterado {
        sha256_antigo: a.sha256.clone(),
        sha256_novo: h.sha256,
        tamanho_antigo: a.tamanho,
        tamanho_novo: ev.bytes().len() as u64,
        modificado_em: std::fs::metadata(caminho).and_then(|m| m.modified()).ok().map(|t| util::iso_utc(util::unix(t))),
        hashes_divergentes: divergentes,
    })
}

/// Reconfere os hashes de todos os itens do caso, em paralelo, e registra o
/// resultado na auditoria. Os arquivos são abertos somente para leitura.
pub fn reconferir(caso: &Caso, progresso: &(dyn Fn(Progresso) + Sync), cancelar: &AtomicBool) -> Result<Reconferencia, Erro> {
    let iniciada_em = util::agora_utc();
    let analises = caso.analises()?;
    let total = analises.len();
    let concluidos = AtomicUsize::new(0);
    let itens: Vec<ItemReconferido> = analises
        .par_iter()
        .map(|a| {
            if cancelar.load(Ordering::Relaxed) {
                return None;
            }
            let situacao = conferir(a, cancelar)?;
            let n = concluidos.fetch_add(1, Ordering::Relaxed) + 1;
            progresso(Progresso { concluidos: n, total, arquivo: a.nome.clone(), reaproveitada: false });
            Some(ItemReconferido { caminho: a.caminho.clone(), situacao })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .flatten()
        .collect();
    let r = Reconferencia { cancelada: itens.len() < total, itens, iniciada_em, concluida_em: util::agora_utc() };
    let s = r.resumo();
    caso.registrar(
        "hashes_reconferidos",
        serde_json::json!({ "itens": total, "integros": s.integros, "alterados": s.alterados, "ausentes": s.ausentes,
            "erros_de_leitura": s.erros_de_leitura, "sem_referencia": s.sem_referencia, "cancelada": r.cancelada,
            "nao_integros": r.nao_integros().collect::<Vec<_>>() }),
    )?;
    Ok(r)
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn cancelamento_dentro_da_leitura_do_hash() {
        let p = std::env::temp_dir().join(format!("vfsa-reconf-cancel-{}.bin", std::process::id()));
        // Mais de um bloco: o sinal é conferido antes de cada um.
        std::fs::write(&p, vec![7u8; util::BLOCO_HASH + 10]).unwrap();
        let mut a: Analise = serde_json::from_value(serde_json::json!({
            "caminho": p.display().to_string(), "nome": "x", "tamanho": 0, "sha256": "x", "md5": "", "formato": "", "mediainfo": "",
            "resumo": {}, "erros": 0, "avisos": 0, "infos": 0, "perfis": [], "assinatura": { "formato": "", "estrutura": [], "campos": [] },
            "grupo": "", "origem": [], "erro": null, "analisado_em": "", "chave": ""
        }))
        .unwrap();
        assert_eq!(conferir(&a, &AtomicBool::new(true)), None);
        a.sha256 = util::hashes(&std::fs::read(&p).unwrap()).sha256;
        assert_eq!(conferir(&a, &AtomicBool::new(false)), Some(Situacao::Integro));
        assert!(util::hashes_cancelavel(b"abc", None).is_some());
        let _ = std::fs::remove_file(&p);
    }
}
