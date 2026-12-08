//! Comparar: diferenças de estrutura e de campos entre o documento ativo (A) e
//! outro documento aberto (B). A comparação roda em thread de fundo e fica em
//! cache por par (A, B); a tabela é virtualizada. A lógica de texto, filtro e
//! CSV está em `crate::comparacao`.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use eframe::egui::{self, vec2, Align, Color32, RichText, Sense, Ui};
use egui_extras::{Column, TableBuilder};
use vfsa_batch::comparar::{self, Comparacao};

use super::{mono, sem_documento, ALTURA_LINHA};
use crate::app::{active_doc, AppState, Entry};
use crate::comparacao::{self as cmp, Grupo};
use crate::document::Panel;

/// Máximo de pares (A, B) mantidos em cache.
const MAX_CACHE: usize = 6;
/// Largura máxima, em caracteres, do texto desenhado numa célula.
const MAX_CELULA: usize = 300;

/// Resultado pronto de um par, com as linhas visíveis para o filtro atual.
pub struct Pronto {
    a: u64,
    b: u64,
    comp: Arc<Comparacao>,
    /// (máscara dos grupos, consulta) usados para calcular `visiveis`.
    chave: Option<(u8, String)>,
    visiveis: Vec<u32>,
}

struct Trabalho {
    a: u64,
    b: u64,
    rx: Receiver<Comparacao>,
}

pub struct EstadoComparar {
    /// B escolhido para cada A (ids de documento).
    alvo: HashMap<u64, u64>,
    grupos: [bool; 5],
    texto: String,
    cache: Vec<Pronto>,
    trabalho: Option<Trabalho>,
    /// Par cuja comparação falhou (thread caiu); não é refeito sozinho.
    falhou: Option<(u64, u64)>,
    /// Diferença selecionada (índice em `diferencas`), do par exibido.
    selecionada: Option<u32>,
}

impl Default for EstadoComparar {
    fn default() -> Self {
        EstadoComparar {
            alvo: HashMap::new(),
            grupos: [true; 5],
            texto: String::new(),
            cache: Vec::new(),
            trabalho: None,
            falhou: None,
            selecionada: None,
        }
    }
}

enum Acao {
    IrA(Range<u64>),
    IrB { a: u64, b: u64, faixa: Range<u64> },
    Trocar { a: u64, b: u64 },
    Exportar,
}

fn cor_grupo(g: Grupo) -> Color32 {
    match g {
        Grupo::SoEmA => Color32::from_rgb(225, 120, 50),
        Grupo::SoEmB => Color32::from_rgb(70, 140, 235),
        Grupo::Posicao => Color32::from_rgb(150, 110, 200),
        Grupo::Campo => Color32::from_rgb(225, 180, 30),
        Grupo::Contagem => Color32::from_rgb(40, 170, 180),
    }
}

fn faixa(i: (u64, u64)) -> Range<u64> {
    i.0..i.0.saturating_add(i.1.max(1))
}

pub fn ui(ui: &mut Ui, st: &mut AppState) {
    let Some(acao) = corpo(ui, st) else { return };
    match acao {
        Acao::IrA(f) => {
            if let Some(d) = st.doc_ativo() {
                d.select_range(f, Panel::Barra, false);
            }
        }
        Acao::IrB { a, b, faixa } => {
            st.active = Some(b);
            st.comparar.alvo.entry(b).or_insert(a);
            if let Some(d) = active_doc(&mut st.entries, Some(b)) {
                d.select_range(faixa, Panel::Barra, false);
            }
        }
        Acao::Trocar { a, b } => {
            st.active = Some(b);
            st.comparar.alvo.insert(b, a);
            st.comparar.selecionada = None;
        }
        Acao::Exportar => exportar(st),
    }
}

fn corpo(ui: &mut Ui, st: &mut AppState) -> Option<Acao> {
    let AppState { entries, active, prefs, comparar: est, .. } = st;
    let hex = prefs.hex;
    let Some(a_id) = (*active).filter(|id| entries.iter().any(|e| matches!(e, Entry::Pronto(d) if d.id == *id))) else {
        sem_documento(ui);
        return None;
    };
    let existe = |id: u64| entries.iter().any(|e| matches!(e, Entry::Pronto(d) if d.id == id));
    let EstadoComparar { alvo, grupos, texto, cache, trabalho, falhou, selecionada } = est;

    // Descarta o que se refere a documentos fechados.
    cache.retain(|p| existe(p.a) && existe(p.b));
    alvo.retain(|a, b| existe(*a) && existe(*b));
    if trabalho.as_ref().is_some_and(|t| !existe(t.a) || !existe(t.b)) {
        *trabalho = None;
    }

    // Outros documentos prontos: (id, nome, caminho completo).
    let candidatos: Vec<(u64, String, String)> = entries
        .iter()
        .filter(|e| matches!(e, Entry::Pronto(d) if d.id != a_id))
        .map(|e| (e.id(), e.nome(), e.path().display().to_string()))
        .collect();
    let (nome_a, caminho_a) = entries
        .iter()
        .find(|e| e.id() == a_id)
        .map(|e| (e.nome(), e.path().display().to_string()))
        .unwrap_or_default();

    ui.weak("Diferenças de estrutura e de campos entre dois arquivos. Níveis repetitivos (quadros, páginas, pacotes) são comparados por contagem.");

    if candidatos.is_empty() {
        ui.add_space(12.0);
        ui.vertical_centered(|ui| {
            ui.label("Para comparar, abra um segundo arquivo. O arquivo ativo é o A.");
            ui.add_space(6.0);
            if ui.button("Abrir arquivo…").on_hover_text("Abrir um ou mais arquivos de mídia (Ctrl+O)").clicked() {
                super::pedir_abrir(ui.ctx());
            }
        });
        return None;
    }

    // B: o lembrado para este A; com um único candidato, ele é escolhido sozinho.
    let mut b_id = alvo.get(&a_id).copied().filter(|b| candidatos.iter().any(|c| c.0 == *b));
    if b_id.is_none() && candidatos.len() == 1 {
        b_id = Some(candidatos[0].0);
    }
    match b_id {
        Some(b) => {
            alvo.insert(a_id, b);
        }
        None => {
            alvo.remove(&a_id);
        }
    }

    let mut acao = None;
    let idx_pronto = b_id.and_then(|b| cache.iter().position(|p| p.a == a_id && p.b == b));
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("A:").strong());
        ui.label(RichText::new(nome_a.as_str()).font(mono())).on_hover_text(caminho_a.as_str());
        ui.add_space(8.0);
        ui.label("Comparar com:");
        let atual = b_id.and_then(|b| candidatos.iter().find(|c| c.0 == b)).map(|c| c.1.clone());
        let mut escolha = b_id;
        egui::ComboBox::from_id_salt(("comparar_b", a_id))
            .width(240.0)
            .selected_text(atual.unwrap_or_else(|| "Escolha o arquivo B…".into()))
            .show_ui(ui, |ui| {
                for c in &candidatos {
                    ui.selectable_value(&mut escolha, Some(c.0), c.1.as_str()).on_hover_text(c.2.as_str());
                }
            });
        if escolha != b_id {
            if let Some(b) = escolha {
                alvo.insert(a_id, b);
                *selecionada = None;
                *falhou = None;
            }
            b_id = escolha;
        }
        ui.add_space(8.0);
        let r = ui.add_enabled(b_id.is_some(), egui::Button::new("Trocar A e B"));
        if r.on_hover_text("Torna B o documento ativo (A) e seleciona o antigo A como arquivo de comparação.").clicked() {
            if let Some(b) = b_id {
                acao = Some(Acao::Trocar { a: a_id, b });
            }
        }
        let pode_exportar = idx_pronto.is_some_and(|i| !cache[i].visiveis.is_empty());
        if ui
            .add_enabled(pode_exportar, egui::Button::new("Exportar CSV…"))
            .on_hover_text("Grava as linhas exibidas (com o filtro atual) em CSV.")
            .clicked()
        {
            acao = Some(Acao::Exportar);
        }
        if trabalho.is_some() {
            ui.spinner();
        }
    });
    if acao.is_some() {
        return acao;
    }
    let Some(b_id) = b_id else {
        ui.add_space(8.0);
        ui.weak("Escolha, em \"Comparar com\", o arquivo B.");
        return None;
    };

    // Resultado do par: pronto, em andamento ou a iniciar.
    if let Some(t) = trabalho.as_ref().filter(|t| t.a == a_id && t.b == b_id) {
        match t.rx.try_recv() {
            Ok(c) => {
                cache.retain(|p| !(p.a == a_id && p.b == b_id));
                if cache.len() >= MAX_CACHE {
                    cache.remove(0);
                }
                cache.push(Pronto { a: a_id, b: b_id, comp: Arc::new(c), chave: None, visiveis: Vec::new() });
                *trabalho = None;
                *selecionada = None;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                *falhou = Some((a_id, b_id));
                *trabalho = None;
            }
        }
    } else if trabalho.is_some() {
        // O usuário trocou o par: o resultado antigo é descartado quando a thread terminar.
        *trabalho = None;
    }
    let idx = cache.iter().position(|p| p.a == a_id && p.b == b_id);
    if idx.is_none() && trabalho.is_none() && *falhou != Some((a_id, b_id)) {
        let carregado = |id: u64| {
            entries.iter().find_map(|e| match e {
                Entry::Pronto(d) if d.id == id => Some(d.loaded.clone()),
                _ => None,
            })
        };
        if let (Some(la), Some(lb)) = (carregado(a_id), carregado(b_id)) {
            let (tx, rx) = mpsc::channel();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let c = comparar::comparar(&la.parsed, &lb.parsed);
                let _ = tx.send(c);
                ctx.request_repaint();
            });
            *trabalho = Some(Trabalho { a: a_id, b: b_id, rx });
        }
    }
    let Some(idx) = idx else {
        ui.add_space(8.0);
        if *falhou == Some((a_id, b_id)) {
            ui.colored_label(super::cor_severidade(vfsa_core::Severity::Error), "A comparação falhou internamente.");
        } else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Comparando as estruturas…");
            });
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
        return None;
    };

    // Cabeçalho: formatos e contagens.
    let comp = cache[idx].comp.clone();
    let r = cmp::resumo(&comp);
    ui.horizontal_wrapped(|ui| {
        if r.formatos_diferem {
            ui.colored_label(super::cor_severidade(vfsa_core::Severity::Warning), RichText::new(r.formatos.as_str()).strong());
        } else {
            ui.label(r.formatos.as_str());
        }
        ui.separator();
        ui.label(r.contagens.as_str());
        if let Some(c) = &r.cortada {
            ui.separator();
            ui.colored_label(super::cor_severidade(vfsa_core::Severity::Warning), c.as_str());
        }
    });

    // Filtros por tipo (com contagens) e por texto.
    let cont = cmp::contagens(&comp.diferencas);
    ui.horizontal_wrapped(|ui| {
        for g in Grupo::TODOS {
            let (m, _) = ui.allocate_exact_size(vec2(10.0, 14.0), Sense::hover());
            ui.painter().circle_filled(m.center(), 4.0, cor_grupo(g));
            ui.checkbox(&mut grupos[g.indice()], format!("{} ({})", g.rotulo(), cont[g.indice()]));
            ui.add_space(6.0);
        }
    });
    let mostradas;
    {
        let p = &mut cache[idx];
        ui.horizontal(|ui| {
            ui.label("Filtro:");
            ui.add(egui::TextEdit::singleline(texto).desired_width(220.0).hint_text("caminho, campo ou valor"));
            if ui.small_button("Limpar").clicked() {
                texto.clear();
            }
        });
        let chave = (cmp::mascara(grupos), texto.clone());
        if p.chave.as_ref() != Some(&chave) {
            p.visiveis = cmp::filtrar(&comp.diferencas, grupos, texto);
            p.chave = Some(chave);
        }
        mostradas = p.visiveis.len();
    }
    ui.horizontal(|ui| {
        ui.weak(format!("{mostradas} de {} diferenças exibidas", comp.diferencas.len()));
    });
    ui.separator();

    if comp.diferencas.is_empty() {
        ui.weak("Nenhuma diferença de estrutura ou de campos foi encontrada entre os níveis comparados.");
        return None;
    }
    if mostradas == 0 {
        ui.weak("Nenhuma diferença corresponde ao filtro.");
        return None;
    }

    let visiveis = &cache[idx].visiveis;
    let difs = &comp.diferencas;
    let mut nova: Option<u32> = None;
    TableBuilder::new(ui)
        .id_salt(("comparar_tabela", a_id, b_id))
        .striped(true)
        .resizable(true)
        .sense(Sense::click())
        .cell_layout(egui::Layout::left_to_right(Align::Center))
        .column(Column::initial(140.0).at_least(60.0).clip(true))
        .column(Column::initial(280.0).at_least(80.0).clip(true))
        .column(Column::initial(110.0).at_least(50.0).clip(true))
        .column(Column::initial(180.0).at_least(60.0).clip(true))
        .column(Column::initial(180.0).at_least(60.0).clip(true))
        .column(Column::initial(100.0).at_least(60.0).clip(true))
        .column(Column::remainder().at_least(80.0).clip(true))
        .header(ALTURA_LINHA + 2.0, |mut h| {
            for t in ["Tipo", "Caminho", "Campo", "Valor em A", "Valor em B", "Offset em A", "Offset em B"] {
                h.col(|ui| {
                    ui.label(RichText::new(t).strong());
                });
            }
        })
        .body(|body| {
            body.rows(ALTURA_LINHA, visiveis.len(), |mut row| {
                let i = visiveis[row.index()];
                let d = &difs[i as usize];
                row.set_selected(*selecionada == Some(i));
                row.col(|ui| {
                    let (m, _) = ui.allocate_exact_size(vec2(12.0, ALTURA_LINHA), Sense::hover());
                    ui.painter().circle_filled(m.center(), 4.0, cor_grupo(cmp::grupo_de(d.tipo)));
                    ui.add(egui::Label::new(cmp::texto_tipo(d.tipo)).truncate());
                });
                row.col(|ui| celula(ui, &d.caminho));
                row.col(|ui| celula(ui, &d.campo));
                row.col(|ui| celula(ui, &d.valor_a));
                row.col(|ui| celula(ui, &d.valor_b));
                row.col(|ui| celula(ui, &cmp::offset_texto(d.a, hex)));
                row.col(|ui| celula(ui, &cmp::offset_texto(d.b, hex)));
                let resp = row.response();
                if resp.clicked() || resp.secondary_clicked() {
                    nova = Some(i);
                }
                if resp.clicked() {
                    if let Some(a) = d.a {
                        acao = Some(Acao::IrA(faixa(a)));
                    }
                }
                resp.context_menu(|ui| {
                    if ui.add_enabled(d.a.is_some(), egui::Button::new("Ir para o trecho em A")).clicked() {
                        if let Some(a) = d.a {
                            acao = Some(Acao::IrA(faixa(a)));
                        }
                        ui.close();
                    }
                    if ui.add_enabled(d.b.is_some(), egui::Button::new("Ir para o trecho em B")).clicked() {
                        if let Some(b) = d.b {
                            acao = Some(Acao::IrB { a: a_id, b: b_id, faixa: faixa(b) });
                        }
                        ui.close();
                    }
                });
            });
        });
    if nova.is_some() {
        *selecionada = nova;
    }
    acao
}

/// Célula de texto monoespaçado, truncada; o texto completo aparece ao passar o mouse.
fn celula(ui: &mut Ui, texto: &str) {
    if texto.is_empty() {
        return;
    }
    let r = ui.add(
        egui::Label::new(RichText::new(cmp::truncar(texto, MAX_CELULA)).font(mono())).truncate().show_tooltip_when_elided(false),
    );
    if texto.chars().count() > 12 {
        r.on_hover_text(RichText::new(cmp::truncar(texto, 4000)).font(mono()));
    }
}

/// Grava em CSV as linhas exibidas do par atual (destino escolhido pelo usuário).
fn exportar(st: &mut AppState) {
    let hex = st.prefs.hex;
    let Some(a) = st.active else { return };
    let Some(b) = st.comparar.alvo.get(&a).copied() else { return };
    let Some(p) = st.comparar.cache.iter().find(|p| p.a == a && p.b == b) else { return };
    let texto = cmp::linhas_csv(&p.comp.diferencas, &p.visiveis, hex);
    let nome = |id: u64| st.entries.iter().find(|e| e.id() == id).map(|e| e.nome()).unwrap_or_default();
    let sugestao = cmp::nome_csv(&nome(a), &nome(b));
    let mut dlg = rfd::FileDialog::new().set_title("Exportar diferenças em CSV").add_filter("CSV (.csv)", &["csv"]).set_file_name(sugestao);
    if let Some(d) = st.lote.dir_export.clone().or_else(crate::app::pasta_documentos) {
        dlg = dlg.set_directory(d);
    }
    let Some(escolhido) = dlg.save_file() else { return };
    let Some(destino) = st.destino_aceito(&escolhido, &[]) else { return };
    st.lote.dir_export = destino.parent().map(|p| p.to_path_buf());
    if let Err(e) = vfsa_batch::saida::gravar_bytes(&destino, texto.as_bytes(), true) {
        st.erro("Erro ao exportar CSV", e);
    }
}
