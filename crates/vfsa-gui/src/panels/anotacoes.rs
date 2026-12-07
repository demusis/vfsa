//! Anotações: marcadores do usuário (intervalo de bytes + local automático + observação), com
//! salvamento e carga em arquivo JSON (ver `anotacoes_io`).

use eframe::egui::{self, Align, Key, RichText, Sense, TextEdit, Ui};
use egui_extras::{Column, TableBuilder};

use super::{mono, sem_documento, ALTURA_LINHA};
use crate::app::{active_doc, AppState, Pedido};
use crate::document::{format_offset, format_size, Panel};

pub fn ui(ui: &mut Ui, st: &mut AppState) {
    let AppState { entries, active, prefs, legenda_anotacao, pedido, editando_obs, lote, .. } = st;
    let tem_caso = lote.caso.is_some();
    let hex = prefs.hex;
    let Some(doc) = active_doc(entries, *active) else {
        sem_documento(ui);
        return;
    };

    let mut anotar = false;
    ui.horizontal(|ui| {
        ui.label("Observação (opcional):");
        let r = ui.add(TextEdit::singleline(legenda_anotacao).desired_width(260.0).hint_text("observação sobre a seleção"));
        let pode = doc.selection.range.is_some();
        if ui.add_enabled(pode, egui::Button::new("Anotar seleção")).clicked() {
            anotar = true;
        }
        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && pode {
            anotar = true;
        }
        ui.weak(format!("{} anotações", doc.annotations.len()));
    });
    ui.horizontal(|ui| {
        let pronto = doc.sha256().is_some();
        let espera = "Aguardando o cálculo do SHA-256 da evidência.";
        if tem_caso {
            let r = ui.add_enabled(pronto, egui::Button::new("Salvar no caso"));
            if r.on_disabled_hover_text(espera).on_hover_text("Guardar as anotações no caso aberto (Ctrl+S)").clicked() {
                *pedido = Some(Pedido::SalvarCaso(doc.id));
            }
        }
        let r = ui.add_enabled(pronto, egui::Button::new(if tem_caso { "Salvar em arquivo…" } else { "Salvar anotações…" }));
        let dica = if tem_caso { "Salvar em arquivo JSON" } else { "Salvar em arquivo JSON (Ctrl+S)" };
        if r.on_disabled_hover_text(espera).on_hover_text(dica).clicked() {
            *pedido = Some(Pedido::Salvar(doc.id));
        }
        if ui.button(if tem_caso { "Carregar de arquivo…" } else { "Carregar anotações…" }).clicked() {
            *pedido = Some(Pedido::Carregar);
        }
        if doc.anotacoes_sujas {
            ui.colored_label(egui::Color32::from_rgb(225, 180, 30), "alterações não salvas");
        }
        ui.separator();
        match doc.sha512() {
            Some(h) => {
                ui.label("SHA-512:");
                let curto = format!("{}…", &h[..32.min(h.len())]);
                ui.add(egui::Label::new(RichText::new(curto).font(mono())).selectable(true)).on_hover_text(h);
            }
            None => {
                ui.spinner();
                ui.weak("SHA-512: calculando…");
            }
        }
        ui.separator();
        ui.weak(crate::anotacoes_io::texto_onde(&doc.onde));
        if doc.carga_pendente.is_some() {
            ui.weak("(carga das anotações aguardando o hash da evidência)");
        }
    });
    if tem_caso {
        if let Some(n) = doc.carregadas_do_caso.filter(|n| *n > 0) {
            ui.weak(crate::anotacoes_io::texto_carregadas_do_caso(n));
        }
        if let Some(n) = doc.oferta_caso.as_ref().map(|a| a.anotacoes.len()) {
            ui.horizontal(|ui| {
                ui.weak(crate::anotacoes_io::texto_oferta_caso(n));
                if ui.small_button("Mesclar").clicked() {
                    *pedido = Some(Pedido::MesclarCaso(doc.id));
                }
            });
        }
    }
    if anotar {
        if let Some(r) = doc.selection.range.clone() {
            let obs = std::mem::take(legenda_anotacao);
            doc.add_annotation(r, obs.trim().to_string());
        }
    }
    ui.separator();

    if doc.annotations.is_empty() {
        ui.weak("Nenhuma anotação. Selecione bytes e use \"Anotar seleção\" (ou o menu de contexto do Hex).");
        return;
    }

    let mut ir = None;
    let mut remover = None;
    let id_doc = doc.id;
    let mut editou = false;
    let anotacoes = &mut doc.annotations;
    TableBuilder::new(ui)
        .id_salt(("anotacoes", id_doc))
        .striped(true)
        .resizable(true)
        .sense(Sense::click())
        .cell_layout(egui::Layout::left_to_right(Align::Center))
        .column(Column::initial(96.0).at_least(60.0))
        .column(Column::initial(80.0).at_least(40.0))
        .column(Column::initial(300.0).at_least(80.0).clip(true))
        .column(Column::remainder().at_least(100.0).clip(true))
        .column(Column::exact(30.0))
        .header(ALTURA_LINHA, |mut h| {
            for t in ["Offset", "Tamanho", "Local", "Observação", ""] {
                h.col(|ui| {
                    ui.strong(t);
                });
            }
        })
        .body(|body| {
            body.rows(ALTURA_LINHA, anotacoes.len(), |mut row| {
                let a = &mut anotacoes[row.index()];
                let mut interagiu_obs = false;
                row.col(|ui| {
                    ui.label(RichText::new(format_offset(a.range.start, hex)).font(mono()));
                });
                row.col(|ui| {
                    ui.label(RichText::new(format_size(a.range.end - a.range.start)).font(mono()));
                });
                row.col(|ui| {
                    let r = ui.add(egui::Label::new(RichText::new(a.local.as_str()).font(mono())).truncate());
                    if !a.local.is_empty() {
                        r.on_hover_text(a.local.as_str());
                    }
                });
                row.col(|ui| {
                    let r = ui.add(
                        TextEdit::singleline(&mut a.observacao)
                            .id_salt(("obs", a.id))
                            .desired_width(f32::INFINITY)
                            .hint_text("observação"),
                    );
                    if r.changed() {
                        editou = true;
                    }
                    if r.has_focus() {
                        *editando_obs = true;
                    }
                    interagiu_obs = r.has_focus() || r.clicked() || r.gained_focus() || r.lost_focus();
                });
                let mut apagar = false;
                row.col(|ui| {
                    apagar = ui.small_button("×").on_hover_text("Excluir anotação").clicked();
                });
                if apagar {
                    remover = Some(a.id);
                } else if row.response().clicked() && !interagiu_obs {
                    ir = Some(a.range.clone());
                }
            });
        });
    if editou {
        doc.anotacoes_sujas = true;
    }
    if let Some(id) = remover {
        doc.remove_annotation(id);
    }
    if let Some(r) = ir {
        doc.select_range(r, Panel::Anotacoes, false);
    }
}
