//! MediaInfo: tabela (Trilha, Campo, Valor) dos metadados do arquivo ativo,
//! com filtro por texto no nome do campo ou no valor.

use eframe::egui::{self, Align, RichText, Ui};
use egui_extras::{Column, TableBuilder};

use super::{mono, sem_documento, ALTURA_LINHA};
use crate::app::{active_doc, AppState};
use crate::avaliacao;

pub fn ui(ui: &mut Ui, st: &mut AppState) {
    let AppState { entries, active, mi_ui, .. } = st;
    let Some(doc) = active_doc(entries, *active) else {
        sem_documento(ui);
        return;
    };
    let loaded = doc.loaded.clone();
    let Some(fatos) = &loaded.facts else {
        ui.weak(format!("Sem dados do MediaInfo: {}", loaded.mediainfo_status));
        return;
    };

    ui.horizontal(|ui| {
        ui.label("Filtro:");
        ui.add(egui::TextEdit::singleline(&mut mi_ui.filtro).desired_width(240.0).hint_text("campo ou valor"));
        if ui.small_button("Limpar").clicked() {
            mi_ui.filtro.clear();
        }
        ui.weak(fatos.library_version.as_str());
    });

    // Cache da lista filtrada (refeito só se documento ou consulta mudarem).
    if mi_ui.cache.as_ref().map(|(d, q, _)| (*d, q.as_str())) != Some((doc.id, mi_ui.filtro.as_str())) {
        mi_ui.cache = Some((doc.id, mi_ui.filtro.clone(), avaliacao::filtrar_fatos(fatos, &mi_ui.filtro)));
    }
    let linhas = &mi_ui.cache.as_ref().unwrap().2;
    ui.weak(format!("{} campo(s)", linhas.len()));

    TableBuilder::new(ui)
        .id_salt(("mediainfo", doc.id))
        .striped(true)
        .resizable(true)
        .cell_layout(egui::Layout::left_to_right(Align::Center))
        .column(Column::initial(100.0).at_least(60.0).clip(true))
        .column(Column::initial(220.0).at_least(60.0).clip(true))
        .column(Column::remainder().at_least(100.0).clip(true))
        .header(ALTURA_LINHA, |mut h| {
            for t in ["Trilha", "Campo", "Valor"] {
                h.col(|ui| {
                    ui.strong(t);
                });
            }
        })
        .body(|body| {
            body.rows(ALTURA_LINHA, linhas.len(), |mut row| {
                let (t, f) = linhas[row.index()];
                let trilha = &fatos.tracks[t as usize];
                let (nome, valor) = &trilha.fields[f as usize];
                row.col(|ui| {
                    ui.label(RichText::new(avaliacao::rotulo_trilha(&trilha.kind, trilha.index)).font(mono()));
                });
                row.col(|ui| {
                    ui.add(egui::Label::new(nome.as_str()).truncate());
                });
                row.col(|ui| {
                    ui.add(egui::Label::new(RichText::new(valor.as_str()).font(mono())).truncate());
                });
            });
        });
}
