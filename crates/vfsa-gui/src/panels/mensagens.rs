//! Mensagens: diagnósticos do parser, com filtro por severidade.

use eframe::egui::{self, vec2, Align, RichText, Sense, Ui};
use egui_extras::{Column, TableBuilder};
use vfsa_core::Severity;

use super::{cor_severidade, mono, ponto_severidade, rotulo_severidade, sem_documento, ALTURA_LINHA};
use crate::app::{active_doc, AppState};
use crate::document::{format_offset, Panel};

const SEVERIDADES: [Severity; 3] = [Severity::Error, Severity::Warning, Severity::Info];

/// Índices dos diagnósticos que passam no filtro (`filtro` indexado por `Severity as usize`).
pub fn filtrar(diags: &[vfsa_core::Diagnostic], filtro: [bool; 3]) -> Vec<u32> {
    diags
        .iter()
        .enumerate()
        .filter(|(_, d)| filtro[d.severity as usize])
        .map(|(i, _)| i as u32)
        .collect()
}

pub fn ui(ui: &mut Ui, st: &mut AppState) {
    let AppState { entries, active, prefs, msg, .. } = st;
    let hex = prefs.hex;
    let Some(doc) = active_doc(entries, *active) else {
        sem_documento(ui);
        return;
    };
    let loaded = doc.loaded.clone();

    ui.horizontal(|ui| {
        for sev in SEVERIDADES {
            let i = sev as usize;
            let rotulo = format!("{} ({})", rotulo_severidade(sev), loaded.diag_counts[i]);
            let (r, _) = ui.allocate_exact_size(vec2(10.0, 14.0), Sense::hover());
            ponto_severidade(ui.painter(), r.center(), sev);
            ui.checkbox(&mut msg.filtro[i], rotulo);
            ui.add_space(8.0);
        }
    });

    // Cache da lista filtrada (recalculado só se documento ou filtro mudarem).
    let mascara = msg.filtro.iter().enumerate().fold(0u8, |m, (i, &b)| m | ((b as u8) << i));
    if msg.cache.as_ref().map(|(d, m, _)| (*d, *m)) != Some((doc.id, mascara)) {
        msg.cache = Some((doc.id, mascara, filtrar(&loaded.parsed.diagnostics, msg.filtro)));
        msg.selecionada = None;
    }
    let indices = &msg.cache.as_ref().unwrap().2;

    if loaded.parsed.diagnostics.is_empty() {
        ui.weak("Nenhuma mensagem: o arquivo não gerou diagnósticos.");
        return;
    }

    let mut pular: Option<u64> = None;
    let mut clicada = None;
    let selecionada = msg.selecionada;
    TableBuilder::new(ui)
        .id_salt(("mensagens", doc.id))
        .striped(true)
        .resizable(true)
        .sense(Sense::click())
        .cell_layout(egui::Layout::left_to_right(Align::Center))
        .column(Column::exact(26.0))
        .column(Column::initial(170.0).at_least(60.0).clip(true))
        .column(Column::initial(96.0).at_least(60.0))
        .column(Column::remainder().at_least(100.0).clip(true))
        .header(ALTURA_LINHA, |mut h| {
            for t in ["", "Código", "Offset", "Mensagem"] {
                h.col(|ui| {
                    ui.strong(t);
                });
            }
        })
        .body(|body| {
            body.rows(ALTURA_LINHA, indices.len(), |mut row| {
                let pos = row.index();
                let d = &loaded.parsed.diagnostics[indices[pos] as usize];
                row.set_selected(selecionada == Some(pos));
                row.col(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(14.0, ALTURA_LINHA), Sense::hover());
                    ponto_severidade(ui.painter(), r.center(), d.severity);
                });
                row.col(|ui| {
                    ui.add(egui::Label::new(RichText::new(&d.code).font(mono()).color(cor_severidade(d.severity))).truncate());
                });
                row.col(|ui| {
                    ui.label(RichText::new(format_offset(d.offset, hex)).font(mono()));
                });
                row.col(|ui| {
                    ui.add(egui::Label::new(d.message.as_str()).truncate());
                });
                let r = row.response();
                if r.double_clicked() {
                    pular = Some(d.offset);
                } else if r.clicked() {
                    clicada = Some(pos);
                }
            });
        });
    if let Some(p) = clicada {
        msg.selecionada = Some(p);
    }
    if let Some(off) = pular {
        doc.select_offset(off, Panel::Mensagens);
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use vfsa_core::Diagnostic;

    fn d(sev: Severity) -> Diagnostic {
        Diagnostic { severity: sev, code: "C".into(), message: "m".into(), offset: 0 }
    }

    #[test]
    fn filtro_por_severidade() {
        let v = vec![d(Severity::Error), d(Severity::Info), d(Severity::Warning), d(Severity::Error)];
        // [Info, Aviso, Erro]
        assert_eq!(filtrar(&v, [true, true, true]), vec![0, 1, 2, 3]);
        assert_eq!(filtrar(&v, [false, false, true]), vec![0, 3]);
        assert_eq!(filtrar(&v, [true, true, false]), vec![1, 2]);
        assert!(filtrar(&v, [false; 3]).is_empty());
    }
}
