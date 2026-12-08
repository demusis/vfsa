//! Caso pericial e assinaturas de referência na interface: estado, operações
//! (abrir/criar caso, análise em lote em segundo plano, CSV, auditoria,
//! biblioteca de referências) e as janelas associadas.
//!
//! `Caso` guarda uma conexão SQLite; a thread de análise abre a sua própria
//! (`Caso::abrir`) em vez de compartilhar a da interface.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Align, Id, RichText};
use egui_extras::{Column, TableBuilder};

use vfsa_batch::assinatura::{biblioteca_padrao, carregar_biblioteca};
use vfsa_batch::{executar, listar_arquivos, perfis_aplicados, Analise, Caso, Evento, Figura, Meta, Motor, Progresso, Referencia, MAX_PONTOS};
use vfsa_rules::Perfil;

use crate::app::{pasta_documentos, AppState};
use crate::panels::{cor_severidade, mono, ALTURA_LINHA};
use crate::grafico::{reduzir_minmax, Eixo, Ponto};
use crate::tabela_lote::{mapa_duplicados, pct, Coluna, Duplicados, Ordem, Params};

// ---------------------------------------------------------------------------
// Estado
// ---------------------------------------------------------------------------

pub struct CasoAberto {
    pub caso: Caso,
    pub meta: Meta,
}

enum Msg {
    Prog(Progresso),
    Fim(Result<usize, String>),
}

/// Análise em lote em segundo plano.
pub struct Job {
    rx: Receiver<Msg>,
    pub cancelar: Arc<AtomicBool>,
    pub prog: Option<Progresso>,
    pub reaproveitadas: usize,
}

pub struct FormNovoCaso {
    pub dir: PathBuf,
    pub nome: String,
    pub numero: String,
    pub perito: String,
}

pub struct EstadoLote {
    pub caso: Option<CasoAberto>,
    pub analises: Vec<Analise>,
    /// Perfis que se aplicaram a ao menos um arquivo (colunas dinâmicas).
    pub perfis_cols: Vec<String>,
    /// Aumenta a cada mudança em `analises`; invalida o cache da tabela.
    pub versao: u64,
    pub ocultas: HashSet<Coluna>,
    pub filtro: String,
    pub categorias: [bool; 6],
    pub ordem: Option<(Coluna, bool)>,
    pub agrupar: bool,
    pub recursivo: bool,
    /// Caminho do item selecionado.
    pub selecionado: Option<String>,
    pub cache: Option<(Params, u64, Ordem)>,
    pub job: Option<Job>,
    pub confirmar_remocao: Option<String>,
    pub form_novo: Option<FormNovoCaso>,
    pub auditoria: Option<Vec<Evento>>,
    /// Janela de opções do relatório.
    pub form_relatorio: Option<FormRelatorio>,
    rel_job: Option<Receiver<Result<Vec<(PathBuf, String)>, String>>>,
    /// Arquivos gerados (caminho, SHA-512), mostrados ao terminar.
    pub rel_resultado: Option<Vec<(PathBuf, String)>>,
    /// Última pasta usada para exportações nesta sessão.
    pub dir_export: Option<PathBuf>,
    /// A aba Lote foi desenhada no quadro anterior (está visível).
    pub visivel: bool,
    /// Anotações que o caso guarda, por SHA-256.
    pub anot_contagem: std::collections::HashMap<String, usize>,
    /// Caso (pasta) para o qual `anot_contagem` e as consultas dos documentos valem.
    pub anot_caso: Option<PathBuf>,
    /// Para cada item com duplicados, os outros caminhos de mesmo conteúdo (calculado
    /// quando o caso muda, não a cada quadro).
    pub duplicados: Duplicados,
    /// Mostra só os itens duplicados na tabela.
    pub so_duplicados: bool,
    /// Reconferência de hashes (Caso > Reconferir hashes…).
    pub reconf: crate::reconferir_ui::EstadoReconferir,
    /// Comparação de um item com o grupo.
    pub grupo: crate::grupo_ui::EstadoGrupo,
    /// Aba "Linha do tempo".
    pub linha_tempo: crate::panels::linha_tempo::EstadoLinhaTempo,
    /// Janela "Adicionar ao relatório" (figura vinda da aba Gráficos).
    pub form_figura: Option<FormFigura>,
    /// Confirmação discreta, com o instante em que apareceu.
    pub aviso: Option<(String, std::time::Instant)>,
    /// Há extração em andamento (Ferramentas); ela registra no caso aberto ao começar.
    pub extraindo: bool,
}

/// Quais itens entram no relatório.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Escopo {
    #[default]
    Todos,
    /// Os que a tabela do lote mostra com o filtro atual.
    Visiveis,
    /// Os marcados na lista da janela.
    Escolhidos,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct OpcoesRelatorio {
    pub so_achados: bool,
    pub pdf: bool,
    pub docx: bool,
    pub trechos_hex: bool,
}

#[derive(Default)]
pub struct FormRelatorio {
    pub so_achados: bool,
    pub pdf: bool,
    pub docx: bool,
    pub trechos_hex: bool,
    pub escopo: Escopo,
    /// Caminhos marcados (escopo `Escolhidos`).
    pub marcados: HashSet<String>,
    pub busca: String,
    /// Figuras do caso; `None` até a janela carregá-las.
    pub figuras: Option<Vec<Figura>>,
    /// Destino (.html) escolhido cujo DOCX/PDF ao lado já existe: aguarda a confirmação.
    pub destino: Option<PathBuf>,
    /// O perito marcou que os DOCX/PDF existentes podem ser substituídos.
    pub substituir: bool,
}

impl OpcoesRelatorio {
    /// Extensões dos arquivos gravados ao lado do HTML.
    pub fn ao_lado(&self) -> Vec<&'static str> {
        [("docx", self.docx), ("pdf", self.pdf)].into_iter().filter(|x| x.1).map(|x| x.0).collect()
    }
}

impl EstadoLote {
    pub fn novo() -> Self {
        EstadoLote {
            caso: None,
            analises: Vec::new(),
            perfis_cols: Vec::new(),
            versao: 0,
            ocultas: HashSet::new(),
            filtro: String::new(),
            categorias: [true; 6],
            ordem: None,
            agrupar: false,
            recursivo: true,
            selecionado: None,
            cache: None,
            job: None,
            confirmar_remocao: None,
            form_novo: None,
            auditoria: None,
            form_relatorio: None,
            rel_job: None,
            rel_resultado: None,
            dir_export: None,
            visivel: false,
            anot_contagem: Default::default(),
            anot_caso: None,
            duplicados: Default::default(),
            so_duplicados: false,
            reconf: Default::default(),
            grupo: Default::default(),
            linha_tempo: Default::default(),
            form_figura: None,
            aviso: None,
            extraindo: false,
        }
    }

    /// Há trabalho em segundo plano que usa o caso (análise, reconferência,
    /// comparação com o grupo, extração).
    pub fn em_andamento(&self) -> bool {
        self.job.is_some() || self.reconf.em_andamento() || self.grupo.em_andamento() || self.extraindo
    }

    pub fn gerando_relatorio(&self) -> bool {
        self.rel_job.is_some()
    }

    /// "número — nome" do caso aberto.
    pub fn rotulo_caso(&self) -> Option<String> {
        let m = &self.caso.as_ref()?.meta;
        Some(match (m.numero.trim(), m.nome.trim()) {
            ("", "") => "(caso sem identificação)".to_string(),
            ("", n) => n.to_string(),
            (num, "") => num.to_string(),
            (num, n) => format!("{num} — {n}"),
        })
    }
}

pub struct FormReferencia {
    pub nome: String,
    pub descricao: String,
    pub arquivos: Vec<PathBuf>,
    job: Option<Receiver<Result<Referencia, String>>>,
    /// Referência pronta cujo arquivo já existe: aguarda confirmação.
    confirmar: Option<(Referencia, PathBuf)>,
    /// Resultado da última gravação: (texto, consistência).
    resultado: Option<(String, Option<f64>)>,
}

pub struct EstadoAssinaturas {
    pub refs: Vec<Referencia>,
    pub erros: Vec<String>,
    pub dir: Option<PathBuf>,
    pub form: Option<FormReferencia>,
    pub janela_lista: bool,
}

impl EstadoAssinaturas {
    pub fn novo() -> Self {
        EstadoAssinaturas { refs: Vec::new(), erros: Vec::new(), dir: biblioteca_padrao(), form: None, janela_lista: false }
    }
}

// ---------------------------------------------------------------------------
// Operações
// ---------------------------------------------------------------------------

fn escolher_pasta(titulo: &str) -> Option<PathBuf> {
    rfd::FileDialog::new().set_title(titulo).pick_folder()
}

impl AppState {
    pub fn novo_caso_dialogo(&mut self) {
        if self.lote.em_andamento() {
            return;
        }
        if let Some(dir) = escolher_pasta("Pasta do novo caso") {
            self.lote.form_novo = Some(FormNovoCaso { dir, nome: String::new(), numero: String::new(), perito: String::new() });
        }
    }

    pub fn abrir_caso_dialogo(&mut self) {
        if self.lote.em_andamento() {
            return;
        }
        if let Some(dir) = escolher_pasta("Pasta do caso (com caso.sqlite)") {
            self.abrir_caso(dir);
        }
    }

    fn definir_caso(&mut self, caso: Caso) {
        match caso.meta() {
            Ok(meta) => {
                self.lote.caso = Some(CasoAberto { caso, meta });
                self.lote.selecionado = None;
                self.lote.auditoria = None;
                self.lote.reconf.resultado = None;
                self.lote.grupo.form = None;
                self.lote.grupo.resultado = None;
                self.lote.form_figura = None;
                self.lote.form_relatorio = None;
                self.recarregar_lote();
            }
            Err(e) => self.erro("Erro ao abrir o caso", e.to_string()),
        }
    }

    pub fn abrir_caso(&mut self, dir: PathBuf) {
        match Caso::abrir(&dir) {
            Ok(c) => self.definir_caso(c),
            Err(e) => self.erro("Erro ao abrir o caso", e.to_string()),
        }
    }

    pub fn fechar_caso(&mut self) {
        if self.lote.em_andamento() {
            return;
        }
        let l = &mut self.lote;
        l.caso = None;
        l.analises.clear();
        l.perfis_cols.clear();
        l.selecionado = None;
        l.auditoria = None;
        l.confirmar_remocao = None;
        l.cache = None;
        l.duplicados.clear();
        l.so_duplicados = false;
        l.reconf.resultado = None;
        l.grupo.form = None;
        l.grupo.resultado = None;
        l.linha_tempo.limpar();
        l.form_figura = None;
        l.form_relatorio = None;
        l.versao += 1;
    }

    /// Relê as análises do caso para a tabela.
    pub fn recarregar_lote(&mut self) {
        let Some(c) = &self.lote.caso else { return };
        match c.caso.analises() {
            Ok(v) => {
                // Falha na consulta só desliga a marcação; os itens continuam listados.
                let duplicados = c.caso.duplicados().map(|g| mapa_duplicados(&g)).unwrap_or_default();
                let l = &mut self.lote;
                l.perfis_cols = perfis_aplicados(&v);
                l.duplicados = duplicados;
                if l.selecionado.as_ref().is_some_and(|s| !v.iter().any(|a| &a.caminho == s)) {
                    l.selecionado = None;
                }
                l.analises = v;
                l.versao += 1;
            }
            Err(e) => self.erro("Erro ao ler o caso", e.to_string()),
        }
    }

    /// Inicia a análise de arquivos/pastas em uma thread de fundo.
    pub fn adicionar_ao_caso(&mut self, ctx: &egui::Context, caminhos: Vec<PathBuf>, recursivo: bool) {
        let Some(c) = &self.lote.caso else { return };
        if self.lote.job.is_some() || caminhos.is_empty() {
            return;
        }
        let dir = c.caso.dir.clone();
        let perfis: Vec<Perfil> = self.perfis.iter().filter(|p| p.ativo).map(|p| (*p.perfil).clone()).collect();
        let mediainfo = self.mediainfo.as_ref().ok().cloned();
        let referencias = self.assin.refs.clone();
        let cancelar = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let (cancelar_t, ctx_t) = (cancelar.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = (|| -> Result<usize, String> {
                let mut caso = Caso::abrir(&dir).map_err(|e| e.to_string())?;
                let arquivos = listar_arquivos(&caminhos, recursivo).map_err(|e| e.to_string())?;
                if arquivos.is_empty() {
                    return Err("Nenhum arquivo encontrado.".into());
                }
                let motor = Motor { perfis, mediainfo, referencias };
                let progresso = |p: Progresso| {
                    if let Ok(t) = tx.lock() {
                        let _ = t.send(Msg::Prog(p));
                    }
                    ctx_t.request_repaint();
                };
                executar(&mut caso, &motor, &arquivos, &progresso, &cancelar_t).map(|v| v.len()).map_err(|e| e.to_string())
            })();
            if let Ok(t) = tx.lock() {
                let _ = t.send(Msg::Fim(r));
            }
            ctx_t.request_repaint();
        });
        self.lote.job = Some(Job { rx, cancelar, prog: None, reaproveitadas: 0 });
    }

    pub fn cancelar_lote(&mut self) {
        if let Some(j) = &self.lote.job {
            j.cancelar.store(true, Ordering::Relaxed);
        }
    }

    /// Recolhe o progresso e o fim da análise em lote.
    pub fn sondar_lote(&mut self) {
        let Some(job) = self.lote.job.as_mut() else { return };
        let mut fim = None;
        loop {
            match job.rx.try_recv() {
                Ok(Msg::Prog(p)) => {
                    job.reaproveitadas += p.reaproveitada as usize;
                    job.prog = Some(p);
                }
                Ok(Msg::Fim(r)) => {
                    fim = Some(r);
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    fim = Some(Err("Falha interna na análise em lote.".to_string()));
                    break;
                }
            }
        }
        if let Some(r) = fim {
            self.lote.job = None;
            self.recarregar_lote();
            if let Err(e) = r {
                self.erro("Erro na análise em lote", e);
            }
        }
    }

    /// Grava a tabela do caso em CSV (destino escolhido pelo usuário).
    pub fn exportar_csv(&mut self) {
        let Some(c) = &self.lote.caso else { return };
        let base: String = c
            .meta
            .numero
            .trim()
            .chars()
            .map(|ch| if ch.is_alphanumeric() || matches!(ch, '-' | '_') { ch } else { '_' })
            .collect();
        let sugestao = if base.is_empty() { "caso_vfsa.csv".to_string() } else { format!("caso_{base}.csv") };
        let mut dlg = rfd::FileDialog::new().set_title("Exportar CSV").add_filter("CSV (.csv)", &["csv"]).set_file_name(sugestao);
        if let Some(d) = self.lote.dir_export.clone().or_else(pasta_documentos) {
            dlg = dlg.set_directory(d);
        }
        let Some(escolhido) = dlg.save_file() else { return };
        let Some(destino) = self.destino_aceito(&escolhido, &[]) else { return };
        self.lote.dir_export = destino.parent().map(|p| p.to_path_buf());
        let linhas = self.lote.analises.len();
        let texto = vfsa_batch::csv(&self.lote.analises);
        if let Err(e) = vfsa_batch::saida::gravar_bytes(&destino, texto.as_bytes(), true) {
            self.erro("Erro ao exportar CSV", e);
            return;
        }
        let Some(c) = &self.lote.caso else { return };
        let r = c.caso.registrar("csv_exportado", serde_json::json!({ "destino": destino.display().to_string(), "linhas": linhas }));
        if let Err(e) = r {
            self.erro("Erro ao registrar a exportação", format!("O CSV foi gravado em '{}', mas o registro de auditoria falhou:\n{e}", destino.display()));
        }
    }

    /// Pede o destino do .html (diálogo de salvar) e confere a política de saídas.
    fn escolher_destino_relatorio(&mut self) -> Option<PathBuf> {
        let c = self.lote.caso.as_ref()?;
        let base: String = c.meta.numero.trim().chars().map(|ch| if ch.is_alphanumeric() || matches!(ch, '-' | '_') { ch } else { '_' }).collect();
        let sugestao = if base.is_empty() { "relatorio_vfsa.html".to_string() } else { format!("relatorio_{base}.html") };
        let mut dlg = rfd::FileDialog::new().set_title("Salvar relatório").add_filter("Relatório HTML (.html)", &["html"]).set_file_name(sugestao);
        if let Some(d) = self.lote.dir_export.clone().or_else(pasta_documentos) {
            dlg = dlg.set_directory(d);
        }
        let escolhido = dlg.save_file()?;
        let saida = self.destino_aceito(&escolhido, &[])?;
        self.lote.dir_export = saida.parent().map(|p| p.to_path_buf());
        Some(saida)
    }

    /// Gera em segundo plano o relatório em `saida` (.html) e, ao lado, o DOCX/PDF.
    /// `itens`: caminhos dos itens incluídos (`None` = todos), como `Pedido::itens`.
    /// Quem chama já confirmou a substituição de DOCX/PDF existentes.
    pub fn gerar_relatorio(&mut self, ctx: &egui::Context, op: OpcoesRelatorio, itens: Option<Vec<String>>, saida: PathBuf) {
        let Some(c) = &self.lote.caso else { return };
        let dir = c.caso.dir.clone();
        self.lote.rel_resultado = None;
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = (|| -> Result<Vec<(PathBuf, String)>, String> {
                let caso = Caso::abrir(&dir).map_err(|e| e.to_string())?;
                let meta = caso.meta().map_err(|e| e.to_string())?;
                let analises = caso.analises().map_err(|e| e.to_string())?;
                let auditoria = caso.auditoria().map_err(|e| e.to_string())?;
                if analises.is_empty() {
                    return Err("O caso não tem arquivos analisados.".into());
                }
                let opcoes = vfsa_report::Opcoes { so_achados: op.so_achados, trechos_hex: op.trechos_hex };
                let anotacoes = caso.todas_anotacoes().map_err(|e| e.to_string())?;
                let figuras = caso.figuras().map_err(|e| e.to_string())?;
                let agora = vfsa_batch::util::agora_utc();
                let pedido = vfsa_report::Pedido {
                    caso: &meta,
                    analises: &analises,
                    anotacoes: &anotacoes,
                    auditoria: &auditoria,
                    figuras: &figuras,
                    gerado_em: &agora,
                    opcoes,
                    itens: itens.as_deref(),
                };
                let html = vfsa_report::html_pedido(&pedido)?;
                vfsa_batch::saida::gravar_bytes(&saida, html.as_bytes(), true)?;
                let sha = vfsa_batch::util::sha512_hex(html.as_bytes());
                // Mesmo registro da CLI (`vfsa relatorio`).
                let incluidos = itens.as_ref().map_or(analises.len(), |i| analises.iter().filter(|x| i.contains(&x.caminho)).count());
                let parcial = incluidos < analises.len();
                let shas: Vec<&str> = analises.iter().filter(|x| itens.as_ref().is_none_or(|i| i.contains(&x.caminho))).map(|x| x.sha256.as_str()).collect();
                caso.registrar(
                    "relatorio_gerado",
                    serde_json::json!({
                        "destino": saida.display().to_string(), "sha512": sha, "arquivos": incluidos, "itens_total": analises.len(),
                        "parcial": parcial, "itens_sha256": if parcial { serde_json::json!(shas) } else { serde_json::Value::Null },
                        "so_achados": op.so_achados, "trechos_hex": op.trechos_hex, "figuras": figuras.len(),
                    }),
                )
                .map_err(|e| e.to_string())?;
                let mut saidas = vec![(saida.clone(), sha)];
                if op.docx {
                    let d = saida.with_extension("docx");
                    let bytes = vfsa_report::docx_pedido(&pedido)?;
                    vfsa_batch::saida::gravar_bytes(&d, &bytes, true)?;
                    let sha = vfsa_batch::util::sha512_hex(&bytes);
                    caso.registrar("docx_gerado", serde_json::json!({ "destino": d.display().to_string(), "sha512": sha, "arquivos": incluidos, "itens_total": analises.len() }))
                        .map_err(|e| e.to_string())?;
                    saidas.push((d, sha));
                }
                if op.pdf {
                    let p = saida.with_extension("pdf");
                    vfsa_report::pdf_via_edge(&saida, &p)?;
                    let bytes = std::fs::read(&p).map_err(|e| format!("PDF não encontrado após a conversão: {e}"))?;
                    let sha = vfsa_batch::util::sha512_hex(&bytes);
                    caso.registrar("pdf_gerado", serde_json::json!({ "destino": p.display().to_string(), "sha512": sha })).map_err(|e| e.to_string())?;
                    saidas.push((p, sha));
                }
                Ok(saidas)
            })();
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        self.lote.rel_job = Some(rx);
    }

    fn sondar_relatorio(&mut self) {
        let Some(rx) = &self.lote.rel_job else { return };
        let r = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Falha interna ao gerar o relatório.".to_string()),
        };
        self.lote.rel_job = None;
        match r {
            Ok(v) => self.lote.rel_resultado = Some(v),
            Err(e) => self.erro("Erro ao gerar o relatório", e),
        }
    }

    /// Inclui arquivos/pastas soltos na janela no caso aberto.
    pub fn soltar_no_caso(&mut self, ctx: &egui::Context, caminhos: Vec<PathBuf>) {
        let rec = self.lote.recursivo;
        self.adicionar_ao_caso(ctx, caminhos, rec);
    }

    pub fn remover_item(&mut self, caminho: &str) {
        let Some(c) = &self.lote.caso else { return };
        match c.caso.remover_item(caminho) {
            Ok(_) => self.recarregar_lote(),
            Err(e) => self.erro("Erro ao remover do caso", e.to_string()),
        }
    }

    pub fn abrir_auditoria(&mut self) {
        let Some(c) = &self.lote.caso else { return };
        match c.caso.auditoria() {
            Ok(v) => self.lote.auditoria = Some(v),
            Err(e) => self.erro("Erro ao ler a auditoria", e.to_string()),
        }
    }

    // --- Referências ---

    /// Relê a biblioteca; arquivos ilegíveis são mostrados, nunca ignorados.
    pub fn recarregar_biblioteca(&mut self) {
        let Some(dir) = self.assin.dir.clone() else {
            self.assin.refs.clear();
            self.assin.erros = vec!["Pasta da biblioteca não definida (variável APPDATA ausente).".into()];
            return;
        };
        let (refs, erros) = carregar_biblioteca(&dir);
        self.assin.refs = refs;
        if !erros.is_empty() {
            self.erro("Referências ilegíveis", format!("Estes arquivos da biblioteca não puderam ser lidos e não serão usados:\n\n{}", erros.join("\n")));
        }
        self.assin.erros = erros;
    }

    pub fn abrir_form_referencia(&mut self) {
        if self.assin.form.is_none() {
            self.assin.form = Some(FormReferencia {
                nome: String::new(),
                descricao: String::new(),
                arquivos: Vec::new(),
                job: None,
                confirmar: None,
                resultado: None,
            });
        }
    }

    fn sondar_referencia(&mut self) {
        let Some(f) = self.assin.form.as_mut() else { return };
        let Some(rx) = &f.job else { return };
        let r = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Falha interna ao criar a referência.".to_string()),
        };
        f.job = None;
        match r {
            Err(e) => self.erro("Erro ao criar a referência", e),
            Ok(r) => {
                let Some(dir) = self.assin.dir.clone() else {
                    self.erro("Erro ao criar a referência", "Pasta da biblioteca não definida (variável APPDATA ausente).".into());
                    return;
                };
                let destino = dir.join(crate::tabela_lote::nome_arquivo_referencia(&r.nome));
                if destino.exists() {
                    if let Some(f) = self.assin.form.as_mut() {
                        f.confirmar = Some((r, destino));
                    }
                } else {
                    self.gravar_referencia(r, destino);
                }
            }
        }
    }

    fn gravar_referencia(&mut self, r: Referencia, destino: PathBuf) {
        let escrita = (|| -> Result<(), String> {
            if let Some(p) = destino.parent() {
                std::fs::create_dir_all(p).map_err(|e| format!("Não foi possível criar '{}': {e}", p.display()))?;
            }
            let json = serde_json::to_string_pretty(&r).map_err(|e| e.to_string())?;
            std::fs::write(&destino, json).map_err(|e| format!("Não foi possível gravar '{}': {e}", destino.display()))
        })();
        if let Err(e) = escrita {
            self.erro("Erro ao gravar a referência", e);
            return;
        }
        let consistencia = r.consistencia();
        let texto = format!("Referência \"{}\" gravada em {} ({} exemplar(es)).", r.nome, destino.display(), r.exemplares.len());
        if let Some(f) = self.assin.form.as_mut() {
            f.resultado = Some((texto, consistencia));
            f.confirmar = None;
        }
        self.recarregar_biblioteca();
    }
}

// ---------------------------------------------------------------------------
// Janelas
// ---------------------------------------------------------------------------

fn texto_selecionavel(ui: &mut egui::Ui, t: impl Into<String>) {
    ui.add(egui::Label::new(RichText::new(t.into()).font(mono())).selectable(true));
}

pub fn janelas(ctx: &egui::Context, st: &mut AppState) {
    st.sondar_referencia();
    st.sondar_relatorio();
    janela_relatorio(ctx, st);
    crate::reconferir_ui::janelas(ctx, st);
    crate::grupo_ui::janelas(ctx, st);
    crate::panels::linha_tempo::resolver_pendente(st);
    janela_figura(ctx, st);
    aviso_discreto(ctx, st);
    janela_novo_caso(ctx, st);
    janela_auditoria(ctx, st);
    janela_remocao(ctx, st);
    janela_form_referencia(ctx, st);
    janela_lista_referencias(ctx, st);
}

fn janela_relatorio(ctx: &egui::Context, st: &mut AppState) {
    if st.lote.form_relatorio.is_some() {
        form_relatorio(ctx, st);
    }
    if st.lote.gerando_relatorio() {
        egui::Window::new("Gerando relatório").id(Id::unique("janela_gerando_rel")).collapsible(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Gerando o relatório…");
            });
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    if let Some(saidas) = st.lote.rel_resultado.clone() {
        let mut aberta = true;
        let mut fechar = false;
        egui::Window::new("Relatório gerado").id(Id::unique("janela_rel_pronto")).open(&mut aberta).collapsible(false).default_width(560.0).show(ctx, |ui| {
            for (p, sha) in &saidas {
                ui.label("Arquivo:");
                texto_selecionavel(ui, p.display().to_string());
                ui.label("SHA-512:");
                texto_selecionavel(ui, sha.as_str());
                ui.add_space(4.0);
            }
            ui.horizontal(|ui| {
                if ui.button("Abrir pasta").clicked() {
                    if let Some(d) = saidas.first().and_then(|s| s.0.parent()) {
                        let _ = std::process::Command::new("explorer").arg(d).spawn();
                    }
                }
                fechar = ui.button("Fechar").clicked();
            });
        });
        if !aberta || fechar {
            st.lote.rel_resultado = None;
        }
    }
}

/// Carrega as figuras do caso na primeira vez que a janela é desenhada.
fn carregar_figuras(st: &mut AppState) {
    if st.lote.form_relatorio.as_ref().is_none_or(|f| f.figuras.is_some()) {
        return;
    }
    let r = st.lote.caso.as_ref().map(|c| c.caso.figuras());
    let lista = match r {
        Some(Ok(v)) => v,
        Some(Err(e)) => {
            st.erro("Erro ao ler as figuras do caso", e.to_string());
            Vec::new()
        }
        None => Vec::new(),
    };
    if let Some(f) = st.lote.form_relatorio.as_mut() {
        f.figuras = Some(lista);
    }
}

fn form_relatorio(ctx: &egui::Context, st: &mut AppState) {
    carregar_figuras(st);
    let Some(mut f) = st.lote.form_relatorio.take() else { return };
    let mut aberta = true;
    let mut escolher = false;
    let mut gerar = false;
    let mut cancelar = false;
    let mut remover: Option<i64> = None;
    let l = &st.lote;
    let todos: Vec<&str> = l.analises.iter().map(|a| a.caminho.as_str()).collect();
    let visiveis: Vec<&str> = l.cache.as_ref().map_or_else(Vec::new, |c| c.2.linhas.iter().filter_map(|&i| l.analises.get(i)).map(|a| a.caminho.as_str()).collect());
    let selecao = montar_selecao(f.escopo, &todos, &visiveis, &f.marcados);
    let incluidos = selecao.as_ref().map_or(todos.len(), |s| s.len());
    let figuras = f.figuras.clone().unwrap_or_default();
    egui::Window::new("Gerar relatório").id(Id::unique("janela_relatorio")).open(&mut aberta).collapsible(false).default_width(560.0).show(ctx, |ui| {
        ui.strong("Itens do relatório");
        ui.radio_value(&mut f.escopo, Escopo::Todos, format!("Todos os itens do caso ({})", todos.len()));
        ui.radio_value(&mut f.escopo, Escopo::Visiveis, format!("Só os itens visíveis pelo filtro atual da tabela ({})", visiveis.len()))
            .on_hover_text("O que a aba Lote mostra agora, com o filtro de texto e as categorias marcadas.");
        ui.radio_value(&mut f.escopo, Escopo::Escolhidos, format!("Escolher os itens ({} marcado(s))", f.marcados.len()));
        if f.escopo == Escopo::Escolhidos {
            let mut busca = std::mem::take(&mut f.busca);
            ui.horizontal(|ui| {
                ui.label("Buscar:");
                ui.add(egui::TextEdit::singleline(&mut busca).desired_width(220.0).hint_text("nome ou caminho"));
                let q = busca.trim().to_lowercase();
                let listados = listar_por_busca(&l.analises, &q);
                if ui.small_button("Marcar os listados").clicked() {
                    f.marcados.extend(listados.iter().map(|&i| l.analises[i].caminho.clone()));
                }
                if ui.small_button("Desmarcar os listados").clicked() {
                    for &i in &listados {
                        f.marcados.remove(&l.analises[i].caminho);
                    }
                }
                if ui.small_button("Limpar marcas").clicked() {
                    f.marcados.clear();
                }
            });
            f.busca = busca;
            let listados = listar_por_busca(&l.analises, &f.busca.trim().to_lowercase());
            egui::ScrollArea::vertical().id_salt("rel_itens").max_height(180.0).auto_shrink([false, true]).show_rows(ui, ALTURA_LINHA + 2.0, listados.len(), |ui, faixa| {
                for k in faixa {
                    let a = &l.analises[listados[k]];
                    let mut marcado = f.marcados.contains(&a.caminho);
                    if ui.checkbox(&mut marcado, a.nome.as_str()).on_hover_text(a.caminho.as_str()).changed() {
                        if marcado {
                            f.marcados.insert(a.caminho.clone());
                        } else {
                            f.marcados.remove(&a.caminho);
                        }
                    }
                }
            });
        }
        if incluidos < todos.len() {
            ui.colored_label(cor_severidade(vfsa_core::Severity::Warning), format!("Relatório parcial: {incluidos} de {} itens", todos.len()))
                .on_hover_text("O relatório avisa que é parcial e a auditoria registra os SHA-256 dos itens incluídos.");
        } else {
            ui.label(format!("Relatório completo: {incluidos} de {} itens", todos.len()));
        }
        ui.separator();
        ui.strong("Conteúdo");
        ui.checkbox(&mut f.so_achados, "Somente achados (omitir regras que passaram)");
        ui.checkbox(&mut f.trechos_hex, "Incluir trecho hexadecimal das anotações")
            .on_hover_text("Para cada anotação com intervalo de bytes, até 256 bytes (hex + ASCII) lidos do arquivo original na geração, depois de conferir que o tamanho e o SHA-256 dele ainda são os da análise (leitura integral do arquivo).");
        ui.horizontal(|ui| {
            ui.checkbox(&mut f.pdf, "Gerar também PDF").on_hover_text("Usa o Microsoft Edge em modo oculto; leva alguns segundos.");
            ui.checkbox(&mut f.docx, "Gerar também DOCX").on_hover_text("Mesmo conteúdo em Word; as figuras entram como tabela-resumo (o gráfico fica no HTML/PDF).");
        });
        ui.separator();
        ui.strong(format!("Figuras do caso ({})", figuras.len()));
        if figuras.is_empty() {
            ui.weak("Nenhuma. Na aba Gráficos, use \"Adicionar ao relatório…\" para escolher gráficos.");
        } else {
            ui.weak("Cada figura aparece sob o primeiro arquivo incluído com o mesmo SHA-256; as de arquivos fora da seleção não entram.");
            egui::ScrollArea::vertical().id_salt("rel_figuras").max_height(120.0).auto_shrink([false, true]).show(ui, |ui| {
                for (n, fig) in figuras.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let arquivo = l.analises.iter().find(|a| a.sha256.eq_ignore_ascii_case(&fig.sha256)).map_or_else(|| format!("SHA-256 {}…", fig.sha256.chars().take(12).collect::<String>()), |a| a.nome.clone());
                        ui.add(egui::Label::new(format!("{}. {} — {} — {} ponto(s)", n + 1, fig.titulo, arquivo, fig.pontos.len())).truncate()).on_hover_text(if fig.nota.is_empty() { fig.titulo.clone() } else { format!("{}\n{}", fig.titulo, fig.nota) });
                        if ui.small_button("Remover").on_hover_text("Remove a figura do caso (registrado na auditoria).").clicked() {
                            remover = Some(fig.id);
                        }
                    });
                }
            });
        }
        ui.add_space(6.0);
        let op = OpcoesRelatorio { so_achados: f.so_achados, pdf: f.pdf, docx: f.docx, trechos_hex: f.trechos_hex };
        let existentes = f.destino.as_ref().map(|d| vfsa_batch::saida::existentes_ao_lado(d, &op.ao_lado())).unwrap_or_default();
        if let Some(d) = &f.destino {
            ui.label("Destino:");
            texto_selecionavel(ui, d.display().to_string());
            if !existentes.is_empty() {
                let lista: Vec<String> = existentes.iter().map(|p| p.display().to_string()).collect();
                ui.colored_label(
                    cor_severidade(vfsa_core::Severity::Warning),
                    format!("Já existe(m), com o mesmo nome do relatório, e será(ão) substituído(s):\n{}", lista.join("\n")),
                );
                ui.checkbox(&mut f.substituir, "Substituir esses arquivos");
            }
        }
        ui.horizontal(|ui| {
            if f.destino.is_some() {
                let pode = incluidos > 0 && (existentes.is_empty() || f.substituir);
                gerar = ui.add_enabled(pode, egui::Button::new("Gerar")).on_disabled_hover_text("Marque \"Substituir esses arquivos\" ou troque o destino.").clicked();
                escolher = ui.add_enabled(incluidos > 0, egui::Button::new("Trocar destino…")).clicked();
            } else {
                escolher = ui.add_enabled(incluidos > 0, egui::Button::new("Escolher destino e gerar…")).clicked();
            }
            cancelar = ui.button("Cancelar").clicked();
        });
    });
    let op = OpcoesRelatorio { so_achados: f.so_achados, pdf: f.pdf, docx: f.docx, trechos_hex: f.trechos_hex };
    if let Some(id) = remover {
        let r = st.lote.caso.as_ref().map(|c| c.caso.remover_figura(id).and_then(|_| c.caso.figuras()));
        match r {
            Some(Ok(v)) => f.figuras = Some(v),
            Some(Err(e)) => st.erro("Erro ao remover a figura", e.to_string()),
            None => {}
        }
    }
    let mut alvo = None;
    if escolher {
        // DOCX/PDF de mesmo nome já existentes: a janela pede a confirmação antes de gerar.
        if let Some(s) = st.escolher_destino_relatorio() {
            if vfsa_batch::saida::existentes_ao_lado(&s, &op.ao_lado()).is_empty() {
                alvo = Some(s);
            } else {
                f.destino = Some(s);
                f.substituir = false;
            }
        }
    } else if gerar {
        alvo = f.destino.clone();
    }
    if let Some(s) = alvo {
        st.gerar_relatorio(ctx, op, selecao, s);
    } else if aberta && !cancelar {
        st.lote.form_relatorio = Some(f);
    }
}

/// Índices dos itens cujo caminho contém `q_minusculo` (vazio lista todos).
fn listar_por_busca(analises: &[Analise], q_minusculo: &str) -> Vec<usize> {
    (0..analises.len()).filter(|&i| q_minusculo.is_empty() || analises[i].caminho.to_lowercase().contains(q_minusculo)).collect()
}

/// Itens do relatório conforme o escopo escolhido. `None`: todos os itens do
/// caso (o relatório não é parcial). `todos`: caminhos na ordem do caso;
/// `visiveis`: os que a tabela mostra com o filtro atual.
pub fn montar_selecao(escopo: Escopo, todos: &[&str], visiveis: &[&str], marcados: &HashSet<String>) -> Option<Vec<String>> {
    let escolhidos: Vec<String> = match escopo {
        Escopo::Todos => return None,
        Escopo::Visiveis => {
            let v: HashSet<&str> = visiveis.iter().copied().collect();
            todos.iter().filter(|c| v.contains(**c)).map(|c| c.to_string()).collect()
        }
        Escopo::Escolhidos => todos.iter().filter(|c| marcados.contains(**c)).map(|c| c.to_string()).collect(),
    };
    // Todos incluídos: o relatório é completo, não parcial.
    (escolhidos.len() < todos.len()).then_some(escolhidos)
}

fn janela_novo_caso(ctx: &egui::Context, st: &mut AppState) {
    let Some(mut f) = st.lote.form_novo.take() else { return };
    let mut aberta = true;
    let mut criar = false;
    let mut cancelar = false;
    let mut trocar = false;
    egui::Window::new("Novo caso").id(Id::unique("janela_novo_caso")).open(&mut aberta).collapsible(false).default_width(460.0).show(ctx, |ui| {
        ui.label("Pasta do caso (será criado o arquivo caso.sqlite):");
        texto_selecionavel(ui, f.dir.display().to_string());
        if ui.small_button("Alterar pasta…").clicked() {
            trocar = true;
        }
        ui.add_space(6.0);
        egui::Grid::new("form_novo_caso").num_columns(2).show(ui, |ui| {
            ui.label("Nome:");
            ui.add(egui::TextEdit::singleline(&mut f.nome).desired_width(300.0));
            ui.end_row();
            ui.label("Número:");
            ui.add(egui::TextEdit::singleline(&mut f.numero).desired_width(300.0));
            ui.end_row();
            ui.label("Perito:");
            ui.add(egui::TextEdit::singleline(&mut f.perito).desired_width(300.0));
            ui.end_row();
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            criar = ui.button("Criar caso").clicked();
            cancelar = ui.button("Cancelar").clicked();
        });
    });
    if trocar {
        if let Some(d) = escolher_pasta("Pasta do novo caso") {
            f.dir = d;
        }
    }
    if criar {
        match Caso::criar(&f.dir, f.nome.trim(), f.numero.trim(), f.perito.trim()) {
            Ok(c) => {
                st.definir_caso(c);
                return;
            }
            Err(e) => st.erro("Erro ao criar o caso", e.to_string()),
        }
    }
    if aberta && !cancelar {
        st.lote.form_novo = Some(f);
    }
}

fn janela_auditoria(ctx: &egui::Context, st: &mut AppState) {
    if st.lote.auditoria.is_none() {
        return;
    }
    let mut aberta = true;
    let mut atualizar = false;
    let titulo = match st.lote.rotulo_caso() {
        Some(r) => format!("Auditoria do caso — {r}"),
        None => "Auditoria do caso".to_string(),
    };
    let eventos = st.lote.auditoria.as_deref().unwrap_or(&[]);
    egui::Window::new(titulo).id(Id::unique("janela_auditoria")).open(&mut aberta).default_size([720.0, 380.0]).show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.weak(format!("{} evento(s)", eventos.len()));
            atualizar = ui.small_button("Atualizar").clicked();
        });
        TableBuilder::new(ui)
            .id_salt("tabela_auditoria")
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(Align::Center))
            .column(Column::initial(150.0).at_least(60.0).clip(true))
            .column(Column::initial(130.0).at_least(60.0).clip(true))
            .column(Column::remainder().at_least(120.0).clip(true))
            .min_scrolled_height(0.0)
            .header(ALTURA_LINHA, |mut h| {
                for t in ["Quando (UTC)", "Evento", "Detalhe"] {
                    h.col(|ui| {
                        ui.strong(t);
                    });
                }
            })
            .body(|body| {
                body.rows(ALTURA_LINHA, eventos.len(), |mut row| {
                    let e = &eventos[row.index()];
                    row.col(|ui| {
                        ui.label(RichText::new(&e.quando).font(mono()));
                    });
                    row.col(|ui| {
                        ui.label(&e.evento);
                    });
                    row.col(|ui| {
                        let d = match &e.detalhe {
                            serde_json::Value::String(s) => s.clone(),
                            v => v.to_string(),
                        };
                        ui.add(egui::Label::new(RichText::new(d.as_str()).font(mono())).truncate()).on_hover_text(d);
                    });
                });
            });
    });
    if atualizar {
        st.abrir_auditoria();
    }
    if !aberta {
        st.lote.auditoria = None;
    }
}

fn janela_remocao(ctx: &egui::Context, st: &mut AppState) {
    let Some(caminho) = st.lote.confirmar_remocao.clone() else { return };
    let mut decisao = None;
    egui::Window::new("Remover do caso").id(Id::unique("janela_remocao")).collapsible(false).show(ctx, |ui| {
        ui.label("Remover este item do caso?");
        texto_selecionavel(ui, caminho.as_str());
        ui.weak("O arquivo em disco não é tocado; a análise continua guardada no caso e a remoção fica registrada na auditoria.");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Remover").clicked() {
                decisao = Some(true);
            }
            if ui.button("Cancelar").clicked() {
                decisao = Some(false);
            }
        });
    });
    match decisao {
        Some(true) => {
            st.lote.confirmar_remocao = None;
            st.remover_item(&caminho);
        }
        Some(false) => st.lote.confirmar_remocao = None,
        None => {}
    }
}

fn janela_form_referencia(ctx: &egui::Context, st: &mut AppState) {
    let Some(mut f) = st.assin.form.take() else { return };
    let mut aberta = true;
    let mut escolher = false;
    let mut criar = false;
    let mut substituir = None;
    let ocupado = f.job.is_some();
    let dir = st.assin.dir.clone();
    egui::Window::new("Criar referência a partir de arquivos")
        .id(Id::unique("janela_form_referencia"))
        .open(&mut aberta)
        .collapsible(false)
        .default_width(520.0)
        .show(ctx, |ui| {
            ui.weak("Use arquivos de origem conhecida (mesmo equipamento ou programa, mesma configuração). A referência guarda a assinatura estrutural deles.");
            ui.add_space(4.0);
            egui::Grid::new("form_ref").num_columns(2).show(ui, |ui| {
                ui.label("Nome:");
                ui.add(egui::TextEdit::singleline(&mut f.nome).desired_width(340.0));
                ui.end_row();
                ui.label("Descrição:");
                ui.add(egui::TextEdit::singleline(&mut f.descricao).desired_width(340.0));
                ui.end_row();
            });
            ui.horizontal(|ui| {
                escolher = ui.add_enabled(!ocupado, egui::Button::new("Escolher arquivos…")).clicked();
                ui.weak(format!("{} arquivo(s)", f.arquivos.len()));
            });
            egui::ScrollArea::vertical().id_salt("arquivos_ref").max_height(120.0).auto_shrink([false, true]).show(ui, |ui| {
                for a in &f.arquivos {
                    ui.add(egui::Label::new(RichText::new(a.display().to_string()).font(mono())).truncate());
                }
            });
            ui.add_space(4.0);
            match &dir {
                Some(d) => {
                    ui.label("Será gravada em:");
                    texto_selecionavel(ui, d.display().to_string());
                }
                None => {
                    ui.colored_label(cor_severidade(vfsa_core::Severity::Error), "Pasta da biblioteca indisponível (APPDATA ausente).");
                }
            }
            ui.add_space(6.0);
            if let Some((r, destino)) = &f.confirmar {
                ui.colored_label(cor_severidade(vfsa_core::Severity::Warning), format!("Já existe um arquivo para \"{}\":", r.nome));
                texto_selecionavel(ui, destino.display().to_string());
                ui.horizontal(|ui| {
                    if ui.button("Substituir").clicked() {
                        substituir = Some(true);
                    }
                    if ui.button("Não substituir").clicked() {
                        substituir = Some(false);
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    let pode = !ocupado && dir.is_some() && !f.nome.trim().is_empty() && !f.arquivos.is_empty();
                    criar = ui.add_enabled(pode, egui::Button::new("Criar referência")).clicked();
                    if ocupado {
                        ui.spinner();
                        ui.label("Analisando os arquivos…");
                    }
                });
            }
            if let Some((texto, consistencia)) = &f.resultado {
                ui.separator();
                ui.add(egui::Label::new(texto.as_str()).selectable(true));
                match consistencia {
                    Some(c) => {
                        ui.label(format!("Consistência entre os exemplares: {} (menor similaridade entre dois deles).", pct(*c, 1)));
                        if *c < 0.9 {
                            ui.colored_label(
                                cor_severidade(vfsa_core::Severity::Warning),
                                "Atenção: os exemplares diferem bastante entre si. Confira se são mesmo da mesma origem e configuração.",
                            );
                        }
                    }
                    None => {
                        ui.weak("Consistência não calculável com um só exemplar.");
                    }
                }
            }
        });
    if escolher {
        if let Some(a) = rfd::FileDialog::new().set_title("Arquivos de referência").pick_files() {
            f.arquivos = a;
            f.resultado = None;
        }
    }
    if criar {
        let (nome, descricao, arquivos) = (f.nome.clone(), f.descricao.clone(), f.arquivos.clone());
        let (tx, rx) = mpsc::channel();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let r = Motor::criar_referencia(&nome, &descricao, &arquivos).map_err(|e| e.to_string());
            let _ = tx.send(r);
            c.request_repaint();
        });
        f.job = Some(rx);
        f.resultado = None;
    }
    let pendente = match substituir {
        Some(true) => f.confirmar.take(),
        Some(false) => {
            f.confirmar = None;
            None
        }
        None => None,
    };
    if aberta {
        st.assin.form = Some(f);
    }
    if let Some((r, destino)) = pendente {
        // O formulário precisa existir para receber o resultado.
        st.gravar_referencia(r, destino);
    }
    if st.assin.form.as_ref().is_some_and(|f| f.job.is_some()) {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

fn janela_lista_referencias(ctx: &egui::Context, st: &mut AppState) {
    if !st.assin.janela_lista {
        return;
    }
    let mut aberta = true;
    let mut recarregar = false;
    let a = &st.assin;
    egui::Window::new("Referências carregadas").id(Id::unique("janela_lista_ref")).open(&mut aberta).default_size([640.0, 340.0]).show(ctx, |ui| {
        ui.label("Pasta da biblioteca:");
        match &a.dir {
            Some(d) => texto_selecionavel(ui, d.display().to_string()),
            None => {
                ui.weak("(indisponível: variável APPDATA ausente)");
            }
        }
        ui.horizontal(|ui| {
            recarregar = ui.button("Recarregar biblioteca").clicked();
            ui.weak(format!("{} referência(s)", a.refs.len()));
        });
        ui.weak("A similaridade com uma referência é uma medida de proximidade estrutural; não identifica a origem por si só.");
        if !a.erros.is_empty() {
            ui.add_space(4.0);
            ui.colored_label(cor_severidade(vfsa_core::Severity::Error), "Arquivos ilegíveis (não usados):");
            for e in &a.erros {
                ui.add(egui::Label::new(RichText::new(e.as_str()).font(mono())).selectable(true));
            }
        }
        ui.add_space(4.0);
        TableBuilder::new(ui)
            .id_salt("tabela_referencias")
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(Align::Center))
            .column(Column::initial(200.0).at_least(60.0).clip(true))
            .column(Column::initial(90.0).at_least(50.0).clip(true))
            .column(Column::initial(80.0).at_least(50.0).clip(true))
            .column(Column::remainder().at_least(80.0).clip(true))
            .min_scrolled_height(0.0)
            .header(ALTURA_LINHA, |mut h| {
                for (t, ajuda) in [
                    ("Nome", ""),
                    ("Formato", ""),
                    ("Exemplares", ""),
                    ("Consistência", "Menor similaridade entre dois exemplares da referência."),
                ] {
                    h.col(|ui| {
                        let r = ui.strong(t);
                        if !ajuda.is_empty() {
                            r.on_hover_text(ajuda);
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(ALTURA_LINHA, a.refs.len(), |mut row| {
                    let r = &a.refs[row.index()];
                    row.col(|ui| {
                        let l = ui.add(egui::Label::new(r.nome.as_str()).truncate());
                        if !r.descricao.is_empty() {
                            l.on_hover_text(r.descricao.as_str());
                        }
                    });
                    row.col(|ui| {
                        ui.label(r.exemplares.first().map_or("", |e| e.assinatura.formato.as_str()));
                    });
                    row.col(|ui| {
                        ui.label(r.exemplares.len().to_string());
                    });
                    row.col(|ui| {
                        ui.label(r.consistencia().map_or("–".to_string(), |c| pct(c, 1)));
                    });
                });
            });
    });
    if recarregar {
        st.recarregar_biblioteca();
    }
    st.assin.janela_lista = aberta;
}

// ---------------------------------------------------------------------------
// Figuras para o relatório
// ---------------------------------------------------------------------------

/// Série reduzida pronta para guardar como figura, mais o que a janela mostra.
pub struct FormFigura {
    pub sha256: String,
    pub arquivo: String,
    pub titulo: String,
    pub nota: String,
    pub rotulo_x: String,
    pub rotulo_y: String,
    pub pontos: Vec<(f64, f64)>,
    pub destacados: Vec<usize>,
    /// Pontos da série original (antes da redução).
    pub total_original: usize,
}

/// Reduz a série ao limite de pontos da figura (preservando picos) e traduz os
/// índices destacados (da série original) para a série reduzida. Os pontos
/// destacados nunca são descartados pela redução. Pontos sem valor finito saem.
pub fn figura_da_serie(pontos: &[Ponto], eixo: Eixo, destaques: &[usize]) -> (Vec<(f64, f64)>, Vec<usize>) {
    let n = pontos.len();
    let mut idx: Vec<usize> = if n <= MAX_PONTOS {
        (0..n).collect()
    } else {
        // Cada balde contribui com até 2 pontos, mais o primeiro e o último.
        reduzir_minmax(pontos, eixo, pontos[0].x(eixo), pontos[n - 1].x(eixo), MAX_PONTOS / 2 - 1)
    };
    idx.retain(|&i| pontos[i].x(eixo).is_finite() && pontos[i].y.is_finite());
    for &d in destaques {
        if d < n && idx.len() < MAX_PONTOS && pontos[d].x(eixo).is_finite() && pontos[d].y.is_finite() && idx.binary_search(&d).is_err() {
            idx.push(d);
            idx.sort_unstable();
        }
    }
    let mut destacados: Vec<usize> = destaques.iter().filter_map(|d| idx.binary_search(d).ok()).collect();
    destacados.sort_unstable();
    destacados.dedup();
    (idx.iter().map(|&i| (pontos[i].x(eixo), pontos[i].y)).collect(), destacados)
}

fn janela_figura(ctx: &egui::Context, st: &mut AppState) {
    let Some(mut f) = st.lote.form_figura.take() else { return };
    let mut aberta = true;
    let mut adicionar = false;
    let mut cancelar = false;
    egui::Window::new("Adicionar ao relatório").id(Id::unique("janela_figura")).open(&mut aberta).collapsible(false).default_width(480.0).show(ctx, |ui| {
        ui.label("Arquivo:");
        texto_selecionavel(ui, f.arquivo.as_str());
        ui.weak(format!(
            "{} ponto(s) na figura{}; {} destacado(s). Eixos: {} × {}.",
            f.pontos.len(),
            if f.total_original > f.pontos.len() { format!(" (série reduzida de {} pontos, preservando picos)", f.total_original) } else { String::new() },
            f.destacados.len(),
            f.rotulo_x,
            f.rotulo_y
        ));
        ui.add_space(4.0);
        egui::Grid::new("form_figura").num_columns(2).show(ui, |ui| {
            ui.label("Título:");
            ui.add(egui::TextEdit::singleline(&mut f.titulo).desired_width(340.0));
            ui.end_row();
            ui.label("Nota:");
            ui.add(egui::TextEdit::multiline(&mut f.nota).desired_width(340.0).desired_rows(3).hint_text("o que o gráfico mostra e por que importa (opcional)"));
            ui.end_row();
        });
        ui.weak("A figura fica guardada no caso e entra no relatório sob o arquivo de mesmo SHA-256. A inclusão fica registrada na auditoria.");
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            adicionar = ui.add_enabled(!f.titulo.trim().is_empty(), egui::Button::new("Adicionar")).clicked();
            cancelar = ui.button("Cancelar").clicked();
        });
    });
    if adicionar {
        let fig = Figura {
            id: 0,
            sha256: f.sha256.clone(),
            titulo: f.titulo.trim().to_string(),
            nota: f.nota.trim().to_string(),
            rotulo_x: f.rotulo_x.clone(),
            rotulo_y: f.rotulo_y.clone(),
            pontos: f.pontos.clone(),
            destacados: f.destacados.clone(),
        };
        let r = st.lote.caso.as_ref().map(|c| c.caso.adicionar_figura(&fig));
        match r {
            Some(Ok(_)) => st.lote.aviso = Some((format!("Figura \"{}\" adicionada ao relatório do caso.", fig.titulo), std::time::Instant::now())),
            Some(Err(e)) => {
                st.erro("Erro ao adicionar a figura", e.to_string());
                st.lote.form_figura = Some(f);
            }
            None => {}
        }
    } else if aberta && !cancelar {
        st.lote.form_figura = Some(f);
    }
}

/// Confirmação discreta (alguns segundos, canto inferior direito).
fn aviso_discreto(ctx: &egui::Context, st: &mut AppState) {
    let Some((texto, t0)) = &st.lote.aviso else { return };
    if t0.elapsed() > std::time::Duration::from_secs(5) {
        st.lote.aviso = None;
        return;
    }
    egui::Area::new(Id::unique("aviso_discreto")).anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, -16.0]).order(egui::Order::Tooltip).show(ctx, |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.label(texto.as_str());
        });
    });
    ctx.request_repaint_after(std::time::Duration::from_millis(500));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marcas(v: &[&str]) -> HashSet<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn selecao_de_itens_do_relatorio() {
        let todos = ["/p/a", "/p/b", "/p/c", "/p/d"];
        // Todos: sem restrição (relatório completo).
        assert_eq!(montar_selecao(Escopo::Todos, &todos, &["/p/a"], &marcas(&["/p/b"])), None);
        // Visíveis: os do filtro atual, na ordem do caso (não na ordem de exibição).
        assert_eq!(montar_selecao(Escopo::Visiveis, &todos, &["/p/d", "/p/b"], &marcas(&[])), Some(vec!["/p/b".to_string(), "/p/d".to_string()]));
        // Nada visível: seleção vazia (a janela desabilita "gerar").
        assert_eq!(montar_selecao(Escopo::Visiveis, &todos, &[], &marcas(&[])), Some(vec![]));
        // Escolhidos: só os marcados que existem no caso; marcas de itens removidos são ignoradas.
        assert_eq!(montar_selecao(Escopo::Escolhidos, &todos, &[], &marcas(&["/p/c", "/p/a", "/p/removido"])), Some(vec!["/p/a".to_string(), "/p/c".to_string()]));
        // Se a escolha cobre o caso inteiro, o relatório não é parcial.
        assert_eq!(montar_selecao(Escopo::Escolhidos, &todos, &[], &marcas(&["/p/a", "/p/b", "/p/c", "/p/d"])), None);
        assert_eq!(montar_selecao(Escopo::Visiveis, &todos, &todos, &marcas(&[])), None);
    }

    fn serie(n: usize) -> Vec<Ponto> {
        (0..n).map(|i| Ponto { id: i as u32, offset: i as u64 * 10, ordem: i as u32, y: (i % 7) as f64 }).collect()
    }

    #[test]
    fn serie_curta_vai_inteira_com_destaques_traduzidos() {
        let p = serie(100);
        let (pts, dest) = figura_da_serie(&p, Eixo::Offset, &[5, 50, 5, 999]);
        assert_eq!(pts.len(), 100);
        assert_eq!(pts[5], (50.0, 5.0));
        // Repetidos e fora da série somem; a ordem é a da série.
        assert_eq!(dest, [5, 50]);
        let (pts, dest) = figura_da_serie(&p, Eixo::Ordem, &[]);
        assert_eq!((pts[3], dest.len()), ((3.0, 3.0), 0));
    }

    #[test]
    fn serie_longa_e_reduzida_ao_limite_preservando_picos_e_destaques() {
        let mut p = serie(40_000);
        p[12_345].y = 1000.0; // pico
        p[20_001].y = -500.0; // vale
        let (pts, dest) = figura_da_serie(&p, Eixo::Offset, &[20_001, 777]);
        assert!(pts.len() <= MAX_PONTOS, "{}", pts.len());
        assert!(pts.len() > 1000);
        assert!(pts.iter().any(|q| q.1 == 1000.0) && pts.iter().any(|q| q.1 == -500.0));
        assert!(pts.windows(2).all(|w| w[0].0 <= w[1].0));
        // Cada destaque aponta para o ponto de mesmo x que na série original.
        assert_eq!(dest.len(), 2);
        let xs: Vec<f64> = dest.iter().map(|&i| pts[i].0).collect();
        assert!(xs.contains(&(20_001.0 * 10.0)) && xs.contains(&7770.0));
        assert!(dest.windows(2).all(|w| w[0] < w[1]) && dest.iter().all(|&i| i < pts.len()));
    }

    #[test]
    fn pontos_nao_finitos_nao_vao_para_a_figura() {
        let mut p = serie(10);
        p[3].y = f64::NAN;
        p[4].y = f64::INFINITY;
        let (pts, dest) = figura_da_serie(&p, Eixo::Ordem, &[3, 5]);
        assert_eq!(pts.len(), 8);
        assert!(pts.iter().all(|q| q.0.is_finite() && q.1.is_finite()));
        // O destaque de um ponto descartado some; o outro é reindexado (5 vira 3).
        assert_eq!(dest, [3]);
        assert_eq!(pts[3].0, 5.0);
    }
}
