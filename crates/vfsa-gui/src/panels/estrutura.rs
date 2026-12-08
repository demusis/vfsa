//! Estrutura: lista plana, uma linha por nó em ordem de arquivo, com barra de
//! categoria, resumo de uma linha e marcadores de diagnóstico. Os campos de um
//! nó podem ser expandidos em linha.

use eframe::egui::{self, pos2, vec2, Align, Align2, Rect, ScrollArea, Sense, Ui};

use super::{cor_categoria, cor_fraca, cor_selecao, cor_texto, largura_char, mono, ponto_severidade, seta, ALTURA_LINHA};
use crate::app::{active_doc, AppState};
use crate::document::{category, format_offset, format_size, summary, Panel, SEM_CAMPO};

enum Acao {
    No(u32),
    Campo(u32, u32),
    AlternarCampos(u32),
}

pub fn ui(ui: &mut Ui, st: &mut AppState) {
    let AppState { entries, active, prefs, extrair, .. } = st;
    let hex = prefs.hex;
    let Some(doc) = active_doc(entries, *active) else {
        super::sem_documento_com_botao(ui);
        return;
    };
    let loaded = doc.loaded.clone();
    let doc_id = doc.id;
    if super::formato_desconhecido(&loaded) {
        super::aviso_formato_desconhecido(ui);
        return;
    }
    let reveal = doc.take_reveal(Panel::Estrutura);
    let cw = largura_char(ui);
    let fonte = mono();
    let n = doc.struct_rows.len();
    let sel = doc.selection.clone();
    let linha_sel = sel.node.and_then(|id| doc.struct_row_of(id, sel.field));

    // Cabeçalho fixo.
    let larg_off = 12.0 * cw;
    let (cab, _) = ui.allocate_exact_size(vec2(ui.available_width(), ALTURA_LINHA), Sense::hover());
    let p = ui.painter_at(cab);
    let fraco = cor_fraca(ui);
    p.text(pos2(cab.left() + 18.0, cab.center().y), Align2::LEFT_CENTER, "Offset", egui::FontId::proportional(12.0), fraco);
    p.text(pos2(cab.left() + 18.0 + larg_off + 20.0, cab.center().y), Align2::LEFT_CENTER, "Resumo", egui::FontId::proportional(12.0), fraco);
    p.text(pos2(cab.right() - 8.0, cab.center().y), Align2::RIGHT_CENTER, "Tamanho", egui::FontId::proportional(12.0), fraco);

    let mut acao: Option<Acao> = None;
    let abertos = &doc.fields_open;
    let rows = &doc.struct_rows;

    // Linhas coladas (sem espaçamento vertical): altura exata = ALTURA_LINHA.
    ui.spacing_mut().item_spacing.y = 0.0;
    ScrollArea::vertical().id_salt(("estrutura", doc.id)).auto_shrink([false, false]).show_rows(
        ui,
        ALTURA_LINHA,
        n,
        |ui, faixa| {
            if reveal {
                if let Some(r) = linha_sel {
                    let topo = ui.max_rect().top() + (r as f32 - faixa.start as f32) * ALTURA_LINHA;
                    let alvo = Rect::from_min_size(pos2(ui.max_rect().left(), topo), vec2(10.0, ALTURA_LINHA));
                    // Fora da janela: centraliza; já visível: rolagem mínima.
                    let alinh = if faixa.contains(&r) { None } else { Some(Align::Center) };
                    ui.scroll_to_rect(alvo, alinh);
                }
            }
            for i in faixa {
                let linha = rows[i];
                let Some(no) = loaded.node(linha.id) else { continue };
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ALTURA_LINHA), Sense::click());
                let e_campo = linha.field != SEM_CAMPO;
                let selecionada = if e_campo {
                    sel.node == Some(linha.id) && sel.field == Some(linha.field)
                } else {
                    sel.node == Some(linha.id) && sel.field.is_none()
                };
                let pintor = ui.painter_at(rect);
                if selecionada {
                    pintor.rect_filled(rect, 0.0, cor_selecao(ui));
                } else if sel.node == Some(linha.id) {
                    pintor.rect_filled(rect, 0.0, cor_selecao(ui).gamma_multiply(0.3));
                } else if resp.hovered() {
                    pintor.rect_filled(rect, 0.0, ui.visuals().widgets.hovered.weak_bg_fill);
                }
                let cy = rect.center().y;
                let prof = loaded.index.depth[no.id as usize] as f32;

                // Marcador de diagnóstico.
                if !e_campo {
                    if let Some(sev) = loaded.diag_sev[no.id as usize] {
                        ponto_severidade(&pintor, pos2(rect.left() + 8.0, cy), sev);
                    }
                }
                let x_off = rect.left() + 18.0;
                let (off, tam) = if e_campo {
                    (no.fields[linha.field as usize].offset, no.fields[linha.field as usize].size)
                } else {
                    (no.offset, no.size)
                };
                pintor.text(pos2(x_off, cy), Align2::LEFT_CENTER, format_offset(off, hex), fonte.clone(), fraco);
                // Barra de categoria.
                let x_barra = x_off + larg_off + 4.0;
                let cat = category(&no.name, !no.children.is_empty());
                pintor.rect_filled(
                    Rect::from_min_size(pos2(x_barra, rect.top() + 1.0), vec2(4.0, ALTURA_LINHA - 2.0)),
                    1.0,
                    cor_categoria(cat),
                );
                // Tamanho à direita.
                let txt_tam = format_size(tam);
                let larg_tam = (txt_tam.len().max(6) as f32) * cw + 14.0;
                pintor.text(pos2(rect.right() - 8.0, cy), Align2::RIGHT_CENTER, txt_tam, fonte.clone(), fraco);

                // Resumo indentado, recortado para não invadir a coluna de tamanho.
                let x_resumo = x_barra + 12.0 + prof * 14.0;
                let area_texto = Rect::from_min_max(rect.min, pos2(rect.right() - larg_tam, rect.bottom()));
                let pt = ui.painter_at(area_texto);
                if e_campo {
                    let f = &no.fields[linha.field as usize];
                    let mut t = format!("{} = {}", f.name, f.value);
                    if let Some(nota) = &f.note {
                        t.push_str(&format!("   ({nota})"));
                    }
                    pt.text(pos2(x_resumo + 24.0, cy), Align2::LEFT_CENTER, t, fonte.clone(), cor_texto(ui));
                } else {
                    let tem_campos = !no.fields.is_empty();
                    let mut x_txt = x_resumo;
                    if tem_campos {
                        seta(&pt, pos2(x_resumo + 6.0, cy), abertos.contains(&no.id), fraco);
                        x_txt += 16.0;
                    }
                    pt.text(pos2(x_txt, cy), Align2::LEFT_CENTER, summary(no), fonte.clone(), cor_texto(ui));
                    if tem_campos && (resp.clicked() || resp.double_clicked()) {
                        let na_seta = resp
                            .interact_pointer_pos()
                            .is_some_and(|p| (p.x - (x_resumo + 6.0)).abs() <= 9.0);
                        if na_seta || resp.double_clicked() {
                            acao = Some(Acao::AlternarCampos(no.id));
                            continue;
                        }
                    }
                }
                if resp.clicked() {
                    acao = Some(if e_campo { Acao::Campo(no.id, linha.field) } else { Acao::No(no.id) });
                }
                resp.context_menu(|ui| {
                    let mut salvar = |ui: &mut Ui, rotulo: &str, offset: u64, tamanho: u64| {
                        if ui.add_enabled(tamanho > 0, egui::Button::new(rotulo)).clicked() {
                            extrair.pedido = Some(crate::extrair_ui::Pedido::Intervalo { doc: doc_id, offset, tamanho });
                            ui.close();
                        }
                    };
                    salvar(ui, "Salvar bytes do nó…", no.offset, no.size);
                    if e_campo {
                        salvar(ui, "Salvar bytes do campo…", off, tam);
                    }
                });
            }
        },
    );

    match acao {
        Some(Acao::No(id)) => doc.select_node(id, Panel::Estrutura),
        Some(Acao::Campo(id, f)) => doc.select_field(id, f, Panel::Estrutura),
        Some(Acao::AlternarCampos(id)) => {
            doc.toggle_fields(id);
            doc.select_node(id, Panel::Estrutura);
        }
        None => {}
    }
}
