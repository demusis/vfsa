//! Quadros: sequência de quadros de vídeo H.264/H.265 (tipo I/P/B e tamanho)
//! numa faixa horizontal, com as divisórias de GOP, os GOPs que destoam do
//! padrão e a tabela desses desvios. A sequência e o resumo (`vfsa_core::gop`)
//! são calculados uma vez por documento, em segundo plano. Só as barras
//! visíveis são desenhadas; com mais quadros que pixels, cada coluna agrega
//! vários quadros e mostra o quadro-chave do grupo, se houver.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

use eframe::egui::{self, pos2, vec2, Align2, Color32, Rect, RichText, ScrollArea, Sense, Stroke, Ui};
use vfsa_core::gop::{self, Quadro, ResumoGop, TipoQuadro};
use vfsa_core::Node;

use super::{aviso_formato_desconhecido, cor_fraca, formato_desconhecido, mono, sem_documento, ALTURA_LINHA};
use crate::app::{active_doc, AppState};
use crate::document::{format_offset, Panel};

/// Pixels por quadro no zoom máximo.
const MAX_PPQ: f64 = 40.0;
const ALTURA_FAIXA: f32 = 110.0;
const ALTURA_VISAO: f32 = 10.0;

pub const AJUDA: &str = "GOP (grupo de quadros) vai de um quadro-chave (I/IDR) ao seguinte. GOP fora do padrão do fluxo é compatível com corte ou emenda sem recodificação integral, mas também ocorre com detecção de mudança de cena no codificador, gravadores de CFTV (eventos, troca de taxa) e transmissões: é indício a examinar, não conclusão.";

// ---------------------------------------------------------------------------
// Lógica pura (sem egui)
// ---------------------------------------------------------------------------

/// Quadros de um fluxo, em ordem de arquivo, com o que o desenho precisa.
pub struct Fluxo {
    pub resumo: ResumoGop,
    /// Índices em `Cache::quadros`.
    pub idx: Vec<usize>,
    pub tipos: Vec<TipoQuadro>,
    pub tamanhos: Vec<u64>,
    pub offsets: Vec<u64>,
    pub max_tamanho: u64,
    /// Posição (no fluxo) do quadro-chave de cada GOP.
    pub inicio_gop: Vec<usize>,
    pub desviante: Vec<bool>,
}

pub struct Cache {
    pub quadros: Vec<Quadro>,
    pub fluxos: Vec<Fluxo>,
}

pub fn montar(raiz: &[Node]) -> Cache {
    let quadros = gop::quadros(raiz);
    let fluxos = gop::resumir(&quadros)
        .into_iter()
        .map(|resumo| {
            let idx: Vec<usize> = (0..quadros.len()).filter(|&i| quadros[i].fluxo == resumo.fluxo).collect();
            let tipos = idx.iter().map(|&i| quadros[i].tipo).collect();
            let tamanhos: Vec<u64> = idx.iter().map(|&i| quadros[i].tamanho).collect();
            let offsets = idx.iter().map(|&i| quadros[i].offset).collect();
            let inicio_gop = resumo.gops.iter().map(|g| idx.partition_point(|&i| i < g.quadro)).collect();
            let mut desviante = vec![false; resumo.gops.len()];
            for d in &resumo.desvios {
                if let Some(x) = desviante.get_mut(d.gop) {
                    *x = true;
                }
            }
            let max_tamanho = tamanhos.iter().copied().max().unwrap_or(1).max(1);
            Fluxo { resumo, idx, tipos, tamanhos, offsets, max_tamanho, inicio_gop, desviante }
        })
        .collect();
    Cache { quadros, fluxos }
}

/// Uma coluna da faixa: um quadro ou um grupo de quadros consecutivos.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Barra {
    pub de: usize,
    pub ate: usize,
    /// Quadro-chave se houver um no grupo; senão o tipo mais frequente.
    pub tipo: TipoQuadro,
    /// Maior tamanho do grupo.
    pub tamanho: u64,
    /// Quadro mostrado ao pairar e selecionado ao clicar (o quadro-chave do grupo, ou o primeiro).
    pub repr: usize,
}

/// Agrupa os quadros de `faixa` em grupos de `k` alinhados a múltiplos de `k`
/// (o agrupamento não muda ao rolar). Com `k = 1`, uma barra por quadro.
pub fn agregar(tipos: &[TipoQuadro], tamanhos: &[u64], faixa: Range<usize>, k: usize) -> Vec<Barra> {
    let k = k.max(1);
    let fim = faixa.end.min(tipos.len()).min(tamanhos.len());
    if faixa.start >= fim {
        return Vec::new();
    }
    let mut out = Vec::with_capacity((fim.saturating_sub(faixa.start)) / k + 1);
    let mut de = faixa.start / k * k;
    while de < fim {
        let ate = (de + k).min(fim);
        let mut cont = [0usize; 3]; // P, B, desconhecido
        let (mut chave, mut tamanho) = (None::<(usize, TipoQuadro)>, 0);
        for i in de..ate {
            tamanho = tamanho.max(tamanhos[i]);
            match tipos[i] {
                TipoQuadro::Idr => {
                    if !matches!(chave, Some((_, TipoQuadro::Idr))) {
                        chave = Some((i, TipoQuadro::Idr));
                    }
                }
                TipoQuadro::I => {
                    chave.get_or_insert((i, TipoQuadro::I));
                }
                TipoQuadro::P => cont[0] += 1,
                TipoQuadro::B => cont[1] += 1,
                TipoQuadro::Desconhecido => cont[2] += 1,
            }
        }
        let (repr, tipo) = chave.unwrap_or_else(|| {
            let t = [TipoQuadro::P, TipoQuadro::B, TipoQuadro::Desconhecido];
            let m = (0..3).max_by_key(|&j| (cont[j], std::cmp::Reverse(j))).unwrap_or(0);
            (de, t[m])
        });
        out.push(Barra { de, ate, tipo, tamanho, repr });
        de = ate;
    }
    out
}

/// Janela visível: primeiro quadro (fracionário) à esquerda e pixels por quadro.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vista {
    pub inicio: f64,
    pub ppq: f64,
}

impl Vista {
    pub fn ajustada(n: usize, largura: f64) -> Vista {
        Vista { inicio: 0.0, ppq: ppq_minimo(n, largura) }
    }

    /// Limita o zoom (do arquivo inteiro a `MAX_PPQ`) e a rolagem.
    pub fn limitar(self, n: usize, largura: f64) -> Vista {
        let min = ppq_minimo(n, largura);
        let ppq = self.ppq.clamp(min, MAX_PPQ.max(min));
        let max_inicio = (n as f64 - largura / ppq).max(0.0);
        Vista { inicio: self.inicio.clamp(0.0, max_inicio), ppq }
    }

    /// Aproxima (`fator` > 1) ou afasta mantendo o quadro sob `x` no lugar.
    pub fn zoom(self, fator: f64, x: f64) -> Vista {
        let sob = self.inicio + x / self.ppq;
        let ppq = self.ppq * fator;
        Vista { inicio: sob - x / ppq, ppq }
    }

    pub fn centralizar(self, i: usize, largura: f64) -> Vista {
        Vista { inicio: i as f64 + 0.5 - largura / self.ppq / 2.0, ..self }
    }

    /// Quadros visíveis (para uma largura em pixels).
    pub fn faixa(self, n: usize, largura: f64) -> Range<usize> {
        let ini = self.inicio.max(0.0).floor() as usize;
        let fim = ((self.inicio + largura / self.ppq).ceil().max(0.0) as usize).min(n);
        ini.min(fim)..fim
    }

    /// Quadros por coluna de agrupamento.
    pub fn grupo(self) -> usize {
        if self.ppq >= 1.0 {
            1
        } else {
            (1.0 / self.ppq).ceil() as usize
        }
    }
}

fn ppq_minimo(n: usize, largura: f64) -> f64 {
    if n == 0 {
        1.0
    } else {
        (largura / n as f64).min(MAX_PPQ)
    }
}

/// Posição no fluxo do quadro cujo intervalo contém `pos`.
pub fn quadro_no_offset(f: &Fluxo, quadros: &[Quadro], pos: u64) -> Option<usize> {
    let p = f.offsets.partition_point(|&o| o <= pos);
    let i = p.checked_sub(1)?;
    let q = &quadros[f.idx[i]];
    (pos - q.offset < q.tamanho.max(1)).then_some(i)
}

/// GOP (índice em `resumo.gops`) que contém o quadro `i` do fluxo.
pub fn gop_do_quadro(f: &Fluxo, i: usize) -> Option<usize> {
    f.inicio_gop.partition_point(|&s| s <= i).checked_sub(1)
}

/// Desvio seguinte (ou anterior) a partir do quadro `atual` do fluxo.
pub fn proximo_desvio(f: &Fluxo, atual: Option<usize>, frente: bool) -> Option<usize> {
    let ini = |d: &gop::Desvio| f.inicio_gop[d.gop];
    let ds = &f.resumo.desvios;
    match (atual, frente) {
        (None, true) => (!ds.is_empty()).then_some(0),
        (None, false) => ds.len().checked_sub(1),
        (Some(a), true) => ds.iter().position(|d| ini(d) > a),
        (Some(a), false) => ds.iter().rposition(|d| ini(d) < a),
    }
}

pub fn rotulo_tipo(t: TipoQuadro) -> &'static str {
    match t {
        TipoQuadro::Idr => "IDR",
        TipoQuadro::I => "I",
        TipoQuadro::P => "P",
        TipoQuadro::B => "B",
        TipoQuadro::Desconhecido => "?",
    }
}

/// Sequência de quadros em CSV (`;`): fluxo, número no fluxo (base 1), GOP no
/// fluxo (base 1; vazio antes do primeiro quadro-chave), tipo, offset, tamanho e nó.
pub fn csv(c: &Cache) -> String {
    use vfsa_batch::util::linha_csv;
    let mut s = linha_csv(&["fluxo", "numero", "gop", "tipo", "offset", "tamanho", "no"].map(String::from));
    for f in &c.fluxos {
        let mut gop = 0usize;
        for (n, &i) in f.idx.iter().enumerate() {
            let q = &c.quadros[i];
            gop += q.tipo.chave() as usize;
            let g = if gop == 0 { String::new() } else { gop.to_string() };
            s.push_str(&linha_csv(&[q.fluxo.to_string(), (n + 1).to_string(), g, rotulo_tipo(q.tipo).into(), q.offset.to_string(), q.tamanho.to_string(), q.caminho.clone()]));
        }
    }
    s
}

// ---------------------------------------------------------------------------
// Estado e desenho
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct EstadoQuadros {
    docs: HashMap<u64, DocQuadros>,
    /// Documento cuja sequência o usuário pediu para exportar em CSV.
    pedido_csv: Option<u64>,
}

#[derive(Default)]
struct DocQuadros {
    cache: Option<Arc<Cache>>,
    job: Option<Receiver<Cache>>,
    fluxo: usize,
    vista: Option<Vista>,
}

fn cor_tipo(t: TipoQuadro) -> Color32 {
    match t {
        TipoQuadro::Idr | TipoQuadro::I => Color32::from_rgb(225, 65, 65),
        TipoQuadro::P => Color32::from_rgb(60, 130, 230),
        TipoQuadro::B => Color32::from_rgb(45, 170, 95),
        TipoQuadro::Desconhecido => Color32::from_rgb(150, 150, 150),
    }
}

const COR_DESVIO: Color32 = Color32::from_rgb(235, 165, 20);

fn legenda(ui: &mut Ui) {
    for (t, nome) in [(TipoQuadro::I, "I/IDR"), (TipoQuadro::P, "P"), (TipoQuadro::B, "B"), (TipoQuadro::Desconhecido, "desconhecido")] {
        let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
        ui.painter().rect_filled(r, 2.0, cor_tipo(t));
        ui.label(nome);
    }
    let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
    ui.painter().rect_filled(r, 2.0, COR_DESVIO);
    ui.label("GOP fora do padrão");
}

enum Acao {
    Selecionar(usize),
    Desvio(usize),
}

pub fn ui(ui: &mut Ui, st: &mut AppState) {
    let ids: Vec<u64> = st.entries.iter().map(|e| e.id()).collect();
    let AppState { entries, active, quadros, prefs, .. } = st;
    quadros.docs.retain(|k, _| ids.contains(k));
    let hex = prefs.hex;
    let Some(doc) = active_doc(entries, *active) else {
        sem_documento(ui);
        return;
    };
    let loaded = doc.loaded.clone();
    if formato_desconhecido(&loaded) {
        aviso_formato_desconhecido(ui);
        return;
    }
    let ctx = ui.ctx().clone();
    let d = quadros.docs.entry(doc.id).or_default();
    if d.cache.is_none() && d.job.is_none() {
        let (tx, rx) = channel();
        let (l, c) = (loaded.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(montar(&l.parsed.root));
            c.request_repaint();
        });
        d.job = Some(rx);
    }
    if let Some(rx) = &d.job {
        match rx.try_recv() {
            Ok(c) => {
                d.cache = Some(Arc::new(c));
                d.job = None;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                d.cache = Some(Arc::new(Cache { quadros: Vec::new(), fluxos: Vec::new() }));
                d.job = None;
            }
        }
    }
    let Some(cache) = d.cache.clone() else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.weak("Montando a sequência de quadros…");
        });
        return;
    };
    if cache.fluxos.is_empty() {
        ui.add_space(12.0);
        ui.vertical_centered(|ui| {
            ui.weak("Nenhum quadro de vídeo H.264/H.265 detalhado neste arquivo.\nA aba mostra os tipos de quadro (I/P/B) e a estrutura de GOP de MP4/MOV, Matroska, MPEG-TS/PS, DAV e fluxos elementares\ncom vídeo H.264/H.265 cujas unidades NAL o analisador detalhou.");
        });
        return;
    }

    // --- controles ---
    d.fluxo = d.fluxo.min(cache.fluxos.len() - 1);
    let mut exportar = false;
    let mut ajustar = false;
    let mut zoom_botao: Option<f64> = None;
    ui.horizontal_wrapped(|ui| {
        if cache.fluxos.len() > 1 {
            ui.label("Fluxo:");
            let antes = d.fluxo;
            egui::ComboBox::from_id_salt(("qd_fluxo", doc.id)).selected_text(format!("{}", cache.fluxos[d.fluxo].resumo.fluxo)).show_ui(ui, |ui| {
                for (k, f) in cache.fluxos.iter().enumerate() {
                    ui.selectable_value(&mut d.fluxo, k, format!("{}  ({} quadros)", f.resumo.fluxo, f.resumo.quadros));
                }
            });
            if d.fluxo != antes {
                d.vista = None;
            }
            ui.separator();
        }
        legenda(ui);
        ui.separator();
        ajustar = ui.button("Ajustar").on_hover_text("Mostrar o fluxo inteiro").clicked();
        if ui.button("−").on_hover_text("Afastar (ou roda do mouse)").clicked() {
            zoom_botao = Some(0.5);
        }
        if ui.button("+").on_hover_text("Aproximar (ou roda do mouse)").clicked() {
            zoom_botao = Some(2.0);
        }
        exportar = ui.button("Exportar CSV…").on_hover_text("Sequência completa de quadros (tipo, offset, tamanho, GOP)").clicked();
    });
    let f = &cache.fluxos[d.fluxo];
    let n = f.tipos.len();

    // --- faixa ---
    let largura_total = ui.available_width().max(50.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(largura_total, ALTURA_FAIXA), Sense::click_and_drag());
    let larg = rect.width() as f64;
    let mut v = match d.vista {
        Some(v) if !ajustar => v,
        _ => Vista::ajustada(n, larg),
    };
    if let Some(z) = zoom_botao {
        v = v.zoom(z, larg / 2.0);
    }
    if resp.hovered() {
        let (dy, dx) = ui.input(|i| (i.smooth_scroll_delta.y, i.smooth_scroll_delta.x));
        let px = resp.hover_pos().map_or(larg / 2.0, |p| (p.x - rect.left()) as f64);
        if dy != 0.0 && !ui.input(|i| i.modifiers.shift) {
            v = v.zoom((dy as f64 / 200.0).exp(), px);
        } else if dy != 0.0 || dx != 0.0 {
            v.inicio -= (dx + dy) as f64 / v.ppq;
        }
    }
    if resp.dragged() {
        v.inicio -= resp.drag_delta().x as f64 / v.ppq;
    }
    // Seleção vinda de outro painel.
    let sel_pos = doc.selection.range.as_ref().and_then(|r| quadro_no_offset(f, &cache.quadros, r.start));
    if doc.take_reveal(Panel::Quadros) {
        if let Some(i) = sel_pos {
            let vis = v.limitar(n, larg).faixa(n, larg);
            if !vis.contains(&i) {
                v = v.centralizar(i, larg);
            }
        }
    }
    v = v.limitar(n, larg);

    let pintor = ui.painter_at(rect);
    pintor.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    let faixa = v.faixa(n, larg);
    let k = v.grupo();
    let x_de = |i: f64| rect.left() + ((i - v.inicio) * v.ppq) as f32;
    let base = rect.bottom() - 2.0;
    let altura_util = rect.height() - 12.0;

    // GOPs destoantes ao fundo.
    let g0 = gop_do_quadro(f, faixa.start).unwrap_or(0);
    for g in g0..f.inicio_gop.len() {
        let ini = f.inicio_gop[g];
        if ini >= faixa.end {
            break;
        }
        if !f.desviante[g] {
            continue;
        }
        let fim = f.inicio_gop.get(g + 1).copied().unwrap_or(n);
        let (xa, xb) = (x_de(ini as f64).max(rect.left()), x_de(fim as f64).min(rect.right()));
        let r = Rect::from_min_max(pos2(xa, rect.top()), pos2(xb.max(xa + 1.0), rect.bottom()));
        pintor.rect_filled(r, 0.0, COR_DESVIO.gamma_multiply(0.22));
        pintor.rect_filled(Rect::from_min_max(r.min, pos2(r.right(), r.top() + 4.0)), 0.0, COR_DESVIO);
    }
    // Barras.
    let barras = agregar(&f.tipos, &f.tamanhos, faixa.clone(), k);
    let vao = if v.ppq >= 3.0 { 1.0 } else { 0.0 };
    for b in &barras {
        let xa = x_de(b.de as f64);
        let xb = x_de(b.ate as f64);
        let h = ((b.tamanho as f64 / f.max_tamanho as f64) as f32 * altura_util).max(2.0);
        let r = Rect::from_min_max(pos2(xa, base - h), pos2((xb - vao).max(xa + 1.0), base));
        pintor.rect_filled(r, 0.0, cor_tipo(b.tipo));
    }
    // Divisórias de GOP (só quando há espaço para elas).
    let divs = f.inicio_gop.partition_point(|&s| s < faixa.start)..f.inicio_gop.partition_point(|&s| s < faixa.end);
    if divs.len() as f64 <= larg / 4.0 {
        let cor = cor_fraca(ui).gamma_multiply(0.6);
        for g in divs {
            let x = x_de(f.inicio_gop[g] as f64) - vao / 2.0;
            pintor.vline(x, rect.top() + 4.0..=rect.bottom(), Stroke::new(1.0, cor));
        }
    }
    // Seleção.
    let cor_sel = ui.visuals().selection.stroke.color;
    if let Some(i) = sel_pos.filter(|i| faixa.contains(i)) {
        let (xa, xb) = (x_de(i as f64), x_de(i as f64 + 1.0).max(x_de(i as f64) + 1.0));
        pintor.rect_stroke(Rect::from_min_max(pos2(xa - 1.0, rect.top() + 1.0), pos2(xb + 1.0, rect.bottom() - 1.0)), 0.0, Stroke::new(2.0, cor_sel), egui::StrokeKind::Middle);
    }
    // Pairar e clicar.
    let mut acao: Option<Acao> = None;
    let sob = resp.hover_pos().filter(|p| rect.contains(*p)).and_then(|p| {
        let i = (v.inicio + (p.x - rect.left()) as f64 / v.ppq).floor();
        (i >= 0.0 && (i as usize) < n).then_some(i as usize)
    });
    if let Some(i) = sob {
        let b = barras.iter().find(|b| (b.de..b.ate).contains(&i)).copied();
        let alvo = b.map_or(i, |b| b.repr);
        if let Some(b) = b {
            let r = Rect::from_min_max(pos2(x_de(b.de as f64), rect.top()), pos2(x_de(b.ate as f64).max(x_de(b.de as f64) + 1.0), rect.bottom()));
            pintor.rect_stroke(r, 0.0, Stroke::new(1.0, ui.visuals().strong_text_color()), egui::StrokeKind::Middle);
        }
        let q = &cache.quadros[f.idx[alvo]];
        let gop = gop_do_quadro(f, alvo);
        let resp = resp.clone().on_hover_ui_at_pointer(|ui| {
            ui.label(RichText::new(format!("Quadro {} de {n}", alvo + 1)).strong());
            ui.label(format!("Tipo: {}", rotulo_tipo(q.tipo)));
            ui.label(format!("Offset: {}", format_offset(q.offset, hex)));
            ui.label(format!("Tamanho: {} bytes", q.tamanho));
            if let Some(g) = gop {
                ui.label(format!("GOP {}{}", g + 1, if f.desviante[g] { " (fora do padrão)" } else { "" }));
            }
            if let Some(b) = b.filter(|b| b.ate - b.de > 1) {
                ui.weak(format!("Coluna com {} quadros ({}–{}); mostrado o quadro-chave do grupo, se houver.", b.ate - b.de, b.de + 1, b.ate));
            }
            ui.weak(&q.caminho);
        });
        if resp.clicked() {
            acao = Some(Acao::Selecionar(alvo));
        }
    }
    // Visão geral: posição da janela no fluxo; clicar ou arrastar leva até lá.
    let (rv, rv_resp) = ui.allocate_exact_size(vec2(largura_total, ALTURA_VISAO), Sense::click_and_drag());
    let pv = ui.painter_at(rv);
    pv.rect_filled(rv, 2.0, ui.visuals().faint_bg_color);
    if n > 0 {
        let fx = |i: f64| rv.left() + (i / n as f64) as f32 * rv.width();
        let (a, b) = (fx(v.inicio), fx(v.inicio + larg / v.ppq));
        pv.rect_filled(Rect::from_min_max(pos2(a, rv.top()), pos2(b.max(a + 2.0), rv.bottom())), 2.0, ui.visuals().widgets.inactive.bg_fill.gamma_multiply(1.6));
        for dv in &f.resumo.desvios {
            let x = fx(f.inicio_gop[dv.gop] as f64);
            pv.vline(x, rv.y_range(), Stroke::new(1.0, COR_DESVIO));
        }
        if let Some(i) = sel_pos {
            pv.vline(fx(i as f64), rv.y_range(), Stroke::new(2.0, cor_sel));
        }
        if let Some(p) = rv_resp.interact_pointer_pos().filter(|_| rv_resp.clicked() || rv_resp.dragged()) {
            let i = ((p.x - rv.left()) / rv.width()) as f64 * n as f64;
            v = Vista { inicio: i - larg / v.ppq / 2.0, ..v }.limitar(n, larg);
        }
    }
    rv_resp.on_hover_text("Posição da janela no fluxo; marcas em laranja: GOPs fora do padrão. Clique para ir até lá.");
    d.vista = Some(v);

    // --- resumo ---
    let r = &f.resumo;
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("{} quadros · {} GOPs", r.quadros, r.gops.len()));
        ui.label("·");
        match &r.padrao {
            Some(p) => ui.label(format!("Padrão predominante: {} ({} de {} GOPs completos)", p.descricao, p.ocorrencias, r.gops.len().saturating_sub(1))),
            None => ui.label("Sem padrão predominante (menos de dois GOPs completos, ou nenhum formato com mais da metade)"),
        };
        if r.sem_chave_inicial > 0 {
            ui.label("·");
            ui.label(format!("{} quadro(s) antes do primeiro quadro-chave", r.sem_chave_inicial))
                .on_hover_text("Gravação iniciada no meio de um GOP, ou trecho inicial removido.");
        }
        if r.ultimo_curto {
            ui.label("·");
            ui.label("último GOP curto").on_hover_text("O último GOP é mais curto que o padrão, como é natural no fim de uma gravação.");
        }
    });

    // --- desvios ---
    let desvios = &r.desvios;
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("GOPs fora do padrão: {}", desvios.len())).strong());
        let atual = sel_pos;
        if ui.add_enabled(!desvios.is_empty(), egui::Button::new("Anterior")).clicked() {
            if let Some(k) = proximo_desvio(f, atual, false) {
                acao = Some(Acao::Desvio(k));
            }
        }
        if ui.add_enabled(!desvios.is_empty(), egui::Button::new("Próximo")).clicked() {
            if let Some(k) = proximo_desvio(f, atual, true) {
                acao = Some(Acao::Desvio(k));
            }
        }
    });
    let altura_ajuda = 48.0;
    if !desvios.is_empty() {
        let gop_sel = sel_pos.and_then(|i| gop_do_quadro(f, i));
        let cw = super::largura_char(ui);
        let cols = [12.0 * cw, 7.0 * cw, 9.0 * cw, 26.0 * cw];
        let fraco = cor_fraca(ui);
        let (cab, _) = ui.allocate_exact_size(vec2(ui.available_width(), ALTURA_LINHA), Sense::hover());
        let p = ui.painter_at(cab);
        let mut x = cab.left() + 4.0;
        for (t, w) in ["Offset", "GOP", "Quadros", "Tipos", "Motivo"].iter().zip(cols.iter().chain([&0.0])) {
            p.text(pos2(x, cab.center().y), Align2::LEFT_CENTER, *t, egui::FontId::proportional(12.0), fraco);
            x += w;
        }
        let max_h = (ui.available_height() - altura_ajuda).max(ALTURA_LINHA * 3.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        ScrollArea::vertical().id_salt(("qd_desvios", doc.id)).max_height(max_h).auto_shrink([false, true]).show_rows(ui, ALTURA_LINHA, desvios.len(), |ui, linhas| {
            for k in linhas {
                let dv = &desvios[k];
                let g = &r.gops[dv.gop];
                let (rr, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ALTURA_LINHA), Sense::click());
                let p = ui.painter_at(rr);
                if gop_sel == Some(dv.gop) {
                    p.rect_filled(rr, 0.0, super::cor_selecao(ui));
                } else if resp.hovered() {
                    p.rect_filled(rr, 0.0, ui.visuals().widgets.hovered.weak_bg_fill);
                }
                let cadeia = if g.cadeia.chars().count() > 24 { format!("{}…", g.cadeia.chars().take(23).collect::<String>()) } else { g.cadeia.clone() };
                let textos = [format_offset(dv.offset, hex), (dv.gop + 1).to_string(), g.comprimento.to_string(), cadeia, dv.motivo.clone()];
                let mut x = rr.left() + 4.0;
                for (t, w) in textos.into_iter().zip(cols.iter().chain([&0.0])) {
                    p.text(pos2(x, rr.center().y), Align2::LEFT_CENTER, t, mono(), ui.visuals().text_color());
                    x += w;
                }
                let resp = resp.on_hover_text(&dv.motivo);
                if resp.clicked() {
                    acao = Some(Acao::Desvio(k));
                }
            }
        });
        ui.spacing_mut().item_spacing.y = 3.0;
    }
    ui.add_space(4.0);
    ui.add(egui::Label::new(RichText::new(AJUDA).weak().small()).wrap());

    // --- ações ---
    match acao {
        Some(Acao::Selecionar(i)) => doc.select_node(cache.quadros[f.idx[i]].no, Panel::Quadros),
        Some(Acao::Desvio(k)) => {
            let i = f.inicio_gop[desvios[k].gop];
            doc.select_node(cache.quadros[f.idx[i]].no, Panel::Quadros);
            d.vista = Some(v.centralizar(i, larg).limitar(n, larg));
        }
        None => {}
    }
    if exportar {
        quadros.pedido_csv = Some(doc.id);
    }
}

/// Exporta o CSV pedido pela aba (o diálogo de arquivo roda fora do dock).
pub fn atender(st: &mut AppState) {
    let Some(id) = st.quadros.pedido_csv.take() else { return };
    let Some(cache) = st.quadros.docs.get(&id).and_then(|d| d.cache.clone()) else { return };
    let Some(evidencia) = active_doc(&mut st.entries, Some(id)).map(|d| d.loaded.evidence.path.clone()) else { return };
    let nome = format!("{}_quadros.csv", evidencia.file_stem().map_or_else(|| "evidencia".into(), |s| s.to_string_lossy().into_owned()));
    let Some(destino) = crate::extrair_ui::escolher_destino(st, &evidencia, "Exportar sequência de quadros", &nome, ("CSV (.csv)", &["csv"])) else { return };
    let texto = csv(&cache);
    if let Err(e) = vfsa_batch::saida::gravar_bytes(&destino, texto.as_bytes(), true) {
        st.erro("Erro ao exportar CSV", e);
        return;
    }
    let sha = vfsa_batch::util::sha256_hex(texto.as_bytes());
    let mut msg = format!("{} quadros gravados em\n{}\nSHA-256: {sha}", cache.quadros.len(), destino.display());
    if let Some(c) = &st.lote.caso {
        let r = c.caso.registrar(
            "quadros_exportados",
            serde_json::json!({ "evidencia": evidencia.display().to_string(), "destino": destino.display().to_string(), "sha256": sha, "quadros": cache.quadros.len() }),
        );
        msg.push_str(&match r {
            Ok(()) => "\n\nExportação registrada na auditoria do caso.".to_string(),
            Err(e) => format!("\n\nO registro na auditoria do caso falhou: {e}"),
        });
    }
    st.dialogos.push(crate::app::Dialogo::Mensagem { titulo: "Sequência de quadros exportada".into(), msg });
}

#[cfg(test)]
mod testes {
    use super::*;

    fn tipos(s: &str) -> Vec<TipoQuadro> {
        s.chars()
            .map(|c| match c {
                'K' => TipoQuadro::Idr,
                'I' => TipoQuadro::I,
                'P' => TipoQuadro::P,
                'B' => TipoQuadro::B,
                _ => TipoQuadro::Desconhecido,
            })
            .collect()
    }

    #[test]
    fn agregacao_preserva_quadros_chave() {
        // 1 000 000 quadros, um quadro-chave a cada 250, em 1 200 pixels.
        let n = 1_000_000;
        let t: Vec<TipoQuadro> = (0..n).map(|i| if i % 250 == 7 { TipoQuadro::Idr } else if i % 3 == 0 { TipoQuadro::B } else { TipoQuadro::P }).collect();
        let tam: Vec<u64> = (0..n as u64).map(|i| i % 1000).collect();
        let v = Vista::ajustada(n, 1200.0);
        let k = v.grupo();
        let b = agregar(&t, &tam, v.faixa(n, 1200.0), k);
        assert!(b.len() <= 1201, "{}", b.len());
        assert_eq!(b.first().unwrap().de, 0);
        assert_eq!(b.last().unwrap().ate, n);
        // Grupos contíguos e todo grupo com quadro-chave mostra o quadro-chave.
        for w in b.windows(2) {
            assert_eq!(w[0].ate, w[1].de);
        }
        for g in &b {
            let tem = (g.de..g.ate).any(|i| t[i].chave());
            assert_eq!(g.tipo.chave(), tem, "{g:?}");
            if tem {
                assert!(t[g.repr].chave() && (g.de..g.ate).contains(&g.repr));
            }
            assert_eq!(g.tamanho, (g.de..g.ate).map(|i| tam[i]).max().unwrap());
        }
        // Mais quadros-chave que colunas: todas as colunas completas mostram um.
        assert!(b[..b.len() - 1].iter().all(|g| g.tipo.chave()));
        // Quadros-chave esparsos (1 a cada 50 000) continuam visíveis.
        let t: Vec<TipoQuadro> = (0..n).map(|i| if i % 50_000 == 123 { TipoQuadro::I } else { TipoQuadro::P }).collect();
        let b = agregar(&t, &tam, 0..n, k);
        assert_eq!(b.iter().filter(|g| g.tipo == TipoQuadro::I).count(), n / 50_000);
    }

    #[test]
    fn agregacao_um_por_quadro_e_tipo_predominante() {
        let t = tipos("KPPBBIPB?");
        let tam = vec![9, 1, 2, 3, 4, 5, 6, 7, 8];
        let b = agregar(&t, &tam, 2..7, 1);
        assert_eq!(b.iter().map(|x| (x.de, x.tipo)).collect::<Vec<_>>(), [(2, TipoQuadro::P), (3, TipoQuadro::B), (4, TipoQuadro::B), (5, TipoQuadro::I), (6, TipoQuadro::P)]);
        // Grupos de 4 alinhados: [0,4) [4,8) [8,9); IDR prevalece sobre I.
        let b = agregar(&tipos("PIKPBBBPB"), &tam, 1..9, 4);
        assert_eq!(b.iter().map(|x| (x.de, x.ate, x.tipo, x.repr)).collect::<Vec<_>>(), [(0, 4, TipoQuadro::Idr, 2), (4, 8, TipoQuadro::B, 4), (8, 9, TipoQuadro::B, 8)]);
        assert!(agregar(&t, &tam, 5..5, 3).is_empty());
        assert!(agregar(&[], &[], 0..10, 1).is_empty());
    }

    #[test]
    fn vista_limita_zoom_e_rolagem() {
        let v = Vista::ajustada(1000, 500.0);
        assert_eq!(v.ppq, 0.5);
        assert_eq!(v.grupo(), 2);
        assert_eq!(v.faixa(1000, 500.0), 0..1000);
        // Aproximar mantém o quadro sob o ponteiro.
        let z = v.zoom(4.0, 250.0);
        assert!((z.inicio + 250.0 / z.ppq - 500.0).abs() < 1e-9);
        assert_eq!(z.grupo(), 1);
        // Limites: nunca além do arquivo inteiro nem de MAX_PPQ; rolagem dentro do fluxo.
        assert_eq!(Vista { inicio: -50.0, ppq: 0.01 }.limitar(1000, 500.0), Vista { inicio: 0.0, ppq: 0.5 });
        let l = Vista { inicio: 990.0, ppq: 1000.0 }.limitar(1000, 500.0);
        assert_eq!((l.ppq, l.inicio), (MAX_PPQ, 1000.0 - 500.0 / MAX_PPQ));
        // Poucos quadros: cabem inteiros, sem rolagem.
        assert_eq!(Vista { inicio: 3.0, ppq: 1.0 }.limitar(4, 500.0).inicio, 0.0);
        assert_eq!(Vista::ajustada(0, 500.0).faixa(0, 500.0), 0..0);
        let c = Vista { inicio: 0.0, ppq: 10.0 }.centralizar(100, 500.0);
        assert_eq!(c.faixa(1000, 500.0), 75..126);
    }

    fn arvore(s: &str) -> Vec<Node> {
        let no = |nome: &str, offset: u64, filhos: Vec<Node>| Node { id: offset as u32, name: nome.into(), path: format!("q{offset}"), offset, size: 10, header_size: 0, fields: Vec::new(), children: filhos };
        let filhos = tipos(s)
            .into_iter()
            .enumerate()
            .map(|(i, t)| {
                let nome = match t {
                    TipoQuadro::Idr => "IDR",
                    TipoQuadro::I => "slice_I",
                    TipoQuadro::P => "slice_P",
                    TipoQuadro::B => "slice_B",
                    TipoQuadro::Desconhecido => "slice",
                };
                no("quadro", 100 + 10 * i as u64, vec![no(nome, 100 + 10 * i as u64, vec![])])
            })
            .collect();
        vec![no("mdat", 0, filhos)]
    }

    #[test]
    fn cache_desvios_e_navegacao() {
        let c = montar(&arvore("PPKPPPKPPPKPKPPPKPPPKPPP"));
        let f = &c.fluxos[0];
        assert_eq!(f.inicio_gop, [2, 6, 10, 12, 16, 20]);
        assert_eq!(f.desviante, [false, false, true, false, false, false]);
        assert_eq!(quadro_no_offset(f, &c.quadros, 100 + 10 * 11 + 3), Some(11));
        assert_eq!(quadro_no_offset(f, &c.quadros, 50), None);
        assert_eq!((gop_do_quadro(f, 1), gop_do_quadro(f, 11)), (None, Some(2)));
        assert_eq!(proximo_desvio(f, None, true), Some(0));
        assert_eq!(proximo_desvio(f, Some(3), true), Some(0));
        assert_eq!(proximo_desvio(f, Some(10), true), None);
        assert_eq!(proximo_desvio(f, Some(15), false), Some(0));
        assert_eq!(proximo_desvio(f, Some(10), false), None);
        let texto = csv(&c);
        let linhas: Vec<&str> = texto.lines().collect();
        assert_eq!(linhas.len(), 25);
        assert!(linhas[1].starts_with("0;1;;P;100;10;"), "{}", linhas[1]);
        assert!(linhas[3].starts_with("0;3;1;IDR;120;10;"), "{}", linhas[3]);
    }
}
