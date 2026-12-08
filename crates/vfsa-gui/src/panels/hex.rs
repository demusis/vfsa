//! Hex: visão clássica hex + ASCII, 16 bytes por linha, lida direto do mmap
//! apenas para as linhas visíveis. A rolagem é própria (índice de linha u64 e
//! barra desenhada à mão) porque a rolagem em f32 do egui perde precisão em
//! arquivos de vários GB.

use std::ops::Range;

use eframe::egui::{self, pos2, vec2, Align2, Color32, Rect, Sense, Stroke, Ui};

use super::{cor_fraca, largura_char, mono, sem_documento};
use crate::app::{active_doc, AppState};
use crate::document::{Annotation, Panel};

pub const POR_LINHA: u64 = 16;
const ALTURA: f32 = 16.0;
const LARGURA_BARRA: f32 = 14.0;

// ---------------------------------------------------------------------------
// Lógica pura (sem egui)
// ---------------------------------------------------------------------------

pub fn total_linhas(tamanho: u64) -> u64 {
    tamanho.div_ceil(POR_LINHA)
}

pub fn linha_de(offset: u64) -> u64 {
    offset / POR_LINHA
}

/// Intervalo de bytes da linha (a última pode ser curta).
pub fn bytes_da_linha(linha: u64, tamanho: u64) -> Range<u64> {
    let ini = (linha.saturating_mul(POR_LINHA)).min(tamanho);
    ini..(ini + POR_LINHA).min(tamanho)
}

pub fn max_topo(total: u64, visiveis: u64) -> u64 {
    total.saturating_sub(visiveis)
}

/// Novo topo para que `linha` fique visível (centralizada se estiver fora).
pub fn topo_para_revelar(topo: u64, visiveis: u64, linha: u64, total: u64) -> u64 {
    if linha >= topo && linha < topo + visiveis.saturating_sub(1).max(1) {
        return topo;
    }
    linha.saturating_sub(visiveis / 2).min(max_topo(total, visiveis))
}

/// Topo correspondente à posição `fracao` (0..=1) da barra de rolagem.
pub fn topo_por_fracao(fracao: f64, total: u64, visiveis: u64) -> u64 {
    let m = max_topo(total, visiveis);
    ((fracao.clamp(0.0, 1.0) * m as f64).round() as u64).min(m)
}

/// Coluna (em caracteres, a partir do início da área hex) do byte `i` da linha.
pub fn coluna_hex(i: usize) -> usize {
    i * 3 + i / 8
}

/// Byte da linha sob a coluna de caracteres `col` da área hex (inclui o espaço
/// à direita de cada byte).
pub fn byte_na_coluna_hex(col: f32) -> Option<usize> {
    if col < 0.0 {
        return None;
    }
    (0..16).find(|&i| col >= coluna_hex(i) as f32 && col < (coluna_hex(i) + 3) as f32)
}

/// Coluna do hex em que o ponteiro está: hex ou ASCII.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coluna {
    Hex,
    Ascii,
}

/// Byte da linha sob o ponteiro, dadas as posições em caracteres a partir do
/// início da área hex e da área ASCII (`None` se estiver fora das duas).
pub fn byte_sob_ponteiro(col_hex: f32, col_asc: f32) -> Option<(Coluna, usize)> {
    byte_na_coluna_hex(col_hex)
        .map(|i| (Coluna::Hex, i))
        .or_else(|| (col_asc >= 0.0 && col_asc < 16.0).then_some((Coluna::Ascii, col_asc as usize)))
}

/// Byte da linha para uma posição qualquer (também fora da coluna): durante o
/// arrasto o ponteiro pode sair da área, e o byte mais próximo vale.
pub fn byte_na_coluna_limitado(coluna: Coluna, col: f32) -> usize {
    match coluna {
        Coluna::Ascii => (col.max(0.0) as usize).min(15),
        Coluna::Hex => (0..16).rev().find(|&i| col >= coluna_hex(i) as f32).unwrap_or(0),
    }
}

/// Linha sob a altura `y_rel` (em pixels, a partir do topo da primeira linha
/// visível; pode ser negativa), limitada ao arquivo.
pub fn linha_do_ponto(y_rel: f32, topo: u64, total: u64) -> u64 {
    let l = topo as i64 + (y_rel / ALTURA).floor() as i64;
    l.clamp(0, total.saturating_sub(1) as i64) as u64
}

/// Offset do byte `idx` da linha, limitado ao último byte do arquivo.
pub fn offset_do_byte(linha: u64, idx: usize, tamanho: u64) -> u64 {
    (linha.saturating_mul(POR_LINHA) + idx as u64).min(tamanho.saturating_sub(1))
}

/// Intervalo de bytes entre a âncora e o byte atual (ambos inclusos).
pub fn intervalo_arrasto(ancora: u64, atual: u64) -> Range<u64> {
    ancora.min(atual)..ancora.max(atual) + 1
}

/// Shift+clique: estende a seleção atual até o byte clicado.
pub fn estender_selecao(sel: &Range<u64>, off: u64) -> Range<u64> {
    if off < sel.start {
        off..sel.end
    } else {
        sel.start..off + 1
    }
}

/// Linhas a rolar neste quadro quando o ponteiro está `excesso` pixels fora da
/// área de bytes (negativo: acima). Mais longe, mais rápido; o sinal é o do excesso.
pub fn rolagem_automatica(excesso: f32, dt: f32) -> f32 {
    if excesso == 0.0 {
        return 0.0;
    }
    let linhas_por_s = 6.0 + (excesso.abs() / ALTURA) * 10.0;
    excesso.signum() * linhas_por_s.min(400.0) * dt.clamp(0.0, 0.1)
}

/// Número de dígitos da coluna de offset.
pub fn digitos_offset(tamanho: u64) -> usize {
    let mut d = 8;
    while d < 16 && tamanho >> (d * 4) != 0 {
        d += 1;
    }
    d
}

pub fn ascii_visivel(b: u8) -> char {
    if (0x20..0x7F).contains(&b) {
        b as char
    } else {
        '.'
    }
}

/// Intervalos a realçar para a seleção atual.
#[derive(Default, Clone, Debug)]
pub struct Marcas {
    pub no: Option<Range<u64>>,
    pub cabecalho: Option<Range<u64>>,
    pub forte: Option<Range<u64>>, // campo ou intervalo arbitrário
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Realce {
    Nenhum,
    No,
    Cabecalho,
    Forte,
}

pub fn classificar(off: u64, m: &Marcas) -> Realce {
    let dentro = |r: &Option<Range<u64>>| r.as_ref().is_some_and(|r| r.contains(&off));
    if dentro(&m.forte) {
        Realce::Forte
    } else if dentro(&m.cabecalho) {
        Realce::Cabecalho
    } else if dentro(&m.no) {
        Realce::No
    } else {
        Realce::Nenhum
    }
}

pub fn anotado(off: u64, anotacoes: &[Annotation]) -> bool {
    anotacoes.iter().any(|a| a.range.contains(&off))
}

// ---------------------------------------------------------------------------
// Desenho
// ---------------------------------------------------------------------------

fn cor_realce(r: Realce) -> Option<Color32> {
    match r {
        Realce::Nenhum => None,
        Realce::No => Some(Color32::from_rgba_unmultiplied(80, 140, 220, 70)),
        Realce::Cabecalho => Some(Color32::from_rgba_unmultiplied(50, 100, 210, 130)),
        Realce::Forte => Some(Color32::from_rgba_unmultiplied(250, 170, 20, 190)),
    }
}

pub fn ui(ui: &mut Ui, st: &mut AppState) {
    let AppState { entries, active, prefs, extrair, .. } = st;
    let _ = prefs;
    let Some(doc) = active_doc(entries, *active) else {
        sem_documento(ui);
        return;
    };
    let loaded = doc.loaded.clone();
    let dados = loaded.bytes();
    let tamanho = dados.len() as u64;
    if tamanho == 0 {
        ui.weak("Arquivo vazio.");
        return;
    }
    let reveal = doc.take_reveal(Panel::Hex);
    let fonte = mono();
    let cw = largura_char(ui);
    let total = total_linhas(tamanho);

    let area = ui.available_rect_before_wrap();
    let (rect, resp) = ui.allocate_exact_size(area.size().max(vec2(50.0, 50.0)), Sense::click_and_drag());
    let altura_cab = ALTURA + 4.0;
    let visiveis = (((rect.height() - altura_cab) / ALTURA).floor().max(1.0)) as u64;
    let maximo = max_topo(total, visiveis);

    // Rolagem pela roda do mouse.
    if resp.hovered() {
        let dy = ui.input(|i| i.smooth_scroll_delta.y);
        if dy != 0.0 {
            doc.hex_frac -= dy / ALTURA;
            let passos = doc.hex_frac.trunc();
            doc.hex_frac -= passos;
            let novo = doc.hex_top as i64 + passos as i64;
            doc.hex_top = novo.clamp(0, maximo as i64) as u64;
        }
    }
    // Revela a seleção vinda de outro painel.
    if reveal {
        if let Some(r) = &doc.selection.range {
            doc.hex_top = topo_para_revelar(doc.hex_top, visiveis, linha_de(r.start), total);
        }
    }
    doc.hex_top = doc.hex_top.min(maximo);

    // Barra de rolagem.
    let trilho = Rect::from_min_max(pos2(rect.right() - LARGURA_BARRA, rect.top() + altura_cab), rect.right_bottom());
    let r_barra = ui.interact(trilho, ui.scope_id().with("barra_hex"), Sense::click_and_drag());
    if maximo > 0 {
        let h_trilho = trilho.height();
        let h_polegar = (h_trilho * visiveis as f32 / total as f32).clamp(24.0, h_trilho);
        if (r_barra.dragged() || r_barra.clicked()) && h_trilho > h_polegar {
            if let Some(p) = r_barra.interact_pointer_pos() {
                let f = ((p.y - trilho.top() - h_polegar / 2.0) / (h_trilho - h_polegar)) as f64;
                doc.hex_top = topo_por_fracao(f, total, visiveis);
            }
        }
        let pos = doc.hex_top as f64 / maximo as f64;
        let y = trilho.top() + (h_trilho - h_polegar) * pos as f32;
        let cor = if r_barra.dragged() {
            ui.visuals().widgets.active.bg_fill
        } else {
            ui.visuals().widgets.inactive.bg_fill.gamma_multiply(1.6)
        };
        ui.painter().rect_filled(
            Rect::from_min_size(pos2(trilho.left() + 2.0, y), vec2(LARGURA_BARRA - 4.0, h_polegar)),
            3.0,
            cor,
        );
    }

    // Geometria das colunas.
    let dig = digitos_offset(tamanho);
    let x_off = rect.left() + 6.0;
    let x_hex = x_off + (dig as f32 + 2.0) * cw;
    let larg_hex = coluna_hex(15) as f32 + 2.0;
    let x_ascii = x_hex + (larg_hex + 2.0) * cw;
    let y_dados = rect.top() + altura_cab;
    let x_max = rect.right() - LARGURA_BARRA;

    // Byte sob um ponto (só dentro das colunas de bytes e do arquivo).
    let byte_em = |p: egui::Pos2, topo: u64| -> Option<(Coluna, u64)> {
        if p.y < y_dados || p.x >= x_max {
            return None;
        }
        let linha = topo + ((p.y - y_dados) / ALTURA) as u64;
        let (col, i) = byte_sob_ponteiro((p.x - x_hex) / cw, (p.x - x_ascii) / cw)?;
        let off = linha * POR_LINHA + i as u64;
        (off < tamanho).then_some((col, off))
    };

    // Arrastar: seleciona um intervalo arbitrário de bytes.
    if resp.drag_started_by(egui::PointerButton::Primary) {
        let origem = ui.input(|i| i.pointer.press_origin());
        doc.hex_arrasto = origem.and_then(|p| byte_em(p, doc.hex_top)).map(|(c, o)| (o, c == Coluna::Ascii));
    }
    if let Some((ancora, ascii)) = doc.hex_arrasto {
        if resp.dragged() {
            if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
                // Ponteiro acima ou abaixo da área de bytes: rola sozinho.
                let base = y_dados + visiveis as f32 * ALTURA;
                let excesso = if p.y < y_dados {
                    p.y - y_dados
                } else if p.y > base {
                    p.y - base
                } else {
                    0.0
                };
                if excesso != 0.0 {
                    doc.hex_frac += rolagem_automatica(excesso, ui.input(|i| i.stable_dt));
                    let passos = doc.hex_frac.trunc();
                    doc.hex_frac -= passos;
                    doc.hex_top = (doc.hex_top as i64 + passos as i64).clamp(0, maximo as i64) as u64;
                    ui.ctx().request_repaint();
                }
                let linha = linha_do_ponto(p.y - y_dados, doc.hex_top, total);
                let (coluna, x0) = if ascii { (Coluna::Ascii, x_ascii) } else { (Coluna::Hex, x_hex) };
                let atual = offset_do_byte(linha, byte_na_coluna_limitado(coluna, (p.x - x0) / cw), tamanho);
                let r = intervalo_arrasto(ancora, atual);
                if doc.selection.range.as_ref() != Some(&r) {
                    doc.select_range(r, Panel::Hex, false);
                }
            }
        } else if resp.drag_stopped() {
            // Arrasto que não saiu do byte inicial vale como um clique.
            doc.hex_arrasto = None;
            if doc.selection.range == Some(ancora..ancora + 1) {
                doc.select_offset(ancora, Panel::Hex);
            }
        } else if !ui.input(|i| i.pointer.primary_down()) {
            doc.hex_arrasto = None;
        }
    }

    // Marcas de seleção.
    let sel = doc.selection.clone();
    let mut marcas = Marcas::default();
    if let Some(no) = sel.node.and_then(|id| loaded.node(id)) {
        marcas.no = Some(no.offset..no.offset + no.size);
        marcas.cabecalho = Some(no.offset..(no.offset + no.header_size).min(no.offset + no.size));
        if let Some(r) = &sel.range {
            if sel.field.is_some() || *r != (no.offset..no.offset + no.size) {
                marcas.forte = Some(r.clone());
            }
        }
    } else {
        marcas.forte = sel.range.clone();
    }

    let pintor = ui.painter_at(Rect::from_min_max(rect.min, pos2(rect.right() - LARGURA_BARRA, rect.bottom())));
    let fraco = cor_fraca(ui);
    let texto = ui.visuals().text_color();
    let verde = Color32::from_rgb(60, 190, 90);

    // Cabeçalho de colunas.
    let cab_y = rect.top() + altura_cab / 2.0;
    pintor.text(pos2(x_off, cab_y), Align2::LEFT_CENTER, "Offset", fonte.clone(), fraco);
    let cab_hex: String =
        (0..16).map(|i| format!("{i:02X}{}", if i == 7 { "  " } else { " " })).collect::<String>().trim_end().to_string();
    pintor.text(pos2(x_hex, cab_y), Align2::LEFT_CENTER, cab_hex, fonte.clone(), fraco);
    pintor.text(pos2(x_ascii, cab_y), Align2::LEFT_CENTER, "ASCII", fonte.clone(), fraco);
    pintor.hline(rect.x_range(), rect.top() + altura_cab - 1.0, Stroke::new(1.0, fraco.gamma_multiply(0.4)));

    // Linhas visíveis.
    let topo = doc.hex_top;
    let ultima = (topo + visiveis + 1).min(total);
    for linha in topo..ultima {
        let y = rect.top() + altura_cab + (linha - topo) as f32 * ALTURA;
        let cy = y + ALTURA / 2.0;
        let faixa = bytes_da_linha(linha, tamanho);
        let bytes = &dados[faixa.start as usize..faixa.end as usize];

        pintor.text(pos2(x_off, cy), Align2::LEFT_CENTER, format!("{:0w$X}", faixa.start, w = dig), fonte.clone(), fraco);

        // Realces e sublinhado de anotações, byte a byte.
        for (i, _) in bytes.iter().enumerate() {
            let off = faixa.start + i as u64;
            let realce = classificar(off, &marcas);
            let xh = x_hex + coluna_hex(i) as f32 * cw;
            let xa = x_ascii + i as f32 * cw;
            if let Some(c) = cor_realce(realce) {
                // O retângulo hex inclui o espaço seguinte, exceto no último byte do bloco realçado.
                let continua = i + 1 < bytes.len() && classificar(off + 1, &marcas) == realce;
                let w = if continua { (coluna_hex(i + 1) - coluna_hex(i)) as f32 } else { 2.0 } * cw;
                pintor.rect_filled(Rect::from_min_size(pos2(xh - 0.5, y), vec2(w, ALTURA)), 0.0, c);
                pintor.rect_filled(Rect::from_min_size(pos2(xa, y), vec2(cw, ALTURA)), 0.0, c);
            }
            if anotado(off, &doc.annotations) {
                let t = Color32::from_rgba_unmultiplied(60, 190, 90, 45);
                pintor.rect_filled(Rect::from_min_size(pos2(xh - 0.5, y), vec2(2.0 * cw + 1.0, ALTURA)), 0.0, t);
                pintor.rect_filled(Rect::from_min_size(pos2(xa, y), vec2(cw, ALTURA)), 0.0, t);
                let yl = y + ALTURA - 2.0;
                pintor.hline(xh - 0.5..=xh + 2.0 * cw + 0.5, yl, Stroke::new(2.0, verde));
                pintor.hline(xa..=xa + cw, yl, Stroke::new(2.0, verde));
            }
        }

        let mut s_hex = String::with_capacity(52);
        let mut s_asc = String::with_capacity(16);
        for (i, b) in bytes.iter().enumerate() {
            if i > 0 {
                s_hex.push(' ');
                if i % 8 == 0 {
                    s_hex.push(' ');
                }
            }
            s_hex.push_str(&format!("{b:02X}"));
            s_asc.push(ascii_visivel(*b));
        }
        pintor.text(pos2(x_hex, cy), Align2::LEFT_CENTER, s_hex, fonte.clone(), texto);
        pintor.text(pos2(x_ascii, cy), Align2::LEFT_CENTER, s_asc, fonte.clone(), texto);
    }

    // Clique simples: seleciona o nó (e campo) mais profundos sob o byte;
    // Shift+clique estende a seleção atual até o byte.
    let mut clique: Option<u64> = None;
    if resp.clicked() {
        if let Some((_, off)) = resp.interact_pointer_pos().and_then(|p| byte_em(p, topo)) {
            clique = Some(off);
        }
    }
    // Menu de contexto: anotar a seleção.
    let mut anotar = false;
    resp.context_menu(|ui| {
        if ui.add_enabled(sel.range.is_some(), egui::Button::new("Anotar seleção")).clicked() {
            anotar = true;
            ui.close();
        }
        if ui.button("Salvar seleção/intervalo…").clicked() {
            let r = sel.range.clone().unwrap_or(0..0);
            extrair.pedido = Some(crate::extrair_ui::Pedido::Formulario { doc: doc.id, offset: r.start, tamanho: r.end - r.start });
            ui.close();
        }
    });
    if anotar {
        if let Some(r) = sel.range.clone() {
            // O local (nó e campo) é calculado por `add_annotation`; a observação fica vazia.
            doc.add_annotation(r, String::new());
        }
    }
    if let Some(off) = clique {
        let estendida = ui.input(|i| i.modifiers.shift).then(|| sel.range.as_ref().map(|r| estender_selecao(r, off))).flatten();
        match estendida {
            Some(r) => doc.select_range(r, Panel::Hex, false),
            None => doc.select_offset(off, Panel::Hex),
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn contagem_de_linhas() {
        assert_eq!(total_linhas(0), 0);
        assert_eq!(total_linhas(1), 1);
        assert_eq!(total_linhas(16), 1);
        assert_eq!(total_linhas(17), 2);
        assert_eq!(total_linhas(32545), 2035);
        assert_eq!(total_linhas(4 * 1024 * 1024 * 1024), 268_435_456);
    }

    #[test]
    fn bytes_da_linha_trata_ultima_linha_curta() {
        assert_eq!(bytes_da_linha(0, 20), 0..16);
        assert_eq!(bytes_da_linha(1, 20), 16..20);
        assert_eq!(bytes_da_linha(5, 20), 20..20);
        assert_eq!(linha_de(31), 1);
        assert_eq!(linha_de(32), 2);
    }

    #[test]
    fn colunas_hex() {
        assert_eq!(coluna_hex(0), 0);
        assert_eq!(coluna_hex(7), 21);
        assert_eq!(coluna_hex(8), 25); // espaço extra após 8 bytes
        assert_eq!(coluna_hex(15), 46);
        assert_eq!(byte_na_coluna_hex(0.5), Some(0));
        assert_eq!(byte_na_coluna_hex(2.9), Some(0));
        assert_eq!(byte_na_coluna_hex(3.0), Some(1));
        assert_eq!(byte_na_coluna_hex(21.0), Some(7));
        assert_eq!(byte_na_coluna_hex(24.0), None); // espaço duplo
        assert_eq!(byte_na_coluna_hex(25.0), Some(8));
        assert_eq!(byte_na_coluna_hex(-1.0), None);
        assert_eq!(byte_na_coluna_hex(60.0), None);
    }

    #[test]
    fn digitos_do_offset() {
        assert_eq!(digitos_offset(100), 8);
        assert_eq!(digitos_offset(0xFFFF_FFFF), 8);
        assert_eq!(digitos_offset(0x1_0000_0000), 9);
    }

    #[test]
    fn rolagem() {
        assert_eq!(max_topo(100, 30), 70);
        assert_eq!(max_topo(10, 30), 0);
        // Já visível: não muda.
        assert_eq!(topo_para_revelar(10, 20, 15, 1000), 10);
        // Fora: centraliza.
        assert_eq!(topo_para_revelar(10, 20, 500, 1000), 490);
        // Perto do fim: limita.
        assert_eq!(topo_para_revelar(0, 20, 999, 1000), 980);
        // Antes do topo.
        assert_eq!(topo_para_revelar(500, 20, 3, 1000), 0);
        assert_eq!(topo_por_fracao(0.0, 1000, 20), 0);
        assert_eq!(topo_por_fracao(1.0, 1000, 20), 980);
        assert_eq!(topo_por_fracao(0.5, 1000, 20), 490);
        assert_eq!(topo_por_fracao(2.0, 1000, 20), 980);
    }

    #[test]
    fn classificacao_de_realce_com_prioridade() {
        let m = Marcas { no: Some(10..50), cabecalho: Some(10..18), forte: Some(20..22) };
        assert_eq!(classificar(9, &m), Realce::Nenhum);
        assert_eq!(classificar(10, &m), Realce::Cabecalho);
        assert_eq!(classificar(18, &m), Realce::No);
        assert_eq!(classificar(20, &m), Realce::Forte);
        assert_eq!(classificar(22, &m), Realce::No);
        assert_eq!(classificar(50, &m), Realce::Nenhum);
        // Campo dentro do cabeçalho prevalece.
        let m = Marcas { no: Some(0..32), cabecalho: Some(0..8), forte: Some(4..6) };
        assert_eq!(classificar(5, &m), Realce::Forte);
    }

    #[test]
    fn anotacoes_cobrem_bytes() {
        let a = vec![Annotation { id: 1, range: 4..8, local: String::new(), observacao: "x".into() }];
        assert!(!anotado(3, &a));
        assert!(anotado(4, &a));
        assert!(anotado(7, &a));
        assert!(!anotado(8, &a));
    }

    #[test]
    fn byte_sob_o_ponteiro() {
        assert_eq!(byte_sob_ponteiro(0.5, -3.0), Some((Coluna::Hex, 0)));
        assert_eq!(byte_sob_ponteiro(24.0, 5.0), Some((Coluna::Ascii, 5)));
        assert_eq!(byte_sob_ponteiro(24.0, 16.0), None);
        assert_eq!(byte_sob_ponteiro(-1.0, -1.0), None);
    }

    #[test]
    fn byte_limitado_durante_o_arrasto() {
        assert_eq!(byte_na_coluna_limitado(Coluna::Hex, -5.0), 0);
        assert_eq!(byte_na_coluna_limitado(Coluna::Hex, 3.0), 1);
        assert_eq!(byte_na_coluna_limitado(Coluna::Hex, 24.0), 7); // espaço duplo: o byte à esquerda
        assert_eq!(byte_na_coluna_limitado(Coluna::Hex, 25.0), 8);
        assert_eq!(byte_na_coluna_limitado(Coluna::Hex, 500.0), 15);
        assert_eq!(byte_na_coluna_limitado(Coluna::Ascii, -2.0), 0);
        assert_eq!(byte_na_coluna_limitado(Coluna::Ascii, 7.9), 7);
        assert_eq!(byte_na_coluna_limitado(Coluna::Ascii, 99.0), 15);
    }

    #[test]
    fn linha_e_offset_do_ponto() {
        assert_eq!(linha_do_ponto(0.0, 10, 100), 10);
        assert_eq!(linha_do_ponto(ALTURA * 2.5, 10, 100), 12);
        assert_eq!(linha_do_ponto(-1.0, 10, 100), 9); // acima da primeira linha
        assert_eq!(linha_do_ponto(-1000.0, 10, 100), 0);
        assert_eq!(linha_do_ponto(1e6, 10, 100), 99);
        assert_eq!(linha_do_ponto(5.0, 0, 0), 0);
        assert_eq!(offset_do_byte(2, 3, 1000), 35);
        assert_eq!(offset_do_byte(1, 15, 20), 19); // limitado ao último byte
        assert_eq!(offset_do_byte(0, 0, 0), 0);
    }

    #[test]
    fn intervalos_de_arrasto_e_shift() {
        assert_eq!(intervalo_arrasto(10, 10), 10..11);
        assert_eq!(intervalo_arrasto(10, 20), 10..21);
        assert_eq!(intervalo_arrasto(20, 10), 10..21);
        assert_eq!(estender_selecao(&(10..14), 30), 10..31);
        assert_eq!(estender_selecao(&(10..14), 12), 10..13);
        assert_eq!(estender_selecao(&(10..14), 4), 4..14);
    }

    #[test]
    fn rolagem_automatica_pelo_excesso() {
        assert!(rolagem_automatica(5.0, 0.016) > 0.0);
        assert!(rolagem_automatica(-5.0, 0.016) < 0.0);
        assert_eq!(rolagem_automatica(0.0, 0.016), 0.0);
        assert!(rolagem_automatica(200.0, 0.016) > rolagem_automatica(10.0, 0.016));
        // Quadro longo demais não dá salto enorme.
        assert!(rolagem_automatica(10.0, 5.0) <= rolagem_automatica(10.0, 0.1) + 1e-6);
    }

    #[test]
    fn ascii() {
        assert_eq!(ascii_visivel(b'A'), 'A');
        assert_eq!(ascii_visivel(0), '.');
        assert_eq!(ascii_visivel(0x7F), '.');
        assert_eq!(ascii_visivel(0xFF), '.');
    }
}
