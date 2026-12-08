//! Gráficos: evolução de uma grandeza numérica (campo de um tipo de nó, tamanho
//! ou intervalo) ao longo do arquivo. Descontinuidades (tempos que saltam ou
//! regridem, quadros que pulam, tamanhos que mudam de regime) denunciam cortes
//! e emendas. A série é montada em segundo plano e guardada em cache; o desenho
//! de séries grandes é reduzido (min/max por balde) à faixa visível.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

use eframe::egui::{self, Color32, RichText, Ui, Vec2};
use egui_plot::{Bar, BarChart, Line, Plot, Points, VLine};

use super::{aviso_formato_desconhecido, formato_desconhecido, sem_documento};
use crate::app::{active_doc, AppState};
use crate::document::{format_offset, Loaded, Panel};
use crate::grafico::{
    analisar, campos_numericos, construir_serie, contar_nos, e_pseudo, escolha_padrao, indice_do_no, mais_proximo,
    proximo_apos, reduzir_minmax, Analise, Eixo, Escolha, Estilo, BALDES, LIMITE_DESENHO, MAX_NOMES, PSEUDO_INTERVALO,
    PSEUDO_TAMANHO,
};

/// Raio (px) para o clique/pairar encontrar um ponto.
const RAIO_PX: f64 = 14.0;

type ChaveSerie = (String, String, String, bool);

#[derive(Default)]
pub struct EstadoGrafico {
    docs: HashMap<u64, DocGrafico>,
}

#[derive(Default)]
struct DocGrafico {
    nos: Option<Vec<(String, usize)>>,
    job_nos: Option<Receiver<Vec<(String, usize)>>>,
    escolha: Option<Escolha>,
    campos: Option<(String, Vec<String>)>,
    job_campos: Option<(String, Receiver<Vec<String>>)>,
    serie: Option<Arc<Analise>>,
    chave_serie: Option<ChaveSerie>,
    job_serie: Option<(ChaveSerie, Receiver<Analise>)>,
    /// Incrementa a cada série nova (invalida o cache da redução).
    geracao: u64,
    /// Reenquadrar no próximo quadro.
    ajustar: bool,
    /// Centralizar o gráfico neste X se estiver fora da vista.
    centro_pendente: Option<f64>,
    reducao: Option<((u64, Eixo, u64, u64), Vec<usize>)>,
}

fn disparar<T: Send + 'static>(ctx: &egui::Context, f: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(f());
        ctx.request_repaint();
    });
    rx
}

fn sondar<T>(rx: &Receiver<T>) -> Option<Option<T>> {
    match rx.try_recv() {
        Ok(v) => Some(Some(v)),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(None),
    }
}

/// Número legível: inteiros sem casas, o resto com até 4 decimais.
fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{v:.0}")
    } else {
        let s = format!("{v:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn fmt_x(x: f64, eixo: Eixo, hex: bool) -> String {
    match eixo {
        Eixo::Offset => format_offset(x.max(0.0) as u64, hex),
        Eixo::Ordem => fmt_num(x),
    }
}

pub fn ui(ui: &mut Ui, st: &mut AppState) {
    let ids: Vec<u64> = st.entries.iter().map(|e| e.id()).collect();
    let AppState { entries, active, grafico, prefs, lote, .. } = st;
    grafico.docs.retain(|k, _| ids.contains(k));
    let hex = prefs.hex;
    let Some(doc) = active_doc(entries, *active) else {
        sem_documento(ui);
        return;
    };
    let loaded: Arc<Loaded> = doc.loaded.clone();
    // "Adicionar ao relatório…": caso aberto e arquivo ativo pertencente a ele (mesmo SHA-256).
    let sha_doc = doc.sha256().map(str::to_string);
    let no_caso = lote.caso.is_some() && sha_doc.as_ref().is_some_and(|s| lote.analises.iter().any(|a| a.sha256.eq_ignore_ascii_case(s)));
    let nome_arquivo = doc.loaded.evidence.path.display().to_string();
    if formato_desconhecido(&loaded) {
        aviso_formato_desconhecido(ui);
        return;
    }
    let ctx = ui.ctx().clone();
    let g = grafico.docs.entry(doc.id).or_default();

    // --- trabalhos em segundo plano ---
    if g.nos.is_none() && g.job_nos.is_none() {
        let l = loaded.clone();
        g.job_nos = Some(disparar(&ctx, move || contar_nos(&l.parsed.root, MAX_NOMES)));
    }
    if let Some(rx) = &g.job_nos {
        if let Some(r) = sondar(rx) {
            g.job_nos = None;
            g.nos = Some(r.unwrap_or_default());
        }
    }
    if g.escolha.is_none() {
        if let Some(nos) = &g.nos {
            if let Some((no, gr)) = escolha_padrao(&loaded.parsed.format, nos) {
                g.escolha = Some(Escolha::nova(no, gr));
            }
        }
    }
    if let Some((_, rx)) = &g.job_campos {
        if let Some(r) = sondar(rx) {
            let (nome, _) = g.job_campos.take().unwrap();
            g.campos = Some((nome, r.unwrap_or_default()));
        }
    }
    if let Some((_, rx)) = &g.job_serie {
        if let Some(r) = sondar(rx) {
            let (chave, _) = g.job_serie.take().unwrap();
            if let Some(a) = r {
                g.serie = Some(Arc::new(a));
                g.chave_serie = Some(chave);
                g.geracao += 1;
                g.ajustar = true;
                g.reducao = None;
            }
        }
    }

    let Some(nos) = g.nos.clone() else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.weak("Lendo a estrutura…");
        });
        return;
    };
    let Some(mut esc) = g.escolha.clone() else {
        ui.add_space(12.0);
        ui.vertical_centered(|ui| {
            ui.weak("O arquivo não tem nós para plotar.");
        });
        return;
    };

    // Campos numéricos do nó escolhido (um trabalho por nome).
    if g.campos.as_ref().map(|(n, _)| n.as_str()) != Some(esc.no.as_str())
        && g.job_campos.as_ref().map(|(n, _)| n.as_str()) != Some(esc.no.as_str())
        && g.job_campos.is_none()
    {
        let (l, nome) = (loaded.clone(), esc.no.clone());
        let n2 = nome.clone();
        g.job_campos = Some((nome, disparar(&ctx, move || campos_numericos(&l.parsed.root, &n2))));
    }
    let campos: Vec<String> = match &g.campos {
        Some((n, c)) if *n == esc.no => c.clone(),
        _ => Vec::new(),
    };
    let campos_prontos = g.campos.as_ref().is_some_and(|(n, _)| *n == esc.no);

    // --- controles ---
    let antes = esc.clone();
    let mut enquadrar = false;
    ui.horizontal_wrapped(|ui| {
        ui.label("Nó:");
        egui::ComboBox::from_id_salt(("gr_no", doc.id))
            .width(150.0)
            .selected_text(esc.no.as_str())
            .show_ui(ui, |ui| {
                for (n, c) in &nos {
                    ui.selectable_value(&mut esc.no, n.clone(), format!("{n}  ({c})"));
                }
            });
        if esc.no != antes.no {
            esc.grandeza = PSEUDO_TAMANHO.to_string();
        }
        ui.label("Grandeza:");
        egui::ComboBox::from_id_salt(("gr_grandeza", doc.id))
            .width(170.0)
            .selected_text(esc.grandeza.as_str())
            .show_ui(ui, |ui| {
                for p in [PSEUDO_TAMANHO, PSEUDO_INTERVALO] {
                    ui.selectable_value(&mut esc.grandeza, p.to_string(), p);
                }
                if !campos.is_empty() {
                    ui.separator();
                }
                for c in &campos {
                    ui.selectable_value(&mut esc.grandeza, c.clone(), c.as_str());
                }
            });
        ui.label("Eixo X:");
        egui::ComboBox::from_id_salt(("gr_eixo", doc.id))
            .selected_text(esc.eixo.rotulo())
            .show_ui(ui, |ui| {
                for e in [Eixo::Offset, Eixo::Ordem] {
                    ui.selectable_value(&mut esc.eixo, e, e.rotulo());
                }
            });
        ui.label("Estilo:");
        egui::ComboBox::from_id_salt(("gr_estilo", doc.id))
            .width(80.0)
            .selected_text(esc.estilo.rotulo())
            .show_ui(ui, |ui| {
                for e in [Estilo::Linha, Estilo::Pontos, Estilo::Barras] {
                    ui.selectable_value(&mut esc.estilo, e, e.rotulo());
                }
            });
        ui.checkbox(&mut esc.diff, "Diferença entre consecutivos")
            .on_hover_text("Plota valor[i] − valor[i−1]: cortes e saltos de tempo ficam evidentes.");
        ui.label("Filtro:");
        ui.add(
            egui::TextEdit::singleline(&mut esc.filtro)
                .desired_width(150.0)
                .hint_text("valor ou nota de algum campo"),
        );
        if ui.button("Enquadrar").clicked() {
            enquadrar = true;
        }
    });
    // Grandeza que não existe neste nó (campos já conhecidos): volta ao tamanho.
    if campos_prontos && !e_pseudo(&esc.grandeza) && !campos.contains(&esc.grandeza) {
        esc.grandeza = PSEUDO_TAMANHO.to_string();
    }
    if esc.eixo != antes.eixo {
        enquadrar = true;
    }
    if esc != antes {
        g.escolha = Some(esc.clone());
    }
    if enquadrar {
        g.ajustar = true;
    }

    // Série pedida (no máximo um trabalho por vez; ao terminar, reavalia).
    let chave: ChaveSerie = (esc.no.clone(), esc.grandeza.clone(), esc.filtro.clone(), esc.diff);
    if g.chave_serie.as_ref() != Some(&chave) && g.job_serie.is_none() {
        let (l, c) = (loaded.clone(), chave.clone());
        let rx = disparar(&ctx, move || {
            let p = construir_serie(&l.parsed.root, &c.0, &c.1, &c.2, c.3);
            analisar(p, c.3)
        });
        g.job_serie = Some((chave.clone(), rx));
    }
    let ocupado = g.job_serie.is_some();

    if campos_prontos && campos.is_empty() {
        ui.weak("Este tipo de nó não tem campos numéricos: só as grandezas de tamanho e de intervalo.");
    }

    let Some(analise) = g.serie.clone() else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.weak("Montando a série…");
        });
        return;
    };
    let chave_atual = g.chave_serie.clone().unwrap_or_else(|| chave.clone());
    let diff_atual = chave_atual.3;

    // --- resumo ---
    let mut ciclo: Option<bool> = None; // Some(true) regressões, Some(false) saltos
    let mut figura = false;
    ui.horizontal_wrapped(|ui| {
        if ocupado {
            ui.spinner();
        }
        match &analise.estat {
            Some(e) => {
                ui.label(format!(
                    "{} ponto(s) · mín {} · máx {} · média {}",
                    e.n,
                    fmt_num(e.min),
                    fmt_num(e.max),
                    fmt_num(e.media)
                ));
                if diff_atual {
                    ui.label("·");
                    let r = analise.regressoes.len();
                    if ui
                        .add_enabled(r > 0, egui::Button::new(format!("{r} regressões")).small())
                        .on_hover_text("Diferenças negativas. Clique para ir à próxima depois da seleção.")
                        .clicked()
                    {
                        ciclo = Some(true);
                    }
                    let s = analise.saltos.len();
                    if ui
                        .add_enabled(s > 0, egui::Button::new(format!("{s} saltos")).small())
                        .on_hover_text("Diferenças maiores que 10× a mediana dos módulos. Clique para ir ao próximo depois da seleção.")
                        .clicked()
                    {
                        ciclo = Some(false);
                    }
                }
            }
            None => {
                ui.weak(if !chave_atual.2.trim().is_empty() {
                    "Nenhum nó casa com o filtro."
                } else if diff_atual {
                    "Pontos insuficientes para calcular diferenças."
                } else {
                    "Nenhum valor numérico para esta grandeza."
                });
            }
        }
        if analise.estat.is_some() {
            ui.separator();
            let r = ui.add_enabled(no_caso, egui::Button::new("Adicionar ao relatório…").small());
            let r = r.on_hover_text("Guarda este gráfico no caso (série reduzida a 5.000 pontos, preservando picos) para o relatório. Com \"Diferença entre consecutivos\", regressões e saltos ficam destacados.");
            if r.on_disabled_hover_text("Exige um caso aberto que contenha o arquivo ativo (e o cálculo do SHA-256 concluído).").clicked() {
                figura = true;
            }
        }
    });
    if figura {
        let destaques: Vec<usize> = if diff_atual { analise.regressoes.iter().chain(analise.saltos.iter()).copied().collect() } else { Vec::new() };
        let (pontos_fig, destacados) = crate::caso_ui::figura_da_serie(&analise.pontos, esc.eixo, &destaques);
        let rotulo_y = if diff_atual { format!("Δ {}", chave_atual.1) } else { chave_atual.1.clone() };
        lote.form_figura = Some(crate::caso_ui::FormFigura {
            sha256: sha_doc.clone().unwrap_or_default(),
            arquivo: nome_arquivo.clone(),
            titulo: format!("{} — {}", esc.no, rotulo_y),
            nota: String::new(),
            rotulo_x: esc.eixo.rotulo().to_string(),
            rotulo_y,
            pontos: pontos_fig,
            destacados,
            total_original: analise.pontos.len(),
        });
    }

    // Seleção atual: índice na série e offset de referência para o ciclo.
    let pontos = &analise.pontos;
    let sel_no = doc.selection.node;
    let sel_idx = sel_no.and_then(|id| indice_do_no(pontos, id));
    if let Some(regr) = ciclo {
        let off_ref = sel_no
            .and_then(|id| loaded.node(id).map(|n| n.offset))
            .or_else(|| doc.selection.range.as_ref().map(|r| r.start));
        let lista = if regr { &analise.regressoes } else { &analise.saltos };
        if let Some(i) = proximo_apos(pontos, lista, off_ref) {
            doc.select_node(pontos[i].id, Panel::Grafico);
            g.centro_pendente = Some(pontos[i].x(esc.eixo));
        }
    }
    if analise.estat.is_none() {
        return;
    }
    let sel_idx = if ciclo.is_some() { doc.selection.node.and_then(|id| indice_do_no(pontos, id)) } else { sel_idx };

    // --- gráfico ---
    let eixo = esc.eixo;
    let estilo = esc.estilo;
    let ajustar = std::mem::take(&mut g.ajustar);
    let centro = g.centro_pendente.take();
    let geracao = g.geracao;
    let total = pontos.len();
    let x_min = pontos[0].x(eixo);
    let x_max = pontos[total - 1].x(eixo);
    let nome_y = if diff_atual { format!("Δ {}", chave_atual.1) } else { chave_atual.1.clone() };
    let cor_serie = Color32::from_rgb(70, 140, 235);
    let cor_sel = Color32::from_rgb(235, 140, 40);
    let cor_hover = Color32::from_rgb(235, 235, 235);

    let mut plot = Plot::new(("grafico", doc.id))
        .allow_boxed_zoom(true)
        .x_axis_label(eixo.rotulo())
        .y_axis_label(nome_y.clone())
        .x_axis_formatter(move |m, _| fmt_x(m.value, eixo, hex))
        .label_formatter(|_| None);
    if ajustar {
        plot = plot.reset();
    }

    let reducao = &mut g.reducao;
    let resp = plot.show(ui, |pu| {
        let b = pu.plot_bounds();
        let (mut x0, mut x1) = (b.min()[0], b.max()[0]);
        if ajustar || !(x0.is_finite() && x1.is_finite()) || x1 <= x0 {
            (x0, x1) = (x_min, x_max);
        }
        // Mover a vista até o ponto pedido, se estiver fora dela.
        if let Some(cx) = centro {
            if cx < x0 || cx > x1 {
                let c = (x0 + x1) / 2.0;
                pu.translate_bounds(Vec2::new((cx - c) as f32, 0.0));
                (x0, x1) = (x0 + (cx - c), x1 + (cx - c));
            }
        }
        let indices: Vec<usize> = if total <= LIMITE_DESENHO {
            (0..total).collect()
        } else {
            let k = (geracao, eixo, x0.to_bits(), x1.to_bits());
            if reducao.as_ref().map(|(kk, _)| *kk) != Some(k) {
                *reducao = Some((k, reduzir_minmax(pontos, eixo, x0, x1, BALDES)));
            }
            reducao.as_ref().unwrap().1.clone()
        };
        match estilo {
            Estilo::Linha => {
                let v: Vec<[f64; 2]> = indices.iter().map(|&i| [pontos[i].x(eixo), pontos[i].y]).collect();
                pu.line(Line::new(nome_y.as_str(), v).color(cor_serie).width(1.2));
            }
            Estilo::Pontos => {
                let v: Vec<[f64; 2]> = indices.iter().map(|&i| [pontos[i].x(eixo), pontos[i].y]).collect();
                pu.points(Points::new(nome_y.as_str(), v).color(cor_serie).radius(2.0).filled(true));
            }
            Estilo::Barras => {
                let largura = if indices.len() > 1 {
                    ((pontos[*indices.last().unwrap()].x(eixo) - pontos[indices[0]].x(eixo)) / (indices.len() - 1) as f64
                        * 0.8)
                        .max(f64::MIN_POSITIVE)
                } else {
                    1.0
                };
                let barras: Vec<Bar> = indices
                    .iter()
                    .map(|&i| Bar::new(pontos[i].x(eixo), pontos[i].y).width(largura).fill(cor_serie))
                    .collect();
                pu.bar_chart(BarChart::new(nome_y.as_str(), barras).color(cor_serie));
            }
        }
        if let Some(i) = sel_idx {
            let p = pontos[i];
            pu.vline(VLine::new("seleção", p.x(eixo)).color(cor_sel).width(1.5));
            pu.points(Points::new("seleção", vec![[p.x(eixo), p.y]]).color(cor_sel).radius(5.0).filled(true));
        }
        // Ponto sob o cursor, procurado na série inteira (não na reduzida).
        let mut hover = None;
        if pu.response().hovered() {
            if let Some(pc) = pu.pointer_coordinate() {
                let [ppx, ppy] = pu.transform().dpos_dvalue();
                hover = mais_proximo(pontos, eixo, pc.x, pc.y, ppx, ppy, RAIO_PX);
            }
        }
        if let Some(i) = hover {
            let p = pontos[i];
            pu.points(Points::new("cursor", vec![[p.x(eixo), p.y]]).color(cor_hover).radius(5.5).filled(false));
        }
        hover
    });

    if let Some(i) = resp.inner {
        let p = pontos[i];
        let caminho = loaded.node(p.id).map(|n| n.path.clone()).unwrap_or_default();
        let r = resp.response.clone().on_hover_ui_at_pointer(|ui| {
            ui.label(RichText::new(caminho).strong());
            ui.label(format!("{}: {}", eixo.rotulo(), fmt_x(p.x(eixo), eixo, hex)));
            if eixo == Eixo::Ordem {
                ui.label(format!("Offset: {}", format_offset(p.offset, hex)));
            }
            ui.label(format!("{nome_y}: {}", fmt_num(p.y)));
        });
        if r.clicked() {
            doc.select_node(p.id, Panel::Grafico);
        }
    }
}
