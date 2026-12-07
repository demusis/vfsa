//! Lógica pura da aba "Comparar": texto de cada diferença, agrupamento por
//! tipo, contagens, filtro e linhas de CSV. Sem tipos do egui, para ser testada
//! isoladamente. A comparação em si vem de `vfsa_batch::comparar`.

use vfsa_batch::comparar::{Comparacao, Diferenca, Tipo};
use vfsa_batch::util::linha_csv;

use crate::document::format_offset;

/// Grupos de filtro da tabela (vários tipos de diferença de campo viram um só).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grupo {
    SoEmA,
    SoEmB,
    Posicao,
    Campo,
    Contagem,
}

impl Grupo {
    pub const TODOS: [Grupo; 5] = [Grupo::SoEmA, Grupo::SoEmB, Grupo::Posicao, Grupo::Campo, Grupo::Contagem];

    pub fn indice(self) -> usize {
        self as usize
    }

    pub fn rotulo(self) -> &'static str {
        match self {
            Grupo::SoEmA => "Só em A",
            Grupo::SoEmB => "Só em B",
            Grupo::Posicao => "Posição diferente",
            Grupo::Campo => "Campo diferente",
            Grupo::Contagem => "Contagem diferente",
        }
    }
}

pub fn grupo_de(t: Tipo) -> Grupo {
    match t {
        Tipo::SoEmA => Grupo::SoEmA,
        Tipo::SoEmB => Grupo::SoEmB,
        Tipo::PosicaoDiferente => Grupo::Posicao,
        Tipo::CampoDiferente | Tipo::CampoSoEmA | Tipo::CampoSoEmB => Grupo::Campo,
        Tipo::ContagemDiferente => Grupo::Contagem,
    }
}

/// Texto do tipo na coluna "Tipo" (distingue os três casos de campo).
pub fn texto_tipo(t: Tipo) -> &'static str {
    match t {
        Tipo::SoEmA => "Só em A",
        Tipo::SoEmB => "Só em B",
        Tipo::PosicaoDiferente => "Posição diferente",
        Tipo::CampoDiferente => "Campo diferente",
        Tipo::CampoSoEmA => "Campo só em A",
        Tipo::CampoSoEmB => "Campo só em B",
        Tipo::ContagemDiferente => "Contagem diferente",
    }
}

/// Quantas diferenças há em cada grupo (ordem de `Grupo::TODOS`).
pub fn contagens(difs: &[Diferenca]) -> [usize; 5] {
    let mut c = [0; 5];
    for d in difs {
        c[grupo_de(d.tipo).indice()] += 1;
    }
    c
}

/// Máscara de bits dos grupos marcados (chave de cache do filtro).
pub fn mascara(f: &[bool; 5]) -> u8 {
    f.iter().enumerate().fold(0, |m, (i, b)| if *b { m | (1 << i) } else { m })
}

/// Início do intervalo, formatado conforme a preferência; vazio se não existe.
pub fn offset_texto(i: Option<(u64, u64)>, hex: bool) -> String {
    i.map_or_else(String::new, |(o, _)| format_offset(o, hex))
}

/// Encurta para exibição: quebras de linha viram espaço e o excesso vira "…".
pub fn truncar(s: &str, max: usize) -> String {
    let mut out: String = s.chars().take(max).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if s.chars().nth(max).is_some() {
        out.push('…');
    }
    out
}

/// Índices (em `difs`) das diferenças dos grupos marcados que contêm `consulta`
/// (sem distinguir maiúsculas) no tipo, caminho, campo ou valores.
pub fn filtrar(difs: &[Diferenca], grupos: &[bool; 5], consulta: &str) -> Vec<u32> {
    let q = consulta.trim().to_lowercase();
    difs.iter()
        .enumerate()
        .filter(|(_, d)| grupos[grupo_de(d.tipo).indice()])
        .filter(|(_, d)| {
            q.is_empty()
                || [texto_tipo(d.tipo), d.caminho.as_str(), d.campo.as_str(), d.valor_a.as_str(), d.valor_b.as_str()]
                    .iter()
                    .any(|t| t.to_lowercase().contains(&q))
        })
        .map(|(i, _)| i as u32)
        .collect()
}

/// Linha de resumo: formatos e contagens, sem conclusão sobre a origem dos arquivos.
pub struct Resumo {
    pub formatos_diferem: bool,
    pub formatos: String,
    pub contagens: String,
    pub cortada: Option<String>,
}

pub fn resumo(c: &Comparacao) -> Resumo {
    let diferem = c.formato_a != c.formato_b;
    let formatos = if diferem {
        format!("Formatos diferentes: A = {}, B = {}", c.formato_a, c.formato_b)
    } else {
        format!("Formato: {} (A e B)", c.formato_a)
    };
    let k = c.diferencas.len();
    let contagens = format!(
        "{} nós pareados, {} com todos os campos iguais, {} {}",
        c.nos_pareados,
        c.nos_iguais,
        k,
        if k == 1 { "diferença" } else { "diferenças" }
    );
    let cortada = c.limitada.then(|| format!("lista cortada em {k}"));
    Resumo { formatos_diferem: diferem, formatos, contagens, cortada }
}

pub const CABECALHO_CSV: [&str; 9] =
    ["Tipo", "Caminho", "Campo", "Valor em A", "Valor em B", "Offset em A", "Tamanho em A", "Offset em B", "Tamanho em B"];

fn campos_csv(d: &Diferenca, hex: bool) -> Vec<String> {
    let tam = |i: Option<(u64, u64)>| i.map_or_else(String::new, |(_, t)| t.to_string());
    vec![
        texto_tipo(d.tipo).to_string(),
        d.caminho.clone(),
        d.campo.clone(),
        d.valor_a.clone(),
        d.valor_b.clone(),
        offset_texto(d.a, hex),
        tam(d.a),
        offset_texto(d.b, hex),
        tam(d.b),
    ]
}

/// CSV (UTF-8 com BOM, separador `;`, como a exportação do Lote) das linhas `indices`.
pub fn linhas_csv(difs: &[Diferenca], indices: &[u32], hex: bool) -> String {
    let mut out = String::from("\u{FEFF}");
    out.push_str(&linha_csv(&CABECALHO_CSV.iter().map(|s| s.to_string()).collect::<Vec<_>>()));
    for &i in indices {
        if let Some(d) = difs.get(i as usize) {
            out.push_str(&linha_csv(&campos_csv(d, hex)));
        }
    }
    out
}

/// Nome de arquivo sugerido para o CSV, a partir dos nomes dos dois arquivos.
pub fn nome_csv(a: &str, b: &str) -> String {
    fn limpo(s: &str) -> String {
        let base = s.rsplit_once('.').map_or(s, |(b, _)| b);
        let t: String = base.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' }).take(40).collect();
        if t.is_empty() { "arquivo".into() } else { t }
    }
    format!("comparacao_{}_{}.csv", limpo(a), limpo(b))
}

#[cfg(test)]
mod testes {
    use super::*;

    fn dif(tipo: Tipo, caminho: &str, campo: &str, va: &str, vb: &str, a: Option<(u64, u64)>, b: Option<(u64, u64)>) -> Diferenca {
        Diferenca { tipo, caminho: caminho.into(), campo: campo.into(), valor_a: va.into(), valor_b: vb.into(), a, b }
    }

    fn amostra() -> Vec<Diferenca> {
        vec![
            dif(Tipo::SoEmA, "/ftyp", "", "", "", Some((0, 32)), None),
            dif(Tipo::SoEmB, "/uuid", "", "", "", None, Some((40, 16))),
            dif(Tipo::PosicaoDiferente, "/moov", "", "", "", Some((32, 100)), Some((200, 100))),
            dif(Tipo::CampoDiferente, "/moov/mvhd", "timescale", "1000", "600", Some((48, 4)), Some((48, 4))),
            dif(Tipo::CampoSoEmA, "/moov/mvhd", "extra", "7", "", Some((60, 2)), None),
            dif(Tipo::CampoSoEmB, "/moov/mvhd", "novo", "", "-1", None, Some((62, 2))),
            dif(Tipo::ContagemDiferente, "/mdat", "", "3 frame", "5 frame", Some((132, 8)), Some((300, 8))),
        ]
    }

    #[test]
    fn agrupamento_e_contagens() {
        assert_eq!(grupo_de(Tipo::CampoSoEmA), Grupo::Campo);
        assert_eq!(grupo_de(Tipo::CampoSoEmB), Grupo::Campo);
        assert_eq!(grupo_de(Tipo::PosicaoDiferente), Grupo::Posicao);
        assert_eq!(contagens(&amostra()), [1, 1, 1, 3, 1]);
        assert_eq!(contagens(&[]), [0; 5]);
    }

    #[test]
    fn textos_de_tipo_e_offsets() {
        assert_eq!(texto_tipo(Tipo::CampoSoEmB), "Campo só em B");
        assert_eq!(offset_texto(Some((255, 4)), true), "0x000000FF");
        assert_eq!(offset_texto(Some((255, 4)), false), "255");
        assert_eq!(offset_texto(None, true), "");
    }

    #[test]
    fn truncamento() {
        assert_eq!(truncar("abc", 5), "abc");
        assert_eq!(truncar("abcdef", 3), "abc…");
        assert_eq!(truncar("a\nb", 5), "a b");
        assert_eq!(truncar("ááááá", 2), "áá…");
    }

    #[test]
    fn filtro_por_grupo_e_texto() {
        let d = amostra();
        let todos = [true; 5];
        assert_eq!(filtrar(&d, &todos, "").len(), 7);
        assert_eq!(filtrar(&d, &[true, false, false, false, false], ""), vec![0]);
        assert_eq!(filtrar(&d, &[false, false, false, true, false], ""), vec![3, 4, 5]);
        assert_eq!(filtrar(&d, &[false; 5], ""), Vec::<u32>::new());
        // Texto: caminho, campo e valores, sem distinguir maiúsculas.
        assert_eq!(filtrar(&d, &todos, "MVHD"), vec![3, 4, 5]);
        assert_eq!(filtrar(&d, &todos, "timescale"), vec![3]);
        assert_eq!(filtrar(&d, &todos, "600"), vec![3]);
        assert_eq!(filtrar(&d, &todos, "5 frame"), vec![6]);
        assert_eq!(filtrar(&d, &todos, "  só em b "), vec![1, 5]);
        // Texto e grupo se combinam.
        assert_eq!(filtrar(&d, &[true, false, false, false, false], "mvhd"), Vec::<u32>::new());
    }

    #[test]
    fn mascara_do_filtro() {
        assert_eq!(mascara(&[true; 5]), 0b11111);
        assert_eq!(mascara(&[false, true, false, false, true]), 0b10010);
    }

    #[test]
    fn resumo_do_cabecalho() {
        let mut c = Comparacao { formato_a: "mp4".into(), formato_b: "mp4".into(), diferencas: amostra(), nos_pareados: 10, nos_iguais: 6, limitada: false };
        let r = resumo(&c);
        assert!(!r.formatos_diferem);
        assert_eq!(r.contagens, "10 nós pareados, 6 com todos os campos iguais, 7 diferenças");
        assert!(r.cortada.is_none());
        c.formato_b = "mov".into();
        c.limitada = true;
        c.diferencas.truncate(1);
        let r = resumo(&c);
        assert!(r.formatos_diferem);
        assert!(r.formatos.contains("A = mp4") && r.formatos.contains("B = mov"));
        assert!(r.contagens.ends_with("1 diferença"));
        assert_eq!(r.cortada.as_deref(), Some("lista cortada em 1"));
    }

    #[test]
    fn csv_das_linhas_filtradas() {
        let d = amostra();
        let idx = filtrar(&d, &[false, false, false, true, false], "timescale");
        let csv = linhas_csv(&d, &idx, true);
        assert!(csv.starts_with('\u{FEFF}'));
        let linhas: Vec<&str> = csv.trim_start_matches('\u{FEFF}').split("\r\n").filter(|l| !l.is_empty()).collect();
        assert_eq!(linhas.len(), 2);
        assert_eq!(linhas[0], "Tipo;Caminho;Campo;Valor em A;Valor em B;Offset em A;Tamanho em A;Offset em B;Tamanho em B");
        assert_eq!(linhas[1], "Campo diferente;/moov/mvhd;timescale;1000;600;0x00000030;4;0x00000030;4");
        // Lado ausente fica vazio; separador e aspas são protegidos.
        let csv = linhas_csv(&d, &[0], false);
        assert!(csv.contains("Só em A;/ftyp;;;;0;32;;\r\n"));
        let e = vec![dif(Tipo::CampoDiferente, "/x", "n", "a;b", "c\"d", None, None)];
        assert!(linhas_csv(&e, &[0], true).contains("\"a;b\";\"c\"\"d\""));
        // Índice inválido é ignorado.
        assert_eq!(linhas_csv(&d, &[99], true).matches("\r\n").count(), 1);
    }

    #[test]
    fn nome_sugerido() {
        assert_eq!(nome_csv("a.mp4", "b v2.mov"), "comparacao_a_b_v2.csv");
        assert_eq!(nome_csv("", "x"), "comparacao_arquivo_x.csv");
    }
}
