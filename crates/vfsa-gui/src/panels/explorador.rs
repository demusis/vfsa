//! Explorador: lista de arquivos abertos e árvore de nós do arquivo ativo.

use eframe::egui::{self, Align, Sense, Ui};
use egui_extras::{Column, TableBuilder};

use super::{cor_fraca, mono, seta, sem_documento, ALTURA_LINHA};
use crate::app::{active_doc, AppState, Entry};
use crate::document::{format_offset, format_size, Panel};

pub fn ui(ui: &mut Ui, st: &mut AppState) {
    lista_de_arquivos(ui, st);
    ui.separator();

    let AppState { entries, active, prefs, .. } = st;
    let hex = prefs.hex;
    let Some(doc) = active_doc(entries, *active) else {
        sem_documento(ui);
        return;
    };
    let loaded = doc.loaded.clone();
    if super::formato_desconhecido(&loaded) {
        super::aviso_formato_desconhecido(ui);
        return;
    }
    let reveal = doc.take_reveal(Panel::Explorador);

    ui.horizontal(|ui| {
        if ui.small_button("Expandir tudo").clicked() {
            doc.expand_all();
        }
        if ui.small_button("Recolher tudo").clicked() {
            doc.collapse_all();
        }
        ui.weak(format!("{} nós", loaded.node_count()));
    });

    let selecionado = doc.selection.node;
    let linha_sel = selecionado.and_then(|id| doc.tree_row_of(id));
    let n = doc.tree_rows.len();

    let mut tabela = TableBuilder::new(ui)
        .id_salt(("arvore", doc.id))
        .striped(true)
        .resizable(true)
        .sense(Sense::click())
        .cell_layout(egui::Layout::left_to_right(Align::Center))
        .column(Column::remainder().at_least(90.0).clip(true))
        .column(Column::initial(92.0).at_least(60.0))
        .column(Column::initial(76.0).at_least(40.0));
    if reveal {
        if let Some(r) = linha_sel {
            tabela = tabela.scroll_to_row(r, Some(Align::Center));
        }
    }

    let mut clicado: Option<u32> = None;
    let mut alternar: Option<u32> = None;
    let rows = &doc.tree_rows;
    let expandido = &doc.tree_expanded;
    tabela
        .header(ALTURA_LINHA, |mut h| {
            h.col(|ui| {
                ui.strong("Nome");
            });
            h.col(|ui| {
                ui.strong("Offset");
            });
            h.col(|ui| {
                ui.strong("Tamanho");
            });
        })
        .body(|body| {
            body.rows(ALTURA_LINHA, n, |mut row| {
                let r = rows[row.index()];
                let Some(no) = loaded.node(r.id) else { return };
                row.set_selected(Some(r.id) == selecionado);
                let mut area_seta = None;
                row.col(|ui| {
                    ui.add_space(r.depth as f32 * 12.0 + 2.0);
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, ALTURA_LINHA), Sense::hover());
                    if r.has_children {
                        seta(ui.painter(), rect.center(), expandido.contains(&r.id), cor_fraca(ui));
                        area_seta = Some(rect);
                    }
                    ui.add(egui::Label::new(no.name.as_str()).truncate());
                });
                row.col(|ui| {
                    ui.label(egui::RichText::new(format_offset(no.offset, hex)).font(mono()));
                });
                row.col(|ui| {
                    ui.label(egui::RichText::new(format_size(no.size)).font(mono()));
                });
                let resp = row.response();
                if resp.clicked() || resp.double_clicked() {
                    let na_seta = area_seta
                        .zip(resp.interact_pointer_pos())
                        .is_some_and(|(a, p)| a.expand2(egui::vec2(4.0, 0.0)).contains(p));
                    if na_seta || resp.double_clicked() {
                        alternar = Some(r.id);
                    }
                    if !na_seta {
                        clicado = Some(r.id);
                    }
                }
            });
        });

    if let Some(id) = alternar {
        doc.toggle_tree(id);
    }
    if let Some(id) = clicado {
        doc.select_node(id, Panel::Explorador);
    }
}

fn lista_de_arquivos(ui: &mut Ui, st: &mut AppState) {
    let mut ativar = None;
    let mut fechar = None;
    let ativos = st.ids_ativos();
    egui::ScrollArea::vertical().id_salt("lista_arquivos").max_height(120.0).auto_shrink([false, true]).show(
        ui,
        |ui| {
            if st.entries.is_empty() {
                ui.weak("Nenhum arquivo aberto.");
            }
            for e in &st.entries {
                ui.horizontal(|ui| match e {
                    Entry::Carregando { .. } => {
                        ui.spinner();
                        ui.label(format!("{} (analisando…)", e.nome()));
                    }
                    Entry::Pronto(d) => {
                        let sel = st.active == Some(d.id);
                        let c = crate::avaliacao::contagens_ativas(&d.resultados, &ativos);
                        let (rp, resp_ponto) = ui.allocate_exact_size(egui::vec2(10.0, ALTURA_LINHA), Sense::hover());
                        if let Some(pior) = crate::avaliacao::pior_estado(&c) {
                            ui.painter().circle_filled(rp.center(), 4.0, super::cor_estado(pior));
                        }
                        let dica = if d.resultados.is_empty() {
                            "Perfis ainda não avaliados.".to_string()
                        } else {
                            crate::avaliacao::resumo_contagens(&c)
                        };
                        resp_ponto.on_hover_text(dica);
                        let sha256 = d.sha256().map(str::to_owned);
                        let sha512 = d.sha512().map(str::to_owned);
                        let dica = format!(
                            "{}\nSHA-512: {}\nSHA-256: {}",
                            e.path().display(),
                            sha512.as_deref().unwrap_or("calculando…"),
                            sha256.as_deref().unwrap_or("calculando…")
                        );
                        let r = ui.selectable_label(sel, e.nome()).on_hover_text(dica);
                        if r.clicked() {
                            ativar = Some(d.id);
                        }
                        r.context_menu(|ui| {
                            for (rotulo, valor) in [("Copiar SHA-512", &sha512), ("Copiar SHA-256", &sha256)] {
                                if ui.add_enabled(valor.is_some(), egui::Button::new(rotulo)).clicked() {
                                    if let Some(h) = valor {
                                        ui.ctx().copy_text(h.clone());
                                    }
                                    ui.close();
                                }
                            }
                        });
                        if sha256.is_none() {
                            ui.spinner();
                        }
                        if ui.small_button("×").on_hover_text("Fechar").clicked() {
                            fechar = Some(d.id);
                        }
                    }
                    Entry::Falhou { id, erro, .. } => {
                        let cor = super::cor_severidade(vfsa_core::Severity::Error);
                        ui.colored_label(cor, format!("{} — {}", e.nome(), erro));
                        if ui.small_button("×").on_hover_text("Remover da lista").clicked() {
                            fechar = Some(*id);
                        }
                    }
                });
            }
        },
    );
    if let Some(id) = ativar {
        st.active = Some(id);
    }
    if let Some(id) = fechar {
        st.pedir_fechar(id);
    }
}
