//! Extração: bytes de um nó, campo ou intervalo; trechos do `mdat` que o
//! índice não referencia, recuperados como fluxo Annex B; trilha de vídeo
//! exportada como Annex B. A gravação roda em segundo plano, num temporário
//! renomeado só no sucesso; o destino segue a política de `vfsa_batch::saida`
//! (nunca na pasta de uma evidência nem em subpasta dela), e a extração entra
//! na auditoria do caso que estava aberto quando começou.
//!
//! Também aqui: `AppState::protegidos` e `AppState::destino_aceito`, usados
//! por todas as exportações da interface.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use eframe::egui::{self, Id, RichText, Ui};
use sha2::{Digest, Sha256};
use vfsa_batch::{saida, Caso};
use vfsa_core::extracao::{self, Intervalo, RelatorioExportacao, RelatorioRecuperacao};

use crate::app::{active_doc, pasta_documentos, AppState};
use crate::document::{format_offset, Loaded};
use crate::panels::{cor_severidade, mono};

pub const AVISO_RECUPERACAO: &str = "O fluxo recuperado pode não ser reproduzível se faltar quadro-chave no trecho. Recuperar zero unidades NAL não prova ausência de conteúdo residual: o trecho pode ter outro formato ou estar fragmentado.";

/// Pedido feito por um painel (Estrutura, Hex), atendido fora do dock.
pub enum Pedido {
    /// Salvar já o intervalo (escolhendo o destino).
    Intervalo { doc: u64, offset: u64, tamanho: u64 },
    /// Abrir o formulário de intervalo preenchido.
    Formulario { doc: u64, offset: u64, tamanho: u64 },
}

enum Form {
    Intervalo { doc: u64, offset: String, tamanho: String, erro: Option<String> },
    Recuperar { doc: u64, trechos: usize, bytes: u64 },
    Trilha { doc: u64, trilha: String, erro: Option<String> },
}

#[derive(Clone)]
enum Tipo {
    Intervalo { offset: u64, tamanho: u64 },
    Recuperar,
    Trilha(Option<u64>),
}

enum Detalhe {
    Intervalo { offset: u64, tamanho: u64 },
    Recuperacao(RelatorioRecuperacao),
    Exportacao(RelatorioExportacao),
}

struct Concluido {
    evidencia: PathBuf,
    sha_evidencia: Option<String>,
    destino: PathBuf,
    sha256: String,
    bytes: u64,
    detalhe: Detalhe,
    /// Resultado do registro na auditoria do caso (`None`: sem caso aberto).
    auditoria: Option<Result<String, String>>,
}

struct Job {
    rx: Receiver<Result<Concluido, String>>,
    destino: PathBuf,
    cancelar: Arc<AtomicBool>,
}

/// Caso aberto ao iniciar a extração: (pasta, rótulo). O registro vai para ele,
/// mesmo que outro caso seja aberto depois.
type CasoDaExtracao = Option<(PathBuf, String)>;

const CANCELADA: &str = "Extração cancelada pelo usuário.";

#[derive(Default)]
pub struct EstadoExtracao {
    pub pedido: Option<Pedido>,
    form: Option<Form>,
    job: Option<Job>,
    concluido: Option<Concluido>,
    /// Trechos não referenciados do documento (por id), calculados uma vez.
    trechos: Option<(u64, Result<Vec<Intervalo>, String>)>,
    /// Última pasta de destino nesta sessão.
    dir: Option<PathBuf>,
}

impl EstadoExtracao {
    pub fn ocupado(&self) -> bool {
        self.job.is_some()
    }
}

impl AppState {
    /// Arquivos que nenhuma saída pode atingir (nem a pasta deles, nem
    /// subpastas): os abertos na interface, `extra` e os itens do caso aberto.
    pub fn protegidos(&self, extra: &[&Path]) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = extra.iter().map(|p| p.to_path_buf()).collect();
        v.extend(self.entries.iter().map(|e| e.path()));
        v.extend(self.lote.analises.iter().map(|a| PathBuf::from(&a.caminho)));
        v
    }

    /// Confere o destino escolhido no diálogo com a política de saídas
    /// (`vfsa_batch::saida`); a recusa vira janela de erro.
    pub fn destino_aceito(&mut self, escolhido: &Path, extra: &[&Path]) -> Option<PathBuf> {
        match saida::destino_permitido(&self.protegidos(extra), escolhido) {
            Ok(d) => Some(d),
            Err(e) => {
                self.erro("Destino recusado", e);
                None
            }
        }
    }
}

/// Pede o destino ao usuário (diálogo de salvar) e confere a política de
/// saídas, com `evidencia` protegida; recusas viram janela de erro.
pub fn escolher_destino(st: &mut AppState, evidencia: &Path, titulo: &str, nome: &str, filtro: (&str, &[&str])) -> Option<PathBuf> {
    let mut dlg = rfd::FileDialog::new().set_title(titulo).set_file_name(nome).add_filter(filtro.0, filtro.1);
    if let Some(d) = st.extrair.dir.clone().or_else(pasta_documentos) {
        dlg = dlg.set_directory(d);
    }
    let escolhido = dlg.save_file()?;
    let d = st.destino_aceito(&escolhido, &[evidencia])?;
    st.extrair.dir = d.parent().map(Path::to_path_buf);
    Some(d)
}

fn radical(p: &Path) -> String {
    p.file_stem().map_or_else(|| "evidencia".into(), |s| s.to_string_lossy().into_owned())
}

/// Extensão do fluxo elementar da primeira trilha de vídeo (H.265 se houver `hvcC`).
fn extensao_video(l: &Loaded) -> &'static str {
    let moov = l.parsed.root.iter().find(|n| n.name == "moov");
    let mut h265 = false;
    if let Some(m) = moov {
        m.walk(&mut |n, _| h265 |= n.name == "hvcC");
    }
    if h265 {
        "h265"
    } else {
        "h264"
    }
}

/// Itens do menu Ferramentas.
pub fn menu(ui: &mut Ui, st: &mut AppState) {
    let ocupado = st.extrair.ocupado();
    let dica = "Aguarde a extração em andamento.";
    let doc = st.doc_ativo().map(|d| (d.id, d.loaded.clone(), d.selection.range.clone()));
    let Some((id, loaded, sel)) = doc else {
        ui.add_enabled(false, egui::Button::new("Salvar intervalo de bytes…")).on_disabled_hover_text("Abra um arquivo.");
        ui.add_enabled(false, egui::Button::new("Recuperar quadros não referenciados…")).on_disabled_hover_text("Abra um arquivo.");
        ui.add_enabled(false, egui::Button::new("Exportar trilha de vídeo (Annex B)…")).on_disabled_hover_text("Abra um arquivo.");
        return;
    };
    if ui.add_enabled(!ocupado, egui::Button::new("Salvar intervalo de bytes…")).on_disabled_hover_text(dica).clicked() {
        let r = sel.unwrap_or(0..0);
        st.extrair.pedido = Some(Pedido::Formulario { doc: id, offset: r.start, tamanho: r.end - r.start });
        ui.close();
    }
    if st.extrair.trechos.as_ref().map(|t| t.0) != Some(id) {
        st.extrair.trechos = Some((id, extracao::intervalos_nao_referenciados(&loaded.parsed).map_err(|e| e.to_string())));
    }
    let (habilitado, dica_rec) = match &st.extrair.trechos.as_ref().unwrap().1 {
        Ok(v) if v.is_empty() => (false, "O índice referencia todo o conteúdo do mdat (ou o arquivo não é MP4/MOV).".to_string()),
        Ok(v) => (!ocupado, format!("{} trecho(s), {} bytes fora do índice.", v.len(), v.iter().map(|i| i.tamanho).sum::<u64>())),
        Err(e) => (false, e.clone()),
    };
    let r = ui.add_enabled(habilitado, egui::Button::new("Recuperar quadros não referenciados…"));
    let r = if habilitado { r.on_hover_text(&dica_rec) } else { r.on_disabled_hover_text(if ocupado { dica } else { dica_rec.as_str() }) };
    if r.clicked() {
        if let Some((_, Ok(v))) = &st.extrair.trechos {
            st.extrair.form = Some(Form::Recuperar { doc: id, trechos: v.len(), bytes: v.iter().map(|i| i.tamanho).sum() });
        }
        ui.close();
    }
    if ui.add_enabled(!ocupado, egui::Button::new("Exportar trilha de vídeo (Annex B)…")).on_disabled_hover_text(dica).clicked() {
        st.extrair.form = Some(Form::Trilha { doc: id, trilha: String::new(), erro: None });
        ui.close();
    }
}

/// Atende pedidos, recolhe o trabalho e mostra as janelas da extração.
pub fn janelas(ctx: &egui::Context, st: &mut AppState) {
    let ids: Vec<u64> = st.entries.iter().map(|e| e.id()).collect();
    if st.extrair.trechos.as_ref().is_some_and(|t| !ids.contains(&t.0)) {
        st.extrair.trechos = None;
    }
    crate::panels::quadros::atender(st);
    match st.extrair.pedido.take() {
        Some(Pedido::Intervalo { doc, offset, tamanho }) if !st.extrair.ocupado() => {
            iniciar_com_destino(ctx, st, doc, Tipo::Intervalo { offset, tamanho });
        }
        Some(Pedido::Formulario { doc, offset, tamanho }) => {
            st.extrair.form = Some(Form::Intervalo { doc, offset: format!("0x{offset:X}"), tamanho: tamanho.to_string(), erro: None });
        }
        Some(Pedido::Intervalo { .. }) => st.erro("Extração", "Aguarde a extração em andamento terminar.".into()),
        None => {}
    }
    sondar(st);
    formulario(ctx, st);
    if let Some(j) = &st.extrair.job {
        egui::Window::new("Extraindo…").id(Id::unique("extracao_andamento")).collapsible(false).resizable(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("Gravando {}", j.destino.display()));
            });
            let cancelando = j.cancelar.load(Ordering::Relaxed);
            if ui.add_enabled(!cancelando, egui::Button::new(if cancelando { "Cancelando…" } else { "Cancelar" })).clicked() {
                j.cancelar.store(true, Ordering::Relaxed);
            }
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    janela_resultado(ctx, st);
}

fn formulario(ctx: &egui::Context, st: &mut AppState) {
    let Some(mut form) = st.extrair.form.take() else { return };
    let mut fechar = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let mut iniciar: Option<(u64, Tipo)> = None;
    let id = Id::unique("extracao_form");
    match &mut form {
        Form::Intervalo { doc, offset, tamanho, erro } => {
            egui::Window::new("Salvar intervalo de bytes").id(id).collapsible(false).resizable(false).show(ctx, |ui| {
                egui::Grid::new("grade_intervalo").num_columns(2).show(ui, |ui| {
                    ui.label("Offset:");
                    ui.add(egui::TextEdit::singleline(offset).desired_width(160.0).font(mono()).hint_text("0x… ou decimal"));
                    ui.end_row();
                    ui.label("Tamanho (bytes):");
                    ui.add(egui::TextEdit::singleline(tamanho).desired_width(160.0).font(mono()).hint_text("0x… ou decimal"));
                    ui.end_row();
                });
                if let Some(e) = erro {
                    ui.colored_label(cor_severidade(vfsa_core::Severity::Error), e.as_str());
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button("Escolher destino…").clicked() {
                        match (crate::search::parse_offset(offset), crate::search::parse_offset(tamanho)) {
                            (Ok(o), Ok(t)) if t > 0 => iniciar = Some((*doc, Tipo::Intervalo { offset: o, tamanho: t })),
                            (Ok(_), Ok(_)) => *erro = Some("O tamanho deve ser maior que zero.".into()),
                            (Err(e), _) => *erro = Some(e),
                            (_, Err(_)) => *erro = Some(format!("Tamanho inválido: '{}'.", tamanho.trim())),
                        }
                    }
                    if ui.button("Cancelar").clicked() {
                        fechar = true;
                    }
                });
            });
        }
        Form::Recuperar { doc, trechos, bytes } => {
            egui::Window::new("Recuperar quadros não referenciados").id(id).collapsible(false).default_width(480.0).show(ctx, |ui| {
                ui.label(format!(
                    "{trechos} trecho(s) do mdat, {bytes} bytes ({}), não são referenciados pelo índice de amostras.",
                    crate::app::tamanho_humano(*bytes)
                ));
                ui.label("Em cada trecho são procuradas unidades NAL coerentes com a trilha de vídeo; as encontradas são gravadas como fluxo Annex B, precedidas dos conjuntos de parâmetros (SPS/PPS) da trilha.");
                ui.add_space(4.0);
                ui.label(RichText::new(AVISO_RECUPERACAO).weak());
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Escolher destino…").clicked() {
                        iniciar = Some((*doc, Tipo::Recuperar));
                    }
                    if ui.button("Cancelar").clicked() {
                        fechar = true;
                    }
                });
            });
        }
        Form::Trilha { doc, trilha, erro } => {
            egui::Window::new("Exportar trilha de vídeo (Annex B)").id(id).collapsible(false).resizable(false).show(ctx, |ui| {
                ui.label("Grava as amostras de uma trilha H.264/H.265 do MP4/MOV como fluxo elementar,\ncom os conjuntos de parâmetros no início.");
                ui.horizontal(|ui| {
                    ui.label("Trilha (track_ID):");
                    ui.add(egui::TextEdit::singleline(trilha).desired_width(80.0).hint_text("primeira"));
                });
                if let Some(e) = erro {
                    ui.colored_label(cor_severidade(vfsa_core::Severity::Error), e.as_str());
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button("Escolher destino…").clicked() {
                        let t = trilha.trim();
                        if t.is_empty() {
                            iniciar = Some((*doc, Tipo::Trilha(None)));
                        } else {
                            match t.parse::<u64>() {
                                Ok(n) => iniciar = Some((*doc, Tipo::Trilha(Some(n)))),
                                Err(_) => *erro = Some(format!("Trilha inválida: '{t}'.")),
                            }
                        }
                    }
                    if ui.button("Cancelar").clicked() {
                        fechar = true;
                    }
                });
            });
        }
    }
    if let Some((doc, tipo)) = iniciar {
        if !iniciar_com_destino(ctx, st, doc, tipo) {
            st.extrair.form = Some(form);
        }
        return;
    }
    if !fechar {
        st.extrair.form = Some(form);
    }
}

/// Escolhe o destino e dispara a gravação. Devolve `false` se o usuário
/// cancelou ou o destino foi recusado.
fn iniciar_com_destino(ctx: &egui::Context, st: &mut AppState, doc: u64, tipo: Tipo) -> bool {
    let Some(d) = active_doc(&mut st.entries, Some(doc)) else { return true };
    let loaded = d.loaded.clone();
    let sha_evidencia = d.sha256().map(str::to_owned);
    let evidencia = loaded.evidence.path.clone();
    let base = radical(&evidencia);
    let ext = extensao_video(&loaded);
    let (titulo, nome, filtro): (&str, String, (&str, &[&str])) = match &tipo {
        Tipo::Intervalo { offset, tamanho } => ("Salvar bytes", format!("{base}_0x{offset:X}_{tamanho}.bin"), ("Dados binários (.bin)", &["bin"])),
        Tipo::Recuperar => ("Salvar quadros recuperados", format!("{base}_nao_referenciados.{ext}"), ("Fluxo Annex B (.h264, .h265)", &["h264", "h265", "264", "265"])),
        Tipo::Trilha(t) => (
            "Exportar trilha de vídeo",
            format!("{base}_trilha{}.{ext}", t.map(|n| format!("_{n}")).unwrap_or_default()),
            ("Fluxo Annex B (.h264, .h265)", &["h264", "h265", "264", "265"]),
        ),
    };
    let Some(destino) = escolher_destino(st, &evidencia, titulo, &nome, filtro) else { return false };
    let caso: CasoDaExtracao = st.lote.caso.as_ref().map(|c| (c.caso.dir.clone(), st.lote.rotulo_caso().unwrap_or_default()));
    let cancelar = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let c = ctx.clone();
    let (alvo, cancelar_t) = (destino.clone(), cancelar.clone());
    std::thread::spawn(move || {
        let _ = tx.send(executar(&loaded, tipo, &alvo, sha_evidencia, caso, &cancelar_t));
        c.request_repaint();
    });
    st.extrair.job = Some(Job { rx, destino, cancelar });
    // Fechar ou trocar o caso fica bloqueado até a extração terminar.
    st.lote.extraindo = true;
    true
}

/// Escreve no destino guardando o SHA-256 e a contagem do que foi escrito;
/// falha (interrompendo a extração) se `cancelar` for acionado.
struct ComHash<'a, W: Write> {
    w: W,
    h: Sha256,
    n: u64,
    cancelar: &'a AtomicBool,
}

impl<W: Write> Write for ComHash<'_, W> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if self.cancelar.load(Ordering::Relaxed) {
            return Err(io::Error::other(CANCELADA));
        }
        let n = self.w.write(b)?;
        self.h.update(&b[..n]);
        self.n += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

/// Grava a extração (o destino escolhido no diálogo, que já confirmou a
/// substituição, só é trocado no sucesso) e a registra na auditoria de `caso`.
fn executar(loaded: &Arc<Loaded>, tipo: Tipo, destino: &Path, sha_evidencia: Option<String>, caso: CasoDaExtracao, cancelar: &AtomicBool) -> Result<Concluido, String> {
    let dados = loaded.bytes();
    let parsed = &loaded.parsed;
    if let Tipo::Intervalo { offset, tamanho } = tipo {
        // Confere antes de criar o arquivo.
        extracao::extrair_intervalo(dados, offset, tamanho, &mut io::sink()).map_err(|e| e.to_string())?;
    }
    let (detalhe, h, n) = saida::gravar(destino, true, |f| {
        let mut w = ComHash { w: f, h: Sha256::new(), n: 0, cancelar };
        let d = match tipo {
            Tipo::Intervalo { offset, tamanho } => extracao::extrair_intervalo(dados, offset, tamanho, &mut w).map(|_| Detalhe::Intervalo { offset, tamanho }),
            Tipo::Recuperar => extracao::recuperar_nao_referenciados(dados, parsed, &mut w).map(Detalhe::Recuperacao),
            Tipo::Trilha(t) => extracao::exportar_trilha(dados, parsed, t, None, &mut w).map(Detalhe::Exportacao),
        };
        // O cancelamento pode chegar como erro de escrita, com outra redação.
        match d {
            _ if cancelar.load(Ordering::Relaxed) => Err(CANCELADA.to_string()),
            Err(e) => Err(e.to_string()),
            Ok(d) => Ok((d, w.h, w.n)),
        }
    })?;
    let mut c = Concluido {
        evidencia: loaded.evidence.path.clone(),
        sha_evidencia,
        destino: destino.to_path_buf(),
        sha256: format!("{:x}", h.finalize()),
        bytes: n,
        detalhe,
        auditoria: None,
    };
    c.auditoria = caso.map(|(dir, rotulo)| Caso::abrir(&dir).and_then(|k| k.registrar("extracao", detalhe_auditoria(&c))).map(|_| rotulo).map_err(|e| e.to_string()));
    Ok(c)
}

fn sondar(st: &mut AppState) {
    let Some(j) = &st.extrair.job else { return };
    let r = match j.rx.try_recv() {
        Ok(r) => r,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => Err("Falha interna durante a extração.".to_string()),
    };
    st.extrair.job = None;
    st.lote.extraindo = false;
    match r {
        Ok(c) => st.extrair.concluido = Some(c),
        Err(e) if e == CANCELADA => st.erro("Extração cancelada", "A extração foi cancelada; nenhum arquivo foi gravado ou substituído.".into()),
        Err(e) => st.erro("Erro na extração", e),
    }
}

/// Detalhe do registro da extração na auditoria do caso.
fn detalhe_auditoria(c: &Concluido) -> serde_json::Value {
    let (tipo, extra) = match &c.detalhe {
        Detalhe::Intervalo { offset, tamanho } => ("intervalo", serde_json::json!({ "offset": offset, "tamanho": tamanho })),
        Detalhe::Recuperacao(r) => (
            "nao_referenciados",
            serde_json::json!({
                "trilha": r.trilha, "codec": r.codec, "trechos": r.intervalos.len(),
                "unidades": r.intervalos.iter().map(|i| i.unidades).sum::<usize>(),
                "bytes_aproveitados": r.intervalos.iter().map(|i| i.aproveitados).sum::<u64>(),
            }),
        ),
        Detalhe::Exportacao(r) => ("trilha", serde_json::json!({ "trilha": r.trilha, "codec": r.codec, "amostras": r.amostras, "unidades": r.unidades })),
    };
    serde_json::json!({
        "tipo": tipo, "evidencia": c.evidencia.display().to_string(), "sha256_evidencia": c.sha_evidencia,
        "destino": c.destino.display().to_string(), "sha256": c.sha256, "bytes": c.bytes, "detalhe": extra,
    })
}

/// Linhas do relatório de uma extração concluída.
fn linhas_relatorio(c: &Concluido, hex: bool) -> Vec<String> {
    let mut l = Vec::new();
    match &c.detalhe {
        Detalhe::Intervalo { offset, tamanho } => l.push(format!("{tamanho} bytes a partir de {} copiados sem interpretação.", format_offset(*offset, hex))),
        Detalhe::Recuperacao(r) => {
            l.push(format!("Trilha {} ({}): {} conjunto(s) de parâmetros no início da saída.", r.trilha, r.codec, r.conjuntos_de_parametros));
            let (mut un, mut ap, mut de) = (0, 0, 0);
            for i in &r.intervalos {
                let tipos: Vec<String> = i.tipos.iter().map(|(t, n)| format!("{t} ×{n}")).collect();
                l.push(format!(
                    "{}  {} bytes: {} unidade(s) NAL{}; {} aproveitados, {} descartados; {}.",
                    format_offset(i.offset, hex),
                    i.tamanho,
                    i.unidades,
                    if tipos.is_empty() { String::new() } else { format!(" ({})", tipos.join(", ")) },
                    i.aproveitados,
                    i.descartados,
                    if i.quadro_chave { "com quadro-chave" } else { "sem quadro-chave" }
                ));
                (un, ap, de) = (un + i.unidades, ap + i.aproveitados, de + i.descartados);
            }
            l.push(format!("Total: {} trecho(s), {un} unidade(s) NAL, {ap} bytes aproveitados, {de} descartados.", r.intervalos.len()));
        }
        Detalhe::Exportacao(r) => {
            l.push(format!("Trilha {} ({}): {} amostra(s), {} unidade(s) NAL.", r.trilha, r.codec, r.amostras, r.unidades));
            if r.amostras_incoerentes > 0 {
                l.push(format!("{} amostra(s) com tamanhos de unidade incoerentes (lidas só em parte).", r.amostras_incoerentes));
            }
            if r.limitado {
                l.push("O detalhamento das amostras foi limitado: só as amostras detalhadas foram exportadas.".into());
            }
        }
    }
    l.push(String::new());
    l.push(format!("Arquivo analisado: {}", c.evidencia.display()));
    l.push(format!("Saída: {}  ({} bytes)", c.destino.display(), c.bytes));
    l.push(format!("SHA-256 da saída: {}", c.sha256));
    l
}

fn janela_resultado(ctx: &egui::Context, st: &mut AppState) {
    let Some(c) = &st.extrair.concluido else { return };
    let hex = st.prefs.hex;
    let mut aberta = true;
    let mut fechar = false;
    egui::Window::new("Extração concluída").id(Id::unique("extracao_resultado")).open(&mut aberta).collapsible(false).default_width(620.0).show(ctx, |ui| {
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for linha in linhas_relatorio(c, hex) {
                ui.add(egui::Label::new(RichText::new(linha).font(mono())).selectable(true));
            }
        });
        if matches!(c.detalhe, Detalhe::Recuperacao(_)) {
            ui.add_space(4.0);
            ui.colored_label(cor_severidade(vfsa_core::Severity::Warning), AVISO_RECUPERACAO);
        }
        match &c.auditoria {
            Some(Ok(caso)) => {
                ui.weak(format!("Extração registrada na auditoria do caso {caso}."));
            }
            Some(Err(e)) => {
                ui.colored_label(cor_severidade(vfsa_core::Severity::Error), format!("O arquivo foi gravado, mas o registro na auditoria do caso falhou: {e}"));
            }
            None => {
                ui.weak("Nenhum caso aberto: a extração não foi registrada em auditoria.");
            }
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button("Copiar SHA-256").clicked() {
                ui.ctx().copy_text(c.sha256.clone());
            }
            if ui.button("Fechar").clicked() {
                fechar = true;
            }
        });
    });
    if !aberta || fechar {
        st.extrair.concluido = None;
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn loaded(dados: &[u8], raiz: &Path) -> Arc<Loaded> {
        let ev = raiz.join("ev.bin");
        std::fs::write(&ev, dados).unwrap();
        Arc::new(Loaded::open(&ev, None).unwrap())
    }

    #[test]
    fn extracao_substitui_so_no_sucesso_cancela_e_registra_no_caso_do_inicio() {
        let raiz = std::env::temp_dir().join(format!("vfsa-gui-extracao-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&raiz);
        let (out, dir_caso) = (raiz.join("saida"), raiz.join("caso"));
        std::fs::create_dir_all(&out).unwrap();
        let l = loaded(b"0123456789", &raiz);
        let caso = Caso::criar(&dir_caso, "T", "1", "P").unwrap();
        let destino = out.join("existente.bin");
        std::fs::write(&destino, b"antigo").unwrap();

        // Erro (intervalo fora do arquivo) e cancelamento: o existente fica intacto, sem temporários.
        assert!(executar(&l, Tipo::Intervalo { offset: 5, tamanho: 50 }, &destino, None, None, &AtomicBool::new(false)).is_err());
        let r = executar(&l, Tipo::Intervalo { offset: 0, tamanho: 4 }, &destino, None, None, &AtomicBool::new(true));
        assert_eq!(r.err().as_deref(), Some(CANCELADA));
        assert_eq!(std::fs::read(&destino).unwrap(), b"antigo");
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);

        // Sucesso: substitui (o diálogo do sistema já confirmou) e registra no caso indicado.
        let c = executar(&l, Tipo::Intervalo { offset: 2, tamanho: 3 }, &destino, None, Some((dir_caso.clone(), "1 — T".into())), &AtomicBool::new(false)).unwrap();
        assert_eq!(std::fs::read(&destino).unwrap(), b"234");
        assert_eq!((c.bytes, c.auditoria), (3, Some(Ok("1 — T".to_string()))));
        let ev: Vec<_> = caso.auditoria().unwrap().into_iter().filter(|e| e.evento == "extracao").collect();
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].detalhe["bytes"], 3);
        drop((caso, l));
        let _ = std::fs::remove_dir_all(&raiz);
    }
}
