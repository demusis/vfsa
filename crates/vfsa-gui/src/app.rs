//! Aplicativo eframe: dock, menus, barra de ferramentas, atalhos e carga de
//! arquivos em segundo plano.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use eframe::egui::{self, Id, Key, Modifiers, Panel, RichText, TextEdit, Ui};
use egui_dock::{DockArea, DockState, NodeIndex, Style, TabViewer};

use vfsa_mediainfo::MediaInfo;
use vfsa_rules::{Estado, Perfil, Resultado};

use crate::anotacoes_io::{self, ArquivoAnotacoes, Onde};
use crate::avaliacao;
use crate::document::{format_offset, Document, Hash, Loaded};
use crate::panels::{self, mono};
use crate::search::{self, SearchKey, SearchMode};

const ID_IR_PARA: &str = "campo_ir_para";
const ID_BUSCA: &str = "campo_busca";

// ---------------------------------------------------------------------------
// Estado
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Explorador,
    Estrutura,
    Propriedades,
    Hex,
    Perfis,
    MediaInfo,
    Grafico,
    Comparar,
    Mensagens,
    Anotacoes,
    Lote,
    Quadros,
    LinhaTempo,
}

impl Tab {
    pub const TODAS: [Tab; 13] = [
        Tab::Explorador,
        Tab::Estrutura,
        Tab::Lote,
        Tab::Propriedades,
        Tab::Hex,
        Tab::Perfis,
        Tab::MediaInfo,
        Tab::Grafico,
        Tab::Quadros,
        Tab::Comparar,
        Tab::Mensagens,
        Tab::Anotacoes,
        Tab::LinhaTempo,
    ];

    pub fn titulo(self) -> &'static str {
        match self {
            Tab::Explorador => "Explorador",
            Tab::Estrutura => "Estrutura",
            Tab::Propriedades => "Propriedades",
            Tab::Hex => "Hex",
            Tab::Perfis => "Perfis",
            Tab::MediaInfo => "MediaInfo",
            Tab::Grafico => "Gráficos",
            Tab::Comparar => "Comparar",
            Tab::Mensagens => "Mensagens",
            Tab::Anotacoes => "Anotações",
            Tab::Lote => "Lote",
            Tab::Quadros => "Quadros",
            Tab::LinhaTempo => "Linha do tempo",
        }
    }
}

/// Um arquivo na lista do Explorador.
pub enum Entry {
    Carregando { id: u64, path: PathBuf, rx: Receiver<Result<Loaded, String>> },
    Pronto(Document),
    Falhou { id: u64, path: PathBuf, erro: String },
}

impl Entry {
    pub fn id(&self) -> u64 {
        match self {
            Entry::Carregando { id, .. } | Entry::Falhou { id, .. } => *id,
            Entry::Pronto(d) => d.id,
        }
    }

    pub fn path(&self) -> PathBuf {
        match self {
            Entry::Carregando { path, .. } | Entry::Falhou { path, .. } => path.clone(),
            Entry::Pronto(d) => d.loaded.evidence.path.clone(),
        }
    }

    pub fn nome(&self) -> String {
        let p = self.path();
        p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
    }
}

/// Janelas de diálogo pendentes (erros, avisos e confirmações).
pub enum Dialogo {
    /// Erro ou aviso com texto selecionável e botão Fechar.
    Mensagem { titulo: String, msg: String },
    /// Arquivo de anotações que não confere com a evidência aberta.
    Divergencia { doc_id: u64, arq: ArquivoAnotacoes, difs: Vec<String> },
    /// Fechar documento com anotações não salvas.
    FecharDoc(u64),
    /// Fechar o aplicativo com anotações não salvas.
    FecharApp,
}

/// Pedido de E/S de anotações feito por um painel, atendido pelo aplicativo
/// no começo do quadro seguinte (os diálogos de arquivo não rodam dentro dos painéis).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pedido {
    /// Salvar em arquivo (diálogo).
    Salvar(u64),
    /// Salvar no caso aberto.
    SalvarCaso(u64),
    /// Mesclar as anotações que o caso oferecia para o documento.
    MesclarCaso(u64),
    Carregar,
}

/// Pasta "Documentos" do usuário, ponto de partida do diálogo de salvar
/// (nunca a pasta da evidência).
pub fn pasta_documentos() -> Option<PathBuf> {
    let base = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let p = PathBuf::from(base).join("Documents");
    p.is_dir().then_some(p)
}

#[derive(Clone, Copy)]
pub struct Prefs {
    pub escuro: bool,
    pub hex: bool,
}

pub struct Barra {
    pub ir_para: String,
    pub ir_para_erro: Option<String>,
    pub consulta: String,
    pub modo: SearchMode,
    pub busca_erro: Option<String>,
    pub focar_ir_para: bool,
    pub focar_busca: bool,
    /// Navegação pedida enquanto a busca ainda não terminou (true = próximo).
    pub nav_pendente: Option<bool>,
}

pub struct EstadoMensagens {
    pub filtro: [bool; 3], // Info, Aviso, Erro
    pub selecionada: Option<usize>,
    /// (id do documento, máscara do filtro, índices dos diagnósticos visíveis)
    pub cache: Option<(u64, u8, Vec<u32>)>,
}

/// Perfil de verificação carregado (embutido ou do disco).
pub struct PerfilCarregado {
    pub id: u64,
    pub perfil: Arc<Perfil>,
    /// `None` para perfis embutidos.
    pub origem: Option<PathBuf>,
    pub ativo: bool,
}

/// Estado do painel "MediaInfo".
pub struct EstadoMediaInfo {
    pub filtro: String,
    /// (id do documento, consulta, pares (trilha, campo) visíveis)
    pub cache: Option<(u64, String, Vec<(u32, u32)>)>,
}

pub struct AppState {
    pub entries: Vec<Entry>,
    pub active: Option<u64>,
    pub ultimo_aberto: Option<u64>,
    next_id: u64,
    pub prefs: Prefs,
    pub barra: Barra,
    pub msg: EstadoMensagens,
    pub legenda_anotacao: String,
    /// Um campo de observação do painel Anotações tinha o foco no quadro anterior.
    pub editando_obs: bool,
    pub avisos: Vec<String>,
    /// MediaInfo carregado uma vez (compartilhado com as threads de carga).
    pub mediainfo: Result<Arc<MediaInfo>, String>,
    pub perfis: Vec<PerfilCarregado>,
    next_perfil: u64,
    /// Erros de carga de perfil, mostrados em janelas dispensáveis.
    pub erros_perfil: Vec<String>,
    /// Filtro de estados do painel Perfis (ordem de `avaliacao::ESTADOS`).
    pub perfis_filtro: [bool; 5],
    /// Mostrar também os perfis que não se aplicam ao formato do arquivo.
    pub perfis_mostrar_na: bool,
    /// Editor de perfis (janela própria).
    pub editor_perfil: crate::editor_perfil::EstadoEditor,
    pub mi_ui: EstadoMediaInfo,
    /// Estado do painel "Gráficos" (por documento).
    pub grafico: panels::grafico::EstadoGrafico,
    /// Estado da aba "Comparar".
    pub comparar: panels::comparar::EstadoComparar,
    /// Buscas salvas (embutidas + do usuário).
    pub buscas: crate::buscas::EstadoBuscas,
    pub dialogos: Vec<Dialogo>,
    pub pedido: Option<Pedido>,
    /// Última pasta usada para anotações nesta sessão.
    pub dir_anotacoes: Option<PathBuf>,
    /// Caso pericial e tabela de análise em lote.
    pub lote: crate::caso_ui::EstadoLote,
    /// Biblioteca de referências (assinaturas estruturais).
    pub assin: crate::caso_ui::EstadoAssinaturas,
    /// Aba a focar no próximo quadro (pedida por um painel).
    pub focar_aba: Option<Tab>,
    /// Aba "Quadros" (sequência de quadros e GOP, por documento).
    pub quadros: panels::quadros::EstadoQuadros,
    /// Extração de bytes, trechos não referenciados e trilhas.
    pub extrair: crate::extrair_ui::EstadoExtracao,
    /// Arquivo da lista de perfis lembrados e a última lista gravada nele.
    pub perfis_lembrados: Option<(PathBuf, Vec<PathBuf>)>,
}

pub fn active_doc(entries: &mut [Entry], active: Option<u64>) -> Option<&mut Document> {
    entries.iter_mut().find_map(|e| match e {
        Entry::Pronto(d) if Some(d.id) == active => Some(d),
        _ => None,
    })
}

impl AppState {
    fn novo() -> Self {
        let (buscas, erro_buscas) = crate::buscas::EstadoBuscas::carregar();
        let mut st = AppState {
            entries: Vec::new(),
            active: None,
            ultimo_aberto: None,
            next_id: 1,
            prefs: Prefs { escuro: true, hex: true },
            barra: Barra {
                ir_para: String::new(),
                ir_para_erro: None,
                consulta: String::new(),
                modo: SearchMode::NomeNo,
                busca_erro: None,
                focar_ir_para: false,
                focar_busca: false,
                nav_pendente: None,
            },
            msg: EstadoMensagens { filtro: [true; 3], selecionada: None, cache: None },
            legenda_anotacao: String::new(),
            editando_obs: false,
            avisos: Vec::new(),
            mediainfo: MediaInfo::load().map(Arc::new).map_err(|e| e.to_string()),
            perfis: Vec::new(),
            next_perfil: 1,
            erros_perfil: Vec::new(),
            perfis_filtro: [true; 5],
            perfis_mostrar_na: false,
            editor_perfil: Default::default(),
            mi_ui: EstadoMediaInfo { filtro: String::new(), cache: None },
            grafico: Default::default(),
            comparar: Default::default(),
            buscas,
            dialogos: Vec::new(),
            pedido: None,
            dir_anotacoes: None,
            lote: crate::caso_ui::EstadoLote::novo(),
            assin: crate::caso_ui::EstadoAssinaturas::novo(),
            focar_aba: None,
            quadros: Default::default(),
            extrair: Default::default(),
            perfis_lembrados: None,
        };
        if let Some(e) = erro_buscas {
            st.erro("Buscas salvas", e);
        }
        st
    }

    pub fn adicionar_perfil(&mut self, perfil: Perfil, origem: Option<PathBuf>) {
        // Recarregar o mesmo arquivo substitui o perfil anterior.
        if let Some(o) = &origem {
            self.perfis.retain(|p| p.origem.as_ref() != Some(o));
        }
        let id = self.next_perfil;
        self.next_perfil += 1;
        self.perfis.push(PerfilCarregado { id, perfil: Arc::new(perfil), origem, ativo: true });
    }

    /// Carrega perfis do disco; falhas viram janelas de erro, nunca somem.
    pub fn carregar_perfis(&mut self, caminhos: Vec<PathBuf>) {
        for c in caminhos {
            match avaliacao::carregar_perfil(&c) {
                Ok(p) => self.adicionar_perfil(p, Some(c)),
                Err(e) => self.erros_perfil.push(e),
            }
        }
    }

    /// Arquivos dos perfis carregados do disco, na ordem da lista.
    fn origens_dos_perfis(&self) -> Vec<PathBuf> {
        self.perfis.iter().filter_map(|p| p.origem.clone()).collect()
    }

    /// Recarrega os perfis lembrados da sessão anterior e passa a lembrar os atuais.
    fn lembrar_perfis(&mut self) {
        let Some(arq) = crate::perfis_lembrados::caminho_padrao() else { return };
        let (existem, sumiram): (Vec<PathBuf>, Vec<PathBuf>) = crate::perfis_lembrados::ler(&arq).into_iter().partition(|p| p.is_file());
        self.carregar_perfis(existem);
        if !sumiram.is_empty() {
            let lista: Vec<String> = sumiram.iter().map(|p| format!("• {}", p.display())).collect();
            self.erro(
                "Perfis lembrados",
                format!("Estes perfis da sessão anterior não foram encontrados e deixam de ser lembrados:\n{}", lista.join("\n")),
            );
        }
        // Lista vazia como "gravada" força regravar se algum perfil sumiu ou falhou.
        let gravada = if sumiram.is_empty() { self.origens_dos_perfis() } else { Vec::new() };
        self.perfis_lembrados = Some((arq, gravada));
    }

    /// Grava a lista de perfis do disco quando ela muda (carregar, remover, salvar no editor).
    fn sincronizar_perfis_lembrados(&mut self) {
        let atual = self.origens_dos_perfis();
        let Some((arq, gravada)) = &mut self.perfis_lembrados else { return };
        if *gravada == atual {
            return;
        }
        match crate::perfis_lembrados::gravar(arq, &atual) {
            Ok(()) => *gravada = atual,
            Err(e) => {
                self.perfis_lembrados = None;
                self.erro("Perfis lembrados", format!("{e}\nOs perfis carregados não serão lembrados na próxima sessão."));
            }
        }
    }

    pub fn ids_ativos(&self) -> Vec<u64> {
        self.perfis.iter().filter(|p| p.ativo).map(|p| p.id).collect()
    }

    pub fn doc_ativo(&mut self) -> Option<&mut Document> {
        active_doc(&mut self.entries, self.active)
    }

    /// Abre um arquivo: a análise roda em thread de fundo.
    pub fn abrir(&mut self, ctx: &egui::Context, path: PathBuf) {
        // Já aberto (ou em carga)? Só ativa.
        if let Some(e) = self.entries.iter().find(|e| e.path() == path) {
            if matches!(e, Entry::Pronto(_)) {
                self.active = Some(e.id());
            }
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        let (tx, rx) = mpsc::channel();
        let p = path.clone();
        let ctx = ctx.clone();
        let mi = self.mediainfo.as_ref().ok().cloned();
        std::thread::spawn(move || {
            let r = Loaded::open(&p, mi.as_deref());
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        self.entries.push(Entry::Carregando { id, path, rx });
        self.ultimo_aberto = Some(id);
    }

    /// Recebe os resultados das cargas em andamento.
    fn sondar_cargas(&mut self, ctx: &egui::Context) {
        let mut ativar = None;
        for e in self.entries.iter_mut() {
            let Entry::Carregando { id, path, rx } = e else { continue };
            let resultado = match rx.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => continue,
                Err(TryRecvError::Disconnected) => Err("Falha interna ao analisar o arquivo.".to_string()),
            };
            let (id, path) = (*id, path.clone());
            *e = match resultado {
                Ok(loaded) => {
                    if self.active.is_none() || self.ultimo_aberto == Some(id) {
                        ativar = Some(id);
                    }
                    let mut doc = Document::new(id, loaded);
                    let c = ctx.clone();
                    doc.iniciar_hash(move || c.request_repaint());
                    Entry::Pronto(doc)
                }
                Err(erro) => Entry::Falhou { id, path, erro },
            };
        }
        if ativar.is_some() {
            self.active = ativar;
        }
    }

    /// Recebe avaliações prontas e dispara as que faltam (perfis novos ou
    /// documentos recém-carregados); descarta resultados de perfis removidos.
    fn sondar_avaliacoes(&mut self, ctx: &egui::Context) {
        let ids: Vec<u64> = self.perfis.iter().map(|p| p.id).collect();
        for e in self.entries.iter_mut() {
            let Entry::Pronto(d) = e else { continue };
            let mut mudou = false;
            if let Some(rx) = &d.aval_job {
                let recebido = match rx.try_recv() {
                    Ok(novos) => Some(novos),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => Some(
                        // A thread caiu: marca os perfis pendentes como não avaliáveis.
                        ids.iter()
                            .filter(|i| !d.resultados.iter().any(|(r, _)| r == *i))
                            .map(|i| (*i, resultado_falha_interna()))
                            .collect(),
                    ),
                };
                if let Some(novos) = recebido {
                    d.aval_job = None;
                    for (id, r) in novos {
                        if ids.contains(&id) && !d.resultados.iter().any(|(i, _)| *i == id) {
                            avaliacao::expandir_todos(id, &r, &mut d.aval.expandidos);
                            d.resultados.push((id, r));
                            mudou = true;
                        }
                    }
                }
            }
            let antes = d.resultados.len();
            d.resultados.retain(|(id, _)| ids.contains(id));
            mudou |= d.resultados.len() != antes;
            if mudou {
                d.resultados.sort_by_key(|(id, _)| ids.iter().position(|i| i == id));
                d.aval_versao += 1;
                d.aval.exp_versao += 1;
            }
            if d.aval_job.is_none() {
                let faltam: Vec<(u64, Arc<Perfil>)> = self
                    .perfis
                    .iter()
                    .filter(|p| !d.resultados.iter().any(|(i, _)| *i == p.id))
                    .map(|p| (p.id, p.perfil.clone()))
                    .collect();
                if !faltam.is_empty() {
                    let (tx, rx) = mpsc::channel();
                    let loaded = d.loaded.clone();
                    let ctx = ctx.clone();
                    std::thread::spawn(move || {
                        let doc = vfsa_rules::Documento { arquivo: &loaded.parsed, fatos: loaded.facts.as_ref() };
                        let r = faltam.iter().map(|(id, p)| (*id, vfsa_rules::avaliar(p, &doc))).collect();
                        let _ = tx.send(r);
                        ctx.request_repaint();
                    });
                    d.aval_job = Some(rx);
                }
            }
        }
    }

    /// Fecha o documento, perguntando antes se houver anotações não salvas.
    pub fn pedir_fechar(&mut self, id: u64) {
        let suja = self.entries.iter().any(|e| matches!(e, Entry::Pronto(d) if d.id == id && d.anotacoes_sujas));
        if !suja {
            self.fechar(id);
        } else if !self.dialogos.iter().any(|d| matches!(d, Dialogo::FecharDoc(i) if *i == id)) {
            self.dialogos.push(Dialogo::FecharDoc(id));
        }
    }

    fn doc_por_id(&mut self, id: u64) -> Option<&mut Document> {
        active_doc(&mut self.entries, Some(id))
    }

    pub(crate) fn erro(&mut self, titulo: &str, msg: String) {
        self.dialogos.push(Dialogo::Mensagem { titulo: titulo.into(), msg });
    }

    /// Recolhe hashes prontos e confere arquivos de anotações que esperavam por eles.
    fn sondar_anotacoes(&mut self) {
        let mut conferir = Vec::new();
        for e in self.entries.iter_mut() {
            let Entry::Pronto(d) = e else { continue };
            d.sondar_hash();
            if d.carga_pendente.is_some() && !matches!(d.hash, Hash::Calculando { .. }) {
                let arq = d.carga_pendente.take().unwrap();
                let difs = anotacoes_io::divergencias(&arq, d.loaded.bytes().len() as u64, d.sha512(), d.sha256());
                conferir.push((d.id, arq, difs));
            }
        }
        for (doc_id, arq, difs) in conferir {
            if difs.is_empty() {
                self.aplicar_anotacoes(doc_id, &arq);
            } else {
                self.dialogos.push(Dialogo::Divergencia { doc_id, arq, difs });
            }
        }
    }

    /// Mescla as anotações do arquivo no documento e relata o resultado.
    fn aplicar_anotacoes(&mut self, doc_id: u64, arq: &ArquivoAnotacoes) {
        let Some(doc) = self.doc_por_id(doc_id) else { return };
        let tam = doc.loaded.bytes().len() as u64;
        let (itens, recalculados) = {
            let raiz = &doc.loaded.parsed.root;
            anotacoes_io::normalizar(arq, |o, t| crate::document::local_da_faixa(raiz, &(o..o.saturating_add(t))))
        };
        let m = anotacoes_io::mesclar(&doc.anotacoes_salvas(), &itens, tam);
        let n = m.novas.len();
        for a in m.novas {
            doc.add_annotation(a.offset..a.offset + a.tamanho, a.observacao);
        }
        let mut msg = format!("{n} anotações adicionadas.");
        if m.duplicadas > 0 {
            msg.push_str(&format!("\n{} já existiam (mesmo offset, tamanho e observação) e foram ignoradas.", m.duplicadas));
        }
        if recalculados > 0 {
            msg.push_str(&format!("\n{recalculados} anotações tiveram o local recalculado."));
        }
        if m.fora > 0 {
            msg.push_str(&format!(
                "\n{} fora do arquivo ({tam} bytes) ou com tamanho zero, ignoradas.",
                m.fora
            ));
        }
        self.dialogos.push(Dialogo::Mensagem { titulo: "Anotações carregadas".into(), msg });
    }

    /// Salva as anotações do documento no caso aberto (uma gravação pequena, feita na thread da interface).
    pub fn salvar_no_caso(&mut self, id: u64) -> bool {
        let Some(rotulo) = self.lote.rotulo_caso() else { return false };
        let Some(doc) = active_doc(&mut self.entries, Some(id)) else { return false };
        let (Some(sha), Some(sha512)) = (doc.sha256().map(str::to_owned), doc.sha512().map(str::to_owned)) else { return false };
        let (_, arq) = montar_arquivo(doc, sha.clone(), sha512);
        let Some(c) = &self.lote.caso else { return false };
        match c.caso.gravar_anotacoes(&sha, &arq.para_json()) {
            Ok(()) => {
                doc.anotacoes_sujas = false;
                doc.onde = Onde::Caso(rotulo);
                self.atualizar_contagem_anotacoes();
                true
            }
            Err(e) => {
                self.erro("Erro ao salvar anotações no caso", e.to_string());
                false
            }
        }
    }

    /// Salva onde o usuário espera: no caso, se houver um aberto; senão em arquivo.
    pub fn salvar_padrao(&mut self, id: u64) -> bool {
        if self.lote.caso.is_some() {
            self.salvar_no_caso(id)
        } else {
            self.salvar_anotacoes(id)
        }
    }

    /// Recalcula quantas anotações o caso guarda por SHA-256 (coluna do Lote).
    pub fn atualizar_contagem_anotacoes(&mut self) {
        self.lote.anot_contagem = match &self.lote.caso {
            Some(c) => c.caso.todas_anotacoes().map(|t| anotacoes_io::contagens_por_sha(&t)).unwrap_or_default(),
            None => Default::default(),
        };
        self.lote.versao += 1;
    }

    /// Acompanha o caso aberto: atualiza contagens e consulta, para cada
    /// documento com hash pronto, as anotações que o caso guarda.
    fn sondar_caso_anotacoes(&mut self) {
        let atual = self.lote.caso.as_ref().map(|c| c.caso.dir.clone());
        if self.lote.anot_caso != atual {
            self.lote.anot_caso = atual.clone();
            self.atualizar_contagem_anotacoes();
            if atual.is_none() {
                for e in self.entries.iter_mut() {
                    if let Entry::Pronto(d) = e {
                        d.consultado_no_caso = None;
                        d.oferta_caso = None;
                        d.carregadas_do_caso = None;
                    }
                }
            }
        }
        let (Some(dir), Some(rotulo)) = (atual, self.lote.rotulo_caso()) else { return };
        let mut erros = Vec::new();
        for e in self.entries.iter_mut() {
            let Entry::Pronto(d) = e else { continue };
            if d.consultado_no_caso.as_ref() == Some(&dir) {
                continue;
            }
            let Some(sha) = d.sha256().map(str::to_owned) else { continue };
            d.consultado_no_caso = Some(dir.clone());
            let Some(c) = &self.lote.caso else { continue };
            let json = match c.caso.anotacoes(&sha) {
                Ok(Some(j)) => j,
                Ok(None) => continue,
                Err(err) => {
                    erros.push(err.to_string());
                    continue;
                }
            };
            let arq = match anotacoes_io::interpretar(&json) {
                Ok(a) => a,
                Err(err) => {
                    erros.push(format!("Anotações do caso para {}: {err}", d.loaded.evidence.path.display()));
                    continue;
                }
            };
            match anotacoes_io::decidir_carga_caso(d.annotations.len(), arq.anotacoes.len()) {
                anotacoes_io::AcaoCaso::Nada => {}
                anotacoes_io::AcaoCaso::OferecerMesclar => d.oferta_caso = Some(arq),
                anotacoes_io::AcaoCaso::CarregarAuto => {
                    let tam = d.loaded.bytes().len() as u64;
                    let (itens, _) = {
                        let raiz = &d.loaded.parsed.root;
                        anotacoes_io::normalizar(&arq, |o, t| crate::document::local_da_faixa(raiz, &(o..o.saturating_add(t))))
                    };
                    let m = anotacoes_io::mesclar(&d.anotacoes_salvas(), &itens, tam);
                    let n = m.novas.len();
                    for a in m.novas {
                        d.add_annotation(a.offset..a.offset + a.tamanho, a.observacao);
                    }
                    d.anotacoes_sujas = false;
                    d.onde = Onde::Caso(rotulo.clone());
                    d.carregadas_do_caso = Some(n);
                }
            }
        }
        for m in erros {
            self.erro("Anotações do caso", m);
        }
    }

    /// Mescla no documento as anotações que o caso oferecia.
    pub fn mesclar_oferta_caso(&mut self, id: u64) {
        let Some(arq) = self.doc_por_id(id).and_then(|d| d.oferta_caso.take()) else { return };
        self.aplicar_anotacoes(id, &arq);
    }

    /// Salva as anotações do documento. Devolve `true` se o arquivo foi gravado.
    /// Exige o SHA-256 pronto; o ponto de partida do diálogo nunca é a pasta da evidência.
    pub fn salvar_anotacoes(&mut self, id: u64) -> bool {
        let dir = self.dir_anotacoes.clone().or_else(pasta_documentos);
        let protegidos = self.protegidos(&[]);
        let Some(doc) = active_doc(&mut self.entries, Some(id)) else { return false };
        let (Some(sha), Some(sha512)) = (doc.sha256().map(str::to_owned), doc.sha512().map(str::to_owned)) else { return false };
        let (nome, arq) = montar_arquivo(doc, sha, sha512);
        let mut dlg = rfd::FileDialog::new()
            .set_title("Salvar anotações")
            .add_filter("Anotações VFSA (.json)", &["json"])
            .set_file_name(format!("{nome}.anotacoes.json"));
        if let Some(d) = dir {
            dlg = dlg.set_directory(d);
        }
        let Some(escolhido) = dlg.save_file() else { return false };
        // Mesma política das demais saídas: nunca na pasta (ou subpasta) de uma evidência.
        let destino = match vfsa_batch::saida::destino_permitido(&protegidos, &escolhido) {
            Ok(d) => d,
            Err(e) => {
                self.erro("Destino recusado", e);
                return false;
            }
        };
        match vfsa_batch::saida::gravar_bytes(&destino, arq.para_json().as_bytes(), true) {
            Ok(()) => {
                doc.anotacoes_sujas = false;
                doc.onde = Onde::Arquivo(destino.file_name().map_or_else(|| destino.display().to_string(), |n| n.to_string_lossy().into_owned()));
                self.dir_anotacoes = destino.parent().map(|p| p.to_path_buf());
                true
            }
            Err(e) => {
                self.erro("Erro ao salvar anotações", e);
                false
            }
        }
    }

    /// Lê um arquivo de anotações para o documento ativo; a conferência com a
    /// evidência acontece quando o SHA-256 estiver pronto.
    pub fn carregar_anotacoes(&mut self) {
        let Some(id) = self.active.filter(|i| self.entries.iter().any(|e| matches!(e, Entry::Pronto(d) if d.id == *i))) else {
            self.erro("Carregar anotações", "Abra um arquivo de evidência antes de carregar anotações.".into());
            return;
        };
        let mut dlg = rfd::FileDialog::new()
            .set_title("Carregar anotações")
            .add_filter("Anotações VFSA (.json)", &["json"]);
        if let Some(d) = self.dir_anotacoes.clone().or_else(pasta_documentos) {
            dlg = dlg.set_directory(d);
        }
        let Some(caminho) = dlg.pick_file() else { return };
        self.dir_anotacoes = caminho.parent().map(|p| p.to_path_buf());
        const LIMITE: u64 = 256 << 20;
        let lido = match std::fs::metadata(&caminho) {
            Ok(m) if m.len() > LIMITE => Err(format!("O arquivo é grande demais para ser um arquivo de anotações ({} bytes).", m.len())),
            Ok(_) => std::fs::read_to_string(&caminho).map_err(|e| format!("Não foi possível ler o arquivo: {e}")),
            Err(e) => Err(format!("Não foi possível ler o arquivo: {e}")),
        };
        match lido.and_then(|t| anotacoes_io::interpretar(&t)) {
            Ok(arq) => {
                if let Some(d) = self.doc_por_id(id) {
                    d.carga_pendente = Some(arq);
                }
            }
            Err(e) => self.erro("Erro ao carregar anotações", format!("{}\n\n{e}", caminho.display())),
        }
    }

    fn atender_pedido(&mut self) {
        match self.pedido.take() {
            Some(Pedido::Salvar(id)) => {
                self.salvar_anotacoes(id);
            }
            Some(Pedido::MesclarCaso(id)) => self.mesclar_oferta_caso(id),
            Some(Pedido::SalvarCaso(id)) => {
                self.salvar_no_caso(id);
            }
            Some(Pedido::Carregar) => self.carregar_anotacoes(),
            None => {}
        }
    }

    pub fn fechar(&mut self, id: u64) {
        let Some(pos) = self.entries.iter().position(|e| e.id() == id) else { return };
        self.entries.remove(pos);
        if self.active == Some(id) {
            let prontos: Vec<u64> =
                self.entries.iter().filter(|e| matches!(e, Entry::Pronto(_))).map(|e| e.id()).collect();
            self.active = prontos.get(pos.saturating_sub(1)).or(prontos.first()).copied();
        }
    }

    fn ir_para_offset(&mut self) {
        let texto = self.barra.ir_para.clone();
        let Some(doc) = active_doc(&mut self.entries, self.active) else {
            self.barra.ir_para_erro = Some("Nenhum arquivo aberto.".into());
            return;
        };
        let tamanho = doc.loaded.bytes().len() as u64;
        self.barra.ir_para_erro = match search::parse_offset(&texto) {
            Err(e) => Some(e),
            Ok(o) if o >= tamanho => Some(format!("Offset fora do arquivo (tamanho: {tamanho} bytes).")),
            Ok(o) => {
                doc.select_offset(o, crate::document::Panel::Barra);
                None
            }
        };
    }

    /// Dispara/coleta a busca do documento ativo e executa navegação pendente.
    fn atualizar_busca(&mut self, ctx: &egui::Context) {
        let key = SearchKey { mode: self.barra.modo, query: self.barra.consulta.clone() };
        self.barra.busca_erro = None;
        let Some(doc) = active_doc(&mut self.entries, self.active) else { return };
        if let Some(job) = &doc.search_job {
            if let Ok(res) = job.rx.try_recv() {
                doc.search_results = Some(res);
                doc.search_job = None;
            }
        }
        if key.query.is_empty() {
            doc.search_job = None;
            doc.search_results = None;
            self.barra.nav_pendente = None;
            return;
        }
        if let Err(e) = search::validate(&key) {
            self.barra.busca_erro = Some(e);
            doc.search_job = None;
            doc.search_results = None;
            self.barra.nav_pendente = None;
            return;
        }
        let atualizado = doc.search_results.as_ref().is_some_and(|r| r.key == key);
        let rodando = doc.search_job.as_ref().is_some_and(|j| j.key == key);
        if !atualizado && !rodando {
            let c = ctx.clone();
            doc.search_job = Some(search::spawn(doc.loaded.clone(), key, move || c.request_repaint()));
        }
        if atualizado {
            if let Some(frente) = self.barra.nav_pendente.take() {
                navegar(doc, frente);
            }
        }
    }
}

/// Monta o documento de anotações do documento ativo (nome do arquivo e conteúdo).
fn montar_arquivo(doc: &Document, sha256: String, sha512: String) -> (String, ArquivoAnotacoes) {
    let nome = doc
        .loaded
        .evidence
        .path
        .file_name()
        .map_or_else(|| "evidencia".to_string(), |n| n.to_string_lossy().into_owned());
    let arq = ArquivoAnotacoes {
        versao_formato: anotacoes_io::VERSAO_FORMATO,
        versao_vfsa: env!("CARGO_PKG_VERSION").to_string(),
        arquivo: nome.clone(),
        tamanho: doc.loaded.bytes().len() as u64,
        sha256,
        sha512: Some(sha512),
        salvo_em: anotacoes_io::agora_iso(),
        anotacoes: doc.anotacoes_salvas(),
    };
    (nome, arq)
}

fn resultado_falha_interna() -> Resultado {
    Resultado {
        nome: "Perfil".into(),
        descricao: String::new(),
        estado: Estado::NaoAplicavel,
        resultado: "Não foi possível avaliar: falha interna ao avaliar o perfil.".into(),
        detalhe: String::new(),
        evidencias: vec![],
        filhos: vec![],
        alternativas: false,
    }
}

/// Seleciona a próxima/anterior ocorrência a partir da seleção atual.
pub fn navegar(doc: &mut Document, frente: bool) {
    let Some(res) = &doc.search_results else { return };
    let atual = match (&doc.selection.range, frente) {
        (Some(r), _) => search::key_of(r.start, doc.selection.node, doc.selection.field),
        (None, true) => (0, 0, -2),
        (None, false) => (u64::MAX, u32::MAX, 0),
    };
    let idx = if frente { search::proxima(&res.hits, atual) } else { search::anterior(&res.hits, atual) };
    let Some(idx) = idx else { return };
    let hit = res.hits[idx].clone();
    let modo = res.key.mode;
    let origem = crate::document::Panel::Barra;
    match (modo, hit.node, hit.field) {
        (SearchMode::NomeNo, Some(n), _) => doc.select_node(n, origem),
        (SearchMode::ValorCampo, Some(n), Some(f)) => doc.select_field(n, f, origem),
        _ => doc.select_range(hit.start..hit.start + hit.len.max(1), origem, false),
    }
}

// ---------------------------------------------------------------------------
// Dock
// ---------------------------------------------------------------------------

pub fn layout_padrao() -> DockState<Tab> {
    let mut dock = DockState::new(vec![Tab::Estrutura, Tab::Lote]);
    let tree = dock.main_surface_mut();
    let [topo, _base] = tree.split_below(
        NodeIndex::root(),
        0.62,
        vec![Tab::Hex, Tab::Perfis, Tab::MediaInfo, Tab::Grafico, Tab::Quadros, Tab::Comparar, Tab::Mensagens, Tab::Anotacoes, Tab::LinhaTempo],
    );
    let [centro, _esq] = tree.split_left(topo, 0.22, vec![Tab::Explorador]);
    let _ = tree.split_right(centro, 0.68, vec![Tab::Propriedades]);
    dock
}

struct Visualizador<'a> {
    st: &'a mut AppState,
}

impl TabViewer for Visualizador<'_> {
    type Tab = Tab;

    fn id(&mut self, tab: &mut Tab) -> Id {
        Id::unique(("aba", *tab as u8))
    }

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        tab.titulo().into()
    }

    fn ui(&mut self, ui: &mut Ui, tab: &mut Tab) {
        match tab {
            Tab::Explorador => panels::explorador::ui(ui, self.st),
            Tab::Estrutura => panels::estrutura::ui(ui, self.st),
            Tab::Propriedades => panels::propriedades::ui(ui, self.st),
            Tab::Hex => panels::hex::ui(ui, self.st),
            Tab::Perfis => panels::perfis::ui(ui, self.st),
            Tab::MediaInfo => panels::mediainfo::ui(ui, self.st),
            Tab::Grafico => panels::grafico::ui(ui, self.st),
            Tab::Comparar => panels::comparar::ui(ui, self.st),
            Tab::Mensagens => panels::mensagens::ui(ui, self.st),
            Tab::Anotacoes => panels::anotacoes::ui(ui, self.st),
            Tab::Lote => panels::lote::ui(ui, self.st),
            Tab::Quadros => panels::quadros::ui(ui, self.st),
            Tab::LinhaTempo => panels::linha_tempo::ui(ui, self.st),
        }
    }

    fn scroll_bars(&self, _tab: &Tab) -> [bool; 2] {
        [false, false] // cada painel cuida da sua rolagem (virtualizada)
    }
}

// ---------------------------------------------------------------------------
// App
// ---------------------------------------------------------------------------

pub struct VfsaApp {
    dock: DockState<Tab>,
    st: AppState,
    tema_aplicado: Option<bool>,
    titulo: String,
    /// Saída já confirmada pelo usuário: a próxima solicitação de fechar passa.
    saida_confirmada: bool,
    ajuda: crate::ajuda::Ajuda,
    captura: Option<(std::path::PathBuf, std::time::Instant, bool)>,
}

impl VfsaApp {
    pub fn new(cc: &eframe::CreationContext<'_>, args: Vec<PathBuf>) -> Self {
        cc.egui_ctx.all_styles_mut(|s| {
            s.spacing.item_spacing = egui::vec2(6.0, 3.0);
            s.spacing.button_padding = egui::vec2(6.0, 2.0);
            s.spacing.interact_size.y = 18.0;
            s.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(13.0));
            s.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
            s.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(11.0));
            s.text_styles.insert(egui::TextStyle::Monospace, mono());
            // Rótulos selecionáveis capturam o clique e impedem a seleção de
            // linhas nas tabelas; onde copiar texto importa, o rótulo pede
            // `selectable(true)` explicitamente.
            s.interaction.selectable_labels = false;
        });
        let mut st = AppState::novo();
        for p in vfsa_rules::embutidos() {
            st.adicionar_perfil(p, None);
        }
        st.lembrar_perfis();
        st.recarregar_biblioteca();
        // `--ajuda` abre o programa já no guia de uso, e `--ajuda=<tópico>` em um
        // tópico dele; os demais argumentos são arquivos.
        let mut ajuda = crate::ajuda::Ajuda::nova();
        // `--aba=<título>` abre com essa aba à frente; `--captura=<arquivo.bmp>`
        // grava uma imagem da janela depois de alguns segundos e encerra (para
        // conferir telas sem interagir com o computador).
        let mut captura = None;
        for a in args {
            let texto = a.to_str().unwrap_or("");
            if let Some(topico) = texto.strip_prefix("--ajuda") {
                ajuda.abrir(topico.trim_start_matches('='));
            } else if let Some(destino) = texto.strip_prefix("--captura=") {
                captura = Some((std::path::PathBuf::from(destino), std::time::Instant::now(), false));
            } else if let Some(nome) = texto.strip_prefix("--aba=") {
                st.focar_aba = Tab::TODAS.into_iter().find(|t| t.titulo().eq_ignore_ascii_case(nome) || t.titulo().to_lowercase().starts_with(&nome.to_lowercase()));
            } else {
                st.abrir(&cc.egui_ctx, a);
            }
        }
        VfsaApp { dock: layout_padrao(), st, tema_aplicado: None, titulo: String::new(), saida_confirmada: false, ajuda, captura }
    }

    fn escolher_arquivos(&mut self, ctx: &egui::Context) {
        if let Some(files) = rfd::FileDialog::new().set_title("Abrir arquivo de mídia").pick_files() {
            for f in files {
                self.st.abrir(ctx, f);
            }
        }
    }

    fn escolher_perfis(&mut self) {
        if let Some(files) = rfd::FileDialog::new()
            .set_title("Carregar perfil")
            .add_filter("Perfis VFSA (.yaml, .yml) e políticas MediaConch (.xml)", &["yaml", "yml", "xml"])
            .pick_files()
        {
            self.st.carregar_perfis(files);
        }
    }

    /// Janelas dispensáveis com o erro completo de cada perfil que não carregou.
    fn janelas_de_erro(&mut self, ctx: &egui::Context) {
        let mut fechar = None;
        for (i, e) in self.st.erros_perfil.iter().enumerate() {
            let mut aberta = true;
            egui::Window::new("Erro ao carregar perfil")
                .id(Id::unique(("erro_perfil", i)))
                .open(&mut aberta)
                .collapsible(false)
                .default_width(480.0)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        ui.add(egui::Label::new(e.as_str()).selectable(true));
                    });
                    ui.add_space(4.0);
                    if ui.button("Fechar").clicked() {
                        fechar = Some(i);
                    }
                });
            if !aberta {
                fechar = Some(i);
            }
        }
        if let Some(i) = fechar {
            self.st.erros_perfil.remove(i);
        }
    }

    /// Janela "Salvar busca atual": pede o nome e grava em `%APPDATA%/VFSA/buscas.json`.
    fn janela_salvar_busca(&mut self, ctx: &egui::Context) {
        let Some((mut nome, mut erro)) = self.st.buscas.dialogo.take() else { return };
        let (modo, consulta) = (self.st.barra.modo, self.st.barra.consulta.clone());
        let mut fechar = false;
        let mut salvar = false;
        egui::Window::new("Salvar busca atual").id(Id::unique("janela_salvar_busca")).collapsible(false).resizable(false).show(ctx, |ui| {
            ui.label(RichText::new(format!("{}: {}", modo.rotulo(), consulta)).font(mono()));
            ui.add_space(4.0);
            ui.label("Nome:");
            let r = ui.add(TextEdit::singleline(&mut nome).desired_width(280.0));
            if !r.has_focus() && erro.is_none() && nome.is_empty() {
                r.request_focus();
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                salvar = true;
            }
            if let Some(e) = &erro {
                ui.colored_label(panels::cor_severidade(vfsa_core::Severity::Error), e);
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button("Salvar").clicked() {
                    salvar = true;
                }
                if ui.button("Cancelar").clicked() {
                    fechar = true;
                }
            });
        });
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            fechar = true;
        }
        if salvar {
            match self.st.buscas.adicionar(&nome, modo, &consulta) {
                Ok(()) => {
                    if let Err(e) = self.st.buscas.gravar() {
                        self.st.erro("Erro ao salvar as buscas", e);
                    }
                    return;
                }
                Err(e) => erro = Some(e),
            }
        }
        if !fechar {
            self.st.buscas.dialogo = Some((nome, erro));
        }
    }

    /// Janelas de erro, aviso e confirmação de anotações.
    fn janelas_dialogo(&mut self, ctx: &egui::Context) {
        let dialogos = std::mem::take(&mut self.st.dialogos);
        let mut manter = Vec::new();
        for (i, d) in dialogos.into_iter().enumerate() {
            let id = Id::unique(("dialogo", i));
            match d {
                Dialogo::Mensagem { titulo, msg } => {
                    let mut aberta = true;
                    let mut ok = false;
                    egui::Window::new(titulo.as_str()).id(id).open(&mut aberta).collapsible(false).default_width(460.0).show(ctx, |ui| {
                        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                            ui.add(egui::Label::new(msg.as_str()).selectable(true));
                        });
                        ui.add_space(4.0);
                        ok = ui.button("Fechar").clicked();
                    });
                    if aberta && !ok {
                        manter.push(Dialogo::Mensagem { titulo, msg });
                    }
                }
                Dialogo::Divergencia { doc_id, arq, difs } => {
                    let mut decisao = None;
                    egui::Window::new("Anotações de outro arquivo?").id(id).collapsible(false).default_width(520.0).show(ctx, |ui| {
                        ui.label(format!(
                            "O arquivo de anotações foi gerado para \"{}\" e não confere com o arquivo aberto:",
                            arq.arquivo
                        ));
                        ui.add_space(4.0);
                        for d in &difs {
                            ui.add(egui::Label::new(RichText::new(d).font(mono())).selectable(true));
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.button("Carregar mesmo assim").clicked() {
                                decisao = Some(true);
                            }
                            if ui.button("Cancelar").clicked() {
                                decisao = Some(false);
                            }
                        });
                    });
                    match decisao {
                        Some(true) => self.st.aplicar_anotacoes(doc_id, &arq),
                        Some(false) => {}
                        None => manter.push(Dialogo::Divergencia { doc_id, arq, difs }),
                    }
                }
                Dialogo::FecharDoc(doc_id) => {
                    let Some((nome, pronto)) = self.st.doc_por_id(doc_id).map(|d| {
                        (d.loaded.evidence.path.display().to_string(), d.sha256().is_some())
                    }) else {
                        continue;
                    };
                    let mut decisao = None;
                    egui::Window::new("Anotações não salvas").id(id).collapsible(false).show(ctx, |ui| {
                        ui.label(format!("Há anotações não salvas em:\n{nome}"));
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let r = ui.add_enabled(pronto, egui::Button::new("Salvar"));
                            if r.on_disabled_hover_text("Aguardando o cálculo do SHA-256 da evidência.").clicked() {
                                decisao = Some(0);
                            }
                            if ui.button("Descartar").clicked() {
                                decisao = Some(1);
                            }
                            if ui.button("Cancelar").clicked() {
                                decisao = Some(2);
                            }
                        });
                    });
                    match decisao {
                        Some(0) => {
                            if self.st.salvar_padrao(doc_id) {
                                self.st.fechar(doc_id);
                            } else {
                                manter.push(Dialogo::FecharDoc(doc_id));
                            }
                        }
                        Some(1) => self.st.fechar(doc_id),
                        Some(_) => {}
                        None => manter.push(Dialogo::FecharDoc(doc_id)),
                    }
                }
                Dialogo::FecharApp => {
                    let sujos: Vec<(u64, String, bool)> = self
                        .st
                        .entries
                        .iter()
                        .filter_map(|e| match e {
                            Entry::Pronto(d) if d.anotacoes_sujas => Some((d.id, e.nome(), d.sha256().is_some())),
                            _ => None,
                        })
                        .collect();
                    if sujos.is_empty() {
                        self.saida_confirmada = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        continue;
                    }
                    let pronto = sujos.iter().all(|s| s.2);
                    let mut decisao = None;
                    egui::Window::new("Anotações não salvas").id(id).collapsible(false).show(ctx, |ui| {
                        ui.label("Há anotações não salvas nos arquivos:");
                        for (_, n, _) in &sujos {
                            ui.label(format!("  - {n}"));
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let r = ui.add_enabled(pronto, egui::Button::new("Salvar"));
                            if r.on_disabled_hover_text("Aguardando o cálculo do SHA-256 da evidência.").clicked() {
                                decisao = Some(0);
                            }
                            if ui.button("Descartar").clicked() {
                                decisao = Some(1);
                            }
                            if ui.button("Cancelar").clicked() {
                                decisao = Some(2);
                            }
                        });
                    });
                    match decisao {
                        Some(0) => {
                            let mut todos = true;
                            for (doc_id, _, _) in &sujos {
                                todos &= self.st.salvar_padrao(*doc_id);
                                if !todos {
                                    break;
                                }
                            }
                            if todos {
                                self.saida_confirmada = true;
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            } else {
                                manter.push(Dialogo::FecharApp);
                            }
                        }
                        Some(1) => {
                            self.saida_confirmada = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Some(_) => {}
                        None => manter.push(Dialogo::FecharApp),
                    }
                }
            }
        }
        self.st.dialogos.extend(manter);
    }

    /// Atende `--captura`: pede a imagem da janela, grava em BMP e encerra.
    fn capturar(&mut self, ctx: &egui::Context) {
        let Some((destino, inicio, pedida)) = &mut self.captura else { return };
        ctx.request_repaint();
        if *pedida || inicio.elapsed().as_secs() < 4 {
            return;
        }
        *pedida = true;
        self.saida_confirmada = true;
        let (destino, ctx2) = (destino.clone(), ctx.clone());
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
            let [w, h] = img.resolution();
            let mut bmp = Vec::with_capacity(54 + w * h * 4);
            bmp.extend_from_slice(b"BM");
            bmp.extend_from_slice(&((54 + w * h * 4) as u32).to_le_bytes());
            bmp.extend_from_slice(&[0, 0, 0, 0, 54, 0, 0, 0, 40, 0, 0, 0]);
            bmp.extend_from_slice(&(w as i32).to_le_bytes());
            bmp.extend_from_slice(&(-(h as i32)).to_le_bytes());
            bmp.extend_from_slice(&[1, 0, 32, 0]);
            bmp.extend_from_slice(&[0; 24]);
            for p in img.pixels() {
                bmp.extend_from_slice(&[p.b(), p.g(), p.r(), 255]);
            }
            let _ = std::fs::write(&destino, bmp);
            ctx2.send_viewport_cmd(egui::ViewportCommand::Close);
        })));
    }

    /// Foca a aba pedida por um painel, reabrindo-a se estiver fechada.
    fn focar_aba_pedida(&mut self) {
        let Some(tab) = self.st.focar_aba.take() else { return };
        match self.dock.find_tab(&tab) {
            Some(caminho) => {
                let _ = self.dock.set_active_tab(caminho);
            }
            None => self.dock.push_to_focused_leaf(tab),
        }
    }

    fn atalhos(&mut self, ctx: &egui::Context) {
        // Com um campo de observação em edição, só Ctrl+S e Ctrl+O continuam valendo.
        let editando = std::mem::take(&mut self.st.editando_obs);
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            if let Some(d) = self.st.doc_ativo().filter(|d| d.sha256().is_some()) {
                let id = d.id;
                self.st.pedido = Some(if self.st.lote.caso.is_some() { Pedido::SalvarCaso(id) } else { Pedido::Salvar(id) });
            }
        }
        if panels::tomar_pedido_abrir(ctx) {
            self.escolher_arquivos(ctx);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F1)) {
            self.ajuda.abrir("Primeiros passos");
        }
        let abrir = ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::O));
        if abrir {
            self.escolher_arquivos(ctx);
        }
        if editando {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            self.st.barra.focar_busca = true;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::G)) {
            self.st.barra.focar_ir_para = true;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F3)) {
            self.st.barra.nav_pendente = Some(false);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F3)) {
            self.st.barra.nav_pendente = Some(true);
        }
        // Setas movem a seleção na lista de estrutura (se nenhum campo de texto está ativo).
        if !ctx.egui_wants_keyboard_input() {
            let passo: i64 = ctx.input_mut(|i| {
                let mut p = 0;
                if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                    p = 1;
                } else if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                    p = -1;
                } else if i.consume_key(Modifiers::NONE, Key::PageDown) {
                    p = 20;
                } else if i.consume_key(Modifiers::NONE, Key::PageUp) {
                    p = -20;
                }
                p
            });
            if passo != 0 {
                if let Some(doc) = self.st.doc_ativo() {
                    mover_selecao(doc, passo);
                }
            }
        }
    }

    fn menu(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("Arquivo", |ui| {
                if ui.button("Abrir…   Ctrl+O").clicked() {
                    ui.close();
                    self.escolher_arquivos(&ctx);
                }
                let ativo = self.st.active;
                if ui.add_enabled(ativo.is_some(), egui::Button::new("Fechar")).clicked() {
                    if let Some(id) = ativo {
                        self.st.pedir_fechar(id);
                    }
                    ui.close();
                }
                ui.separator();
                let doc_ativo = self.st.doc_ativo().map(|d| (d.id, d.sha256().is_some()));
                let com_caso = self.st.lote.caso.is_some();
                if com_caso {
                    let r = ui.add_enabled(doc_ativo.is_some_and(|d| d.1), egui::Button::new("Salvar anotações no caso   Ctrl+S"));
                    let r = if doc_ativo.is_some() { r.on_disabled_hover_text("Aguardando o cálculo do SHA-256 da evidência.") } else { r };
                    if r.clicked() {
                        self.st.pedido = doc_ativo.map(|d| Pedido::SalvarCaso(d.0));
                        ui.close();
                    }
                }
                let r = ui.add_enabled(
                    doc_ativo.is_some_and(|d| d.1),
                    egui::Button::new(if com_caso { "Salvar anotações em arquivo…" } else { "Salvar anotações…   Ctrl+S" }),
                );
                let r = if doc_ativo.is_some() {
                    r.on_disabled_hover_text("Aguardando o cálculo do SHA-256 da evidência.")
                } else {
                    r
                };
                if r.clicked() {
                    self.st.pedido = doc_ativo.map(|d| Pedido::Salvar(d.0));
                    ui.close();
                }
                if ui.add_enabled(doc_ativo.is_some(), egui::Button::new(if self.st.lote.caso.is_some() { "Carregar anotações de arquivo…" } else { "Carregar anotações…" })).clicked() {
                    self.st.pedido = Some(Pedido::Carregar);
                    ui.close();
                }
                ui.separator();
                if ui.button("Sair").clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Caso", |ui| {
                let ocupado = self.st.lote.em_andamento();
                let aberto = self.st.lote.caso.is_some();
                let dica = "Aguarde ou cancele o trabalho em andamento (análise, reconferência, comparação ou extração).";
                if ui.add_enabled(!ocupado, egui::Button::new("Novo caso…")).on_disabled_hover_text(dica).clicked() {
                    ui.close();
                    self.st.novo_caso_dialogo();
                }
                if ui.add_enabled(!ocupado, egui::Button::new("Abrir caso…")).on_disabled_hover_text(dica).clicked() {
                    ui.close();
                    self.st.abrir_caso_dialogo();
                }
                if ui.add_enabled(aberto && !ocupado, egui::Button::new("Fechar caso")).on_disabled_hover_text(dica).clicked() {
                    ui.close();
                    self.st.fechar_caso();
                }
                ui.separator();
                let pode_rel = aberto && !ocupado && !self.st.lote.analises.is_empty() && !self.st.lote.gerando_relatorio();
                if ui.add_enabled(pode_rel, egui::Button::new("Gerar relatório…")).clicked() {
                    ui.close();
                    self.st.lote.form_relatorio = Some(Default::default());
                }
                if ui.add_enabled(aberto, egui::Button::new("Ver auditoria…")).clicked() {
                    ui.close();
                    self.st.abrir_auditoria();
                }
                ui.separator();
                let pode_reconferir = aberto && !ocupado && !self.st.lote.analises.is_empty();
                if ui
                    .add_enabled(pode_reconferir, egui::Button::new("Reconferir hashes…"))
                    .on_hover_text("Recalcula os hashes dos itens do caso e compara com os guardados na análise.")
                    .on_disabled_hover_text(dica)
                    .clicked()
                {
                    ui.close();
                    self.st.reconferir_hashes(&ctx);
                }
                if ui.button("Linha do tempo").on_hover_text("Datas declaradas pelos arquivos do caso (ou do arquivo ativo, sem caso aberto).").clicked() {
                    ui.close();
                    self.st.focar_aba = Some(Tab::LinhaTempo);
                }
            });
            ui.menu_button("Assinaturas", |ui| {
                if ui.button("Criar referência a partir de arquivos…").clicked() {
                    ui.close();
                    self.st.abrir_form_referencia();
                }
                if ui.button("Referências carregadas…").clicked() {
                    ui.close();
                    self.st.assin.janela_lista = true;
                }
                if ui.button("Recarregar biblioteca").clicked() {
                    ui.close();
                    self.st.recarregar_biblioteca();
                }
            });
            ui.menu_button("Ferramentas", |ui| crate::extrair_ui::menu(ui, &mut self.st));
            ui.menu_button("Exibir", |ui| {
                ui.label(RichText::new("Tema").weak());
                ui.radio_value(&mut self.st.prefs.escuro, false, "Claro");
                ui.radio_value(&mut self.st.prefs.escuro, true, "Escuro");
                ui.separator();
                ui.label(RichText::new("Offsets").weak());
                ui.radio_value(&mut self.st.prefs.hex, true, "Hexadecimal");
                ui.radio_value(&mut self.st.prefs.hex, false, "Decimal");
            });
            ui.menu_button("Perfis", |ui| {
                if ui.button("Carregar perfil…").clicked() {
                    ui.close();
                    self.escolher_perfis();
                }
                crate::editor_perfil::menu(ui, &mut self.st);
                ui.separator();
                let mut remover = None;
                for p in self.st.perfis.iter_mut() {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut p.ativo, p.perfil.nome.as_str()).on_hover_text(match &p.origem {
                            Some(o) => o.display().to_string(),
                            None => "Perfil embutido".to_string(),
                        });
                        if p.origem.is_some() && ui.small_button("Remover").clicked() {
                            remover = Some(p.id);
                        }
                    });
                }
                if let Some(id) = remover {
                    self.st.perfis.retain(|p| p.id != id);
                }
            });
            ui.menu_button("Janela", |ui| {
                if ui.button("Restaurar layout").clicked() {
                    self.dock = layout_padrao();
                    ui.close();
                }
                ui.separator();
                for tab in Tab::TODAS {
                    let caminho = self.dock.find_tab(&tab);
                    let mut visivel = caminho.is_some();
                    if ui.checkbox(&mut visivel, tab.titulo()).changed() {
                        match (visivel, caminho) {
                            (true, None) => self.dock.push_to_focused_leaf(tab),
                            (false, Some(c)) => {
                                self.dock.remove_tab(c);
                            }
                            _ => {}
                        }
                    }
                }
            });
            ui.menu_button("Ajuda", |ui| {
                for (rotulo, topico) in [
                    ("Guia de uso   F1", "Primeiros passos"),
                    ("Como ler os resultados dos perfis", "Perfis de verificação"),
                    ("Atalhos de teclado", "Atalhos de teclado"),
                    ("Limites e cuidados", "Limites e cuidados"),
                ] {
                    if ui.button(rotulo).clicked() {
                        ui.close();
                        self.ajuda.abrir(topico);
                    }
                }
                ui.separator();
                if ui.button("Sobre o VFSA").clicked() {
                    ui.close();
                    self.ajuda.abrir("Sobre o VFSA");
                }
            });
        });
    }

    fn barra_ferramentas(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let mut ir = false;
        let mut nav: Option<bool> = None;
        let id_ir = Id::unique(ID_IR_PARA);
        let id_busca = Id::unique(ID_BUSCA);
        if std::mem::take(&mut self.st.barra.focar_ir_para) {
            ctx.memory_mut(|m| m.request_focus(id_ir));
        }
        if std::mem::take(&mut self.st.barra.focar_busca) {
            ctx.memory_mut(|m| m.request_focus(id_busca));
        }
        // Contador "n de m" do documento ativo para a consulta atual.
        let key = SearchKey { mode: self.st.barra.modo, query: self.st.barra.consulta.clone() };
        let mut contador = None;
        let mut buscando = false;
        if let Some(doc) = self.st.doc_ativo() {
            buscando = doc.search_job.is_some();
            if let Some(r) = doc.search_results.as_ref().filter(|r| r.key == key) {
                let atual = doc
                    .selection
                    .range
                    .as_ref()
                    .and_then(|s| search::posicao_exata(&r.hits, search::key_of(s.start, doc.selection.node, doc.selection.field)));
                let m = format!("{}{}", r.hits.len(), if r.truncated { "+" } else { "" });
                contador = Some(match atual {
                    Some(i) => format!("{} de {m}", i + 1),
                    None => format!("– de {m}"),
                });
            }
        }
        let barra = &mut self.st.barra;
        let buscas = &mut self.st.buscas;
        let mut aplicar: Option<crate::buscas::BuscaSalva> = None;
        let mut remover: Option<String> = None;
        ui.horizontal(|ui| {
            if ui.button("Abrir arquivo…").on_hover_text("Abrir um ou mais arquivos de mídia (Ctrl+O)").clicked() {
                panels::pedir_abrir(ui.ctx());
            }
            ui.separator();
            ui.label("Ir para offset:");
            let r = ui.add(
                TextEdit::singleline(&mut barra.ir_para)
                    .id(id_ir)
                    .desired_width(110.0)
                    .font(mono())
                    .hint_text("0x… ou decimal"),
            );
            if r.changed() {
                barra.ir_para_erro = None;
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                ir = true;
            }
            if ui.button("Ir").clicked() {
                ir = true;
            }
            if let Some(e) = &barra.ir_para_erro {
                ui.colored_label(panels::cor_severidade(vfsa_core::Severity::Error), e);
            }
            ui.separator();
            ui.label("Buscar:");
            egui::ComboBox::from_id_salt("modo_busca").selected_text(barra.modo.rotulo()).show_ui(ui, |ui| {
                for m in SearchMode::TODOS {
                    ui.selectable_value(&mut barra.modo, m, m.rotulo());
                }
            });
            let hint = match barra.modo {
                SearchMode::HexBytes => "66 74 79 70",
                SearchMode::TextoBytes => "texto exato",
                _ => "consulta",
            };
            let r = ui.add(TextEdit::singleline(&mut barra.consulta).id(id_busca).desired_width(220.0).hint_text(hint));
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                nav = Some(!ui.input(|i| i.modifiers.shift));
                r.request_focus();
            }
            ui.menu_button("Salvas", |ui| {
                let pode = !barra.consulta.trim().is_empty() && search::validate(&SearchKey { mode: barra.modo, query: barra.consulta.clone() }).is_ok();
                let r = ui.add_enabled(pode, egui::Button::new("Salvar busca atual…"));
                if r.on_disabled_hover_text("Digite uma consulta válida na caixa de busca.").clicked() {
                    buscas.dialogo = Some((String::new(), None));
                    ui.close();
                }
                ui.separator();
                egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    for b in buscas.todas() {
                        ui.horizontal(|ui| {
                            if ui.button(crate::buscas::rotulo(&b)).on_hover_text("Aplicar esta busca").clicked() {
                                aplicar = Some(b.clone());
                                ui.close();
                            }
                            if !b.embutida && ui.small_button("Remover").on_hover_text("Remover esta busca salva").clicked() {
                                remover = Some(b.nome.clone());
                            }
                        });
                    }
                });
            });
            if ui.button("Anterior").clicked() {
                nav = Some(false);
            }
            if ui.button("Próximo").clicked() {
                nav = Some(true);
            }
            if buscando {
                ui.spinner();
            }
            if let Some(c) = contador {
                ui.label(RichText::new(c).font(mono()));
            }
            if let Some(e) = &barra.busca_erro {
                ui.colored_label(panels::cor_severidade(vfsa_core::Severity::Error), e);
            }
        });
        if let Some(b) = aplicar {
            self.st.barra.modo = b.modo;
            self.st.barra.consulta = b.consulta;
            nav = Some(true);
        }
        if let Some(nome) = remover {
            if self.st.buscas.remover(&nome) {
                if let Err(e) = self.st.buscas.gravar() {
                    self.st.erro("Erro ao salvar as buscas", e);
                }
            }
        }
        if nav.is_some() {
            self.st.barra.nav_pendente = nav;
        }
        if ir {
            self.st.ir_para_offset();
        }
    }

    fn barra_status(&mut self, ui: &mut Ui) {
        let hex = self.st.prefs.hex;
        let avisos = self.st.avisos.len();
        let mi = match &self.st.mediainfo {
            Ok(m) => (format!("MediaInfo {}", avaliacao::versao_curta(&m.version)), None),
            Err(e) => ("MediaInfo indisponível".to_string(), Some(e.clone())),
        };
        let mi = match self.st.lote.rotulo_caso() {
            Some(c) => (format!("Caso: {c}   |   {}", mi.0), mi.1),
            None => mi,
        };
        let Some(doc) = self.st.doc_ativo() else {
            ui.horizontal(|ui| {
                ui.label(if avisos > 0 { "Pronto." } else { "Nenhum arquivo aberto." });
                status_mediainfo(ui, &mi);
            });
            return;
        };
        let l = doc.loaded.clone();
        ui.horizontal(|ui| {
            status_mediainfo(ui, &mi);
            ui.label(RichText::new(l.evidence.path.display().to_string()).font(mono()));
            ui.separator();
            ui.label(format!("{} bytes ({})", l.parsed.size, tamanho_humano(l.parsed.size)));
            ui.separator();
            ui.label(format!("Formato: {}", l.parsed.format));
            ui.separator();
            match &doc.selection.range {
                Some(r) => ui.label(
                    RichText::new(format!("Seleção: {}  ({} bytes)", format_offset(r.start, hex), r.end - r.start))
                        .font(mono()),
                ),
                None => ui.label("Sem seleção"),
            };
            ui.separator();
            let [i, a, e] = l.diag_counts;
            ui.colored_label(panels::cor_severidade(vfsa_core::Severity::Error), format!("{e} erros"));
            ui.colored_label(panels::cor_severidade(vfsa_core::Severity::Warning), format!("{a} avisos"));
            ui.colored_label(panels::cor_severidade(vfsa_core::Severity::Info), format!("{i} infos"));
        });
    }
}

/// Texto do MediaInfo alinhado à direita da barra de status (erro na dica).
fn status_mediainfo(ui: &mut Ui, mi: &(String, Option<String>)) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let r = ui.label(RichText::new(&mi.0).weak());
        if let Some(e) = &mi.1 {
            r.on_hover_text(e);
        }
    });
}

/// Move a seleção `passo` linhas na lista de estrutura (setas / PageUp / PageDown).
fn mover_selecao(doc: &mut Document, passo: i64) {
    let n = doc.struct_rows.len();
    if n == 0 {
        return;
    }
    let atual = doc
        .selection
        .node
        .and_then(|id| doc.struct_row_of(id, doc.selection.field))
        .map_or(if passo > 0 { -1 } else { n as i64 }, |r| r as i64);
    let novo = (atual + passo).clamp(0, n as i64 - 1) as usize;
    let linha = doc.struct_rows[novo];
    if linha.field == crate::document::SEM_CAMPO {
        doc.select_node(linha.id, crate::document::Panel::Estrutura);
    } else {
        doc.select_field(linha.id, linha.field, crate::document::Panel::Estrutura);
    }
    doc.include_source_in_reveal();
}

pub fn tamanho_humano(b: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{v:.2} {}", U[i])
    }
}

impl eframe::App for VfsaApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.capturar(&ctx);

        if self.tema_aplicado != Some(self.st.prefs.escuro) {
            ctx.set_theme(if self.st.prefs.escuro { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
            self.tema_aplicado = Some(self.st.prefs.escuro);
        }

        // Arquivos soltos na janela.
        let soltos: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        let lote_visivel = std::mem::take(&mut self.st.lote.visivel);
        if lote_visivel && self.st.lote.caso.is_some() && !soltos.is_empty() {
            // Com a aba Lote visível e um caso aberto, o que se solta entra no caso.
            self.st.soltar_no_caso(&ctx, soltos);
        } else {
            for p in soltos {
                self.st.abrir(&ctx, p);
            }
        }

        // Fechar a janela com anotações não salvas: pergunta antes.
        if ctx.input(|i| i.viewport().close_requested()) && !self.saida_confirmada {
            let sujo = self.st.entries.iter().any(|e| matches!(e, Entry::Pronto(d) if d.anotacoes_sujas));
            if sujo {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if !self.st.dialogos.iter().any(|d| matches!(d, Dialogo::FecharApp)) {
                    self.st.dialogos.push(Dialogo::FecharApp);
                }
            }
        }

        self.st.sondar_cargas(&ctx);
        self.st.sondar_lote();
        self.st.sondar_anotacoes();
        self.st.sondar_caso_anotacoes();
        self.st.sondar_avaliacoes(&ctx);
        self.atalhos(&ctx);
        self.st.atender_pedido();
        self.st.atualizar_busca(&ctx);

        // Título da janela.
        let caso = self.st.lote.rotulo_caso();
        let titulo = match (self.st.doc_ativo(), caso) {
            (Some(d), Some(c)) => format!("VFSA — Caso {c} — {}", d.loaded.evidence.path.display()),
            (Some(d), None) => format!("VFSA — {}", d.loaded.evidence.path.display()),
            (None, Some(c)) => format!("VFSA — Caso {c}"),
            (None, None) => "VFSA — Analisador de estrutura de arquivos de mídia".to_string(),
        };
        if titulo != self.titulo {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(titulo.clone()));
            self.titulo = titulo;
        }

        Panel::top("menu").show(ui, |ui| self.menu(ui));
        Panel::top("ferramentas").show(ui, |ui| {
            ui.add_space(2.0);
            self.barra_ferramentas(ui);
            ui.add_space(2.0);
        });
        Panel::bottom("status").show(ui, |ui| self.barra_status(ui));

        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
            let mut viewer = Visualizador { st: &mut self.st };
            let estilo = Style::from_egui(ui.style().as_ref());
            DockArea::new(&mut self.dock)
                .style(estilo)
                .show_leaf_close_all_buttons(false)
                .show_leaf_collapse_buttons(false)
                .show_inside(ui, &mut viewer);
        });

        self.janelas_de_erro(&ctx);
        self.janelas_dialogo(&ctx);
        self.janela_salvar_busca(&ctx);
        self.ajuda.janela(&ctx);
        crate::caso_ui::janelas(&ctx, &mut self.st);
        crate::extrair_ui::janelas(&ctx, &mut self.st);
        crate::editor_perfil::janela(&ctx, &mut self.st);
        self.st.sincronizar_perfis_lembrados();
        self.focar_aba_pedida();

        // Aviso visual ao arrastar arquivos sobre a janela.
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let r = ctx.content_rect();
            let p = ui.painter();
            p.rect_filled(r, 0.0, egui::Color32::from_black_alpha(140));
            p.text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                "Solte para abrir",
                egui::FontId::proportional(24.0),
                egui::Color32::WHITE,
            );
        }

        // Mantém a interface viva enquanto há cargas ou buscas em andamento.
        let ocupado = self.st.entries.iter().any(|e| matches!(e, Entry::Carregando { .. }))
            || self.st.entries.iter().any(|e| matches!(e, Entry::Pronto(d) if d.aval_job.is_some()))
            || self.st.entries.iter().any(|e| matches!(e, Entry::Pronto(d) if matches!(d.hash, Hash::Calculando { .. })))
            || self.st.lote.em_andamento()
            || self.st.doc_ativo().is_some_and(|d| d.search_job.is_some());
        if ocupado {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}
