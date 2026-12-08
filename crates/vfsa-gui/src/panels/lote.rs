//! Lote: tabela comparativa dos arquivos do caso aberto (análises em lote),
//! com filtro, ordenação, agrupamento por estrutura e painel de detalhes.

use std::path::PathBuf;

use eframe::egui::{self, Align, Color32, Panel, RichText, Sense, Ui};
use egui_extras::{Column, TableBuilder};
use vfsa_batch::{rotulo_estado, Analise};
use vfsa_rules::Estado;

use super::{cor_estado, cor_fraca, cor_severidade, mono, ALTURA_LINHA};
use crate::app::{tamanho_humano, AppState, Tab};
use crate::tabela_lote::{self as tl, Coluna, Params, AVISO_PROXIMIDADE, CATEGORIAS};

/// Ação pedida por uma linha, executada depois de desenhar a tabela.
enum Acao {
    Abrir(String),
    CopiarSha(String),
    CopiarCaminho(String),
    Remover(String),
}

pub fn ui(ui: &mut Ui, st: &mut AppState) {
    if st.lote.caso.is_none() {
        sem_caso(ui, st);
        return;
    }
    st.lote.visivel = true;
    barra_ferramentas(ui, st);
    ui.weak("Arraste arquivos ou pastas para cá para incluí-los no caso.");
    barra_filtros(ui, st);
    ui.separator();

    // Colunas visíveis e ordem exibida (recalculada só quando as entradas mudam).
    let visiveis: Vec<Coluna> = tl::todas(&st.lote.perfis_cols).into_iter().filter(|c| !st.lote.ocultas.contains(c)).collect();
    let params = Params {
        filtro: st.lote.filtro.clone(),
        categorias: st.lote.categorias,
        ordem: st.lote.ordem.clone(),
        agrupar: st.lote.agrupar,
        visiveis: visiveis.clone(),
        so_duplicados: st.lote.so_duplicados,
    };
    let versao = st.lote.versao;
    if st.lote.cache.as_ref().is_none_or(|(p, v, _)| *v != versao || *p != params) {
        let o = tl::calcular(&st.lote.analises, &params, &st.lote.duplicados);
        st.lote.cache = Some((params, versao, o));
    }

    let mut acao: Option<Acao> = None;
    let mut clicou_cabecalho: Option<Coluna> = None;
    let mut nova_selecao: Option<String> = None;
    {
        let l = &st.lote;
        let ordem = &l.cache.as_ref().expect("cache calculado acima").2;
        let selecionada = l.selecionado.as_ref().and_then(|s| l.analises.iter().find(|a| &a.caminho == s));

        if let Some(a) = selecionada {
            Panel::right("lote_detalhes").resizable(true).default_size(340.0).min_size(240.0).show(ui, |ui| detalhes(ui, a));
        }

        if l.analises.is_empty() {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| {
                ui.weak("O caso ainda não tem arquivos.\nUse \"Adicionar arquivos…\" ou \"Adicionar pasta…\".");
            });
            return;
        }
        if ordem.linhas.is_empty() {
            ui.weak("Nenhum arquivo corresponde ao filtro.");
            return;
        }

        let agrupar = l.agrupar;
        let sel_path = l.selecionado.as_deref();
        egui::ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
            let mut tabela = TableBuilder::new(ui)
                .id_salt(("tabela_lote", visiveis.len()))
                .striped(!agrupar)
                .resizable(true)
                .sense(Sense::click())
                .cell_layout(egui::Layout::left_to_right(Align::Center));
            for c in &visiveis {
                tabela = tabela.column(Column::initial(c.largura()).at_least(40.0).clip(true));
            }
            tabela
                .header(ALTURA_LINHA + 2.0, |mut h| {
                    for c in &visiveis {
                        let (_, resp) = h.col(|ui| {
                            let r = ui.add(egui::Label::new(RichText::new(c.titulo()).strong()).truncate().sense(Sense::click()));
                            if let Some((oc, asc)) = &l.ordem {
                                if oc == c {
                                    triangulo_ordem(ui, *asc);
                                }
                            }
                            let r = match c.ajuda() {
                                Some(h) => r.on_hover_text(h),
                                None => r.on_hover_text("Clique para ordenar"),
                            };
                            if r.clicked() {
                                clicou_cabecalho = Some(c.clone());
                            }
                        });
                        let _ = resp;
                    }
                })
                .body(|body| {
                    body.rows(ALTURA_LINHA, ordem.linhas.len(), |mut row| {
                        let a = &l.analises[ordem.linhas[row.index()]];
                        let sel = sel_path == Some(a.caminho.as_str());
                        row.set_selected(sel);
                        let tinta = (agrupar && !sel && !a.grupo.is_empty()).then(|| cor_grupo(&a.grupo));
                        for c in &visiveis {
                            row.col(|ui| {
                                if let Some(t) = tinta {
                                    ui.painter().rect_filled(ui.clip_rect(), 0.0, t);
                                }
                                celula(ui, a, c, agrupar, ordem.tam_grupo.get(&a.grupo).copied(), &l.anot_contagem, &l.duplicados);
                            });
                        }
                        let resp = row.response();
                        if resp.clicked() || resp.secondary_clicked() {
                            nova_selecao = Some(a.caminho.clone());
                        }
                        if resp.double_clicked() {
                            acao = Some(Acao::Abrir(a.caminho.clone()));
                        }
                        resp.context_menu(|ui| {
                            if ui.button("Abrir no analisador").clicked() {
                                acao = Some(Acao::Abrir(a.caminho.clone()));
                                ui.close();
                            }
                            ui.separator();
                            if ui.add_enabled(!a.sha512.is_empty(), egui::Button::new("Copiar SHA-512")).clicked() {
                                acao = Some(Acao::CopiarSha(a.sha512.clone()));
                                ui.close();
                            }
                            if ui.add_enabled(!a.sha256.is_empty(), egui::Button::new("Copiar SHA-256")).clicked() {
                                acao = Some(Acao::CopiarSha(a.sha256.clone()));
                                ui.close();
                            }
                            if ui.button("Copiar caminho").clicked() {
                                acao = Some(Acao::CopiarCaminho(a.caminho.clone()));
                                ui.close();
                            }
                            ui.separator();
                            if ui.button("Remover do caso…").clicked() {
                                acao = Some(Acao::Remover(a.caminho.clone()));
                                ui.close();
                            }
                        });
                    });
                });
        });
    }

    if let Some(c) = clicou_cabecalho {
        // Alterna crescente/decrescente na mesma coluna; outra coluna começa crescente.
        st.lote.ordem = match st.lote.ordem.take() {
            Some((oc, asc)) if oc == c => Some((oc, !asc)),
            _ => Some((c, true)),
        };
    }
    if let Some(s) = nova_selecao {
        st.lote.selecionado = Some(s);
    }
    match acao {
        Some(Acao::Abrir(p)) => {
            let ctx = ui.ctx().clone();
            st.abrir(&ctx, PathBuf::from(p));
            st.focar_aba = Some(Tab::Estrutura);
        }
        Some(Acao::CopiarSha(h)) => ui.ctx().copy_text(h),
        Some(Acao::CopiarCaminho(p)) => ui.ctx().copy_text(p),
        Some(Acao::Remover(p)) => st.lote.confirmar_remocao = Some(p),
        None => {}
    }
}

/// Indicador de ordenação desenhado (as fontes padrão podem não ter setas).
fn triangulo_ordem(ui: &mut Ui, crescente: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, ALTURA_LINHA), Sense::hover());
    let c = rect.center();
    let r = 4.0;
    let pts = if crescente {
        vec![egui::pos2(c.x - r, c.y + r * 0.5), egui::pos2(c.x + r, c.y + r * 0.5), egui::pos2(c.x, c.y - r * 0.7)]
    } else {
        vec![egui::pos2(c.x - r, c.y - r * 0.5), egui::pos2(c.x + r, c.y - r * 0.5), egui::pos2(c.x, c.y + r * 0.7)]
    };
    ui.painter().add(egui::Shape::convex_polygon(pts, ui.visuals().text_color(), egui::Stroke::NONE));
}

/// Cor de fundo discreta, estável por grupo, boa nos dois temas.
fn cor_grupo(grupo: &str) -> Color32 {
    let h = tl::matiz_grupo(grupo);
    Color32::from(egui::ecolor::Hsva::new(h, 0.65, 0.95, 1.0)).gamma_multiply(0.16)
}

fn celula(ui: &mut Ui, a: &Analise, c: &Coluna, agrupar: bool, tam_grupo: Option<usize>, contagem: &std::collections::HashMap<String, usize>, dups: &tl::Duplicados) {
    let t = match c {
        Coluna::Anotacoes => crate::anotacoes_io::texto_contagem(contagem, &a.sha256),
        Coluna::Duplicado => tl::texto_duplicado(dups, &a.caminho),
        _ => tl::texto(a, c),
    };
    match c {
        Coluna::Estado => {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, ALTURA_LINHA), Sense::hover());
            let cor = match (&a.erro, a.pior_estado()) {
                (Some(_), _) => Some(cor_severidade(vfsa_core::Severity::Error)),
                (None, Some(e)) => Some(cor_estado(e)),
                (None, None) => None,
            };
            if let Some(cor) = cor {
                ui.painter().circle_filled(rect.center(), 4.0, cor);
            }
            let r = ui.add(egui::Label::new(t.as_str()).truncate());
            if let Some(e) = &a.erro {
                r.on_hover_text(e.as_str());
            }
        }
        Coluna::Sha512 | Coluna::Sha256 => {
            let completo = if *c == Coluna::Sha512 { a.sha512.as_str() } else { a.sha256.as_str() };
            let r = ui.add(egui::Label::new(RichText::new(t.as_str()).font(mono())).truncate());
            if !completo.is_empty() {
                r.on_hover_text(completo);
            }
        }
        Coluna::Arquivo => {
            ui.add(egui::Label::new(t.as_str()).truncate()).on_hover_text(a.caminho.as_str());
        }
        Coluna::Duplicado => {
            let r = ui.add(egui::Label::new(t.as_str()).truncate());
            if let Some(o) = dups.get(&a.caminho).filter(|o| !o.is_empty()) {
                r.on_hover_text(format!("Conteúdo idêntico (mesmo SHA-256) ao de:
{}", o.join("
")));
            }
        }
        Coluna::Grupo => {
            let txt = match (agrupar, tam_grupo) {
                (true, Some(n)) if !a.grupo.is_empty() => format!("{t}  ({n})"),
                _ => t,
            };
            let r = ui.add(egui::Label::new(RichText::new(txt.as_str()).font(mono())).truncate());
            if let Some(n) = tam_grupo.filter(|_| !a.grupo.is_empty()) {
                r.on_hover_text(format!("{n} arquivo(s) do caso com esta mesma estrutura."));
            }
        }
        Coluna::Referencia => {
            let r = ui.add(egui::Label::new(t.as_str()).truncate());
            if let Some(o) = a.origem.first() {
                r.on_hover_text(format!("Exemplar: {}\n{AVISO_PROXIMIDADE}", o.exemplar));
            }
        }
        Coluna::Perfil(n) => {
            let r = a.perfis.iter().find(|r| &r.nome == n);
            let txt = RichText::new(t.as_str());
            let txt = match r {
                Some(r) => txt.color(cor_estado(r.estado)),
                None => txt,
            };
            ui.add(egui::Label::new(txt).truncate());
        }
        Coluna::Tamanho | Coluna::Erros | Coluna::Avisos => {
            ui.add(egui::Label::new(RichText::new(t.as_str()).font(mono())).truncate());
        }
        _ => {
            ui.add(egui::Label::new(t.as_str()).truncate());
        }
    }
}

fn sem_caso(ui: &mut Ui, st: &mut AppState) {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.heading("Nenhum caso aberto");
        ui.add_space(8.0);
        ui.label("A análise em lote guarda os resultados em um caso: uma pasta, escolhida por você,\ncom o banco do caso e o registro de auditoria.");
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space((ui.available_width() - 330.0).max(0.0) / 2.0);
            if ui.add(egui::Button::new(RichText::new("Novo caso…").size(15.0)).min_size(egui::vec2(160.0, 32.0))).clicked() {
                st.novo_caso_dialogo();
            }
            if ui.add(egui::Button::new(RichText::new("Abrir caso…").size(15.0)).min_size(egui::vec2(160.0, 32.0))).clicked() {
                st.abrir_caso_dialogo();
            }
        });
    });
}

fn barra_ferramentas(ui: &mut Ui, st: &mut AppState) {
    let ctx = ui.ctx().clone();
    let ocupado = st.lote.em_andamento();
    let mut adicionar: Option<(Vec<PathBuf>, bool)> = None;
    let mut exportar = false;
    let mut relatorio = false;
    let mut cancelar = false;
    let mut grupo = false;
    ui.horizontal_wrapped(|ui| {
        if let Some(r) = st.lote.rotulo_caso() {
            ui.label(RichText::new(format!("Caso: {r}")).strong());
            ui.separator();
        }
        if ui.add_enabled(!ocupado, egui::Button::new("Adicionar arquivos…")).clicked() {
            if let Some(f) = rfd::FileDialog::new().set_title("Adicionar arquivos ao caso").pick_files() {
                adicionar = Some((f, false));
            }
        }
        if ui.add_enabled(!ocupado, egui::Button::new("Adicionar pasta…")).clicked() {
            if let Some(d) = rfd::FileDialog::new().set_title("Adicionar pasta ao caso").pick_folder() {
                adicionar = Some((vec![d], st.lote.recursivo));
            }
        }
        ui.checkbox(&mut st.lote.recursivo, "incluir subpastas");
        ui.separator();
        let pode = !ocupado && !st.lote.analises.is_empty();
        if ui.add_enabled(pode, egui::Button::new("Exportar CSV…")).on_hover_text("Grava a tabela do caso (todos os arquivos) em CSV e registra a exportação na auditoria").clicked() {
            exportar = true;
        }
        let pode_rel = pode && !st.lote.gerando_relatorio();
        if ui.add_enabled(pode_rel, egui::Button::new("Gerar relatório…")).on_hover_text("Relatório do caso em HTML (e PDF ou DOCX): todos os itens, os visíveis pelo filtro ou os escolhidos").clicked() {
            relatorio = true;
        }
        let pode_grupo = !ocupado && st.lote.selecionado.is_some();
        if ui
            .add_enabled(pode_grupo, egui::Button::new("Comparar com o grupo…"))
            .on_hover_text("Compara o item selecionado com os demais itens do mesmo grupo estrutural (ou, sem grupo, os visíveis do mesmo formato) e mostra em que ele destoa.")
            .on_disabled_hover_text("Selecione um item da tabela.")
            .clicked()
        {
            grupo = true;
        }
        ui.weak(format!("Referências: {}", st.assin.refs.len()));
        if let Some(j) = &st.lote.job {
            ui.separator();
            match &j.prog {
                Some(p) => {
                    let frac = if p.total == 0 { 0.0 } else { p.concluidos as f32 / p.total as f32 };
                    let base = format!("{} de {} — {}", p.concluidos, p.total, p.arquivo);
                    ui.add(egui::ProgressBar::new(frac).desired_width(320.0).text(base));
                    if j.reaproveitadas > 0 {
                        ui.weak(format!("{} análise(s) reaproveitada(s) do caso", j.reaproveitadas));
                    }
                }
                None => {
                    ui.spinner();
                    ui.label("Preparando…");
                }
            }
            let cancelando = j.cancelar.load(std::sync::atomic::Ordering::Relaxed);
            if ui.add_enabled(!cancelando, egui::Button::new(if cancelando { "Cancelando…" } else { "Cancelar" })).clicked() {
                cancelar = true;
            }
        }
    });
    if let Some((caminhos, rec)) = adicionar {
        st.adicionar_ao_caso(&ctx, caminhos, rec);
    }
    if exportar {
        st.exportar_csv();
    }
    if relatorio {
        st.lote.form_relatorio = Some(Default::default());
    }
    if grupo {
        st.comparar_com_grupo_dialogo();
    }
    if cancelar {
        st.cancelar_lote();
    }
}

fn barra_filtros(ui: &mut Ui, st: &mut AppState) {
    let perfis = st.lote.perfis_cols.clone();
    let total = st.lote.analises.len();
    let mostradas = st.lote.cache.as_ref().map_or(total, |c| c.2.linhas.len());
    let l = &mut st.lote;
    ui.horizontal_wrapped(|ui| {
        ui.label("Filtro:");
        ui.add(egui::TextEdit::singleline(&mut l.filtro).desired_width(200.0).hint_text("qualquer coluna"));
        if ui.small_button("Limpar").clicked() {
            l.filtro.clear();
        }
        ui.separator();
        for (i, nome) in CATEGORIAS.iter().enumerate() {
            ui.checkbox(&mut l.categorias[i], *nome);
        }
        ui.separator();
        ui.checkbox(&mut l.agrupar, "Agrupar por estrutura")
            .on_hover_text("Ordena por grupo de estrutura e dá a linhas do mesmo grupo um fundo comum. Arquivos sem estrutura reconhecida ficam por último.");
        let n_dup = l.duplicados.len();
        ui.add_enabled(n_dup > 0 || l.so_duplicados, egui::Checkbox::new(&mut l.so_duplicados, format!("Só duplicados ({n_dup})")))
            .on_hover_text("Itens de conteúdo idêntico (mesmo SHA-256) em caminhos diferentes. Veja a coluna \"Duplicado\".")
            .on_disabled_hover_text("Nenhum item do caso tem conteúdo idêntico ao de outro.");
        ui.menu_button("Colunas", |ui| {
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                for c in tl::todas(&perfis) {
                    let mut vis = !l.ocultas.contains(&c);
                    if ui.checkbox(&mut vis, c.titulo()).changed() {
                        if vis {
                            l.ocultas.remove(&c);
                        } else {
                            l.ocultas.insert(c);
                        }
                    }
                }
            });
        });
        ui.weak(format!("{mostradas} de {total} arquivo(s)"));
    });
}

fn rotulo_valor(ui: &mut Ui, rotulo: &str, valor: impl Into<String>) {
    ui.label(RichText::new(rotulo).color(cor_fraca(ui)));
    ui.add(egui::Label::new(RichText::new(valor.into()).font(mono())).selectable(true));
}

fn detalhes(ui: &mut Ui, a: &Analise) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.heading(a.nome.as_str());
        rotulo_valor(ui, "Caminho", a.caminho.as_str());
        if let Some(e) = &a.erro {
            ui.add_space(4.0);
            ui.colored_label(cor_severidade(vfsa_core::Severity::Error), "Erro");
            ui.add(egui::Label::new(e.as_str()).selectable(true));
        }
        rotulo_valor(ui, "Tamanho", format!("{} bytes ({})", a.tamanho, tamanho_humano(a.tamanho)));
        rotulo_valor(ui, "SHA-512", if a.sha512.is_empty() { "–" } else { a.sha512.as_str() });
        rotulo_valor(ui, "SHA-256", a.sha256.as_str());
        rotulo_valor(ui, "MD5", a.md5.as_str());
        rotulo_valor(ui, "Formato", a.formato.as_str());
        rotulo_valor(ui, "Analisado em (UTC)", a.analisado_em.as_str());
        rotulo_valor(ui, "MediaInfo", a.mediainfo.as_str());
        ui.separator();
        ui.strong("Estrutura");
        ui.label(format!("{} erro(s), {} aviso(s), {} info(s)", a.erros, a.avisos, a.infos));
        if !a.grupo.is_empty() {
            rotulo_valor(ui, "Grupo de estrutura", a.grupo.as_str());
        }
        ui.separator();
        ui.strong("Perfis");
        if a.perfis.is_empty() {
            ui.weak("Nenhum perfil aplicado.");
        }
        for r in &a.perfis {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(cor_estado(r.estado), rotulo_estado(r.estado));
                ui.label(r.nome.as_str());
                if r.estado != Estado::NaoAplicavel {
                    ui.weak(format!("{} falha(s), {} indício(s), {} observação(ões)", r.contar(Estado::Falha), r.contar(Estado::Aviso), r.contar(Estado::Info)));
                }
            });
        }
        ui.separator();
        ui.strong("Referências mais próximas").on_hover_text(AVISO_PROXIMIDADE);
        ui.weak(AVISO_PROXIMIDADE);
        if a.origem.is_empty() {
            ui.weak("Nenhuma referência do mesmo formato com similaridade acima de zero.");
        }
        for o in &a.origem {
            let s = &o.similaridade;
            ui.add_space(2.0);
            ui.label(RichText::new(o.referencia.as_str()).strong());
            ui.add(egui::Label::new(format!("Exemplar: {}", o.exemplar)).selectable(true));
            ui.label(format!(
                "similaridade {}  (estrutura {}, campos {})",
                tl::pct(s.total, 1),
                tl::pct(s.estrutura, 1),
                s.campos.map_or("–".to_string(), |c| tl::pct(c, 1))
            ));
        }
    });
}
