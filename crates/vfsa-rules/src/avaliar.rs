//! Avaliação de um perfil sobre um arquivo.

use crate::{Alvo, Dado, Esperado, Item, Nivel, Operador, Padrao, Perfil, Quantificador, Regra, Teste, TipoGrupo};
use regex::Regex;
use serde::Serialize;
use vfsa_core::{MediaFacts, Node, ParsedFile, Value};

/// Máximo de evidências guardadas por regra.
const MAX_EVIDENCIAS: usize = 20;

pub struct Documento<'a> {
    pub arquivo: &'a ParsedFile,
    /// `None` quando a MediaInfoLib não está disponível ou falhou neste arquivo.
    pub fatos: Option<&'a MediaFacts>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Estado {
    Passa,
    /// Regra não satisfeita, de nível info / aviso / erro.
    Info,
    Aviso,
    Falha,
    /// Não foi possível avaliar; `detalhe` diz por quê.
    NaoAplicavel,
}

impl Estado {
    fn gravidade(self) -> u8 {
        match self {
            Estado::NaoAplicavel | Estado::Passa => 0,
            Estado::Info => 1,
            Estado::Aviso => 2,
            Estado::Falha => 3,
        }
    }
}

/// O dado que sustenta um resultado, com o intervalo de bytes quando existe.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct Evidencia {
    pub texto: String,
    pub offset: Option<u64>,
    pub tamanho: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct Resultado {
    pub nome: String,
    pub descricao: String,
    pub estado: Estado,
    /// O que foi apurado, em uma frase ("Nada a apontar.", "O arquivo declara…").
    #[serde(default)]
    pub resultado: String,
    /// O critério aplicado (regras) ou como o grupo combina seus itens.
    pub detalhe: String,
    pub evidencias: Vec<Evidencia>,
    /// Vazio para regras; preenchido para grupos e para o perfil.
    pub filhos: Vec<Resultado>,
    /// Verdadeiro para grupos "ou": as alternativas contam como uma só regra.
    pub alternativas: bool,
}

impl Resultado {
    /// Quantas regras (folhas) terminaram em cada estado.
    pub fn contar(&self, estado: Estado) -> usize {
        if self.filhos.is_empty() || self.alternativas {
            (self.estado == estado) as usize
        } else {
            self.filhos.iter().map(|f| f.contar(estado)).sum()
        }
    }
}

pub fn avaliar(perfil: &Perfil, doc: &Documento) -> Resultado {
    let mut r = Resultado {
        nome: perfil.nome.clone(),
        descricao: perfil.descricao.clone(),
        estado: Estado::NaoAplicavel,
        resultado: String::new(),
        detalhe: String::new(),
        evidencias: Vec::new(),
        filhos: Vec::new(),
        alternativas: false,
    };
    if !perfil.aplica_a.is_empty() && !perfil.aplica_a.iter().any(|f| f.eq_ignore_ascii_case(&doc.arquivo.format)) {
        r.resultado = format!("Perfil para {}; o arquivo é {}.", perfil.aplica_a.join(", "), doc.arquivo.format);
        return r;
    }
    r.filhos = perfil.itens.iter().map(|i| item(i, doc)).collect();
    r.estado = combina(TipoGrupo::E, &r.filhos);
    r
}

fn item(i: &Item, doc: &Documento) -> Resultado {
    match i {
        Item::Regra(r) => regra(r, doc),
        Item::Grupo { nome, descricao, tipo, itens } => {
            let filhos: Vec<Resultado> = itens.iter().map(|i| item(i, doc)).collect();
            Resultado {
                nome: nome.clone(),
                descricao: descricao.clone(),
                estado: combina(*tipo, &filhos),
                resultado: String::new(),
                detalhe: match tipo {
                    TipoGrupo::E => "todas as regras aplicáveis devem passar".into(),
                    TipoGrupo::Ou => "basta uma regra passar".into(),
                },
                evidencias: Vec::new(),
                filhos,
                alternativas: *tipo == TipoGrupo::Ou,
            }
        }
    }
}

fn combina(tipo: TipoGrupo, filhos: &[Resultado]) -> Estado {
    let aplicaveis = || filhos.iter().map(|f| f.estado).filter(|e| *e != Estado::NaoAplicavel);
    match tipo {
        // O pior resultado entre os aplicáveis.
        TipoGrupo::E => aplicaveis().max_by_key(|e| e.gravidade()).unwrap_or(Estado::NaoAplicavel),
        // O melhor resultado entre os aplicáveis.
        TipoGrupo::Ou => aplicaveis().min_by_key(|e| e.gravidade()).unwrap_or(Estado::NaoAplicavel),
    }
}

/// Valor observado no arquivo.
struct Obs {
    rotulo: String,
    dado: Dado,
    offset: Option<u64>,
    tamanho: Option<u64>,
}

enum Veredito {
    Passa,
    NaoSatisfeita,
    NaoAplicavel,
}

fn regra(r: &Regra, doc: &Documento) -> Resultado {
    let (veredito, auto, obs) = testa(&r.teste, doc);
    let ou = |texto: &str, padrao: &str| if texto.is_empty() { padrao.to_string() } else { texto.to_string() };
    let (resultado, detalhe) = match veredito {
        Veredito::Passa => (ou(&r.se_passa, "Nada a apontar."), ou(&r.criterio, &auto)),
        Veredito::NaoSatisfeita => {
            // Sem frase própria, a descrição automática é o resultado; o critério fica à parte.
            // Nos testes de valor a descrição automática é o critério ("O valor
            // deve ser…"); nos demais ela descreve o achado, não o critério.
            let auto_e_criterio = matches!(&r.teste, Teste::Valor { operador, .. } if !matches!(operador, Operador::Existe | Operador::NaoExiste));
            if r.se_falha.is_empty() {
                (auto, r.criterio.clone())
            } else if auto_e_criterio {
                (r.se_falha.clone(), ou(&r.criterio, &auto))
            } else {
                (r.se_falha.clone(), r.criterio.clone())
            }
        }
        Veredito::NaoAplicavel => (format!("Não foi possível avaliar: {auto}."), r.criterio.clone()),
    };
    let estado = match (veredito, r.nivel) {
        (Veredito::Passa, _) => Estado::Passa,
        (Veredito::NaoAplicavel, _) => Estado::NaoAplicavel,
        (Veredito::NaoSatisfeita, Nivel::Erro) => Estado::Falha,
        (Veredito::NaoSatisfeita, Nivel::Aviso) => Estado::Aviso,
        (Veredito::NaoSatisfeita, Nivel::Info) => Estado::Info,
    };
    let total = obs.len();
    let mut evidencias: Vec<Evidencia> = obs
        .into_iter()
        .take(MAX_EVIDENCIAS)
        .map(|o| Evidencia { texto: o.rotulo, offset: o.offset, tamanho: o.tamanho })
        .collect();
    if total > MAX_EVIDENCIAS {
        evidencias.push(Evidencia { texto: format!("… e mais {} ocorrências", total - MAX_EVIDENCIAS), offset: None, tamanho: None });
    }
    Resultado { nome: r.nome.clone(), descricao: r.descricao.clone(), estado, resultado, detalhe, evidencias, filhos: Vec::new(), alternativas: false }
}

fn testa(t: &Teste, doc: &Documento) -> (Veredito, String, Vec<Obs>) {
    use Veredito::*;
    match t {
        Teste::Indisponivel(motivo) => (NaoAplicavel, motivo.clone(), vec![]),
        Teste::SemDiagnostico(codigos) => {
            let achados: Vec<Obs> = doc
                .arquivo
                .diagnostics
                .iter()
                .filter(|d| codigos.contains(&d.code))
                .map(|d| Obs { rotulo: format!("{}: {}", d.code, d.message), dado: Dado::de_texto(&d.code), offset: Some(d.offset), tamanho: None })
                .collect();
            if achados.is_empty() {
                (Passa, format!("O leitor da estrutura não deve registrar: {}", codigos.join(", ")), achados)
            } else {
                (NaoSatisfeita, format!("O leitor da estrutura registrou {} ocorrência(s) deste tipo.", achados.len()), achados)
            }
        }
        Teste::Ordem { primeiro, segundo } => {
            let (a, b) = (primeiro_no(doc, primeiro), primeiro_no(doc, segundo));
            match (a, b) {
                (Some(a), Some(b)) => {
                    let ok = a.offset < b.offset;
                    let det = format!("'{}' em 0x{:X}, '{}' em 0x{:X}", a.path, a.offset, b.path, b.offset);
                    (if ok { Passa } else { NaoSatisfeita }, det, vec![obs_no(a), obs_no(b)])
                }
                (None, _) => (NaoAplicavel, format!("alvo ausente: {primeiro}"), vec![]),
                (_, None) => (NaoAplicavel, format!("alvo ausente: {segundo}"), vec![]),
            }
        }
        Teste::Valor { alvo, operador, esperado, quantificador } => valor(alvo, *operador, esperado, *quantificador, doc),
    }
}

fn valor(alvo: &Alvo, op: Operador, esperado: &Esperado, quant: Quantificador, doc: &Documento) -> (Veredito, String, Vec<Obs>) {
    use Veredito::*;
    let obs = match resolve(alvo, doc) {
        Ok(o) => o,
        Err(motivo) => return (NaoAplicavel, motivo, vec![]),
    };
    match op {
        Operador::Existe => {
            return if obs.is_empty() {
                (NaoSatisfeita, format!("Não encontrado: {alvo}."), obs)
            } else {
                (Passa, format!("Deve existir: {alvo}"), obs)
            }
        }
        Operador::NaoExiste => {
            return if obs.is_empty() {
                (Passa, format!("Não deve existir: {alvo}"), obs)
            } else {
                (NaoSatisfeita, format!("Encontrado: {} ocorrência(s) de {alvo}.", obs.len()), obs)
            }
        }
        _ => {}
    }
    if obs.is_empty() {
        return (NaoAplicavel, format!("alvo ausente: {alvo}"), obs);
    }

    // Valor de referência lido do próprio arquivo, se for o caso.
    let lido;
    let (referencia, descricao) = match esperado {
        Esperado::De(outro) => {
            let v = match resolve(outro, doc) {
                Ok(v) => v,
                Err(motivo) => return (NaoAplicavel, motivo, vec![]),
            };
            let Some(primeiro) = v.first() else {
                return (NaoAplicavel, format!("valor de referência ausente: {outro}"), vec![]);
            };
            if v.iter().any(|o| !o.dado.igual(&primeiro.dado)) {
                return (NaoAplicavel, format!("valor de referência ambíguo: {outro} tem valores diferentes"), v);
            }
            lido = primeiro.dado.clone();
            (Ref::Lit(&lido), format!("{outro} (= {})", lido.texto))
        }
        Esperado::Literal(d) => (Ref::Lit(d), d.texto.clone()),
        Esperado::Lista(l) => (Ref::Lista(l), l.iter().map(|d| d.texto.as_str()).collect::<Vec<_>>().join(", ")),
        Esperado::Regex(re) => (Ref::Re(re), re.as_str().to_string()),
        Esperado::Nenhum => return (NaoAplicavel, "regra sem valor esperado".into(), vec![]),
    };
    let esperava = format!("O valor {} {descricao}", frase(op));

    let juizos: Vec<Option<bool>> = obs.iter().map(|o| julga(op, &o.dado, &referencia)).collect();
    let filtra = |quer: Option<bool>| -> Vec<Obs> {
        obs.iter()
            .zip(&juizos)
            .filter(|(_, j)| **j == quer)
            .map(|(o, _)| Obs { rotulo: o.rotulo.clone(), dado: o.dado.clone(), offset: o.offset, tamanho: o.tamanho })
            .collect()
    };
    let nao_comparavel = || (NaoAplicavel, "o valor encontrado não é numérico".to_string(), filtra(None));
    match quant {
        Quantificador::Todos => {
            if juizos.contains(&Some(false)) {
                (NaoSatisfeita, esperava, filtra(Some(false)))
            } else if juizos.contains(&None) {
                nao_comparavel()
            } else {
                (Passa, esperava, obs)
            }
        }
        Quantificador::Algum => {
            if juizos.contains(&Some(true)) {
                (Passa, esperava, filtra(Some(true)))
            } else if juizos.iter().all(Option::is_none) {
                nao_comparavel()
            } else {
                (NaoSatisfeita, esperava, filtra(Some(false)))
            }
        }
    }
}

/// Como a expectativa de cada operador é lida em uma frase.
fn frase(op: Operador) -> &'static str {
    use Operador::*;
    match op {
        Existe => "deve existir",
        NaoExiste => "não deve existir",
        Igual => "deve ser igual a",
        Diferente => "deve ser diferente de",
        Menor => "deve ser menor que",
        MenorIgual => "deve ser menor ou igual a",
        Maior => "deve ser maior que",
        MaiorIgual => "deve ser maior ou igual a",
        ComecaCom => "deve começar com",
        NaoComecaCom => "não deve começar com",
        Contem => "deve conter",
        NaoContem => "não deve conter",
        Regex => "deve corresponder à expressão",
        NaoRegex => "não deve corresponder à expressão",
        Em => "deve ser um de:",
        NaoEm => "não deve ser nenhum de:",
    }
}

enum Ref<'a> {
    Lit(&'a Dado),
    Lista(&'a [Dado]),
    Re(&'a Regex),
}

/// `None` quando a comparação não faz sentido (ordenação de valor não numérico).
fn julga(op: Operador, a: &Dado, r: &Ref) -> Option<bool> {
    use std::cmp::Ordering::*;
    use Operador::*;
    let minusc = |d: &Dado| d.texto.to_lowercase();
    match (op, r) {
        (Igual, Ref::Lit(b)) => Some(a.igual(b)),
        (Diferente, Ref::Lit(b)) => Some(!a.igual(b)),
        (Menor, Ref::Lit(b)) => a.ordem(b).map(|o| o == Less),
        (MenorIgual, Ref::Lit(b)) => a.ordem(b).map(|o| o != Greater),
        (Maior, Ref::Lit(b)) => a.ordem(b).map(|o| o == Greater),
        (MaiorIgual, Ref::Lit(b)) => a.ordem(b).map(|o| o != Less),
        (ComecaCom, Ref::Lit(b)) => Some(minusc(a).starts_with(&minusc(b))),
        (NaoComecaCom, Ref::Lit(b)) => Some(!minusc(a).starts_with(&minusc(b))),
        (Contem, Ref::Lit(b)) => Some(minusc(a).contains(&minusc(b))),
        (NaoContem, Ref::Lit(b)) => Some(!minusc(a).contains(&minusc(b))),
        (Regex, Ref::Re(re)) => Some(re.is_match(&a.texto)),
        (NaoRegex, Ref::Re(re)) => Some(!re.is_match(&a.texto)),
        (Em, Ref::Lista(l)) => Some(l.iter().any(|b| a.igual(b))),
        (NaoEm, Ref::Lista(l)) => Some(!l.iter().any(|b| a.igual(b))),
        _ => None,
    }
}

fn nos<'a>(doc: &Documento<'a>, padrao: &Padrao) -> Vec<&'a Node> {
    let mut v = Vec::new();
    for raiz in &doc.arquivo.root {
        raiz.walk(&mut |n, _| {
            if padrao.casa(&n.path) {
                v.push(n);
            }
        });
    }
    v
}

fn primeiro_no<'a>(doc: &Documento<'a>, padrao: &Padrao) -> Option<&'a Node> {
    nos(doc, padrao).into_iter().min_by_key(|n| n.offset)
}

fn obs_no(n: &Node) -> Obs {
    Obs { rotulo: n.path.clone(), dado: Dado::de_texto(&n.name), offset: Some(n.offset), tamanho: Some(n.size) }
}

fn dado_de_valor(v: &Value) -> Dado {
    match v {
        Value::UInt(u) => Dado::de_int(*u as i128),
        Value::Int(i) => Dado::de_int(*i as i128),
        Value::Float(f) => Dado::de_float(*f),
        Value::Text(s) => Dado::de_texto(s),
        Value::Bytes(_) => Dado { texto: v.to_string(), int: None, num: None },
    }
}

/// Valores do alvo no arquivo. `Err` traz o motivo de não ser possível avaliar.
fn resolve(alvo: &Alvo, doc: &Documento) -> Result<Vec<Obs>, String> {
    Ok(match alvo {
        Alvo::No(p) => nos(doc, p).into_iter().map(obs_no).collect(),
        Alvo::Campo { caminho, campo } => nos(doc, caminho)
            .into_iter()
            .flat_map(|n| {
                n.fields.iter().filter(|f| f.name == *campo).map(move |f| {
                    let dado = dado_de_valor(&f.value);
                    let nota = f.note.as_deref().map(|n| format!(" ({n})")).unwrap_or_default();
                    Obs { rotulo: format!("\"{}\"{nota} em {}@{}", dado.texto, n.path, f.name), dado, offset: Some(f.offset), tamanho: Some(f.size) }
                })
            })
            .collect(),
        Alvo::MediaInfo { trilha, ocorrencia, campo } => {
            let fatos = doc.fatos.ok_or("MediaInfo não disponível para este arquivo")?;
            fatos
                .tracks_of(trilha, *ocorrencia)
                .flat_map(|t| {
                    t.fields.iter().filter(|(k, _)| k == campo).map(move |(k, v)| Obs {
                        rotulo: format!("\"{v}\" em {}[{}].{k} (MediaInfo)", t.kind, t.index),
                        dado: Dado::de_texto(v),
                        offset: None,
                        tamanho: None,
                    })
                })
                .collect()
        }
    })
}
