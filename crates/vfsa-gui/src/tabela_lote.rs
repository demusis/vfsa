//! Lógica pura da tabela do painel "Lote": texto das células, chaves de
//! ordenação (numéricas ou textuais), filtro, agrupamento por estrutura e
//! formatação de percentuais. Não usa tipos do egui, para ser testável.

use std::cmp::Ordering;
use std::collections::HashMap;

use vfsa_batch::{rotulo_estado, Analise, GrupoDuplicado, COLUNAS_RESUMO};
use vfsa_rules::Estado;

use crate::app::tamanho_humano;

/// Colunas da tabela. `Perfil` é uma coluna por perfil aplicado.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Coluna {
    Estado,
    Arquivo,
    Formato,
    Tamanho,
    Sha512,
    Sha256,
    /// Nº de anotações que o caso guarda para o SHA-256 do arquivo.
    Anotacoes,
    /// "duplicado de N": outros itens do caso com o mesmo SHA-256.
    Duplicado,
    Resumo(usize),
    Erros,
    Avisos,
    Grupo,
    Referencia,
    Perfil(String),
}

impl Coluna {
    pub fn titulo(&self) -> String {
        match self {
            Coluna::Estado => "Estado".into(),
            Coluna::Arquivo => "Arquivo".into(),
            Coluna::Formato => "Formato".into(),
            Coluna::Tamanho => "Tamanho".into(),
            Coluna::Sha512 => "SHA-512".into(),
            Coluna::Sha256 => "SHA-256".into(),
            Coluna::Anotacoes => "Anotações".into(),
            Coluna::Duplicado => "Duplicado".into(),
            Coluna::Resumo(i) => COLUNAS_RESUMO[*i].0.into(),
            Coluna::Erros => "Erros de estrutura".into(),
            Coluna::Avisos => "Avisos de estrutura".into(),
            Coluna::Grupo => "Grupo de estrutura".into(),
            Coluna::Referencia => "Referência mais próxima".into(),
            Coluna::Perfil(n) => n.clone(),
        }
    }

    /// Texto de ajuda do cabeçalho, quando houver.
    pub fn ajuda(&self) -> Option<&'static str> {
        match self {
            Coluna::Referencia => Some(AVISO_PROXIMIDADE),
            Coluna::Duplicado => Some("Itens do caso com conteúdo idêntico (mesmo SHA-256) em outros caminhos. Passe o mouse sobre a célula para ver os caminhos."),
            Coluna::Grupo => Some("Arquivos com o mesmo identificador têm exatamente a mesma sequência de nós."),
            Coluna::Perfil(_) => Some("Estado do perfil e contagem de falhas/indícios/observações."),
            Coluna::Estado => Some("Pior estado entre os perfis aplicados; \"Erro\" quando o arquivo não pôde ser lido."),
            _ => None,
        }
    }

    /// Largura inicial sugerida (em pontos).
    pub fn largura(&self) -> f32 {
        match self {
            Coluna::Estado => 90.0,
            Coluna::Arquivo => 220.0,
            Coluna::Formato => 80.0,
            Coluna::Tamanho => 80.0,
            Coluna::Sha512 | Coluna::Sha256 => 100.0,
            Coluna::Anotacoes => 80.0,
            Coluna::Duplicado => 100.0,
            Coluna::Resumo(_) => 100.0,
            Coluna::Erros | Coluna::Avisos => 70.0,
            Coluna::Grupo => 110.0,
            Coluna::Referencia => 190.0,
            Coluna::Perfil(_) => 120.0,
        }
    }
}

/// Texto de ajuda da similaridade (cabeçalho da coluna e painel de detalhes).
pub const AVISO_PROXIMIDADE: &str =
    "Medida de proximidade estrutural com arquivos de origem conhecida. Não identifica a origem por si só.";

/// Todas as colunas, na ordem de exibição.
pub fn todas(perfis: &[String]) -> Vec<Coluna> {
    let mut v = vec![Coluna::Estado, Coluna::Arquivo, Coluna::Formato, Coluna::Tamanho, Coluna::Sha512, Coluna::Sha256, Coluna::Anotacoes, Coluna::Duplicado];
    v.extend((0..COLUNAS_RESUMO.len()).map(Coluna::Resumo));
    v.extend([Coluna::Erros, Coluna::Avisos, Coluna::Grupo, Coluna::Referencia]);
    v.extend(perfis.iter().cloned().map(Coluna::Perfil));
    v
}

/// Percentual a partir de uma fração (0 a 1), com vírgula decimal. Nunca
/// mostra 100% para algo menor que 1: o arredondamento não deve afirmar mais
/// do que a medida.
pub fn pct(x: f64, casas: usize) -> String {
    let x = if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 };
    let fator = 10f64.powi(casas as i32);
    let mut v = (x * 100.0 * fator).round() / fator;
    if x < 1.0 && v >= 100.0 {
        v = 100.0 - 1.0 / fator;
    }
    format!("{v:.casas$}%").replace('.', ",")
}

/// Nome de arquivo seguro derivado do nome da referência (igual ao da CLI).
pub fn nome_arquivo_referencia(nome: &str) -> String {
    let s: String = nome.trim().chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }).collect();
    let s = s.trim_matches('.');
    format!("{}.json", if s.is_empty() { "referencia" } else { s })
}

/// Rótulo "Falha  2/1/0" (estado e contagem de falhas/indícios/observações) de um perfil.
fn texto_perfil(a: &Analise, nome: &str) -> String {
    match a.perfis.iter().find(|r| r.nome == nome) {
        Some(r) => format!("{}  {}/{}/{}", rotulo_estado(r.estado), r.contar(Estado::Falha), r.contar(Estado::Aviso), r.contar(Estado::Info)),
        None => String::new(),
    }
}

/// Texto da referência mais próxima: "Nome (87%)".
pub fn texto_referencia(a: &Analise) -> String {
    a.origem.first().map_or(String::new(), |o| format!("{} ({})", o.referencia, pct(o.similaridade.total, 0)))
}

/// Texto exibido na célula.
pub fn texto(a: &Analise, c: &Coluna) -> String {
    match c {
        Coluna::Estado => match (&a.erro, a.pior_estado()) {
            (Some(_), _) => "Erro".into(),
            (None, Some(e)) => rotulo_estado(e).into(),
            (None, None) => "–".into(),
        },
        Coluna::Arquivo => a.nome.clone(),
        Coluna::Formato => a.formato.clone(),
        Coluna::Tamanho => {
            if a.erro.is_some() {
                String::new()
            } else {
                tamanho_humano(a.tamanho)
            }
        }
        Coluna::Sha512 if a.sha512.is_empty() => "–".into(),
        Coluna::Sha512 => a.sha512.chars().take(12).collect(),
        Coluna::Sha256 => a.sha256.chars().take(12).collect(),
        // Depende do caso aberto: preenchida por `panels::lote` com `anotacoes_io::texto_contagem`.
        Coluna::Anotacoes | Coluna::Duplicado => String::new(),
        Coluna::Resumo(i) => a.resumo.get(COLUNAS_RESUMO[*i].0).cloned().unwrap_or_default(),
        Coluna::Erros => a.erros.to_string(),
        Coluna::Avisos => a.avisos.to_string(),
        Coluna::Grupo => a.grupo.clone(),
        Coluna::Referencia => texto_referencia(a),
        Coluna::Perfil(n) => texto_perfil(a, n),
    }
}

/// Posto de severidade (maior = pior), usado na ordenação por estado.
fn posto(e: Estado) -> f64 {
    match e {
        Estado::NaoAplicavel => 0.0,
        Estado::Passa => 1.0,
        Estado::Info => 2.0,
        Estado::Aviso => 3.0,
        Estado::Falha => 4.0,
    }
}

/// Chave de ordenação de uma célula.
#[derive(Debug, Clone, PartialEq)]
pub enum Chave {
    Num(f64),
    Txt(String),
}

fn cmp_chave(a: &Chave, b: &Chave) -> Ordering {
    match (a, b) {
        (Chave::Num(x), Chave::Num(y)) => x.total_cmp(y),
        (Chave::Txt(x), Chave::Txt(y)) => x.cmp(y),
        (Chave::Num(_), Chave::Txt(_)) => Ordering::Less,
        (Chave::Txt(_), Chave::Num(_)) => Ordering::Greater,
    }
}

fn numero(t: &str) -> Option<f64> {
    t.trim().replace(',', ".").parse::<f64>().ok().filter(|x| x.is_finite())
}

fn txt(s: &str) -> Option<Chave> {
    (!s.is_empty()).then(|| Chave::Txt(s.to_lowercase()))
}

/// Chave de ordenação; `None` (célula vazia) vai sempre para o fim.
pub fn chave(a: &Analise, c: &Coluna) -> Option<Chave> {
    match c {
        Coluna::Estado => Some(Chave::Num(match (&a.erro, a.pior_estado()) {
            (Some(_), _) => 5.0,
            (None, Some(e)) => posto(e),
            (None, None) => 0.0,
        })),
        Coluna::Arquivo => txt(&a.nome),
        Coluna::Formato => txt(&a.formato),
        Coluna::Tamanho => Some(Chave::Num(a.tamanho as f64)),
        Coluna::Sha512 => txt(&a.sha512),
        Coluna::Sha256 => txt(&a.sha256),
        Coluna::Anotacoes | Coluna::Duplicado => None,
        Coluna::Resumo(_) => {
            let t = texto(a, c);
            match numero(&t) {
                Some(n) => Some(Chave::Num(n)),
                None => txt(&t),
            }
        }
        Coluna::Erros => Some(Chave::Num(a.erros as f64)),
        Coluna::Avisos => Some(Chave::Num(a.avisos as f64)),
        Coluna::Grupo => txt(&a.grupo),
        Coluna::Referencia => a.origem.first().map(|o| Chave::Num(o.similaridade.total)),
        Coluna::Perfil(n) => a.perfis.iter().find(|r| &r.nome == n).map(|r| Chave::Num(posto(r.estado))),
    }
}

fn comparar(x: &Option<Chave>, y: &Option<Chave>, crescente: bool) -> Ordering {
    match (x, y) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => {
            let o = cmp_chave(a, b);
            if crescente {
                o
            } else {
                o.reverse()
            }
        }
    }
}

/// Categorias do filtro por estado, na ordem das caixas de seleção.
pub const CATEGORIAS: [&str; 6] = ["Falha", "Indício", "Observação", "Sem achado", "Erro", "Sem perfil"];

pub fn categoria(a: &Analise) -> usize {
    if a.erro.is_some() {
        return 4;
    }
    match a.pior_estado() {
        Some(Estado::Falha) => 0,
        Some(Estado::Aviso) => 1,
        Some(Estado::Info) => 2,
        Some(Estado::Passa) => 3,
        _ => 5,
    }
}

/// Entradas que determinam a ordem exibida; a ordem só é recalculada quando mudam.
#[derive(Clone, Debug, PartialEq)]
pub struct Params {
    pub filtro: String,
    pub categorias: [bool; 6],
    pub ordem: Option<(Coluna, bool)>,
    pub agrupar: bool,
    pub visiveis: Vec<Coluna>,
    /// Mostra só os itens com conteúdo idêntico ao de outro item do caso.
    pub so_duplicados: bool,
}

/// Para cada item que tem duplicados, os caminhos dos outros itens de mesmo conteúdo.
pub type Duplicados = HashMap<String, Vec<String>>;

/// Mapa caminho -> outros caminhos de mesmo conteúdo, a partir dos grupos de `Caso::duplicados`.
pub fn mapa_duplicados(grupos: &[GrupoDuplicado]) -> Duplicados {
    let mut m = Duplicados::new();
    for g in grupos {
        for c in &g.caminhos {
            m.insert(c.clone(), g.caminhos.iter().filter(|o| *o != c).cloned().collect());
        }
    }
    m
}

/// Texto da coluna "Duplicado": "duplicado de N" (N = outros itens de mesmo conteúdo).
pub fn texto_duplicado(dups: &Duplicados, caminho: &str) -> String {
    match dups.get(caminho) {
        Some(o) if !o.is_empty() => format!("duplicado de {}", o.len()),
        _ => String::new(),
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Ordem {
    /// Índices em `analises`, na ordem de exibição.
    pub linhas: Vec<usize>,
    /// Quantos arquivos do caso (não só os visíveis) há em cada grupo.
    pub tam_grupo: HashMap<String, usize>,
}

pub fn tamanhos_de_grupos(analises: &[Analise]) -> HashMap<String, usize> {
    let mut m = HashMap::new();
    for a in analises.iter().filter(|a| !a.grupo.is_empty()) {
        *m.entry(a.grupo.clone()).or_insert(0) += 1;
    }
    m
}

/// A linha casa com o filtro de texto? Considera as células das colunas
/// visíveis e, além delas, o SHA-512 e o SHA-256 completos e o caminho.
pub fn casa_filtro(a: &Analise, filtro_minusculo: &str, visiveis: &[Coluna]) -> bool {
    if filtro_minusculo.is_empty() {
        return true;
    }
    visiveis.iter().any(|c| texto(a, c).to_lowercase().contains(filtro_minusculo))
        || a.sha512.to_lowercase().contains(filtro_minusculo)
        || a.sha256.to_lowercase().contains(filtro_minusculo)
        || a.caminho.to_lowercase().contains(filtro_minusculo)
}

pub fn calcular(analises: &[Analise], p: &Params, dups: &Duplicados) -> Ordem {
    let f = p.filtro.trim().to_lowercase();
    let mut linhas: Vec<usize> = (0..analises.len())
        .filter(|&i| {
            p.categorias[categoria(&analises[i])]
                && (!p.so_duplicados || dups.contains_key(&analises[i].caminho))
                && casa_filtro(&analises[i], &f, &p.visiveis)
        })
        .collect();
    let chaves: Option<Vec<Option<Chave>>> = p.ordem.as_ref().map(|(c, _)| analises.iter().map(|a| chave(a, c)).collect());
    let crescente = p.ordem.as_ref().is_none_or(|o| o.1);
    linhas.sort_by(|&i, &j| {
        let mut o = Ordering::Equal;
        if p.agrupar {
            let (gi, gj) = (&analises[i].grupo, &analises[j].grupo);
            // Grupo vazio (formato não reconhecido) por último.
            o = match (gi.is_empty(), gj.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => gi.cmp(gj),
            };
        }
        if o == Ordering::Equal {
            if let Some(ch) = &chaves {
                o = comparar(&ch[i], &ch[j], crescente);
            }
        }
        o
    });
    Ordem { linhas, tam_grupo: tamanhos_de_grupos(analises) }
}

/// Matiz (0 a 1) estável para o grupo, usada na cor de fundo das linhas.
pub fn matiz_grupo(grupo: &str) -> f32 {
    let mut h: u32 = 2166136261;
    for b in grupo.bytes() {
        h = (h ^ b as u32).wrapping_mul(16777619);
    }
    (h % 360) as f32 / 360.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use vfsa_batch::assinatura::Assinatura;
    use vfsa_batch::{Proximidade, Similaridade};
    use vfsa_rules::Resultado;

    fn analise(nome: &str, grupo: &str) -> Analise {
        Analise {
            caminho: format!("C:\\prova\\{nome}"),
            nome: nome.into(),
            tamanho: 1000,
            sha256: "ab".repeat(32),
            sha512: "cd".repeat(64),
            md5: String::new(),
            formato: "ISO-BMFF".into(),
            mediainfo: String::new(),
            resumo: BTreeMap::new(),
            erros: 0,
            avisos: 0,
            infos: 0,
            perfis: Vec::new(),
            assinatura: Assinatura::default(),
            grupo: grupo.into(),
            origem: Vec::new(),
            erro: None,
            analisado_em: String::new(),
            chave: String::new(),
        }
    }

    fn perfil(nome: &str, estado: Estado) -> Resultado {
        Resultado { nome: nome.into(), descricao: String::new(), estado, resultado: String::new(), detalhe: String::new(), evidencias: vec![], filhos: vec![], alternativas: false }
    }

    /// Sem duplicados: a maioria dos testes não os usa.
    fn calcular(a: &[Analise], p: &Params) -> Ordem {
        super::calcular(a, p, &Duplicados::new())
    }

    fn params(ordem: Option<(Coluna, bool)>, agrupar: bool) -> Params {
        Params { filtro: String::new(), categorias: [true; 6], ordem, agrupar, visiveis: todas(&[]), so_duplicados: false }
    }

    fn nomes(a: &[Analise], o: &Ordem) -> Vec<String> {
        o.linhas.iter().map(|&i| a[i].nome.clone()).collect()
    }

    #[test]
    fn percentuais() {
        assert_eq!(pct(0.0, 0), "0%");
        assert_eq!(pct(0.874, 0), "87%");
        assert_eq!(pct(0.875, 1), "87,5%");
        assert_eq!(pct(1.0, 0), "100%");
        // Nunca 100% para algo menor que 1.
        assert_eq!(pct(0.9996, 0), "99%");
        assert_eq!(pct(0.9996, 1), "99,9%");
        assert_eq!(pct(f64::NAN, 0), "0%");
        assert_eq!(pct(1.7, 0), "100%");
    }

    #[test]
    fn nome_de_referencia() {
        assert_eq!(nome_arquivo_referencia("  Câmera A/B: x  "), "Câmera_A_B__x.json");
        assert_eq!(nome_arquivo_referencia("   "), "referencia.json");
        assert_eq!(nome_arquivo_referencia(".."), "referencia.json");
        assert_eq!(nome_arquivo_referencia("a-b_c.1"), "a-b_c.1.json");
        assert!(!nome_arquivo_referencia("..\\..\\x").contains(['\\', '/']));
    }

    #[test]
    fn texto_das_celulas() {
        let mut a = analise("v.mp4", "g1");
        assert_eq!(texto(&a, &Coluna::Estado), "–");
        assert_eq!(texto(&a, &Coluna::Sha256), "abababababab");
        assert_eq!(texto(&a, &Coluna::Sha512), "cdcdcdcdcdcd");
        a.sha512.clear();
        assert_eq!(texto(&a, &Coluna::Sha512), "–");
        assert!(casa_filtro(&analise("v.mp4", "g1"), "cdcdcdcdcdcdcdcd", &[Coluna::Arquivo]));
        a.perfis = vec![perfil("P1", Estado::Aviso), perfil("P2", Estado::NaoAplicavel)];
        assert_eq!(texto(&a, &Coluna::Estado), "Indício");
        assert_eq!(texto(&a, &Coluna::Perfil("P1".into())), "Indício  0/1/0");
        assert_eq!(texto(&a, &Coluna::Perfil("X".into())), "");
        a.origem = vec![Proximidade {
            referencia: "Câmera X".into(),
            exemplar: "e.mp4".into(),
            similaridade: Similaridade { total: 0.874, estrutura: 0.9, campos: None },
        }];
        assert_eq!(texto(&a, &Coluna::Referencia), "Câmera X (87%)");
        a.erro = Some("falhou".into());
        assert_eq!(texto(&a, &Coluna::Estado), "Erro");
        assert_eq!(texto(&a, &Coluna::Tamanho), "");
    }

    #[test]
    fn ordenacao_numerica_e_vazios_por_ultimo() {
        let idx = COLUNAS_RESUMO.iter().position(|c| c.0 == "Largura").unwrap();
        let col = Coluna::Resumo(idx);
        let mut a: Vec<Analise> = ["a", "b", "c", "d"].iter().map(|n| analise(n, "")).collect();
        for (x, v) in a.iter_mut().zip(["1920", "640", "", "1080"]) {
            if !v.is_empty() {
                x.resumo.insert("Largura".into(), v.into());
            }
        }
        // Textualmente "1080" < "1920" < "640"; numericamente 640 vem primeiro.
        let o = calcular(&a, &params(Some((col.clone(), true)), false));
        assert_eq!(nomes(&a, &o), ["b", "d", "a", "c"]);
        // Decrescente: o vazio continua por último.
        let o = calcular(&a, &params(Some((col, false)), false));
        assert_eq!(nomes(&a, &o), ["a", "d", "b", "c"]);
    }

    #[test]
    fn ordenacao_por_texto_ignora_caixa_e_e_estavel() {
        let mut a = vec![analise("b.mp4", ""), analise("A.mp4", ""), analise("a2.mp4", "")];
        a[0].tamanho = 5;
        a[1].tamanho = 5;
        a[2].tamanho = 5;
        let o = calcular(&a, &params(Some((Coluna::Arquivo, true)), false));
        assert_eq!(nomes(&a, &o), ["A.mp4", "a2.mp4", "b.mp4"]);
        // Empates preservam a ordem de inclusão.
        let o = calcular(&a, &params(Some((Coluna::Tamanho, true)), false));
        assert_eq!(nomes(&a, &o), ["b.mp4", "A.mp4", "a2.mp4"]);
        let o = calcular(&a, &params(None, false));
        assert_eq!(o.linhas, [0, 1, 2]);
    }

    #[test]
    fn ordenacao_por_estado_e_referencia() {
        let mut a = vec![analise("ok", ""), analise("falha", ""), analise("erro", "")];
        a[0].perfis = vec![perfil("P", Estado::Passa)];
        a[1].perfis = vec![perfil("P", Estado::Falha)];
        a[2].erro = Some("x".into());
        let o = calcular(&a, &params(Some((Coluna::Estado, false)), false));
        assert_eq!(nomes(&a, &o), ["erro", "falha", "ok"]);
        let o = calcular(&a, &params(Some((Coluna::Perfil("P".into()), true)), false));
        assert_eq!(nomes(&a, &o), ["ok", "falha", "erro"]);
    }

    #[test]
    fn agrupamento_ordena_por_grupo_e_deixa_vazios_no_fim() {
        let a = vec![analise("n1", ""), analise("b1", "bbbb"), analise("a1", "aaaa"), analise("b2", "bbbb"), analise("n2", "")];
        let o = calcular(&a, &params(None, true));
        assert_eq!(nomes(&a, &o), ["a1", "b1", "b2", "n1", "n2"]);
        assert_eq!(o.tam_grupo.get("bbbb"), Some(&2));
        assert_eq!(o.tam_grupo.get("aaaa"), Some(&1));
        assert!(!o.tam_grupo.contains_key(""));
        // Dentro do grupo vale a ordenação escolhida.
        let o = calcular(&a, &params(Some((Coluna::Arquivo, false)), true));
        assert_eq!(nomes(&a, &o), ["a1", "b2", "b1", "n2", "n1"]);
    }

    #[test]
    fn filtro_de_texto_e_de_estado() {
        let mut a = vec![analise("Video.MP4", "g1"), analise("outro.avi", "g2")];
        a[1].formato = "RIFF".into();
        a[1].perfis = vec![perfil("P", Estado::Falha)];
        let mut p = params(None, false);
        p.filtro = "mp4".into();
        assert_eq!(calcular(&a, &p).linhas, [0]);
        p.filtro = "riff".into();
        assert_eq!(calcular(&a, &p).linhas, [1]);
        // SHA-256 completo também casa.
        p.filtro = "ab".repeat(20);
        assert_eq!(calcular(&a, &p).linhas, [0, 1]);
        p.filtro.clear();
        p.categorias[0] = false; // sem Falha
        assert_eq!(calcular(&a, &p).linhas, [0]);
        p.categorias = [false; 6];
        assert!(calcular(&a, &p).linhas.is_empty());
    }

    #[test]
    fn filtro_so_considera_colunas_visiveis_e_extras() {
        let a = vec![analise("x.mp4", "g1")];
        let mut p = params(None, false);
        p.visiveis = vec![Coluna::Arquivo];
        p.filtro = "iso".into(); // formato oculto
        assert!(calcular(&a, &p).linhas.is_empty());
        p.filtro = "prova".into(); // caminho
        assert_eq!(calcular(&a, &p).linhas, [0]);
    }

    #[test]
    fn marcacao_e_filtro_de_duplicados() {
        let grupos = vec![
            GrupoDuplicado { sha256: "aa".into(), caminhos: vec!["/p/a".into(), "/p/b".into(), "/p/c".into()] },
            GrupoDuplicado { sha256: "bb".into(), caminhos: vec!["/p/d".into(), "/p/e".into()] },
        ];
        let m = mapa_duplicados(&grupos);
        assert_eq!(m.len(), 5);
        assert_eq!(m["/p/a"], ["/p/b", "/p/c"]);
        assert_eq!(texto_duplicado(&m, "/p/a"), "duplicado de 2");
        assert_eq!(texto_duplicado(&m, "/p/e"), "duplicado de 1");
        assert_eq!(texto_duplicado(&m, "/p/x"), "");
        // Filtro "só duplicados".
        let a = vec![analise("a", ""), analise("b", ""), analise("z", "")];
        let m = mapa_duplicados(&[GrupoDuplicado { sha256: "aa".into(), caminhos: vec![a[0].caminho.clone(), a[1].caminho.clone()] }]);
        let mut p = params(None, false);
        assert_eq!(super::calcular(&a, &p, &m).linhas, [0, 1, 2]);
        p.so_duplicados = true;
        assert_eq!(super::calcular(&a, &p, &m).linhas, [0, 1]);
        assert!(super::calcular(&a, &p, &Duplicados::new()).linhas.is_empty());
    }

    #[test]
    fn matiz_estavel() {
        assert_eq!(matiz_grupo("abc"), matiz_grupo("abc"));
        assert!((0.0..1.0).contains(&matiz_grupo("zzz")));
    }
}
