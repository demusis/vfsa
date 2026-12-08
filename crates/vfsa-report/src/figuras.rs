//! Figuras do relatório: gráfico de linhas em SVG gerado aqui mesmo (sem
//! JavaScript), legível também em impressão preto e branco — pontos
//! destacados usam losango maior, além da cor.

pub use vfsa_batch::Figura;

/// Escape para XML (DOCX e SVG): além dos caracteres especiais, descarta os
/// que o XML 1.0 não admite (controles C0 e U+FFFE/U+FFFF; substitutos
/// isolados não ocorrem em `str`).
pub(crate) fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            '\u{FFFE}' | '\u{FFFF}' => {}
            c => o.push(c),
        }
    }
    o
}

/// Formata com vírgula decimal e `dec` casas.
pub(crate) fn num_ptbr(v: f64, dec: usize) -> String {
    if !v.is_finite() {
        return "—".into();
    }
    let v = if v == 0.0 { 0.0 } else { v }; // evita "-0"
    if v.abs() >= 1e12 || (v != 0.0 && v.abs() < 1e-6) {
        return format!("{v:.3e}").replace('.', ",");
    }
    format!("{v:.dec$}").replace('.', ",")
}

/// Escolhe passo "redondo" e limites que cobrem [lo, hi], com 4 a 6 marcas.
fn escala(lo: f64, hi: f64) -> (f64, f64, f64, usize) {
    let (lo, hi) = if (hi - lo).abs() < f64::EPSILON * lo.abs().max(hi.abs()).max(1.0) * 8.0 {
        let m = lo.abs().max(1e-9) * 0.05;
        let m = if lo == 0.0 { 1.0 } else { m };
        (lo - m, hi + m)
    } else {
        (lo, hi)
    };
    let bruto = (hi - lo) / 4.0;
    let mag = 10f64.powf(bruto.log10().floor());
    let mut escolhido = (lo, hi, hi - lo);
    'fora: for k in -1..=3 {
        for m in [1.0, 2.0, 2.5, 5.0] {
            let passo = mag * 10f64.powi(k) * m;
            let (a, b) = ((lo / passo).floor() * passo, (hi / passo).ceil() * passo);
            let n = ((b - a) / passo).round() as usize;
            if (3..=5).contains(&n) || (n < 3 && passo >= bruto) {
                escolhido = (a, b, passo);
                break 'fora;
            }
        }
    }
    let (a, b, passo) = escolhido;
    let dec = if passo > 0.0 { (-passo.log10().floor()).clamp(0.0, 8.0) as usize } else { 0 };
    // 0,25 exige duas casas mesmo com passo na ordem de 0,1.
    let dec = if (passo * 10f64.powi(dec as i32)).fract().abs() > 1e-9 { dec + 1 } else { dec };
    (a, b, passo, dec)
}

fn marcas(a: f64, b: f64, passo: f64) -> Vec<f64> {
    let n = (((b - a) / passo).round() as usize).min(12);
    (0..=n).map(|i| a + passo * i as f64).collect()
}

const L: f64 = 640.0;
const A: f64 = 340.0;
const ML: f64 = 74.0;
const MR: f64 = 20.0;
const MT: f64 = 30.0;
const MB: f64 = 54.0;

/// SVG do gráfico. Pontos com coordenada não finita são ignorados (os índices
/// de `destacados` continuam referindo-se a `pontos` original).
pub fn svg(f: &Figura) -> String {
    let validos: Vec<(usize, f64, f64)> = f.pontos.iter().enumerate().filter(|(_, p)| p.0.is_finite() && p.1.is_finite()).map(|(i, p)| (i, p.0, p.1)).collect();
    let mut s = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {L} {A}\" width=\"100%\" role=\"img\" aria-label=\"{}\" font-family=\"Arial, sans-serif\" font-size=\"11\">",
        esc(&f.titulo)
    );
    s.push_str(&format!("<rect x=\"0\" y=\"0\" width=\"{L}\" height=\"{A}\" fill=\"#fff\"/>"));
    let (pw, ph) = (L - ML - MR, A - MT - MB);
    let (x0, y0) = (ML, MT);
    if validos.is_empty() {
        s.push_str(&format!("<rect x=\"{x0}\" y=\"{y0}\" width=\"{pw}\" height=\"{ph}\" fill=\"none\" stroke=\"#000\"/>"));
        s.push_str(&format!("<text x=\"{}\" y=\"{}\" text-anchor=\"middle\" font-size=\"13\">Sem pontos para exibir</text></svg>", x0 + pw / 2.0, y0 + ph / 2.0));
        return s;
    }
    let (xmin, xmax) = validos.iter().fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
    let (ymin, ymax) = validos.iter().fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.2), b.max(p.2)));
    let (xa, xb, xp, xd) = escala(xmin, xmax);
    let (ya, yb, yp, yd) = escala(ymin, ymax);
    let px = |x: f64| x0 + (x - xa) / (xb - xa) * pw;
    let py = |y: f64| y0 + ph - (y - ya) / (yb - ya) * ph;
    // Grade, marcas e valores.
    for v in marcas(ya, yb, yp) {
        let y = py(v);
        s.push_str(&format!("<line x1=\"{x0}\" y1=\"{y:.1}\" x2=\"{:.1}\" y2=\"{y:.1}\" stroke=\"#ccc\" stroke-width=\"0.6\"/>", x0 + pw));
        s.push_str(&format!("<line x1=\"{:.1}\" y1=\"{y:.1}\" x2=\"{x0}\" y2=\"{y:.1}\" stroke=\"#000\"/>", x0 - 4.0));
        s.push_str(&format!("<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">{}</text>", x0 - 7.0, y + 4.0, esc(&num_ptbr(v, yd))));
    }
    for v in marcas(xa, xb, xp) {
        let x = px(v);
        s.push_str(&format!("<line x1=\"{x:.1}\" y1=\"{y0}\" x2=\"{x:.1}\" y2=\"{:.1}\" stroke=\"#ccc\" stroke-width=\"0.6\"/>", y0 + ph));
        s.push_str(&format!("<line x1=\"{x:.1}\" y1=\"{:.1}\" x2=\"{x:.1}\" y2=\"{:.1}\" stroke=\"#000\"/>", y0 + ph, y0 + ph + 4.0));
        s.push_str(&format!("<text x=\"{x:.1}\" y=\"{:.1}\" text-anchor=\"middle\">{}</text>", y0 + ph + 17.0, esc(&num_ptbr(v, xd))));
    }
    s.push_str(&format!("<rect x=\"{x0}\" y=\"{y0}\" width=\"{pw}\" height=\"{ph}\" fill=\"none\" stroke=\"#000\"/>"));
    s.push_str(&format!("<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-size=\"12\">{}</text>", x0 + pw / 2.0, A - 12.0, esc(&f.rotulo_x)));
    s.push_str(&format!(
        "<text transform=\"translate(14 {:.1}) rotate(-90)\" text-anchor=\"middle\" font-size=\"12\">{}</text>",
        y0 + ph / 2.0,
        esc(&f.rotulo_y)
    ));
    // Série.
    if validos.len() > 1 {
        let pts: Vec<String> = validos.iter().map(|p| format!("{:.1},{:.1}", px(p.1), py(p.2))).collect();
        s.push_str(&format!("<polyline points=\"{}\" fill=\"none\" stroke=\"#1f5fa8\" stroke-width=\"1.3\" stroke-linejoin=\"round\"/>", pts.join(" ")));
    }
    let destaque = |i: usize| f.destacados.contains(&i);
    if validos.len() <= 400 {
        for p in validos.iter().filter(|p| !destaque(p.0)) {
            s.push_str(&format!("<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"2.2\" fill=\"#fff\" stroke=\"#1f5fa8\" stroke-width=\"1\"/>", px(p.1), py(p.2)));
        }
    }
    let losango = |cx: f64, cy: f64, r: f64| format!("<polygon points=\"{:.1},{:.1} {:.1},{:.1} {:.1},{:.1} {:.1},{:.1}\" fill=\"#d4380d\" stroke=\"#000\" stroke-width=\"1.3\"/>", cx, cy - r, cx + r, cy, cx, cy + r, cx - r, cy);
    let mut ha_destaque = false;
    for p in validos.iter().filter(|p| destaque(p.0)) {
        ha_destaque = true;
        s.push_str(&losango(px(p.1), py(p.2), 6.5));
    }
    // Legenda.
    s.push_str(&format!("<circle cx=\"{:.1}\" cy=\"14\" r=\"2.2\" fill=\"#fff\" stroke=\"#1f5fa8\"/><text x=\"{:.1}\" y=\"18\">Ponto</text>", x0 + 6.0, x0 + 14.0));
    if ha_destaque {
        s.push_str(&losango(x0 + 70.0, 14.0, 5.5));
        s.push_str(&format!("<text x=\"{:.1}\" y=\"18\">Ponto destacado</text>", x0 + 80.0));
    }
    s.push_str("</svg>");
    s
}

/// Figura rasterizada para o DOCX.
pub(crate) struct Raster {
    pub png: Vec<u8>,
    pub largura: u32,
    pub altura: u32,
    /// Nenhuma fonte do sistema foi encontrada: o PNG sai sem textos.
    pub sem_fontes: bool,
}

/// Largura em pixels do PNG (imprime nítido em ~16 cm).
const LARGURA_PNG: f32 = 1600.0;

/// Rasteriza o SVG de `svg()` para PNG (fundo branco, ~1600 px de largura).
/// Fontes: as do sistema, com Arial (ou Segoe UI) como sans-serif padrão.
pub(crate) fn rasterizar(svg: &str) -> Result<Raster, String> {
    use resvg::{tiny_skia, usvg};
    let mut db = usvg::fontdb::Database::new();
    db.load_system_fonts();
    let sem_fontes = db.is_empty();
    for f in ["Arial", "Segoe UI"] {
        if db.faces().any(|x| x.families.iter().any(|(n, _)| n == f)) {
            db.set_sans_serif_family(f);
            break;
        }
    }
    let resolvedor = usvg::FontdbResolver::new(move || db);
    let opcoes = usvg::Options { font_family: "Arial".into(), ..Default::default() };
    let resolvers = usvg::Resolvers { font: &resolvedor, ..Default::default() };
    let arvore = usvg::Tree::from_str(svg, &opcoes, &resolvers).map_err(|e| format!("SVG inválido: {e}"))?;
    let tam = arvore.size();
    if !(tam.width() > 0.0 && tam.height() > 0.0) {
        return Err("SVG sem dimensões".into());
    }
    let escala = LARGURA_PNG / tam.width();
    let (largura, altura) = (LARGURA_PNG as u32, ((tam.height() * escala).ceil() as u32).clamp(1, 8000));
    let mut pixmap = tiny_skia::Pixmap::new(largura, altura).ok_or("não foi possível alocar a imagem")?;
    pixmap.fill(tiny_skia::Color::WHITE);
    resvg::render(&arvore, tiny_skia::Transform::from_scale(escala, escala), &mut pixmap.as_mut());
    let png = pixmap.encode_png().map_err(|e| format!("codificação PNG: {e}"))?;
    Ok(Raster { png, largura, altura, sem_fontes })
}

/// Resumo textual da figura (para a versão em DOCX): pares rótulo/valor.
pub(crate) fn resumo(f: &Figura) -> Vec<(String, String)> {
    let validos: Vec<&(f64, f64)> = f.pontos.iter().filter(|p| p.0.is_finite() && p.1.is_finite()).collect();
    let mut r = vec![("Pontos".to_string(), format!("{} válido(s) de {}", validos.len(), f.pontos.len()))];
    if !validos.is_empty() {
        let (xmin, xmax) = validos.iter().fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
        let (ymin, ymax) = validos.iter().fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
        let g = |v: f64| num_ptbr(v, 6).trim_end_matches('0').trim_end_matches(',').to_string();
        r.push((if f.rotulo_x.is_empty() { "X".into() } else { format!("{} (mín.–máx.)", f.rotulo_x) }, format!("{} a {}", g(xmin), g(xmax))));
        r.push((if f.rotulo_y.is_empty() { "Y".into() } else { format!("{} (mín.–máx.)", f.rotulo_y) }, format!("{} a {}", g(ymin), g(ymax))));
    }
    let dest: Vec<String> = f
        .destacados
        .iter()
        .filter_map(|&i| f.pontos.get(i).filter(|p| p.0.is_finite() && p.1.is_finite()).map(|p| format!("#{}: ({}; {})", i + 1, num_ptbr(p.0, 4), num_ptbr(p.1, 4))))
        .collect();
    r.push(("Pontos destacados".into(), if dest.is_empty() { "nenhum".into() } else { dest.join("; ") }));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bem_formado(s: &str) {
        let mut r = quick_xml::Reader::from_str(s);
        loop {
            match r.read_event() {
                Ok(quick_xml::events::Event::Eof) => break,
                Ok(_) => {}
                Err(e) => panic!("XML malformado: {e}\n{s}"),
            }
        }
    }

    fn fig(pontos: Vec<(f64, f64)>, destacados: Vec<usize>) -> Figura {
        Figura { id: 1, sha256: "ab".into(), titulo: "T <1> & \"2\"".into(), nota: "n".into(), rotulo_x: "Tempo (s)".into(), rotulo_y: "Valor".into(), pontos, destacados }
    }

    #[test]
    fn serie_normal_com_destaque() {
        let f = fig((0..20).map(|i| (i as f64, (i as f64).sin() * 3.0 + 10.0)).collect(), vec![3, 7]);
        let s = svg(&f);
        bem_formado(&s);
        assert!(s.contains("<polyline") && s.contains("<polygon") && s.contains("Ponto destacado"));
        assert!(s.contains("Tempo (s)") && s.contains("&lt;1&gt; &amp;"));
        // Valores com vírgula decimal.
        assert!(s.contains(">12<"), "{s}");
        let d = svg(&fig(vec![(0.0, 0.0), (1.0, 0.5), (2.0, 1.0)], vec![]));
        assert!(d.contains(">0,25<") || d.contains(">0,2<") || d.contains(">0,5<"), "{d}");
        assert!(d.contains(">0,5<"), "{d}");
        let marcas_y = s.matches("text-anchor=\"end\"").count();
        assert!((3..=7).contains(&marcas_y), "{marcas_y}");
    }

    #[test]
    fn casos_limite() {
        for (pts, d) in [
            (vec![], vec![]),
            (vec![(1.0, 2.0)], vec![0]),
            (vec![(1.0, 5.0), (2.0, 5.0), (3.0, 5.0)], vec![]),
            (vec![(2.0, 5.0), (2.0, 5.0)], vec![1]),
            (vec![(0.0, 0.0), (0.0, 0.0)], vec![]),
            (vec![(f64::NAN, 1.0), (1.0, f64::INFINITY), (2.0, 3.0), (3.0, 4.0)], vec![0, 2, 99]),
            (vec![(f64::NAN, f64::NAN)], vec![0]),
            (vec![(1e15, 1e-9), (2e15, 5e-9)], vec![]),
            (vec![(-5.0, -1e6), (5.0, 1e6)], vec![1]),
        ] {
            let s = svg(&fig(pts.clone(), d));
            bem_formado(&s);
            assert!(!s.contains("NaN") && !s.contains("inf"), "{pts:?}\n{s}");
            let _ = resumo(&fig(pts, vec![]));
        }
        assert!(svg(&fig(vec![], vec![])).contains("Sem pontos"));
    }

    #[test]
    fn formatacao_ptbr() {
        assert_eq!(num_ptbr(1.5, 2), "1,50");
        assert_eq!(num_ptbr(-0.0, 1), "0,0");
        let (a, b, p, d) = escala(0.0, 1.0);
        assert!(a <= 0.0 && b >= 1.0 && p > 0.0);
        assert_eq!(num_ptbr(p, d).contains('.'), false);
    }
}
