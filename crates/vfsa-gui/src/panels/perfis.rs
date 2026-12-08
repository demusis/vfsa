//! Perfis: resultados da verificação (perfil → grupos → regras), com filtro
//! por estado e detalhes da regra selecionada. Evidências com offset levam a
//! seleção (e, portanto, Estrutura, Propriedades e Hex) até aquele ponto.

use eframe::egui::{self, vec2, Align, RichText, Sense, Ui};
use egui_extras::{Column, TableBuilder};
use vfsa_rules::Estado;

use super::{cor_estado, cor_fraca, mono, seta, sem_documento, ALTURA_LINHA};
use crate::app::{active_doc, AppState};
use crate::avaliacao::{self, ChaveNo, Exibicao, ESTADOS};
use crate::document::{format_offset, Panel};

/// Largura mínima para mostrar os detalhes ao lado da árvore.
const LARGURA_LADO_A_LADO: f32 = 640.0;

fn cor_exibicao(ui: &Ui, e: Exibicao) -> egui::Color32 {
    match e {
        Exibicao::Estado(e) => cor_estado(e),
        Exibicao::Alternativa => cor_fraca(ui),
    }
}

fn texto_exibicao(e: Exibicao) -> &'static str {
    match e {
        Exibicao::Estado(e) => avaliacao::rotulo_estado(e),
        Exibicao::Alternativa => "Alternativa",
    }
}

pub fn ui(ui: &mut Ui, st: &mut AppState) {
    let AppState { entries, active, prefs, perfis, perfis_filtro, perfis_mostrar_na, editor_perfil, .. } = st;
    let hex = prefs.hex;
    let ativos: Vec<u64> = perfis.iter().filter(|p| p.ativo).map(|p| p.id).collect();
    let Some(doc) = active_doc(entries, *active) else {
        sem_documento(ui);
        return;
    };

    if perfis.is_empty() {
        ui.weak("Nenhum perfil carregado. Use o menu Perfis > Carregar perfil…");
        return;
    }

    // Linha superior: contagens por estado e filtros.
    let c = avaliacao::contagens_ativas(&doc.resultados, &ativos);
    ui.horizontal_wrapped(|ui| {
        for (i, e) in ESTADOS.iter().enumerate() {
            let (r, _) = ui.allocate_exact_size(vec2(10.0, 14.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 4.0, cor_estado(*e));
            ui.checkbox(&mut perfis_filtro[i], format!("{} ({})", avaliacao::rotulo_estado(*e), c[i]));
            ui.add_space(8.0);
        }
        if doc.aval_job.is_some() {
            ui.spinner();
        }
    });
    ui.separator();

    if ativos.is_empty() {
        ui.weak("Nenhum perfil ativo. Marque um perfil no menu Perfis.");
        return;
    }
    if doc.resultados.is_empty() {
        ui.weak("Avaliando perfis…");
        return;
    }

    // Cache das linhas visíveis: refeito só se resultados, filtro, perfis
    // ativos ou expansão mudarem.
    let chave = (doc.aval_versao, *perfis_filtro, ativos.clone(), doc.aval.exp_versao);
    if doc.aval.chave_cache.as_ref() != Some(&chave) {
        let visiveis: Vec<_> =
            doc.resultados.iter().filter(|(id, _)| ativos.contains(id)).map(|(id, r)| (*id, r)).collect();
        doc.aval.linhas = avaliacao::achatar(&visiveis, &doc.aval.expandidos, perfis_filtro);
        doc.aval.chave_cache = Some(chave);
    }

    let mut ir_para: Option<(u64, Option<u64>)> = None;
    let mut alternar: Option<ChaveNo> = None;
    let mut clicada: Option<ChaveNo> = None;
    let mut editar: Option<ChaveNo> = None;
    // Perfis do usuário editáveis (os demais são duplicados para editar).
    let editaveis: Vec<u64> = perfis.iter().filter(|p| p.origem.as_deref().is_some_and(crate::editor_perfil::e_yaml)).map(|p| p.id).collect();

    // Detalhes: à direita, ou abaixo se o painel for estreito.
    let largo = ui.available_width() >= LARGURA_LADO_A_LADO;
    let painel = if largo {
        egui::Panel::right("perfis_detalhes").resizable(true).default_size(ui.available_width() * 0.42).min_size(220.0)
    } else {
        egui::Panel::bottom("perfis_detalhes").resizable(true).default_size(ui.available_height() * 0.4).min_size(60.0)
    };
    painel.show(ui, |ui| {
        egui::ScrollArea::both().id_salt("perfis_detalhes_rolagem").auto_shrink([false, false]).show(ui, |ui| {
            detalhes(ui, doc, hex, &mut ir_para, &editaveis, &mut editar);
        });
    });

    // Perfis que não se aplicam ao formato (raiz sem filhos e "não avaliada")
    // ficam recolhidos numa linha ao final, a menos que o usuário peça.
    let nao_se_aplicam: Vec<bool> = doc
        .aval
        .linhas
        .iter()
        .map(|l| {
            l.profundidade == 0
                && !l.tem_filhos
                && avaliacao::resolver(&doc.resultados, &l.chave)
                    .is_some_and(|r| r.estado == Estado::NaoAplicavel && r.filhos.is_empty())
        })
        .collect();
    let qtd_na = nao_se_aplicam.iter().filter(|b| **b).count();
    let indices: Vec<usize> =
        (0..nao_se_aplicam.len()).filter(|i| *perfis_mostrar_na || !nao_se_aplicam[*i]).collect();
    let n = indices.len();
    if n == 0 && qtd_na == 0 {
        ui.weak("Nenhuma regra corresponde ao filtro.");
    } else {
        let selecionada = doc.aval.selecionado.clone();
        let linhas = &doc.aval.linhas;
        let resultados = &doc.resultados;
        TableBuilder::new(ui)
            .id_salt(("perfis_arvore", doc.id))
            .striped(true)
            .sense(Sense::click())
            .cell_layout(egui::Layout::left_to_right(Align::Center))
            .column(Column::remainder().at_least(120.0).clip(true))
            .column(Column::exact(96.0))
            .body(|body| {
                body.rows(ALTURA_LINHA, n, |mut row| {
                    let l = &linhas[indices[row.index()]];
                    let Some(r) = avaliacao::resolver(resultados, &l.chave) else { return };
                    row.set_selected(selecionada.as_ref() == Some(&l.chave));
                    let mut area_seta = None;
                    row.col(|ui| {
                        ui.add_space(l.profundidade as f32 * 14.0 + 2.0);
                        let (rect, _) = ui.allocate_exact_size(vec2(12.0, ALTURA_LINHA), Sense::hover());
                        if l.tem_filhos {
                            seta(ui.painter(), rect.center(), l.aberta, cor_fraca(ui));
                            area_seta = Some(rect);
                        }
                        let cor = cor_exibicao(ui, l.exibicao);
                        let (m, _) = ui.allocate_exact_size(vec2(12.0, ALTURA_LINHA), Sense::hover());
                        match l.exibicao {
                            Exibicao::Alternativa => {
                                ui.painter().text(
                                    m.center(),
                                    egui::Align2::CENTER_CENTER,
                                    "–",
                                    egui::FontId::proportional(13.0),
                                    cor,
                                );
                            }
                            Exibicao::Estado(_) => {
                                ui.painter().circle_filled(m.center(), 4.0, cor);
                            }
                        }
                        let mut t = RichText::new(r.nome.as_str());
                        if l.profundidade == 0 {
                            t = t.strong();
                        } else if matches!(l.exibicao, Exibicao::Alternativa) {
                            t = t.color(cor);
                        }
                        ui.add(egui::Label::new(t).truncate());
                        if l.profundidade == 0 && !l.tem_filhos && !r.resultado.is_empty() {
                            ui.add(egui::Label::new(RichText::new(format!("— {}", r.resultado)).weak()).truncate());
                        } else if let Some(v) = avaliacao::resumo_do_achado(r, 60) {
                            ui.add(egui::Label::new(RichText::new(format!("— \"{v}\"")).weak()).truncate());
                        }
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(texto_exibicao(l.exibicao)).color(cor_exibicao(ui, l.exibicao)));
                    });
                    let resp = row.response();
                    resp.context_menu(|ui| {
                        if ui.button(rotulo_editar(&l.chave, &editaveis)).clicked() {
                            editar = Some(l.chave.clone());
                            ui.close();
                        }
                    });
                    if resp.clicked() || resp.double_clicked() {
                        let na_seta = area_seta
                            .zip(resp.interact_pointer_pos())
                            .is_some_and(|(a, p)| a.expand2(vec2(4.0, 0.0)).contains(p));
                        if na_seta || resp.double_clicked() {
                            alternar = Some(l.chave.clone());
                        }
                        if !na_seta {
                            clicada = Some(l.chave.clone());
                        }
                    }
                });
            });
    }

    if qtd_na > 0 {
        ui.horizontal(|ui| {
            ui.weak(if qtd_na == 1 {
                "1 perfil não se aplica a este formato".to_string()
            } else {
                format!("{qtd_na} perfis não se aplicam a este formato")
            });
            if ui.small_button(if *perfis_mostrar_na { "ocultar" } else { "mostrar" }).clicked() {
                *perfis_mostrar_na = !*perfis_mostrar_na;
            }
        });
    }

    if let Some(k) = alternar {
        if !doc.aval.expandidos.remove(&k) {
            doc.aval.expandidos.insert(k);
        }
        doc.aval.exp_versao += 1;
    }
    if let Some(k) = clicada {
        doc.aval.selecionado = Some(k);
    }
    if let Some((id, regra)) = editar {
        editor_perfil.pedir(id, regra);
    }
    if let Some((off, tam)) = ir_para {
        match tam.filter(|t| *t > 0) {
            Some(t) => doc.select_range(off..off.saturating_add(t), Panel::Perfis, false),
            None => doc.select_offset(off, Panel::Perfis),
        }
        doc.include_source_in_reveal();
    }
}

/// "Editar esta regra" (perfil do usuário) ou "Duplicar perfil para editar" (embutido).
fn rotulo_editar(chave: &ChaveNo, editaveis: &[u64]) -> &'static str {
    match (editaveis.contains(&chave.0), chave.1.is_empty()) {
        (true, true) => "Editar este perfil",
        (true, false) => "Editar esta regra",
        (false, _) => "Duplicar perfil para editar",
    }
}

fn detalhes(
    ui: &mut Ui,
    doc: &crate::document::Document,
    hex: bool,
    ir_para: &mut Option<(u64, Option<u64>)>,
    editaveis: &[u64],
    editar: &mut Option<ChaveNo>,
) {
    let Some(chave) = &doc.aval.selecionado else {
        ui.weak("Selecione uma linha para ver os detalhes.");
        return;
    };
    let Some(r) = avaliacao::resolver(&doc.resultados, chave) else {
        ui.weak("Selecione uma linha para ver os detalhes.");
        return;
    };
    let alternativa = avaliacao::e_alternativa(&doc.resultados, chave) && r.estado != Estado::Passa;
    let exib = if alternativa { Exibicao::Alternativa } else { Exibicao::Estado(r.estado) };
    ui.heading(r.nome.as_str());
    if ui.small_button(rotulo_editar(chave, editaveis)).on_hover_text("Abre o editor de perfis").clicked() {
        *editar = Some(chave.clone());
    }
    ui.horizontal(|ui| {
        ui.label("Estado:");
        ui.label(RichText::new(texto_exibicao(exib)).strong().color(cor_exibicao(ui, exib)));
    });
    let explicacao = match r.estado {
        Estado::Passa => "Nada a apontar neste aspecto.",
        Estado::Info => "Característica a considerar, de pouco peso isolado.",
        Estado::Aviso => "Traço que costuma acompanhar edição ou reprocessamento. É um ponto a examinar, não uma conclusão.",
        Estado::Falha => "Defeito de integridade da estrutura.",
        Estado::NaoAplicavel => "A regra não pôde ser aplicada a este arquivo.",
    };
    if alternativa {
        ui.weak(format!(
            "Alternativa de um grupo \"ou\" já satisfeito; resultado próprio: {}.",
            avaliacao::rotulo_estado(r.estado)
        ));
    } else {
        ui.weak(explicacao);
    }
    ui.add_space(4.0);
    ui.label(RichText::new("Resultado").weak());
    let texto_resultado = if alternativa { "Alternativa não utilizada." } else { r.resultado.as_str() };
    if !texto_resultado.is_empty() {
        ui.add(egui::Label::new(RichText::new(texto_resultado).size(14.0)).wrap());
    }
    if !r.evidencias.is_empty() {
        ui.add_space(4.0);
        // Sem achado: a lista traz os valores examinados, não indícios.
        let passou = r.estado == Estado::Passa;
        let titulo = if passou { "Valores examinados" } else { "Encontrado" };
        ui.label(RichText::new(format!("{titulo} ({})", r.evidencias.len())).weak());
        let estilo = |t: String| {
            let t = RichText::new(t).font(mono());
            if passou {
                t.weak()
            } else {
                t
            }
        };
        for e in &r.evidencias {
            match e.offset {
                Some(o) => {
                    let t = format!("{}  {}", format_offset(o, hex), e.texto);
                    if ui
                        .add(egui::Button::selectable(false, estilo(t)).wrap())
                        .on_hover_text("Ir para este offset")
                        .clicked()
                    {
                        *ir_para = Some((o, e.tamanho));
                    }
                }
                None => {
                    ui.add(egui::Label::new(estilo(format!("· {}", e.texto))).wrap());
                }
            }
        }
    }
    if !r.descricao.trim().is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new("O que esta regra examina").weak());
        ui.add(egui::Label::new(r.descricao.trim()).wrap());
    }
    if !r.detalhe.trim().is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new("Critério").weak());
        ui.add(egui::Label::new(RichText::new(r.detalhe.trim()).weak()).wrap());
    }
}
