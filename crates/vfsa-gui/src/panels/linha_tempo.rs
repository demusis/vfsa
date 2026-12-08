//! Linha do tempo: todas as datas que os arquivos do caso declaram sobre si
//! mesmos (e as do sistema de arquivos, as menos confiáveis), com fuso, origem
//! e as incoerências entre elas. Sem caso aberto, mostra as datas do arquivo
//! ativo. A coleta roda em segundo plano; a tabela é virtualizada.
//!
//! As datas são indícios: horas locais sem fuso declarado só se comparam com
//! outras datas com a margem de um fuso, e as do sistema de arquivos mudam com
//! cópias e ferramentas. O texto desta aba não conclui nada sobre adulteração.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use eframe::egui::{self, Align, Color32, RichText, Sense, Ui};
use egui_extras::{Column, TableBuilder};
use egui_plot::{Plot, Points};
use vfsa_batch::datas::{self, DataRegistrada, DatasDoSistema, EntradaDaLinha, Fonte, Fuso, Precisao};
use vfsa_batch::{util, Caso, LinhaDoTempo};

use super::{cor_severidade, mono, sem_documento, ALTURA_LINHA};
use crate::app::{AppState, Entry, Tab};
use crate::document::Panel;

const COR_INTERNA: Color32 = Color32::from_rgb(70, 140, 235);
const COR_SISTEMA: Color32 = Color32::from_rgb(225, 140, 40);
const ALTURA_FAIXA: f32 = 90.0;

// ---------------------------------------------------------------------------
// Lógica pura
// ---------------------------------------------------------------------------

/// Data civil (ano, mês, dia) de um número de dias desde 1970-01-01.
pub fn civil_de_dias(dias: i64) -> (i64, u32, u32) {
    let z = dias + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dia = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let mes = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + (mes <= 2) as i64, mes, dia)
}

/// "dd/mm/aaaa hh:mm:ss" mais a referência de fuso: " UTC", " (hora local, sem
/// fuso)" ou o deslocamento declarado (então o relógio mostrado é o do arquivo,
/// não o UTC). Datas só com dia ou minuto omitem o que o arquivo não declara.
pub fn formatar_instante(instante: i64, fuso: Fuso, precisao: Precisao) -> String {
    let relogio = match fuso {
        Fuso::Deslocamento(m) => instante.saturating_add(m as i64 * 60),
        _ => instante,
    };
    let (a, m, d) = civil_de_dias(relogio.div_euclid(86_400));
    let seg = relogio.rem_euclid(86_400);
    let hora = match precisao {
        Precisao::Segundo => format!(" {:02}:{:02}:{:02}", seg / 3600, seg % 3600 / 60, seg % 60),
        Precisao::Minuto => format!(" {:02}:{:02}", seg / 3600, seg % 3600 / 60),
        _ => String::new(),
    };
    let sufixo = match fuso {
        Fuso::Utc => " UTC".to_string(),
        Fuso::Local => " (hora local, sem fuso)".to_string(),
        Fuso::Deslocamento(_) => format!(" {}", fuso.rotulo()),
    };
    format!("{d:02}/{m:02}/{a:04}{hora}{sufixo}")
}

/// Texto da coluna "Instante".
pub fn texto_instante(d: &DataRegistrada) -> String {
    match (d.nao_preenchida, d.instante) {
        (true, _) => "(não preenchida)".into(),
        (false, None) => "(texto não interpretado como data)".into(),
        (false, Some(i)) => formatar_instante(i, d.fuso, d.precisao),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColT {
    Instante,
    Rotulo,
    Fonte,
    Arquivo,
    Texto,
}

impl ColT {
    const TODAS: [ColT; 5] = [ColT::Instante, ColT::Rotulo, ColT::Fonte, ColT::Arquivo, ColT::Texto];

    fn titulo(self) -> &'static str {
        match self {
            ColT::Instante => "Instante",
            ColT::Rotulo => "Data",
            ColT::Fonte => "Fonte",
            ColT::Arquivo => "Arquivo",
            ColT::Texto => "Texto no arquivo",
        }
    }
}

/// Tudo o que determina quais linhas aparecem e em que ordem.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Criterio {
    pub filtro: String,
    pub ocultar_sistema: bool,
    pub ocultar_vazias: bool,
    /// Caminho de um item: só as datas dele.
    pub item: Option<String>,
    pub ordem: Option<(ColT, bool)>,
}

fn casa_filtro(e: &EntradaDaLinha, q: &str) -> bool {
    let d = &e.data;
    [d.rotulo.as_str(), e.nome.as_str(), e.caminho.as_str(), d.texto.as_str(), d.local().as_str(), texto_instante(d).as_str(), d.nota.as_str()]
        .iter()
        .any(|t| t.to_lowercase().contains(q))
}

fn comparar(col: ColT, a: &EntradaDaLinha, b: &EntradaDaLinha, crescente: bool) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    let dir = |o: std::cmp::Ordering| if crescente { o } else { o.reverse() };
    match col {
        // Datas sem instante ficam sempre no fim.
        ColT::Instante => match (a.data.instante, b.data.instante) {
            (None, None) => Equal,
            (None, _) => Greater,
            (_, None) => Less,
            (Some(x), Some(y)) => dir(x.cmp(&y)),
        },
        ColT::Rotulo => dir(a.data.rotulo.to_lowercase().cmp(&b.data.rotulo.to_lowercase())),
        ColT::Fonte => dir((a.data.fonte == Fonte::SistemaDeArquivos).cmp(&(b.data.fonte == Fonte::SistemaDeArquivos))),
        ColT::Arquivo => dir(a.nome.to_lowercase().cmp(&b.nome.to_lowercase())),
        ColT::Texto => dir(a.data.texto.to_lowercase().cmp(&b.data.texto.to_lowercase())),
    }
}

/// Índices (em `entradas`) das linhas que passam nos filtros, na ordem pedida
/// (a ordenação é estável: empates mantêm a ordem por instante da API).
pub fn selecionar(entradas: &[EntradaDaLinha], c: &Criterio) -> Vec<usize> {
    let q = c.filtro.trim().to_lowercase();
    let mut v: Vec<usize> = (0..entradas.len())
        .filter(|&i| {
            let e = &entradas[i];
            !(c.ocultar_sistema && e.data.fonte == Fonte::SistemaDeArquivos)
                && !(c.ocultar_vazias && e.data.nao_preenchida)
                && c.item.as_deref().is_none_or(|it| it == e.caminho)
                && (q.is_empty() || casa_filtro(e, &q))
        })
        .collect();
    if let Some((col, asc)) = c.ordem {
        v.sort_by(|&i, &j| comparar(col, &entradas[i], &entradas[j], asc));
    }
    v
}

/// Uma incoerência (ou observação informativa) de um item.
#[derive(Clone, Debug, PartialEq)]
pub struct Inc {
    pub caminho: String,
    pub nome: String,
    pub informativa: bool,
    pub texto: String,
}

/// Incoerências item a item (`datas::incoerencias` compara as datas de um
/// mesmo arquivo). As que exigem atenção vêm antes das informativas.
pub fn incoerencias_dos_itens(linha: &LinhaDoTempo, agora: i64) -> Vec<Inc> {
    let mut ordem: Vec<&str> = Vec::new();
    let mut por_item: HashMap<&str, Vec<DataRegistrada>> = HashMap::new();
    for e in &linha.entradas {
        por_item
            .entry(e.caminho.as_str())
            .or_insert_with(|| {
                ordem.push(e.caminho.as_str());
                Vec::new()
            })
            .push(e.data.clone());
    }
    let mut out = Vec::new();
    for caminho in ordem {
        let nome = linha.entradas.iter().find(|e| e.caminho == caminho).map(|e| e.nome.clone()).unwrap_or_default();
        for i in datas::incoerencias(&por_item[caminho], agora) {
            out.push(Inc { caminho: caminho.to_string(), nome: nome.clone(), informativa: i.informativa, texto: i.texto });
        }
    }
    out.sort_by_key(|i| i.informativa);
    out
}

/// Rótulo do eixo de tempo da faixa gráfica; mostra a hora só com a vista estreita.
fn formatar_eixo(x: f64, visivel: f64) -> String {
    if !x.is_finite() || x.abs() > 1e13 {
        return String::new();
    }
    let s = x.round() as i64;
    let (a, m, d) = civil_de_dias(s.div_euclid(86_400));
    let seg = s.rem_euclid(86_400);
    if visivel < 3.0 * 86_400.0 {
        format!("{d:02}/{m:02}/{a:04} {:02}:{:02}", seg / 3600, seg % 3600 / 60)
    } else {
        format!("{d:02}/{m:02}/{a:04}")
    }
}

// ---------------------------------------------------------------------------
// Estado
// ---------------------------------------------------------------------------

pub struct Dados {
    pub linha: LinhaDoTempo,
    pub incoerencias: Vec<Inc>,
    /// Descrição do que está sendo mostrado.
    pub titulo: String,
}

#[derive(Clone, Debug, PartialEq)]
enum Origem {
    Caso(PathBuf, u64),
    Arquivo(u64),
}

/// Linhas visíveis e os pontos da faixa gráfica, recalculados quando algo muda.
struct Visao {
    criterio: Criterio,
    geracao: u64,
    versao: u64,
    linhas: Vec<usize>,
    interna: Vec<[f64; 2]>,
    sistema: Vec<[f64; 2]>,
    /// Entrada de cada ponto de `interna` e de `sistema`.
    ref_interna: Vec<usize>,
    ref_sistema: Vec<usize>,
}

#[derive(Default)]
pub struct EstadoLinhaTempo {
    dados: Option<(Origem, Arc<Dados>)>,
    carga: Option<(Origem, Receiver<Result<Dados, String>>)>,
    falhou: Option<(Origem, String)>,
    criterio: Criterio,
    visao: Option<Visao>,
    geracao: u64,
    versao_visao: u64,
    selecionada: Option<usize>,
    rolar_para: Option<usize>,
    sem_faixa: bool,
    /// Arquivo a abrir e offset a selecionar quando a carga terminar.
    pendente: Option<(PathBuf, Option<u64>)>,
}

impl EstadoLinhaTempo {
    pub fn limpar(&mut self) {
        *self = EstadoLinhaTempo::default();
    }
}

enum Acao {
    Abrir(String, Option<u64>),
    Exportar,
    FiltrarItem(String),
}

fn coletar(origem: &Origem, caso_dir: Option<PathBuf>, doc: Option<(Arc<crate::document::Loaded>, PathBuf, String)>) -> Result<Dados, String> {
    let agora = util::agora_unix();
    let linha = match (origem, caso_dir, doc) {
        (Origem::Caso(..), Some(dir), _) => Caso::abrir(&dir).and_then(|c| c.linha_do_tempo()).map_err(|e| e.to_string())?,
        (Origem::Arquivo(_), _, Some((loaded, caminho, sha))) => {
            let nome = caminho.file_name().map_or_else(|| caminho.display().to_string(), |n| n.to_string_lossy().into_owned());
            let lista = datas::datas_do_arquivo(&loaded.parsed, &DatasDoSistema::ler(&caminho));
            let mut entradas: Vec<EntradaDaLinha> =
                lista.into_iter().map(|data| EntradaDaLinha { caminho: caminho.display().to_string(), nome: nome.clone(), sha256: sha.clone(), data }).collect();
            entradas.sort_by_key(|e| (e.data.instante.is_none(), e.data.instante));
            LinhaDoTempo { entradas, sem_datas: Vec::new() }
        }
        _ => return Err("Origem das datas indisponível.".into()),
    };
    let incoerencias = incoerencias_dos_itens(&linha, agora);
    let titulo = match origem {
        Origem::Caso(..) => format!("Datas dos {} itens do caso", {
            let mut c: Vec<&str> = linha.entradas.iter().map(|e| e.caminho.as_str()).chain(linha.sem_datas.iter().map(String::as_str)).collect();
            c.sort_unstable();
            c.dedup();
            c.len()
        }),
        Origem::Arquivo(_) => format!("Datas de {}", linha.entradas.first().map_or("(sem datas)", |e| e.nome.as_str())),
    };
    Ok(Dados { linha, incoerencias, titulo })
}

fn iniciar_coleta(st: &mut AppState, ctx: &egui::Context, origem: Origem) {
    let caso_dir = st.lote.caso.as_ref().map(|c| c.caso.dir.clone());
    let doc = match origem {
        Origem::Arquivo(id) => st.entries.iter().find_map(|e| match e {
            Entry::Pronto(d) if d.id == id => Some((d.loaded.clone(), d.loaded.evidence.path.clone(), d.sha256().unwrap_or_default().to_string())),
            _ => None,
        }),
        Origem::Caso(..) => None,
    };
    let (tx, rx) = mpsc::channel();
    let (o, c) = (origem.clone(), ctx.clone());
    std::thread::spawn(move || {
        let _ = tx.send(coletar(&o, caso_dir, doc));
        c.request_repaint();
    });
    st.lote.linha_tempo.carga = Some((origem, rx));
}

fn sondar(e: &mut EstadoLinhaTempo) {
    let Some((o, rx)) = &e.carga else { return };
    let r = match rx.try_recv() {
        Ok(r) => r,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => Err("Falha interna ao coletar as datas.".to_string()),
    };
    let o = o.clone();
    e.carga = None;
    match r {
        Ok(d) => {
            e.dados = Some((o, Arc::new(d)));
            e.falhou = None;
            e.geracao += 1;
        }
        Err(m) => e.falhou = Some((o, m)),
    }
}

// ---------------------------------------------------------------------------
// Interface
// ---------------------------------------------------------------------------

pub fn ui(ui: &mut Ui, st: &mut AppState) {
    let ctx = ui.ctx().clone();
    let origem = match &st.lote.caso {
        Some(c) => Some(Origem::Caso(c.caso.dir.clone(), st.lote.versao)),
        None => st.active.filter(|id| st.entries.iter().any(|e| matches!(e, Entry::Pronto(d) if d.id == *id))).map(Origem::Arquivo),
    };
    let Some(origem) = origem else {
        sem_documento(ui);
        ui.vertical_centered(|ui| {
            ui.weak("Com um caso aberto, esta aba mostra as datas de todos os itens do caso.");
        });
        return;
    };
    sondar(&mut st.lote.linha_tempo);
    {
        let e = &st.lote.linha_tempo;
        let atual = e.dados.as_ref().is_some_and(|d| d.0 == origem);
        let em_carga = e.carga.as_ref().is_some_and(|c| c.0 == origem);
        let falhou = e.falhou.as_ref().is_some_and(|f| f.0 == origem);
        if !atual && !em_carga && !falhou {
            // Uma carga de outra origem em andamento é descartada (o resultado antigo é ignorado).
            iniciar_coleta(st, &ctx, origem.clone());
        }
    }
    if let Some((o, m)) = &st.lote.linha_tempo.falhou {
        if *o == origem {
            ui.colored_label(cor_severidade(vfsa_core::Severity::Error), format!("Não foi possível obter as datas: {m}"));
            return;
        }
    }
    let Some(dados) = st.lote.linha_tempo.dados.as_ref().map(|d| d.1.clone()) else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Coletando as datas…");
        });
        return;
    };
    let com_caso = matches!(origem, Origem::Caso(..));
    let carregando = st.lote.linha_tempo.carga.is_some();
    let mut acao: Option<Acao> = None;

    // --- barra de controles ---
    {
        let e = &mut st.lote.linha_tempo;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(dados.titulo.as_str()).strong());
            if carregando {
                ui.spinner();
            }
            ui.separator();
            if ui
                .add_enabled(!dados.linha.entradas.is_empty() || !dados.linha.sem_datas.is_empty(), egui::Button::new("Exportar CSV…"))
                .on_hover_text(if com_caso {
                    "Grava todas as datas do caso (sem aplicar o filtro) em CSV e registra a exportação na auditoria."
                } else {
                    "Grava as datas do arquivo em CSV."
                })
                .clicked()
            {
                acao = Some(Acao::Exportar);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Filtro:");
            ui.add(egui::TextEdit::singleline(&mut e.criterio.filtro).desired_width(220.0).hint_text("data, arquivo, texto, fonte"));
            if ui.small_button("Limpar").clicked() {
                e.criterio.filtro.clear();
            }
            ui.separator();
            ui.checkbox(&mut e.criterio.ocultar_sistema, "Ocultar datas do sistema de arquivos")
                .on_hover_text("As datas do sistema de arquivos são as menos confiáveis: mudam com cópias, extração de arquivos compactados e ferramentas.");
            ui.checkbox(&mut e.criterio.ocultar_vazias, "Ocultar não preenchidas").on_hover_text("Campos presentes, mas com valor zero ou vazio.");
            ui.checkbox(&mut e.sem_faixa, "Ocultar faixa gráfica");
            if let Some(item) = e.criterio.item.clone() {
                ui.separator();
                let nome = std::path::Path::new(&item).file_name().map_or(item.clone(), |n| n.to_string_lossy().into_owned());
                ui.label(RichText::new(format!("Só o item: {nome}")).strong()).on_hover_text(item.as_str());
                if ui.small_button("Mostrar todos").clicked() {
                    e.criterio.item = None;
                }
            }
        });
    }

    // --- itens sem datas guardadas ---
    if !dados.linha.sem_datas.is_empty() {
        let n = dados.linha.sem_datas.len();
        ui.colored_label(
            cor_severidade(vfsa_core::Severity::Warning),
            format!("{n} item(ns) foram analisados por uma versão anterior e não têm datas guardadas. Reanalise-os pelo Lote (Adicionar arquivos… ou Adicionar pasta…) para obtê-las."),
        );
        ui.collapsing("Itens sem datas", |ui| {
            egui::ScrollArea::vertical().id_salt("lt_sem_datas").max_height(90.0).show(ui, |ui| {
                for c in &dados.linha.sem_datas {
                    ui.add(egui::Label::new(RichText::new(c.as_str()).font(mono())).truncate());
                }
            });
        });
    }

    // --- incoerências ---
    if !dados.incoerencias.is_empty() {
        let atencao = dados.incoerencias.iter().filter(|i| !i.informativa).count();
        let titulo = format!("Incoerências e observações ({} para conferir, {} informativas)", atencao, dados.incoerencias.len() - atencao);
        egui::CollapsingHeader::new(titulo).id_salt("lt_incoerencias").default_open(atencao > 0).show(ui, |ui| {
            ui.weak("Observações sobre as datas de cada arquivo, com explicações possíveis; não indicam por si sós adulteração. Clique para ver só as datas do item.");
            egui::ScrollArea::vertical().id_salt("lt_inc_lista").max_height(110.0).auto_shrink([false, true]).show(ui, |ui| {
                for i in &dados.incoerencias {
                    let marca = if i.informativa { "·" } else { "!" };
                    let cor = if i.informativa { ui.visuals().weak_text_color() } else { cor_severidade(vfsa_core::Severity::Warning) };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(marca).color(cor).strong());
                        let r = ui.add(egui::Label::new(format!("{}: {}", i.nome, i.texto)).sense(Sense::click()).truncate());
                        if r.on_hover_text(format!("{}\n\n{}\n(clique para filtrar este item)", i.caminho, i.texto)).clicked() {
                            acao = Some(Acao::FiltrarItem(i.caminho.clone()));
                        }
                    });
                }
            });
        });
    }

    // --- linhas visíveis (recalculadas só quando algo muda) ---
    {
        let e = &mut st.lote.linha_tempo;
        let precisa = e.visao.as_ref().is_none_or(|v| v.criterio != e.criterio || v.geracao != e.geracao);
        if precisa {
            let linhas = selecionar(&dados.linha.entradas, &e.criterio);
            let (mut interna, mut sistema, mut ri, mut rs) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            for &i in &linhas {
                let d = &dados.linha.entradas[i].data;
                let Some(x) = d.instante.filter(|_| !d.nao_preenchida) else { continue };
                if d.fonte == Fonte::SistemaDeArquivos {
                    sistema.push([x as f64, 0.0]);
                    rs.push(i);
                } else {
                    interna.push([x as f64, 1.0]);
                    ri.push(i);
                }
            }
            e.versao_visao += 1;
            e.visao = Some(Visao { criterio: e.criterio.clone(), geracao: e.geracao, versao: e.versao_visao, linhas, interna, sistema, ref_interna: ri, ref_sistema: rs });
        }
    }
    let e = &mut st.lote.linha_tempo;
    let Some(visao) = e.visao.as_ref() else { return };
    ui.weak(format!("{} de {} data(s) exibidas", visao.linhas.len(), dados.linha.entradas.len()));

    // --- faixa gráfica ---
    let mut clicada: Option<usize> = None;
    if !e.sem_faixa && !(visao.interna.is_empty() && visao.sistema.is_empty()) {
        ui.horizontal(|ui| {
            for (cor, t) in [(COR_INTERNA, "interna ao arquivo"), (COR_SISTEMA, "sistema de arquivos (menos confiável)")] {
                let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 14.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, cor);
                ui.weak(t);
                ui.add_space(8.0);
            }
            ui.weak("Horas locais sem fuso aparecem como se fossem UTC. Clique em um ponto para ir à linha da tabela.");
        });
        let (interna, sistema) = (&visao.interna, &visao.sistema);
        let r = Plot::new(("lt_faixa", visao.versao))
            .height(ALTURA_FAIXA)
            .show_axes([true, false])
            .show_grid([true, false])
            .allow_scroll(false)
            .allow_drag([true, false])
            .allow_zoom([true, false])
            .include_y(-0.7)
            .include_y(1.7)
            .x_axis_formatter(|m, intervalo| formatar_eixo(m.value, intervalo.end() - intervalo.start()))
            .label_formatter(|_| None)
            .show(ui, |pu| {
                if !sistema.is_empty() {
                    pu.points(Points::new("sistema de arquivos", sistema.clone()).color(COR_SISTEMA).radius(3.0).filled(true));
                }
                if !interna.is_empty() {
                    pu.points(Points::new("interna", interna.clone()).color(COR_INTERNA).radius(3.0).filled(true));
                }
                if !pu.response().clicked() {
                    return None;
                }
                let pc = pu.pointer_coordinate()?;
                let [ppx, ppy] = pu.transform().dpos_dvalue();
                let mut melhor: Option<(f64, bool, usize)> = None;
                for (lista, interno) in [(interna, true), (sistema, false)] {
                    for (k, p) in lista.iter().enumerate() {
                        let d = ((p[0] - pc.x) * ppx).hypot((p[1] - pc.y) * ppy.abs());
                        if d <= 14.0 && melhor.is_none_or(|m| d < m.0) {
                            melhor = Some((d, interno, k));
                        }
                    }
                }
                melhor.map(|(_, interno, k)| (interno, k))
            });
        if let Some((interno, k)) = r.inner {
            clicada = Some(if interno { visao.ref_interna[k] } else { visao.ref_sistema[k] });
        }
    }
    if let Some(i) = clicada {
        e.selecionada = Some(i);
        e.rolar_para = visao.linhas.iter().position(|&l| l == i);
    }
    ui.separator();

    if dados.linha.entradas.is_empty() {
        ui.weak("Nenhuma data declarada que o VFSA saiba ler.");
    } else if visao.linhas.is_empty() {
        ui.weak("Nenhuma data corresponde ao filtro.");
    } else {
        tabela(ui, e, &dados, &mut acao);
    }

    match acao {
        Some(Acao::FiltrarItem(c)) => st.lote.linha_tempo.criterio.item = Some(c),
        Some(Acao::Abrir(caminho, offset)) => {
            let p = PathBuf::from(caminho);
            st.lote.linha_tempo.pendente = Some((p.clone(), offset));
            st.abrir(&ctx, p);
            st.focar_aba = Some(Tab::Estrutura);
            resolver_pendente(st);
        }
        Some(Acao::Exportar) => exportar(st, &dados, com_caso),
        None => {}
    }
}

fn triangulo(ui: &mut Ui, crescente: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, ALTURA_LINHA), Sense::hover());
    let (c, r) = (rect.center(), 4.0);
    let pts = if crescente {
        vec![egui::pos2(c.x - r, c.y + r * 0.5), egui::pos2(c.x + r, c.y + r * 0.5), egui::pos2(c.x, c.y - r * 0.7)]
    } else {
        vec![egui::pos2(c.x - r, c.y - r * 0.5), egui::pos2(c.x + r, c.y - r * 0.5), egui::pos2(c.x, c.y + r * 0.7)]
    };
    ui.painter().add(egui::Shape::convex_polygon(pts, ui.visuals().text_color(), egui::Stroke::NONE));
}

fn tabela(ui: &mut Ui, e: &mut EstadoLinhaTempo, dados: &Dados, acao: &mut Option<Acao>) {
    let EstadoLinhaTempo { visao, criterio, selecionada, rolar_para, .. } = e;
    let Some(visao) = visao.as_ref() else { return };
    let entradas = &dados.linha.entradas;
    let mut cabecalho: Option<ColT> = None;
    let mut nova: Option<usize> = None;
    let mut tabela = TableBuilder::new(ui)
        .id_salt("lt_tabela")
        .striped(true)
        .resizable(true)
        .sense(Sense::click())
        .cell_layout(egui::Layout::left_to_right(Align::Center))
        .column(Column::initial(240.0).at_least(80.0).clip(true))
        .column(Column::initial(210.0).at_least(60.0).clip(true))
        .column(Column::initial(120.0).at_least(60.0).clip(true))
        .column(Column::initial(170.0).at_least(60.0).clip(true))
        .column(Column::remainder().at_least(80.0).clip(true));
    if let Some(l) = rolar_para.take() {
        tabela = tabela.scroll_to_row(l, Some(Align::Center));
    }
    tabela
        .header(ALTURA_LINHA + 2.0, |mut h| {
            for c in ColT::TODAS {
                h.col(|ui| {
                    let r = ui.add(egui::Label::new(RichText::new(c.titulo()).strong()).truncate().sense(Sense::click()));
                    if let Some((oc, asc)) = criterio.ordem {
                        if oc == c {
                            triangulo(ui, asc);
                        }
                    }
                    if r.on_hover_text("Clique para ordenar").clicked() {
                        cabecalho = Some(c);
                    }
                });
            }
        })
        .body(|body| {
            body.rows(ALTURA_LINHA, visao.linhas.len(), |mut row| {
                let i = visao.linhas[row.index()];
                let en = &entradas[i];
                let d = &en.data;
                let sistema = d.fonte == Fonte::SistemaDeArquivos;
                row.set_selected(*selecionada == Some(i));
                row.col(|ui| {
                    let t = texto_instante(d);
                    let mut rt = RichText::new(t).font(mono());
                    if sistema || d.instante.is_none() {
                        rt = rt.weak();
                    }
                    if sistema {
                        rt = rt.italics();
                    }
                    ui.add(egui::Label::new(rt).truncate()).on_hover_ui(|ui| dica_instante(ui, en));
                });
                row.col(|ui| {
                    ui.add(egui::Label::new(d.rotulo.as_str()).truncate()).on_hover_text(if d.nota.is_empty() { d.local() } else { format!("{}\n{}", d.local(), d.nota) });
                });
                row.col(|ui| {
                    let (m, _) = ui.allocate_exact_size(egui::vec2(12.0, ALTURA_LINHA), Sense::hover());
                    ui.painter().circle_filled(m.center(), 4.0, if sistema { COR_SISTEMA } else { COR_INTERNA });
                    let r = if sistema { ui.add(egui::Label::new(RichText::new("sistema de arquivos").italics().weak()).truncate()) } else { ui.add(egui::Label::new("interna").truncate()) };
                    r.on_hover_text(if sistema {
                        "Data do sistema de arquivos: a fonte menos confiável; muda com cópias, extração de arquivos compactados e ferramentas."
                    } else {
                        "Data declarada dentro do arquivo."
                    });
                });
                row.col(|ui| {
                    ui.add(egui::Label::new(en.nome.as_str()).truncate()).on_hover_text(en.caminho.as_str());
                });
                row.col(|ui| {
                    if !d.texto.is_empty() {
                        let t: String = d.texto.chars().take(300).map(|c| if c.is_control() { ' ' } else { c }).collect();
                        ui.add(egui::Label::new(RichText::new(t).font(mono())).truncate());
                    }
                });
                let resp = row.response();
                if resp.clicked() || resp.secondary_clicked() {
                    nova = Some(i);
                }
                if resp.double_clicked() {
                    *acao = Some(Acao::Abrir(en.caminho.clone(), if sistema { None } else { d.offset }));
                }
                resp.context_menu(|ui| {
                    if ui.button("Abrir no analisador").clicked() {
                        *acao = Some(Acao::Abrir(en.caminho.clone(), if sistema { None } else { d.offset }));
                        ui.close();
                    }
                    if ui.button("Mostrar só as datas deste item").clicked() {
                        *acao = Some(Acao::FiltrarItem(en.caminho.clone()));
                        ui.close();
                    }
                    if ui.button("Copiar texto da data").clicked() {
                        ui.ctx().copy_text(texto_instante(d));
                        ui.close();
                    }
                });
            });
        });
    if nova.is_some() {
        *selecionada = nova;
    }
    if let Some(c) = cabecalho {
        criterio.ordem = match criterio.ordem {
            Some((oc, asc)) if oc == c => Some((oc, !asc)),
            _ => Some((c, true)),
        };
    }
}

fn dica_instante(ui: &mut Ui, e: &EntradaDaLinha) {
    let d = &e.data;
    ui.label(RichText::new(d.rotulo.as_str()).strong());
    ui.label(format!("Arquivo: {}", e.caminho));
    ui.label(format!("Onde: {}", d.local()));
    if let Some(o) = d.offset {
        ui.label(format!("Offset: 0x{o:08X}"));
    }
    ui.label(format!("Texto no arquivo: {}", d.texto));
    if let Some(i) = d.instante {
        ui.label(format!("Instante (ISO 8601): {}", util::iso_utc(i)));
        ui.label(format!("Referência de fuso: {}", d.fuso.rotulo()));
    }
    ui.label(format!("Precisão: {}", format!("{:?}", d.precisao).to_lowercase()));
    if !d.nota.is_empty() {
        ui.label(format!("Observação: {}", d.nota));
    }
    ui.weak("Duplo clique abre o arquivo no analisador (e seleciona o campo, se houver offset).");
}

/// Conclui "abrir e selecionar" quando o arquivo termina de carregar.
pub fn resolver_pendente(st: &mut AppState) {
    let Some((p, offset)) = st.lote.linha_tempo.pendente.clone() else { return };
    let achado = st.entries.iter().find(|e| e.path() == p).map(|e| match e {
        Entry::Pronto(d) => Some(Some(d.id)),
        Entry::Carregando { .. } => Some(None),
        Entry::Falhou { .. } => None,
    });
    match achado {
        Some(Some(Some(id))) => {
            st.lote.linha_tempo.pendente = None;
            st.active = Some(id);
            if let (Some(o), Some(d)) = (offset, st.doc_ativo()) {
                d.select_offset(o, Panel::Barra);
            }
        }
        Some(Some(None)) => {}
        _ => st.lote.linha_tempo.pendente = None,
    }
}

fn exportar(st: &mut AppState, dados: &Dados, com_caso: bool) {
    let base: String = match (&st.lote.caso, dados.linha.entradas.first()) {
        (Some(c), _) => c.meta.numero.trim().chars().map(|ch| if ch.is_alphanumeric() || matches!(ch, '-' | '_') { ch } else { '_' }).collect(),
        (None, Some(e)) => e.nome.chars().map(|ch| if ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.') { ch } else { '_' }).collect(),
        _ => String::new(),
    };
    let sugestao = if base.is_empty() { "linha_do_tempo_vfsa.csv".to_string() } else { format!("datas_{base}.csv") };
    let mut dlg = rfd::FileDialog::new().set_title("Exportar linha do tempo").add_filter("CSV (.csv)", &["csv"]).set_file_name(sugestao);
    if let Some(d) = st.lote.dir_export.clone().or_else(crate::app::pasta_documentos) {
        dlg = dlg.set_directory(d);
    }
    let Some(escolhido) = dlg.save_file() else { return };
    let Some(destino) = st.destino_aceito(&escolhido, &[]) else { return };
    st.lote.dir_export = destino.parent().map(|p| p.to_path_buf());
    if let Err(e) = vfsa_batch::saida::gravar_bytes(&destino, datas::csv(&dados.linha).as_bytes(), true) {
        st.erro("Erro ao exportar CSV", e);
        return;
    }
    if !com_caso {
        return;
    }
    let Some(c) = &st.lote.caso else { return };
    let r = c.caso.registrar(
        "datas_exportadas",
        serde_json::json!({ "destino": destino.display().to_string(), "datas": dados.linha.entradas.len(), "sem_datas": dados.linha.sem_datas.len() }),
    );
    if let Err(e) = r {
        st.erro("Erro ao registrar a exportação", format!("O CSV foi gravado em '{}', mas o registro de auditoria falhou:\n{e}", destino.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vfsa_batch::datas::Papel;

    fn data(rotulo: &str, fonte: Fonte, instante: Option<i64>) -> DataRegistrada {
        DataRegistrada {
            rotulo: rotulo.into(),
            fonte,
            papel: Papel::Outra,
            conjunto: String::new(),
            caminho: "moov/mvhd".into(),
            campo: "creation_time".into(),
            offset: Some(0x20),
            texto: "texto".into(),
            instante,
            fuso: Fuso::Utc,
            precisao: Precisao::Segundo,
            nao_preenchida: false,
            nota: String::new(),
        }
    }

    fn entrada(arq: &str, d: DataRegistrada) -> EntradaDaLinha {
        EntradaDaLinha { caminho: format!("/p/{arq}"), nome: arq.into(), sha256: String::new(), data: d }
    }

    #[test]
    fn datas_civis() {
        assert_eq!(civil_de_dias(0), (1970, 1, 1));
        assert_eq!(civil_de_dias(-1), (1969, 12, 31));
        assert_eq!(civil_de_dias(19_782), (2024, 2, 29));
        // Confere com a formatação ISO da própria biblioteca em vários instantes.
        for s in [0_i64, 951_782_400, 1_700_000_000, 1_796_653_025, -2_082_844_800, 4_102_444_799] {
            let (a, m, d) = civil_de_dias(s.div_euclid(86_400));
            assert!(util::iso_utc(s).starts_with(&format!("{a:04}-{m:02}-{d:02}T")), "{s}");
        }
    }

    #[test]
    fn formato_do_instante_e_do_fuso() {
        let s = 1_796_653_025; // 2026-12-07 14:17:05 UTC
        assert_eq!(formatar_instante(s, Fuso::Utc, Precisao::Segundo), "07/12/2026 14:17:05 UTC");
        assert_eq!(formatar_instante(s, Fuso::Local, Precisao::Segundo), "07/12/2026 14:17:05 (hora local, sem fuso)");
        // Deslocamento declarado: o relógio mostrado é o do arquivo (UTC-03:00 -> 11:17:05).
        assert_eq!(formatar_instante(s, Fuso::Deslocamento(-180), Precisao::Segundo), "07/12/2026 11:17:05 UTC-03:00");
        assert_eq!(formatar_instante(s, Fuso::Deslocamento(330), Precisao::Segundo), "07/12/2026 19:47:05 UTC+05:30");
        assert_eq!(formatar_instante(s, Fuso::Utc, Precisao::Minuto), "07/12/2026 14:17 UTC");
        assert_eq!(formatar_instante(s - 14 * 3600 - 17 * 60 - 5, Fuso::Utc, Precisao::Dia), "07/12/2026 UTC");
        // Antes de 1970 e na virada de dia por causa do deslocamento.
        assert_eq!(formatar_instante(-1, Fuso::Utc, Precisao::Segundo), "31/12/1969 23:59:59 UTC");
        assert_eq!(formatar_instante(0, Fuso::Deslocamento(-60), Precisao::Segundo), "31/12/1969 23:00:00 UTC-01:00");
        let mut d = data("x", Fonte::Estrutura, None);
        assert_eq!(texto_instante(&d), "(texto não interpretado como data)");
        d.nao_preenchida = true;
        assert_eq!(texto_instante(&d), "(não preenchida)");
    }

    fn amostra() -> Vec<EntradaDaLinha> {
        vec![
            entrada("b.mp4", data("Criação do filme", Fonte::Estrutura, Some(300))),
            entrada("a.mp4", data("Modificação no sistema de arquivos", Fonte::SistemaDeArquivos, Some(100))),
            entrada("a.mp4", data("Captura (Exif)", Fonte::Estrutura, Some(200))),
            entrada("b.mp4", {
                let mut d = data("Data vazia", Fonte::Estrutura, None);
                d.nao_preenchida = true;
                d
            }),
        ]
    }

    #[test]
    fn filtros_da_linha_do_tempo() {
        let e = amostra();
        let todos = Criterio::default();
        assert_eq!(selecionar(&e, &todos), [0, 1, 2, 3]);
        let c = Criterio { ocultar_sistema: true, ..Default::default() };
        assert_eq!(selecionar(&e, &c), [0, 2, 3]);
        let c = Criterio { ocultar_vazias: true, ..Default::default() };
        assert_eq!(selecionar(&e, &c), [0, 1, 2]);
        let c = Criterio { item: Some("/p/a.mp4".into()), ..Default::default() };
        assert_eq!(selecionar(&e, &c), [1, 2]);
        // Texto: rótulo, arquivo ou instante formatado, sem diferenciar maiúsculas.
        let c = Criterio { filtro: "EXIF".into(), ..Default::default() };
        assert_eq!(selecionar(&e, &c), [2]);
        let c = Criterio { filtro: "b.mp4".into(), ..Default::default() };
        assert_eq!(selecionar(&e, &c), [0, 3]);
        let c = Criterio { filtro: "01/01/1970 00:05".into(), ..Default::default() };
        assert_eq!(selecionar(&e, &c), [0]);
        let c = Criterio { filtro: "inexistente".into(), ..Default::default() };
        assert!(selecionar(&e, &c).is_empty());
    }

    #[test]
    fn ordenacao_da_linha_do_tempo() {
        let e = amostra();
        let por = |col, asc| selecionar(&e, &Criterio { ordem: Some((col, asc)), ..Default::default() });
        assert_eq!(por(ColT::Instante, true), [1, 2, 0, 3]);
        // Decrescente: a data sem instante continua no fim.
        assert_eq!(por(ColT::Instante, false), [0, 2, 1, 3]);
        assert_eq!(por(ColT::Arquivo, true), [1, 2, 0, 3]);
        assert_eq!(por(ColT::Arquivo, false), [0, 3, 1, 2]);
        // Interna antes do sistema de arquivos; estável.
        assert_eq!(por(ColT::Fonte, true), [0, 2, 3, 1]);
        assert_eq!(por(ColT::Fonte, false), [1, 0, 2, 3]);
        assert_eq!(por(ColT::Rotulo, true), [2, 0, 3, 1]);
    }

    #[test]
    fn incoerencias_por_item() {
        // Criação posterior à modificação no mesmo conjunto: observação do item "a".
        let mut cria = data("Criação do filme (mvhd)", Fonte::Estrutura, Some(1_700_100_000));
        cria.papel = Papel::Criacao;
        cria.conjunto = "moov/mvhd".into();
        let mut modif = data("Modificação do filme (mvhd)", Fonte::Estrutura, Some(1_700_000_000));
        modif.papel = Papel::Modificacao;
        modif.conjunto = "moov/mvhd".into();
        let linha = LinhaDoTempo {
            entradas: vec![
                entrada("a.mp4", cria),
                entrada("a.mp4", modif),
                entrada("b.mp4", data("Captura", Fonte::Estrutura, Some(1_700_000_000))),
            ],
            sem_datas: vec![],
        };
        let inc = incoerencias_dos_itens(&linha, 1_800_000_000);
        assert!(!inc.is_empty());
        assert!(inc.iter().all(|i| i.caminho == "/p/a.mp4" && i.nome == "a.mp4"));
        assert!(inc.iter().any(|i| !i.informativa));
        // Sem datas incoerentes, nada a listar.
        let ok = LinhaDoTempo { entradas: vec![entrada("b.mp4", data("Captura", Fonte::Estrutura, Some(1_700_000_000)))], sem_datas: vec![] };
        assert!(incoerencias_dos_itens(&ok, 1_800_000_000).is_empty());
    }

    #[test]
    fn rotulo_do_eixo() {
        assert_eq!(formatar_eixo(1_796_653_025.0, 10.0 * 86_400.0), "07/12/2026");
        assert_eq!(formatar_eixo(1_796_653_025.0, 3600.0), "07/12/2026 14:17");
        assert_eq!(formatar_eixo(f64::NAN, 1.0), "");
    }
}
