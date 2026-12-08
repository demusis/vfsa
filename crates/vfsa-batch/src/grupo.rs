//! Comparação de um arquivo com um grupo de arquivos de mesma origem
//! presumida: a comparação de `comparar` contra cada membro, consolidada.
//! Uma diferença que aparece frente a todos os membros, homogêneos entre si,
//! mostra em que o arquivo destoa do grupo.

use crate::comparar::{comparar, Comparacao, Tipo, MAX_DIFERENCAS};
use crate::{Caso, Erro};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use vfsa_core::{Evidence, ParsedFile};

/// Membros além deste número não são comparados.
pub const MAX_MEMBROS: usize = 50;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DiferencaNoGrupo {
    pub tipo: Tipo,
    pub caminho: String,
    pub campo: String,
    /// Valor no alvo (vazio nas diferenças de presença de nó).
    pub valor_alvo: String,
    /// Intervalo de bytes no alvo, quando existe nele.
    pub intervalo_alvo: Option<(u64, u64)>,
    /// Índices (em `ComparacaoDeGrupo::membros`) dos membros em que a diferença aparece.
    pub membros: Vec<usize>,
    /// Membros em que este ponto pôde ser conferido: os que têm a diferença e
    /// os de comparação completa. Um membro cuja comparação foi cortada pelo
    /// limite e que não lista a diferença fica de fora (não se sabe se difere).
    pub comparaveis: usize,
    /// Diferenças de campo e de contagem: valores encontrados nos membros
    /// comparáveis, com quantos têm cada um, do mais para o menos frequente.
    /// Membros comparáveis sem a diferença contam com o valor do alvo.
    pub valores: Vec<(String, usize)>,
    /// O valor mais frequente no grupo.
    pub consenso: Option<String>,
    /// Os membros concordam entre si neste ponto.
    pub homogeneo: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ComparacaoDeGrupo {
    pub formato_alvo: String,
    /// Nomes dos membros comparados.
    pub membros: Vec<String>,
    /// Membros não comparados por exceder `MAX_MEMBROS`.
    pub membros_ignorados: usize,
    /// Membros descartados por duplicidade: caminho repetido ou mesmo
    /// conteúdo (SHA-256) que outro membro ou que o alvo; cada conteúdo conta uma vez.
    pub membros_duplicados: usize,
    /// Primeiro as que aparecem frente a todos os membros, depois as parciais
    /// (das mais para as menos frequentes).
    pub diferencas: Vec<DiferencaNoGrupo>,
    /// Quantas diferenças aparecem frente a todos os membros.
    pub contra_todos: usize,
    /// A lista foi cortada (aqui ou em alguma comparação individual).
    pub limitada: bool,
}

impl DiferencaNoGrupo {
    /// A diferença aparece frente a todos os membros comparáveis neste ponto.
    pub fn em_todos(&self) -> bool {
        self.comparaveis > 0 && self.membros.len() == self.comparaveis
    }
}

/// Valor que um membro tem no ponto de uma diferença de campo que ele não
/// apresenta: o do alvo, salvo se lhe faltar o campo ou o nó.
fn valor_sem_diferenca(c: &Comparacao, caminho: &str, campo: &str, valor_alvo: &str) -> String {
    for d in &c.diferencas {
        match d.tipo {
            Tipo::SoEmA if caminho == d.caminho || caminho.starts_with(&format!("{}/", d.caminho)) => return "(nó ausente)".into(),
            Tipo::CampoSoEmA if d.caminho == caminho && d.campo == campo => return "(campo ausente)".into(),
            _ => {}
        }
    }
    valor_alvo.to_string()
}

/// Compara `alvo` com cada membro (nome, árvore) e consolida as diferenças.
pub fn comparar_com_grupo(alvo: &ParsedFile, membros: &[(&str, &ParsedFile)]) -> ComparacaoDeGrupo {
    let usados = &membros[..membros.len().min(MAX_MEMBROS)];
    let comps: Vec<Comparacao> = usados.iter().map(|(_, m)| comparar(alvo, m)).collect();
    let nomes = usados.iter().map(|(n, _)| n.to_string()).collect();
    consolidar(&alvo.format, nomes, membros.len() - usados.len(), &comps)
}

/// Consolida as comparações do alvo com cada membro (`comps[k]` ↔ `nomes[k]`).
pub(crate) fn consolidar(formato: &str, nomes: Vec<String>, ignorados: usize, comps: &[Comparacao]) -> ComparacaoDeGrupo {
    let mut out = ComparacaoDeGrupo {
        formato_alvo: formato.to_string(),
        membros: nomes,
        membros_ignorados: ignorados,
        membros_duplicados: 0,
        diferencas: Vec::new(),
        contra_todos: 0,
        limitada: comps.iter().any(|c| c.limitada),
    };
    let mut indice: HashMap<(Tipo, String, String, String), usize> = HashMap::new();
    // Valor de cada membro com a diferença: (membro, valor no membro).
    let mut valores_b: Vec<Vec<(usize, String)>> = Vec::new();
    for (k, c) in comps.iter().enumerate() {
        for d in &c.diferencas {
            let chave = (d.tipo, d.caminho.clone(), d.campo.clone(), d.valor_a.clone());
            let i = match indice.get(&chave) {
                Some(i) => *i,
                None => {
                    if out.diferencas.len() >= MAX_DIFERENCAS {
                        out.limitada = true;
                        continue;
                    }
                    out.diferencas.push(DiferencaNoGrupo {
                        tipo: d.tipo,
                        caminho: d.caminho.clone(),
                        campo: d.campo.clone(),
                        valor_alvo: d.valor_a.clone(),
                        intervalo_alvo: d.a,
                        membros: Vec::new(),
                        comparaveis: 0,
                        valores: Vec::new(),
                        consenso: None,
                        homogeneo: false,
                    });
                    valores_b.push(Vec::new());
                    indice.insert(chave, out.diferencas.len() - 1);
                    out.diferencas.len() - 1
                }
            };
            // Campos repetidos com o mesmo nome e valor contam uma vez por membro.
            if out.diferencas[i].membros.last() != Some(&k) {
                out.diferencas[i].membros.push(k);
                valores_b[i].push((k, d.valor_b.clone()));
            }
        }
    }
    for (d, vb) in out.diferencas.iter_mut().zip(valores_b) {
        let com: HashSet<usize> = d.membros.iter().copied().collect();
        // Membros sem a diferença só contam se a comparação com eles foi completa.
        let iguais: Vec<&Comparacao> = comps.iter().enumerate().filter(|(k, c)| !com.contains(k) && !c.limitada).map(|(_, c)| c).collect();
        d.comparaveis = d.membros.len() + iguais.len();
        if matches!(d.tipo, Tipo::CampoDiferente | Tipo::ContagemDiferente) {
            let mut todos: Vec<String> = vb.into_iter().map(|(_, v)| v).collect();
            for c in iguais {
                todos.push(if d.tipo == Tipo::CampoDiferente { valor_sem_diferenca(c, &d.caminho, &d.campo, &d.valor_alvo) } else { d.valor_alvo.clone() });
            }
            let mut contagem: Vec<(String, usize)> = Vec::new();
            for v in todos {
                match contagem.iter_mut().find(|(x, _)| *x == v) {
                    Some((_, n)) => *n += 1,
                    None => contagem.push((v, 1)),
                }
            }
            contagem.sort_by(|a, b| b.1.cmp(&a.1));
            d.homogeneo = contagem.len() == 1;
            d.consenso = contagem.first().map(|(v, _)| v.clone());
            d.valores = contagem;
        } else {
            d.homogeneo = d.em_todos();
        }
    }
    // Estável: dentro de cada faixa, a ordem de arquivo é mantida.
    out.diferencas.sort_by_key(|d| std::cmp::Reverse(d.membros.len()));
    out.contra_todos = out.diferencas.iter().filter(|d| d.em_todos()).count();
    out
}

fn abrir(caminho: &str) -> Result<Evidence, Erro> {
    Evidence::open(caminho).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Erro(format!("O arquivo do item '{caminho}' não foi encontrado; pode ter sido movido, renomeado ou removido."))
        } else {
            Erro(format!("Não foi possível abrir '{caminho}': {e}"))
        }
    })
}

/// Reabre (somente leitura) os arquivos de itens do caso e compara `alvo`
/// com `membros`. Registra a comparação na auditoria.
pub fn comparar_itens(caso: &Caso, alvo: &str, membros: &[String]) -> Result<ComparacaoDeGrupo, Erro> {
    let itens: HashMap<String, String> = caso.itens()?.into_iter().collect();
    for c in std::iter::once(alvo).chain(membros.iter().map(String::as_str)) {
        if !itens.contains_key(c) {
            return Err(Erro(format!("'{c}' não é item do caso.")));
        }
    }
    let outros: Vec<&String> = membros.iter().filter(|m| m.as_str() != alvo).collect();
    if outros.is_empty() {
        return Err(Erro("Escolha ao menos um membro do grupo além do arquivo comparado.".into()));
    }
    // Cada conteúdo (SHA-256 guardado no caso) conta uma vez; cópias do alvo não são membros independentes.
    let mut vistos: HashSet<&str> = HashSet::from([itens[alvo].as_str()]);
    let escolhidos: Vec<&String> = outros.iter().copied().filter(|m| vistos.insert(itens[m.as_str()].as_str())).collect();
    let duplicados = outros.len() - escolhidos.len();
    if escolhidos.is_empty() {
        return Err(Erro("Todos os membros escolhidos têm o mesmo conteúdo (SHA-256) do arquivo comparado.".into()));
    }
    let usados = &escolhidos[..escolhidos.len().min(MAX_MEMBROS)];
    let ev_alvo = abrir(alvo)?;
    let evs = usados.iter().map(|m| abrir(m)).collect::<Result<Vec<_>, _>>()?;
    let arvore_alvo = vfsa_core::parse(ev_alvo.bytes());
    let arvores: Vec<ParsedFile> = evs.iter().map(|e| vfsa_core::parse(e.bytes())).collect();
    let pares: Vec<(&str, &ParsedFile)> = usados.iter().map(|m| m.as_str()).zip(&arvores).collect();
    let mut r = comparar_com_grupo(&arvore_alvo, &pares);
    r.membros_ignorados = escolhidos.len() - usados.len();
    r.membros_duplicados = duplicados;
    caso.registrar(
        "comparacao_de_grupo",
        serde_json::json!({ "alvo": alvo, "membros": r.membros, "membros_ignorados": r.membros_ignorados, "membros_duplicados": r.membros_duplicados,
            "diferencas": r.diferencas.len(), "contra_todos": r.contra_todos, "limitada": r.limitada }),
    )?;
    Ok(r)
}
