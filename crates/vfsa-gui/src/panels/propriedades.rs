//! Propriedades: campos do nó selecionado.

use eframe::egui::{self, Align, RichText, Sense, Ui};
use egui_extras::{Column, TableBuilder};
use vfsa_core::model::BYTES_PREVIEW;
use vfsa_core::Value;

use super::{mono, sem_documento, ALTURA_LINHA};
use crate::app::{active_doc, AppState};
use crate::document::{format_offset, format_size, Panel};

pub fn ui(ui: &mut Ui, st: &mut AppState) {
    let AppState { entries, active, prefs, editor_perfil, .. } = st;
    let hex = prefs.hex;
    let Some(doc) = active_doc(entries, *active) else {
        sem_documento(ui);
        return;
    };
    let loaded = doc.loaded.clone();
    let reveal = doc.take_reveal(Panel::Propriedades);
    let sel = doc.selection.clone();
    let formato = loaded.parsed.format.clone();

    let Some(no) = sel.node.and_then(|id| loaded.node(id)) else {
        match &sel.range {
            Some(r) => {
                ui.label("Bytes selecionados fora de qualquer nó.");
                ui.label(
                    RichText::new(format!(
                        "Offset {}   Tamanho {}",
                        format_offset(r.start, hex),
                        format_size(r.end - r.start)
                    ))
                    .font(mono()),
                );
            }
            None => {
                ui.weak("Nenhum nó selecionado.");
            }
        }
        return;
    };

    egui::Grid::new("cab_prop").num_columns(2).spacing([10.0, 2.0]).show(ui, |ui| {
        ui.weak("Caminho");
        ui.label(RichText::new(&no.path).font(mono()));
        ui.end_row();
        ui.weak("Offset");
        ui.label(RichText::new(format!("{}  ({})", format_offset(no.offset, hex), no.offset)).font(mono()));
        ui.end_row();
        ui.weak("Tamanho");
        ui.label(RichText::new(format_size(no.size)).font(mono()));
        ui.end_row();
        ui.weak("Cabeçalho");
        ui.label(RichText::new(format!("{} bytes", no.header_size)).font(mono()));
        ui.end_row();
    });
    ui.menu_button("Criar regra…", |ui| {
        for (rotulo, existe) in [("Criar regra: este nó deve existir", true), ("Criar regra: este nó não deve existir", false)] {
            if ui.button(rotulo).on_hover_text("Abre o editor de perfis com a regra pré-preenchida").clicked() {
                editor_perfil.adicionar_regra(crate::editor_perfil::regra_de_no(no, existe), &formato);
                ui.close();
            }
        }
    });
    ui.separator();

    if no.fields.is_empty() {
        ui.weak("Este nó não tem campos.");
        return;
    }

    let mut tabela = TableBuilder::new(ui)
        .id_salt(("campos", doc.id))
        .striped(true)
        .resizable(true)
        .sense(Sense::click())
        .cell_layout(egui::Layout::left_to_right(Align::Center))
        .column(Column::initial(120.0).at_least(50.0).clip(true))
        .column(Column::initial(170.0).at_least(60.0).clip(true))
        .column(Column::initial(140.0).at_least(50.0).clip(true))
        .column(Column::initial(84.0).at_least(50.0))
        .column(Column::remainder().at_least(40.0));
    if reveal {
        if let Some(f) = sel.field {
            tabela = tabela.scroll_to_row(f as usize, Some(Align::Center));
        }
    }
    let mut clicado = None;
    let mut criar = None;
    tabela
        .header(ALTURA_LINHA, |mut h| {
            for t in ["Nome", "Valor", "Nota", "Offset", "Tamanho"] {
                h.col(|ui| {
                    ui.strong(t);
                });
            }
        })
        .body(|body| {
            body.rows(ALTURA_LINHA, no.fields.len(), |mut row| {
                let i = row.index();
                let f = &no.fields[i];
                row.set_selected(sel.field == Some(i as u32));
                row.col(|ui| {
                    ui.add(egui::Label::new(f.name.as_str()).truncate());
                });
                row.col(|ui| {
                    let mut v = f.value.to_string();
                    if let Value::Bytes(b) = &f.value {
                        if f.size as usize > b.len().min(BYTES_PREVIEW) {
                            v.push_str(" …");
                        }
                    }
                    ui.add(egui::Label::new(RichText::new(v).font(mono())).truncate());
                });
                row.col(|ui| {
                    if let Some(n) = &f.note {
                        ui.add(egui::Label::new(n.as_str()).truncate());
                    }
                });
                row.col(|ui| {
                    ui.label(RichText::new(format_offset(f.offset, hex)).font(mono()));
                });
                row.col(|ui| {
                    ui.label(RichText::new(format_size(f.size)).font(mono()));
                });
                let resp = row.response();
                if resp.clicked() {
                    clicado = Some(i as u32);
                }
                resp.context_menu(|ui| {
                    if ui.button("Criar regra a partir deste campo…").clicked() {
                        criar = Some(i);
                        ui.close();
                    }
                });
            });
        });
    if let Some(i) = clicado {
        doc.select_field(no.id, i, Panel::Propriedades);
    }
    if let Some(r) = criar.and_then(|i| crate::editor_perfil::regra_de_campo(no, i)) {
        editor_perfil.adicionar_regra(r, &formato);
    }
}
