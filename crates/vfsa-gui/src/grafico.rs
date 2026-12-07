//! Lógica pura do painel "Gráficos" (sem tipos do egui, para ser testável):
//! contagem de nós por nome, campos numéricos, construção da série (inclusive
//! as grandezas pseudo e o modo de diferença), filtro, estatísticas, redução
//! min/max por balde, ponto mais próximo e escolha padrão por formato.

use std::collections::{HashMap, HashSet};

use vfsa_core::{Node, Value};

/// Grandeza pseudo: o tamanho do nó, em bytes.
pub const PSEUDO_TAMANHO: &str = "(tamanho do nó)";
/// Grandeza pseudo: diferença de offset até o próximo nó de mesmo nome.
pub const PSEUDO_INTERVALO: &str = "(intervalo até o nó seguinte de mesmo nome)";
/// Quantos nomes de nó o seletor oferece.
pub const MAX_NOMES: usize = 50;
/// Acima disto o desenho é reduzido (min/max por balde).
pub const LIMITE_DESENHO: usize = 20_000;
/// Baldes usados na redução (cada um contribui com até 2 pontos).
pub const BALDES: usize = 2_000;

pub fn e_pseudo(grandeza: &str) -> bool {
    grandeza == PSEUDO_TAMANHO || grandeza == PSEUDO_INTERVALO
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eixo {
    Offset,
    Ordem,
}

impl Eixo {
    pub fn rotulo(self) -> &'static str {
        match self {
            Eixo::Offset => "Offset no arquivo",
            Eixo::Ordem => "Ordem (n-ésimo nó)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Estilo {
    Linha,
    Pontos,
    Barras,
}

impl Estilo {
    pub fn rotulo(self) -> &'static str {
        match self {
            Estilo::Linha => "linha",
            Estilo::Pontos => "pontos",
            Estilo::Barras => "barras",
        }
    }
}

/// Escolha do usuário para um documento.
#[derive(Clone, Debug, PartialEq)]
pub struct Escolha {
    pub no: String,
    pub grandeza: String,
    pub eixo: Eixo,
    pub estilo: Estilo,
    pub diff: bool,
    pub filtro: String,
}

impl Escolha {
    pub fn nova(no: String, grandeza: String) -> Self {
        Escolha { no, grandeza, eixo: Eixo::Offset, estilo: Estilo::Linha, diff: false, filtro: String::new() }
    }
}

/// Um ponto da série. `id` é o id do nó (cresce ao longo da série: ordem de arquivo).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ponto {
    pub id: u32,
    pub offset: u64,
    /// Posição (0-based) entre os nós da série antes da diferença.
    pub ordem: u32,
    pub y: f64,
}

impl Ponto {
    pub fn x(&self, eixo: Eixo) -> f64 {
        match eixo {
            Eixo::Offset => self.offset as f64,
            Eixo::Ordem => self.ordem as f64,
        }
    }
}

// ---------------------------------------------------------------------------
// Coleta de nomes e campos
// ---------------------------------------------------------------------------

fn percorrer<'a>(roots: &'a [Node], f: &mut impl FnMut(&'a Node)) {
    for n in roots {
        f(n);
        percorrer(&n.children, f);
    }
}

/// Nomes de nó com contagem, mais frequentes primeiro (empate: ordem alfabética),
/// limitado a `max`.
pub fn contar_nos(roots: &[Node], max: usize) -> Vec<(String, usize)> {
    let mut m: HashMap<&str, usize> = HashMap::new();
    percorrer(roots, &mut |n| *m.entry(n.name.as_str()).or_insert(0) += 1);
    let mut v: Vec<(String, usize)> = m.into_iter().map(|(k, c)| (k.to_string(), c)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v.truncate(max);
    v
}

/// Valor numérico (finito) de um campo; texto e bytes não contam.
pub fn valor_numerico(v: &Value) -> Option<f64> {
    match v {
        Value::UInt(x) => Some(*x as f64),
        Value::Int(x) => Some(*x as f64),
        Value::Float(x) if x.is_finite() => Some(*x),
        _ => None,
    }
}

/// Nomes dos campos numéricos presentes em nós chamados `nome`, na ordem em que
/// aparecem pela primeira vez.
pub fn campos_numericos(roots: &[Node], nome: &str) -> Vec<String> {
    let mut vistos = HashSet::new();
    let mut out = Vec::new();
    percorrer(roots, &mut |n| {
        if n.name == nome {
            for f in &n.fields {
                if valor_numerico(&f.value).is_some() && vistos.insert(f.name.as_str()) {
                    out.push(f.name.clone());
                }
            }
        }
    });
    out
}

/// Filtro: algum campo cujo valor exibido ou nota contém o texto (sem diferenciar
/// maiúsculas). `filtro_min` já deve estar em minúsculas; vazio aceita tudo.
pub fn passa_filtro(n: &Node, filtro_min: &str) -> bool {
    if filtro_min.is_empty() {
        return true;
    }
    n.fields.iter().any(|f| {
        f.value.to_string().to_lowercase().contains(filtro_min)
            || f.note.as_deref().is_some_and(|t| t.to_lowercase().contains(filtro_min))
    })
}

// ---------------------------------------------------------------------------
// Série
// ---------------------------------------------------------------------------

struct Candidato {
    id: u32,
    offset: u64,
    size: u64,
    valor: Option<f64>,
}

/// Percorre a árvore uma vez e monta a série de `grandeza` dos nós `nome` que
/// passam no `filtro`. Com `diff`, cada y vira `y[i] - y[i-1]` (o primeiro ponto
/// some). A ordem dos pontos é a do arquivo (ids crescentes).
pub fn construir_serie(roots: &[Node], nome: &str, grandeza: &str, filtro: &str, diff: bool) -> Vec<Ponto> {
    let filtro_min = filtro.trim().to_lowercase();
    let mut cands: Vec<Candidato> = Vec::new();
    let pseudo = e_pseudo(grandeza);
    percorrer(roots, &mut |n| {
        if n.name != nome || !passa_filtro(n, &filtro_min) {
            return;
        }
        let valor = if pseudo {
            None
        } else {
            n.fields.iter().find(|f| f.name == grandeza).and_then(|f| valor_numerico(&f.value))
        };
        cands.push(Candidato { id: n.id, offset: n.offset, size: n.size, valor });
    });

    let mut base: Vec<Ponto> = Vec::with_capacity(cands.len());
    if grandeza == PSEUDO_TAMANHO {
        for c in &cands {
            base.push(Ponto { id: c.id, offset: c.offset, ordem: base.len() as u32, y: c.size as f64 });
        }
    } else if grandeza == PSEUDO_INTERVALO {
        for w in cands.windows(2) {
            base.push(Ponto {
                id: w[0].id,
                offset: w[0].offset,
                ordem: base.len() as u32,
                y: w[1].offset as f64 - w[0].offset as f64,
            });
        }
    } else {
        for c in &cands {
            if let Some(v) = c.valor {
                base.push(Ponto { id: c.id, offset: c.offset, ordem: base.len() as u32, y: v });
            }
        }
    }
    if !diff {
        return base;
    }
    base.windows(2).map(|w| Ponto { y: w[1].y - w[0].y, ..w[1] }).collect()
}

// ---------------------------------------------------------------------------
// Estatísticas
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Estat {
    pub n: usize,
    pub min: f64,
    pub max: f64,
    pub media: f64,
}

pub fn estatisticas(pontos: &[Ponto]) -> Option<Estat> {
    if pontos.is_empty() {
        return None;
    }
    let (mut min, mut max, mut soma) = (f64::INFINITY, f64::NEG_INFINITY, 0.0);
    for p in pontos {
        min = min.min(p.y);
        max = max.max(p.y);
        soma += p.y;
    }
    Some(Estat { n: pontos.len(), min, max, media: soma / pontos.len() as f64 })
}

/// Mediana do valor absoluto (para número par de elementos, o elemento superior do meio).
pub fn mediana_abs(pontos: &[Ponto]) -> f64 {
    if pontos.is_empty() {
        return 0.0;
    }
    let mut v: Vec<f64> = pontos.iter().map(|p| p.y.abs()).collect();
    let k = v.len() / 2;
    *v.select_nth_unstable_by(k, |a, b| a.total_cmp(b)).1
}

/// Índices dos pontos de diferença negativa (regressões) e dos de diferença em
/// módulo maior que 10 vezes a mediana dos módulos (saltos; sempre > 0).
pub fn regressoes_e_saltos(difs: &[Ponto]) -> (Vec<usize>, Vec<usize>) {
    let lim = 10.0 * mediana_abs(difs);
    let mut regr = Vec::new();
    let mut saltos = Vec::new();
    for (i, p) in difs.iter().enumerate() {
        if p.y < 0.0 {
            regr.push(i);
        }
        if p.y.abs() > lim && p.y != 0.0 {
            saltos.push(i);
        }
    }
    (regr, saltos)
}

/// Série pronta com estatísticas (resultado do trabalho em segundo plano).
pub struct Analise {
    pub pontos: Vec<Ponto>,
    pub estat: Option<Estat>,
    pub regressoes: Vec<usize>,
    pub saltos: Vec<usize>,
}

pub fn analisar(pontos: Vec<Ponto>, diff: bool) -> Analise {
    let estat = estatisticas(&pontos);
    let (regressoes, saltos) = if diff { regressoes_e_saltos(&pontos) } else { (Vec::new(), Vec::new()) };
    Analise { pontos, estat, regressoes, saltos }
}

/// Primeiro índice de `indices` (crescente em offset) cujo ponto está depois de
/// `offset`; dá a volta ao fim. Sem seleção, o primeiro.
pub fn proximo_apos(pontos: &[Ponto], indices: &[usize], offset: Option<u64>) -> Option<usize> {
    let primeiro = *indices.first()?;
    let Some(off) = offset else { return Some(primeiro) };
    Some(indices.iter().copied().find(|&i| pontos[i].offset > off).unwrap_or(primeiro))
}

/// Índice do ponto do nó `id` (ids crescem ao longo da série).
pub fn indice_do_no(pontos: &[Ponto], id: u32) -> Option<usize> {
    let p = pontos.partition_point(|q| q.id < id);
    (pontos.get(p)?.id == id).then_some(p)
}

// ---------------------------------------------------------------------------
// Redução para o desenho e busca do ponto mais próximo
// ---------------------------------------------------------------------------

/// Índices a desenhar na faixa X `[x0, x1]`: se a faixa tem mais de `2 * baldes`
/// pontos, divide-a em `baldes` partes iguais (por índice) e mantém o mínimo e o
/// máximo de cada uma (mais o primeiro e o último), para que picos sobrevivam.
/// Inclui um ponto de folga de cada lado para a linha chegar à borda.
pub fn reduzir_minmax(pontos: &[Ponto], eixo: Eixo, x0: f64, x1: f64, baldes: usize) -> Vec<usize> {
    let lo = pontos.partition_point(|p| p.x(eixo) < x0).saturating_sub(1);
    let hi = (pontos.partition_point(|p| p.x(eixo) <= x1) + 1).min(pontos.len());
    if lo >= hi {
        return Vec::new();
    }
    let n = hi - lo;
    if baldes == 0 || n <= 2 * baldes {
        return (lo..hi).collect();
    }
    let mut out = Vec::with_capacity(2 * baldes + 2);
    out.push(lo);
    for b in 0..baldes {
        let ini = lo + b * n / baldes;
        let fim = lo + (b + 1) * n / baldes;
        if ini >= fim {
            continue;
        }
        let (mut imin, mut imax) = (ini, ini);
        for i in ini..fim {
            if pontos[i].y < pontos[imin].y {
                imin = i;
            }
            if pontos[i].y > pontos[imax].y {
                imax = i;
            }
        }
        let (a, b2) = if imin <= imax { (imin, imax) } else { (imax, imin) };
        out.push(a);
        if b2 != a {
            out.push(b2);
        }
    }
    out.push(hi - 1);
    out.dedup();
    out
}

/// Ponto real mais próximo de `(px, py)` (coordenadas de dados) medindo a
/// distância em pixels (`ppx`, `ppy` = pixels por unidade de dado) e aceitando
/// só até `raio` pixels. Procura na série inteira, sem reduzir.
pub fn mais_proximo(pontos: &[Ponto], eixo: Eixo, px: f64, py: f64, ppx: f64, ppy: f64, raio: f64) -> Option<usize> {
    if pontos.is_empty() || ppx <= 0.0 || !px.is_finite() || !py.is_finite() {
        return None;
    }
    let (ppy, dx_max) = (ppy.abs(), raio / ppx);
    let lo = pontos.partition_point(|p| p.x(eixo) < px - dx_max);
    let mut melhor: Option<(usize, f64)> = None;
    for (i, p) in pontos.iter().enumerate().skip(lo) {
        let dx = (p.x(eixo) - px) * ppx;
        if dx > raio {
            break;
        }
        let dy = (p.y - py) * ppy;
        let d2 = dx * dx + dy * dy;
        if d2 <= raio * raio && melhor.is_none_or(|(_, m)| d2 < m) {
            melhor = Some((i, d2));
        }
    }
    melhor.map(|(i, _)| i)
}

// ---------------------------------------------------------------------------
// Escolha padrão
// ---------------------------------------------------------------------------

/// (nó, grandeza) iniciais conforme o formato; se o nó preferido não existir no
/// documento, o nó mais frequente com o tamanho. `nos` vem de `contar_nos`.
pub fn escolha_padrao(formato: &str, nos: &[(String, usize)]) -> Option<(String, String)> {
    let preferida = match formato {
        "MPEG-TS" => Some(("PES", "pts")),
        "DAV" => Some(("DHAV", "frame_number")),
        "Ogg" => Some(("OggS", "granule_position")),
        "MP3" => Some(("frame", "bitrate_kbps")),
        "Matroska" => Some(("SimpleBlock", PSEUDO_TAMANHO)),
        _ => None,
    };
    if let Some((no, g)) = preferida {
        if nos.iter().any(|(n, _)| n == no) {
            return Some((no.to_string(), g.to_string()));
        }
    }
    nos.first().map(|(n, _)| (n.clone(), PSEUDO_TAMANHO.to_string()))
}

// ---------------------------------------------------------------------------
// Testes
// ---------------------------------------------------------------------------

#[cfg(test)]
mod testes {
    use super::*;
    use vfsa_core::Field;

    fn campo(nome: &str, v: Value, nota: Option<&str>) -> Field {
        Field { name: nome.into(), value: v, offset: 0, size: 1, note: nota.map(String::from) }
    }

    fn no(id: u32, nome: &str, offset: u64, size: u64, fields: Vec<Field>, children: Vec<Node>) -> Node {
        Node { id, name: nome.into(), path: format!("{nome}[{id}]"), offset, size, header_size: 0, fields, children }
    }

    fn pts(ys: &[f64]) -> Vec<Ponto> {
        ys.iter().enumerate().map(|(i, y)| Ponto { id: i as u32, offset: i as u64 * 100, ordem: i as u32, y: *y }).collect()
    }

    /// bloco{ PES(pts=10) PES(pts=20, "quadro-chave") ctrl } PES(pts=5 Int) PES(sem pts, Text)
    fn amostra() -> Vec<Node> {
        vec![
            no(
                0,
                "bloco",
                0,
                1000,
                vec![],
                vec![
                    no(1, "PES", 0, 100, vec![campo("pts", Value::UInt(10), Some("0.1 s")), campo("pid", Value::Text("0x0100".into()), None)], vec![]),
                    no(2, "PES", 200, 50, vec![campo("pts", Value::UInt(20), None), campo("flag", Value::Text("Quadro-Chave".into()), None)], vec![]),
                    no(3, "ctrl", 300, 10, vec![campo("x", Value::Float(1.5), None)], vec![]),
                ],
            ),
            no(4, "PES", 400, 70, vec![campo("pts", Value::Int(-5), None)], vec![]),
            no(5, "PES", 600, 70, vec![campo("pts", Value::Text("n/a".into()), None), campo("f", Value::Float(f64::NAN), None)], vec![]),
        ]
    }

    #[test]
    fn contagem_ordenada_e_limitada() {
        let c = contar_nos(&amostra(), 50);
        assert_eq!(c[0], ("PES".to_string(), 4));
        assert_eq!(c.len(), 3);
        assert_eq!(c[1].1, 1);
        assert_eq!(c[1].0, "bloco"); // empate: alfabética
        assert_eq!(contar_nos(&amostra(), 1).len(), 1);
    }

    #[test]
    fn campos_numericos_ignoram_texto_nan_e_repetidos() {
        assert_eq!(campos_numericos(&amostra(), "PES"), vec!["pts"]);
        assert_eq!(campos_numericos(&amostra(), "ctrl"), vec!["x"]);
        assert!(campos_numericos(&amostra(), "bloco").is_empty());
        assert!(campos_numericos(&amostra(), "nada").is_empty());
    }

    #[test]
    fn filtro_valor_e_nota_sem_caixa() {
        let a = amostra();
        let n1 = &a[0].children[0];
        let n2 = &a[0].children[1];
        assert!(passa_filtro(n1, ""));
        assert!(passa_filtro(n1, "0x0100"));
        assert!(passa_filtro(n1, "0.1 s")); // nota
        assert!(!passa_filtro(n2, "0x0100"));
        assert!(passa_filtro(n2, "quadro-chave"));
    }

    #[test]
    fn serie_de_campo_pula_sem_valor_numerico() {
        let s = construir_serie(&amostra(), "PES", "pts", "", false);
        assert_eq!(s.iter().map(|p| p.y).collect::<Vec<_>>(), vec![10.0, 20.0, -5.0]);
        assert_eq!(s.iter().map(|p| p.id).collect::<Vec<_>>(), vec![1, 2, 4]);
        assert_eq!(s.iter().map(|p| p.ordem).collect::<Vec<_>>(), vec![0, 1, 2]);
    }

    #[test]
    fn serie_com_filtro_e_diferenca() {
        let s = construir_serie(&amostra(), "PES", "pts", "quadro-chave", false);
        assert_eq!(s.len(), 1);
        let d = construir_serie(&amostra(), "PES", "pts", "", true);
        assert_eq!(d.iter().map(|p| p.y).collect::<Vec<_>>(), vec![10.0, -25.0]);
        assert_eq!(d[0].id, 2);
        assert_eq!(d[0].offset, 200);
        assert!(construir_serie(&amostra(), "PES", "pts", "zzz", false).is_empty());
    }

    #[test]
    fn pseudo_campos() {
        let t = construir_serie(&amostra(), "PES", PSEUDO_TAMANHO, "", false);
        assert_eq!(t.iter().map(|p| p.y).collect::<Vec<_>>(), vec![100.0, 50.0, 70.0, 70.0]);
        let i = construir_serie(&amostra(), "PES", PSEUDO_INTERVALO, "", false);
        assert_eq!(i.iter().map(|p| p.y).collect::<Vec<_>>(), vec![200.0, 200.0, 200.0]); // 0,200,400,600
        let i = construir_serie(&amostra(), "PES", PSEUDO_INTERVALO, "", true);
        assert_eq!(i.iter().map(|p| p.y).collect::<Vec<_>>(), vec![0.0, 0.0]);
    }

    #[test]
    fn estatisticas_basicas() {
        let e = estatisticas(&pts(&[1.0, 5.0, 3.0])).unwrap();
        assert_eq!((e.n, e.min, e.max, e.media), (3, 1.0, 5.0, 3.0));
        assert!(estatisticas(&[]).is_none());
    }

    #[test]
    fn regressoes_e_saltos_contados() {
        // mediana |y| = 1; limite 10
        let p = pts(&[1.0, 1.0, 1.0, -1.0, 1.0, 50.0, 1.0, -30.0, 1.0]);
        assert_eq!(mediana_abs(&p), 1.0);
        let (r, s) = regressoes_e_saltos(&p);
        assert_eq!(r, vec![3, 7]);
        assert_eq!(s, vec![5, 7]);
        // mediana zero: só valores não nulos contam como salto
        let (_, s) = regressoes_e_saltos(&pts(&[0.0, 0.0, 0.0, 7.0, 0.0]));
        assert_eq!(s, vec![3]);
        assert_eq!(regressoes_e_saltos(&[]), (vec![], vec![]));
    }

    #[test]
    fn ciclo_depois_da_selecao() {
        let p = pts(&[0.0; 10]); // offsets 0,100,...
        let idx = vec![2, 5, 8];
        assert_eq!(proximo_apos(&p, &idx, None), Some(2));
        assert_eq!(proximo_apos(&p, &idx, Some(0)), Some(2));
        assert_eq!(proximo_apos(&p, &idx, Some(200)), Some(5)); // exatamente no ponto: avança
        assert_eq!(proximo_apos(&p, &idx, Some(250)), Some(5));
        assert_eq!(proximo_apos(&p, &idx, Some(800)), Some(2)); // volta ao início
        assert_eq!(proximo_apos(&p, &[], Some(0)), None);
    }

    #[test]
    fn indice_por_id() {
        let mut p = pts(&[0.0; 5]);
        for (i, q) in p.iter_mut().enumerate() {
            q.id = (i * 3) as u32;
        }
        assert_eq!(indice_do_no(&p, 6), Some(2));
        assert_eq!(indice_do_no(&p, 7), None);
        assert_eq!(indice_do_no(&p, 100), None);
    }

    #[test]
    fn reducao_preserva_picos_e_limita_tamanho() {
        let n = 100_000;
        let mut ys = vec![1.0; n];
        ys[54_321] = 1000.0;
        ys[77_777] = -1000.0;
        let p = pts(&ys);
        let idx = reduzir_minmax(&p, Eixo::Ordem, 0.0, n as f64, 500);
        assert!(idx.len() <= 1002 + 2, "{}", idx.len());
        assert!(idx.contains(&54_321) && idx.contains(&77_777));
        assert!(idx.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(idx[0], 0);
        assert_eq!(*idx.last().unwrap(), n - 1);
    }

    #[test]
    fn reducao_respeita_a_faixa_visivel() {
        let p = pts(&vec![0.0; 100]); // offsets 0..9900
        // poucos pontos: devolve todos da faixa (com 1 de folga de cada lado)
        let idx = reduzir_minmax(&p, Eixo::Offset, 1000.0, 2000.0, 500);
        assert_eq!(idx, (9..=21).collect::<Vec<_>>());
        assert!(reduzir_minmax(&[], Eixo::Offset, 0.0, 1.0, 10).is_empty());
        // faixa totalmente fora, à direita: só o último
        assert_eq!(reduzir_minmax(&p, Eixo::Offset, 1e9, 2e9, 10), vec![99]);
    }

    #[test]
    fn ponto_mais_proximo_em_pixels() {
        let p = pts(&[0.0, 10.0, 0.0, 10.0]); // x(ordem)=0..3
        // 100 px por unidade em x, 10 px por unidade em y
        let r = mais_proximo(&p, Eixo::Ordem, 1.02, 9.0, 100.0, 10.0, 15.0);
        assert_eq!(r, Some(1));
        // longe demais
        assert_eq!(mais_proximo(&p, Eixo::Ordem, 1.5, 5.0, 100.0, 10.0, 15.0), None);
        // empate de x resolvido por y
        let r = mais_proximo(&p, Eixo::Ordem, 2.0, 1.0, 100.0, 10.0, 15.0);
        assert_eq!(r, Some(2));
        assert_eq!(mais_proximo(&[], Eixo::Ordem, 0.0, 0.0, 1.0, 1.0, 5.0), None);
    }

    #[test]
    fn escolha_padrao_por_formato() {
        let nos = |v: &[(&str, usize)]| v.iter().map(|(n, c)| (n.to_string(), *c)).collect::<Vec<_>>();
        let ts = nos(&[("bloco", 9), ("PES", 5)]);
        assert_eq!(escolha_padrao("MPEG-TS", &ts), Some(("PES".into(), "pts".into())));
        let dav = nos(&[("DHAV", 3)]);
        assert_eq!(escolha_padrao("DAV", &dav), Some(("DHAV".into(), "frame_number".into())));
        let ogg = nos(&[("OggS", 3)]);
        assert_eq!(escolha_padrao("Ogg", &ogg), Some(("OggS".into(), "granule_position".into())));
        let mp3 = nos(&[("frame", 3), ("ID3v2", 1)]);
        assert_eq!(escolha_padrao("MP3", &mp3), Some(("frame".into(), "bitrate_kbps".into())));
        let mkv = nos(&[("Cluster", 9), ("SimpleBlock", 4)]);
        assert_eq!(escolha_padrao("Matroska", &mkv), Some(("SimpleBlock".into(), PSEUDO_TAMANHO.into())));
        // RIFF e desconhecidos: o mais frequente com o tamanho
        let riff = nos(&[("00dc", 40), ("idx1", 1)]);
        assert_eq!(escolha_padrao("RIFF", &riff), Some(("00dc".into(), PSEUDO_TAMANHO.into())));
        // nó preferido ausente: recua para o mais frequente
        assert_eq!(escolha_padrao("MPEG-TS", &riff), Some(("00dc".into(), PSEUDO_TAMANHO.into())));
        assert_eq!(escolha_padrao("RIFF", &[]), None);
    }
}
