//! Janela de ajuda: o guia de uso (`docs/ajuda.md`), embutido no programa.
//!
//! O guia é um texto só, lido também no repositório. Aqui ele é dividido em
//! tópicos pelos títulos de primeiro nível e desenhado com um subconjunto de
//! Markdown: títulos, parágrafos, listas, notas (`>`), blocos de código,
//! tabelas, **negrito** e `código`.

use eframe::egui::{self, text::LayoutJob, FontId, RichText, TextFormat, Ui};

const GUIA: &str = include_str!("../../../docs/ajuda.md");
pub const ICONE_PNG: &[u8] = include_bytes!("../../../assets/vfsa-256.png");

#[derive(Debug, PartialEq)]
enum Bloco {
    Subtitulo(String),
    Paragrafo(String),
    /// Itens de lista; `true` = numerada.
    Lista(bool, Vec<String>),
    Nota(String),
    Codigo(String),
    /// Linhas de células; a primeira é o cabeçalho.
    Tabela(Vec<Vec<String>>),
}

struct Topico {
    titulo: String,
    blocos: Vec<Bloco>,
    /// Texto em minúsculas, para a busca.
    texto: String,
}

/// Item de lista: `- texto` ou `1. texto`.
fn item_de_lista(l: &str) -> Option<(bool, &str)> {
    if let Some(t) = l.strip_prefix("- ") {
        return Some((false, t));
    }
    let (n, t) = l.split_once(". ")?;
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some((true, t))
}

fn topicos(guia: &str) -> Vec<Topico> {
    let mut out: Vec<Topico> = Vec::new();
    let mut paragrafo = String::new();
    let mut codigo: Option<String> = None;
    fn fechar(out: &mut [Topico], paragrafo: &mut String) {
        if !paragrafo.is_empty() {
            if let Some(t) = out.last_mut() {
                t.blocos.push(Bloco::Paragrafo(std::mem::take(paragrafo)));
            }
        }
    }
    for linha in guia.lines() {
        if let Some(c) = codigo.as_mut() {
            if linha.trim_start().starts_with("```") {
                let c = codigo.take().unwrap();
                if let Some(t) = out.last_mut() {
                    t.blocos.push(Bloco::Codigo(c.trim_end().to_string()));
                }
            } else {
                c.push_str(linha);
                c.push('\n');
            }
            continue;
        }
        let l = linha.trim();
        if let Some(t) = l.strip_prefix("# ") {
            fechar(&mut out, &mut paragrafo);
            out.push(Topico { titulo: t.to_string(), blocos: Vec::new(), texto: String::new() });
            continue;
        }
        if out.is_empty() {
            continue;
        }
        if l.is_empty() {
            fechar(&mut out, &mut paragrafo);
        } else if l.starts_with("```") {
            fechar(&mut out, &mut paragrafo);
            codigo = Some(String::new());
        } else if let Some(t) = l.strip_prefix("## ") {
            fechar(&mut out, &mut paragrafo);
            out.last_mut().unwrap().blocos.push(Bloco::Subtitulo(t.to_string()));
        } else if let Some(t) = l.strip_prefix("> ") {
            fechar(&mut out, &mut paragrafo);
            out.last_mut().unwrap().blocos.push(Bloco::Nota(t.to_string()));
        } else if l.starts_with('|') {
            fechar(&mut out, &mut paragrafo);
            let celulas: Vec<String> = l.trim_matches('|').split('|').map(|c| c.trim().to_string()).collect();
            // A linha `|---|---|` só separa o cabeçalho.
            if celulas.iter().all(|c| !c.is_empty() && c.chars().all(|x| x == '-' || x == ':')) {
                continue;
            }
            match out.last_mut().unwrap().blocos.last_mut() {
                Some(Bloco::Tabela(linhas)) => linhas.push(celulas),
                _ => out.last_mut().unwrap().blocos.push(Bloco::Tabela(vec![celulas])),
            }
        } else if let Some((numerada, t)) = item_de_lista(l).filter(|_| paragrafo.is_empty()) {
            let blocos = &mut out.last_mut().unwrap().blocos;
            match blocos.last_mut() {
                Some(Bloco::Lista(n, itens)) if *n == numerada => itens.push(t.to_string()),
                _ => blocos.push(Bloco::Lista(numerada, vec![t.to_string()])),
            }
        } else {
            if !paragrafo.is_empty() {
                paragrafo.push(' ');
            }
            paragrafo.push_str(l);
        }
    }
    fechar(&mut out, &mut paragrafo);
    for t in &mut out {
        let mut s = t.titulo.clone();
        for b in &t.blocos {
            s.push('\n');
            match b {
                Bloco::Subtitulo(x) | Bloco::Paragrafo(x) | Bloco::Nota(x) | Bloco::Codigo(x) => s.push_str(x),
                Bloco::Lista(_, itens) => s.push_str(&itens.join("\n")),
                Bloco::Tabela(linhas) => s.push_str(&linhas.iter().map(|l| l.join(" ")).collect::<Vec<_>>().join("\n")),
            }
        }
        t.texto = s.to_lowercase();
    }
    out
}

/// Trechos de um texto com `**negrito**`, `*itálico*` e `` `código` ``:
/// (texto, negrito, itálico, código).
fn trechos(s: &str) -> Vec<(&str, bool, bool, bool)> {
    let mut out = Vec::new();
    let (mut resto, mut negrito, mut italico) = (s, false, false);
    while !resto.is_empty() {
        let Some(i) = resto.find(['*', '`']) else {
            out.push((resto, negrito, italico, false));
            break;
        };
        out.push((&resto[..i], negrito, italico, false));
        let depois = &resto[i..];
        if depois.starts_with("**") {
            negrito = !negrito;
            resto = &depois[2..];
        } else if depois.starts_with('*') {
            italico = !italico;
            resto = &depois[1..];
        } else {
            match depois[1..].find('`') {
                Some(k) => {
                    out.push((&depois[1..1 + k], negrito, italico, true));
                    resto = &depois[k + 2..];
                }
                None => {
                    out.push((depois, negrito, italico, false));
                    resto = "";
                }
            }
        }
    }
    out.retain(|t| !t.0.is_empty());
    out
}

fn formatado(ui: &Ui, s: &str, tamanho: f32, largura: f32) -> LayoutJob {
    let v = ui.visuals();
    let mut job = LayoutJob::default();
    job.wrap.max_width = largura;
    for (texto, negrito, italico, codigo) in trechos(s) {
        let mut f = TextFormat { font_id: FontId::proportional(tamanho), color: v.text_color(), line_height: Some(tamanho * 1.45), ..Default::default() };
        if negrito {
            f.color = v.strong_text_color();
        }
        f.italics = italico;
        if codigo {
            f.font_id = FontId::monospace(tamanho - 1.0);
            f.background = v.extreme_bg_color;
            f.color = v.strong_text_color();
        }
        job.append(texto, 0.0, f);
    }
    job
}

const CORPO: f32 = 14.0;

/// Texto formatado que quebra a linha em `largura`, também dentro de linhas
/// horizontais e de grades, onde o rótulo comum não quebra.
fn texto(ui: &mut Ui, s: &str, largura: f32) {
    ui.allocate_ui_with_layout(egui::vec2(largura, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_max_width(largura);
        let job = formatado(ui, s, CORPO, largura);
        ui.add(egui::Label::new(job).wrap());
    });
}

fn desenhar(ui: &mut Ui, t: &Topico, logo: Option<&egui::TextureHandle>) {
    ui.horizontal(|ui| {
        if let Some(l) = logo {
            ui.add(egui::Image::new(l).fit_to_exact_size(egui::vec2(36.0, 36.0)));
        }
        ui.label(RichText::new(&t.titulo).size(24.0).strong());
    });
    ui.add_space(8.0);
    let acento = ui.visuals().selection.bg_fill;
    for b in &t.blocos {
        let largura = ui.available_width();
        match b {
            Bloco::Subtitulo(s) => {
                ui.add_space(12.0);
                ui.label(RichText::new(s).size(17.0).strong());
                ui.add_space(2.0);
            }
            Bloco::Paragrafo(s) => {
                texto(ui, s, largura);
                ui.add_space(6.0);
            }
            Bloco::Lista(numerada, itens) => {
                for (i, item) in itens.iter().enumerate() {
                    ui.horizontal_top(|ui| {
                        ui.add_space(8.0);
                        let marca = if *numerada { format!("{}.", i + 1) } else { "•".to_string() };
                        ui.add_sized([20.0, CORPO * 1.45], egui::Label::new(RichText::new(marca).size(CORPO).strong()));
                        texto(ui, item, (largura - 40.0).max(80.0));
                    });
                    ui.add_space(2.0);
                }
                ui.add_space(4.0);
            }
            Bloco::Nota(s) => {
                egui::Frame::new().fill(ui.visuals().faint_bg_color).stroke(egui::Stroke::new(1.0, acento)).corner_radius(4).inner_margin(10).show(ui, |ui| {
                    texto(ui, s, (largura - 22.0).max(80.0));
                });
                ui.add_space(8.0);
            }
            Bloco::Codigo(s) => {
                egui::Frame::new().fill(ui.visuals().extreme_bg_color).corner_radius(4).inner_margin(10).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(s).monospace().size(12.5)).selectable(true).wrap_mode(egui::TextWrapMode::Extend));
                });
                ui.add_space(8.0);
            }
            Bloco::Tabela(linhas) => {
                let colunas = linhas.iter().map(Vec::len).max().unwrap_or(1).max(1);
                // Colunas iniciais na medida do texto mais longo, até 40% da
                // largura; a última, de texto corrido, fica com o que sobra.
                let vao = 14.0;
                let mut larguras: Vec<f32> = (0..colunas - 1)
                    .map(|k| {
                        let maior = linhas.iter().filter_map(|l| l.get(k)).map(|c| c.chars().filter(|x| *x != '`' && *x != '*').count()).max().unwrap_or(0);
                        (maior as f32 * 7.8 + 10.0).min(largura * 0.40)
                    })
                    .collect();
                larguras.push((largura - larguras.iter().sum::<f32>() - vao * colunas as f32).max(140.0));
                for (i, linha) in linhas.iter().enumerate() {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = vao;
                        for (k, celula) in linha.iter().enumerate() {
                            let w = larguras[k.min(colunas - 1)];
                            ui.allocate_ui_with_layout(egui::vec2(w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                                ui.set_min_width(w);
                                ui.set_max_width(w);
                                if i == 0 {
                                    ui.label(RichText::new(celula).size(CORPO).strong());
                                } else {
                                    let job = formatado(ui, celula, CORPO, w);
                                    ui.add(egui::Label::new(job).wrap());
                                }
                            });
                        }
                    });
                    ui.add_space(2.0);
                    ui.separator();
                    ui.add_space(2.0);
                }
                ui.add_space(8.0);
            }
        }
    }
}

pub struct Ajuda {
    pub aberta: bool,
    topicos: Vec<Topico>,
    atual: usize,
    filtro: String,
    logo: Option<egui::TextureHandle>,
    /// Voltar a rolagem ao topo (ao trocar de tópico).
    ao_topo: bool,
}

impl Ajuda {
    pub fn nova() -> Self {
        Ajuda { aberta: false, topicos: topicos(GUIA), atual: 0, filtro: String::new(), logo: None, ao_topo: false }
    }

    /// Abre a janela no tópico cujo título começa por `titulo` (ou no primeiro).
    pub fn abrir(&mut self, titulo: &str) {
        self.atual = self.topicos.iter().position(|t| t.titulo.starts_with(titulo)).unwrap_or(0);
        self.filtro.clear();
        self.ao_topo = true;
        self.aberta = true;
    }

    pub fn janela(&mut self, ctx: &egui::Context) {
        if !self.aberta {
            return;
        }
        if self.logo.is_none() {
            if let Ok(i) = eframe::icon_data::from_png_bytes(ICONE_PNG) {
                let img = egui::ColorImage::from_rgba_unmultiplied([i.width as usize, i.height as usize], &i.rgba);
                self.logo = Some(ctx.load_texture("vfsa_logo", img, egui::TextureOptions::LINEAR));
            }
        }
        let mut aberta = true;
        // Cabe na janela principal, qualquer que seja o tamanho dela.
        let tela = ctx.content_rect().size();
        egui::Window::new(format!("Ajuda do VFSA {}", env!("CARGO_PKG_VERSION")))
            .id(egui::Id::unique("janela_ajuda"))
            .open(&mut aberta)
            .collapsible(false)
            .default_size([(tela.x - 60.0).clamp(560.0, 940.0), (tela.y - 110.0).clamp(320.0, 640.0)])
            .min_size([560.0, 320.0])
            .show(ctx, |ui| {
                let altura = ui.available_height();
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(egui::vec2(215.0, altura), egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.filtro).hint_text("procurar na ajuda").desired_width(f32::INFINITY));
                        ui.add_space(4.0);
                        let f = self.filtro.trim().to_lowercase();
                        let mut algum = false;
                        egui::ScrollArea::vertical().id_salt("ajuda_topicos").show(ui, |ui| {
                            for (i, t) in self.topicos.iter().enumerate() {
                                if !f.is_empty() && !t.texto.contains(&f) {
                                    continue;
                                }
                                algum = true;
                                if ui.selectable_label(i == self.atual, RichText::new(&t.titulo).size(13.5)).clicked() {
                                    self.atual = i;
                                    self.ao_topo = true;
                                }
                            }
                            if !algum {
                                ui.weak("Nenhum tópico contém esse texto.");
                            }
                        });
                    });
                    ui.separator();
                    let mut area = egui::ScrollArea::vertical().id_salt("ajuda_texto").auto_shrink([false, false]);
                    if std::mem::take(&mut self.ao_topo) {
                        area = area.vertical_scroll_offset(0.0);
                    }
                    ui.vertical(|ui| {
                        area.show(ui, |ui| {
                            ui.set_max_width((ui.available_width() - 12.0).min(760.0));
                            ui.add_space(4.0);
                            if let Some(t) = self.topicos.get(self.atual) {
                                desenhar(ui, t, self.logo.as_ref());
                            }
                            ui.add_space(16.0);
                        });
                    });
                });
            });
        self.aberta = aberta;
    }
}

impl Default for Ajuda {
    fn default() -> Self {
        Self::nova()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guia_embutido_tem_os_topicos_esperados() {
        let t = topicos(GUIA);
        let titulos: Vec<&str> = t.iter().map(|t| t.titulo.as_str()).collect();
        for esperado in ["Primeiros passos", "Perfis de verificação", "Atalhos de teclado", "Sobre o VFSA"] {
            assert!(titulos.contains(&esperado), "{titulos:?}");
        }
        // Nenhum tópico vazio, nenhuma tabela com linhas de larguras diferentes.
        for topico in &t {
            assert!(!topico.blocos.is_empty(), "{}", topico.titulo);
            for b in &topico.blocos {
                if let Bloco::Tabela(l) = b {
                    assert!(l.len() > 1 && l.iter().all(|x| x.len() == l[0].len()), "{}", topico.titulo);
                }
            }
        }
    }

    #[test]
    fn blocos_e_trechos() {
        let t = topicos("# A\n\num\ndois\n\n- x\n- y\n\n1. p\n2. q\n\n> nota\n\n```\ncod 1. x\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n## Sub\n");
        assert_eq!(
            t[0].blocos,
            vec![
                Bloco::Paragrafo("um dois".into()),
                Bloco::Lista(false, vec!["x".into(), "y".into()]),
                Bloco::Lista(true, vec!["p".into(), "q".into()]),
                Bloco::Nota("nota".into()),
                Bloco::Codigo("cod 1. x".into()),
                Bloco::Tabela(vec![vec!["a".into(), "b".into()], vec!["1".into(), "2".into()]]),
                Bloco::Subtitulo("Sub".into()),
            ]
        );
        assert_eq!(
            trechos("a **b `c`** *d* `e"),
            vec![("a ", false, false, false), ("b ", true, false, false), ("c", true, false, true), (" ", false, false, false), ("d", false, true, false), (" ", false, false, false), ("`e", false, false, false)]
        );
    }
}
