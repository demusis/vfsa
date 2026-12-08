//! Documento aberto: evidência (somente leitura) + árvore analisada + índices
//! achatados + seleção + anotações. Nada aqui depende de tipos do egui, para
//! que a lógica possa ser testada isoladamente.

use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use vfsa_core::{Evidence, MediaFacts, Node, ParsedFile, Severity};
use vfsa_mediainfo::MediaInfo;
use vfsa_rules::Resultado;

use crate::anotacoes_io::{AnotacaoSalva, ArquivoAnotacoes, Onde};
use crate::avaliacao::{ChaveNo, Linha};

use crate::search::{SearchJob, SearchResults};

/// Marca de "sem pai" em `TreeIndex::parent`.
pub const SEM_PAI: u32 = u32::MAX;
/// Marca de "sem campo" em linhas da lista de estrutura.
pub const SEM_CAMPO: u32 = u32::MAX;

// ---------------------------------------------------------------------------
// Índice da árvore
// ---------------------------------------------------------------------------

/// Vetores paralelos indexados pelo `id` do nó (ids são sequenciais em ordem
/// de arquivo, ou seja, pré-ordem da árvore).
#[derive(Default)]
pub struct TreeIndex {
    pub parent: Vec<u32>,
    pub depth: Vec<u16>,
    /// Primeiro id depois da subárvore do nó (exclusivo).
    pub end: Vec<u32>,
}

impl TreeIndex {
    pub fn build(roots: &[Node]) -> Self {
        let mut idx = TreeIndex::default();
        fn rec(nodes: &[Node], parent: u32, depth: u16, idx: &mut TreeIndex) -> u32 {
            let mut total = 0;
            for n in nodes {
                let i = n.id as usize;
                if idx.parent.len() <= i {
                    idx.parent.resize(i + 1, SEM_PAI);
                    idx.depth.resize(i + 1, 0);
                    idx.end.resize(i + 1, 0);
                }
                idx.parent[i] = parent;
                idx.depth[i] = depth;
                let sub = 1 + rec(&n.children, n.id, depth.saturating_add(1), idx);
                idx.end[i] = n.id + sub;
                total += sub;
            }
            total
        }
        rec(roots, SEM_PAI, 0, &mut idx);
        idx
    }

    pub fn len(&self) -> usize {
        self.parent.len()
    }
}

/// Localiza um nó pelo id descendo a árvore (ids crescem em pré-ordem, então
/// em cada nível basta uma busca binária): O(profundidade · log n).
pub fn find_by_id(roots: &[Node], id: u32) -> Option<&Node> {
    let mut level = roots;
    loop {
        let pos = level.partition_point(|n| n.id <= id);
        let n = level.get(pos.checked_sub(1)?)?;
        if n.id == id {
            return Some(n);
        }
        level = &n.children;
    }
}

fn contem(offset: u64, size: u64, pos: u64) -> bool {
    pos >= offset && pos - offset < size
}

/// Nó mais profundo cujo intervalo contém `pos`. Desce a árvore usando busca
/// binária por offset entre irmãos (que estão em ordem de arquivo).
pub fn node_at_offset(roots: &[Node], pos: u64) -> Option<&Node> {
    let mut level = roots;
    let mut found = None;
    loop {
        let p = level.partition_point(|n| n.offset <= pos);
        // Tenta o candidato à esquerda e, por robustez com arquivos
        // corrompidos (irmãos sobrepostos), mais alguns anteriores.
        let mut next = None;
        for n in level[..p].iter().rev().take(4) {
            if contem(n.offset, n.size, pos) {
                next = Some(n);
                break;
            }
        }
        match next {
            Some(n) => {
                found = Some(n);
                level = &n.children;
            }
            None => return found,
        }
    }
}

/// Índice do campo do nó que contém `pos` (o de menor tamanho, se houver
/// sobreposição).
pub fn field_at(node: &Node, pos: u64) -> Option<usize> {
    node.fields
        .iter()
        .enumerate()
        .filter(|(_, f)| contem(f.offset, f.size, pos))
        .min_by_key(|(_, f)| f.size)
        .map(|(i, _)| i)
}

/// Para cada nó, a pior severidade entre os diagnósticos cujo offset cai
/// dentro do seu intervalo (o nó mais profundo e todos os ancestrais).
pub fn mark_diagnostics(roots: &[Node], diags: &[vfsa_core::Diagnostic], n: usize) -> Vec<Option<Severity>> {
    let mut out = vec![None; n];
    for d in diags {
        let mut level = roots;
        loop {
            let p = level.partition_point(|x| x.offset <= d.offset);
            let Some(nd) = level[..p].iter().rev().take(4).find(|x| contem(x.offset, x.size, d.offset)) else {
                break;
            };
            if let Some(slot) = out.get_mut(nd.id as usize) {
                if slot.map_or(true, |s| d.severity > s) {
                    *slot = Some(d.severity);
                }
            }
            level = &nd.children;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Linhas achatadas (reconstruídas só quando a expansão ou o documento mudam)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreeRow {
    pub id: u32,
    pub depth: u16,
    pub has_children: bool,
}

/// Linhas visíveis da árvore do Explorador, em ordem de arquivo.
pub fn flatten_tree(roots: &[Node], expanded: &HashSet<u32>) -> Vec<TreeRow> {
    fn rec(nodes: &[Node], depth: u16, expanded: &HashSet<u32>, out: &mut Vec<TreeRow>) {
        for n in nodes {
            out.push(TreeRow { id: n.id, depth, has_children: !n.children.is_empty() });
            if !n.children.is_empty() && expanded.contains(&n.id) {
                rec(&n.children, depth.saturating_add(1), expanded, out);
            }
        }
    }
    let mut out = Vec::new();
    rec(roots, 0, expanded, &mut out);
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StructRow {
    pub id: u32,
    /// `SEM_CAMPO` para a linha do nó; senão o índice do campo.
    pub field: u32,
}

/// Linhas da lista "Estrutura": um nó por linha, mais as linhas de campos dos
/// nós expandidos. Devolve também `node_row[id]` (posição da linha do nó).
pub fn flatten_structure(roots: &[Node], fields_open: &HashSet<u32>, n_nodes: usize) -> (Vec<StructRow>, Vec<u32>) {
    fn rec(nodes: &[Node], open: &HashSet<u32>, rows: &mut Vec<StructRow>, node_row: &mut Vec<u32>) {
        for n in nodes {
            if let Some(slot) = node_row.get_mut(n.id as usize) {
                *slot = rows.len() as u32;
            }
            rows.push(StructRow { id: n.id, field: SEM_CAMPO });
            if open.contains(&n.id) {
                for i in 0..n.fields.len() {
                    rows.push(StructRow { id: n.id, field: i as u32 });
                }
            }
            rec(&n.children, open, rows, node_row);
        }
    }
    let mut rows = Vec::with_capacity(n_nodes + fields_open.len() * 4);
    let mut node_row = vec![0u32; n_nodes];
    rec(roots, fields_open, &mut rows, &mut node_row);
    (rows, node_row)
}

// ---------------------------------------------------------------------------
// Categorias e formatação
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Identificacao,
    Conteiner,
    Cabecalho,
    Codec,
    TabelaAmostras,
    Dados,
    Preenchimento,
    Outro,
}

/// Chunk de dados de fluxo do AVI dentro de `LIST:movi`: dois dígitos e `dc`/`db`/`wb`.
fn chunk_de_fluxo(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 4 && b[0].is_ascii_digit() && b[1].is_ascii_digit() && matches!(&b[2..], b"dc" | b"db" | b"wb")
}

/// Quadro ID3v2 (filho de `ID3v2`): identificador de 4 caracteres maiúsculos/dígitos
/// começando por letra (TIT2, APIC, COMM...). Só vale para folhas.
fn quadro_id3(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 4 && b[0].is_ascii_uppercase() && b.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

/// `prefixo` seguido só de dígitos (SOF0..SOF15, APP0..APP15).
fn marcador_numerado(name: &str, prefixo: &str) -> bool {
    name.strip_prefix(prefixo).is_some_and(|r| !r.is_empty() && r.len() <= 2 && r.bytes().all(|c| c.is_ascii_digit()))
}

pub fn category(name: &str, has_children: bool) -> Category {
    match name {
        // MP3
        "ID3v2" | "ID3v1" | "APEv2" => Category::Cabecalho,
        "frame" => Category::Dados,
        "Xing" | "Info" if !has_children => Category::Cabecalho,
        // JPEG
        "SOI" | "EOI" => Category::Identificacao,
        n if marcador_numerado(n, "APP") => Category::Cabecalho,
        "DQT" | "DHT" => Category::TabelaAmostras,
        n if marcador_numerado(n, "SOF") => Category::Codec,
        "SOS" => Category::Dados,
        "COM" => Category::Cabecalho,
        "DRI" => Category::Cabecalho,
        "dados-apos-EOI" => Category::Preenchimento,
        "IFD0" | "ExifIFD" | "GPS" | "IFD1" => Category::Cabecalho,
        // MPEG-TS
        "resumo" => Category::Identificacao,
        "bloco" => Category::Conteiner,
        "PAT" | "PMT" | "SDT" => Category::Cabecalho,
        "PES" => Category::Dados,
        // RIFF (WAV/AVI)
        "fmt " | "avih" | "strh" | "strf" | "bext" | "ds64" | "fact" => Category::Cabecalho,
        "data" => Category::Dados,
        "JUNK" | "PAD " => Category::Preenchimento,
        "idx1" => Category::TabelaAmostras,
        n if chunk_de_fluxo(n) => Category::Dados,
        // Matroska / WebM (os mestres viram contêineres por terem filhos)
        "SimpleBlock" | "Block" => Category::Dados,
        "Void" => Category::Preenchimento,
        "CRC-32" | "Seek" | "SeekID" | "SeekPosition" | "CuePoint" | "CueTime" | "CueTrackPositions" | "CueTrack"
        | "CueClusterPosition" | "CueRelativePosition" | "CueDuration" | "CueBlockNumber" => Category::TabelaAmostras,
        "CodecID" | "CodecPrivate" | "CodecName" => Category::Codec,
        // Dahua DAV
        "DHAV" => Category::Dados,
        "cabecalho-DAHUA" => Category::Cabecalho,
        // Ogg
        "OggS" if !has_children => Category::Dados,
        "OggS" => Category::Conteiner,
        "identification" => Category::Codec,
        "comments" => Category::Cabecalho,
        // ISO-BMFF
        "ftyp" | "styp" | "pdin" => Category::Identificacao,
        "mdat" => Category::Dados,
        "free" | "skip" | "wide" => Category::Preenchimento,
        "mvhd" | "tkhd" | "mdhd" | "hdlr" | "vmhd" | "smhd" | "nmhd" | "hmhd" | "mehd" | "trex" | "mfhd" | "tfhd"
        | "tfdt" | "elst" | "dref" | "url " | "urn " => Category::Cabecalho,
        "stsd" | "avc1" | "avc3" | "hvc1" | "hev1" | "mp4a" | "avcC" | "hvcC" | "esds" | "pasp" | "btrt" | "colr"
        | "av01" | "av1C" | "vp09" | "vpcC" | "enca" | "encv" => Category::Codec,
        "stts" | "stss" | "ctts" | "stsc" | "stsz" | "stz2" | "stco" | "co64" | "sdtp" | "trun" | "sgpd" | "sbgp"
        | "saiz" | "saio" => Category::TabelaAmostras,
        // Quadros ID3v2 (TIT2, APIC...): por último, para não tomar nomes RIFF de 4 letras.
        n if !has_children && quadro_id3(n) => Category::Cabecalho,
        _ if has_children => Category::Conteiner,
        _ => Category::Outro,
    }
}

pub fn format_offset(off: u64, hex: bool) -> String {
    if hex {
        format!("0x{off:08X}")
    } else {
        off.to_string()
    }
}

pub fn format_size(size: u64) -> String {
    size.to_string()
}

/// Até 3 campos "chave" para o resumo de uma linha: ignora versão, flags,
/// reservados, campos com nota (datas decodificadas), binários e valores longos.
pub fn key_fields(node: &Node, max: usize) -> Vec<(&str, String)> {
    let mut out = Vec::new();
    for f in &node.fields {
        if out.len() >= max {
            break;
        }
        let nome = f.name.as_str();
        if matches!(nome, "version" | "flags" | "entry_count")
            || nome.starts_with("reserved")
            || nome.starts_with("pre_defined")
            || f.note.is_some()
            || matches!(f.value, vfsa_core::Value::Bytes(_))
        {
            continue;
        }
        let v = f.value.to_string();
        if v.is_empty() || v.chars().count() > 28 {
            continue;
        }
        out.push((nome, v));
    }
    // Se tudo foi filtrado (ex.: só entry_count), volta a mostrar entry_count.
    if out.is_empty() {
        if let Some(f) = node.field("entry_count") {
            out.push((f.name.as_str(), f.value.to_string()));
        }
    }
    out
}

pub fn summary(node: &Node) -> String {
    let mut s = node.name.clone();
    for (k, v) in key_fields(node, 3) {
        s.push_str("  ");
        s.push_str(k);
        s.push('=');
        s.push_str(&v);
    }
    s
}

// ---------------------------------------------------------------------------
// Arquivo carregado (imutável, compartilhável com threads de busca)
// ---------------------------------------------------------------------------

pub struct Loaded {
    pub evidence: Evidence,
    pub parsed: ParsedFile,
    pub index: TreeIndex,
    pub diag_sev: Vec<Option<Severity>>,
    /// Contagem de diagnósticos: [Info, Aviso, Erro].
    pub diag_counts: [usize; 3],
    /// Metadados do MediaInfo (se disponível e bem-sucedido neste arquivo).
    pub facts: Option<MediaFacts>,
    /// Versão usada ou o motivo de não haver `facts`.
    pub mediainfo_status: String,
}

impl Loaded {
    /// Abre (somente leitura) e analisa, inclusive com o MediaInfo se houver.
    /// Roda em thread de fundo (a chamada ao MediaInfo pode demorar).
    pub fn open(path: &Path, mi: Option<&MediaInfo>) -> Result<Loaded, String> {
        let evidence = Evidence::open(path).map_err(|e| format!("Não foi possível abrir o arquivo: {e}"))?;
        let parsed = vfsa_core::parse(evidence.bytes());
        let index = TreeIndex::build(&parsed.root);
        let diag_sev = mark_diagnostics(&parsed.root, &parsed.diagnostics, index.len());
        let mut diag_counts = [0; 3];
        for d in &parsed.diagnostics {
            diag_counts[d.severity as usize] += 1;
        }
        let (facts, mediainfo_status) = match mi {
            None => (None, "MediaInfo indisponível".to_string()),
            Some(m) => match m.analyze(&evidence.path) {
                Ok(r) => (Some(r.facts), format!("MediaInfo {}", crate::avaliacao::versao_curta(&m.version))),
                Err(e) => (None, format!("O MediaInfo falhou neste arquivo: {e}")),
            },
        };
        Ok(Loaded { evidence, parsed, index, diag_sev, diag_counts, facts, mediainfo_status })
    }

    pub fn bytes(&self) -> &[u8] {
        self.evidence.bytes()
    }

    pub fn node(&self, id: u32) -> Option<&Node> {
        find_by_id(&self.parsed.root, id)
    }

    pub fn node_count(&self) -> usize {
        self.index.len()
    }
}

// ---------------------------------------------------------------------------
// Seleção sincronizada
// ---------------------------------------------------------------------------

/// Painéis que podem originar uma seleção (para não re-rolar o próprio painel).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Explorador,
    Estrutura,
    Propriedades,
    Hex,
    Mensagens,
    Anotacoes,
    Perfis,
    Grafico,
    Barra, // busca / ir para offset
    Quadros,
}

impl Panel {
    pub const TOTAL: usize = 10;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub node: Option<u32>,
    pub field: Option<u32>,
    pub range: Option<Range<u64>>,
}

#[derive(Clone, Copy, Debug)]
pub struct Reveal {
    pub seq: u64,
    pub source: Panel,
    /// Quando verdadeiro, o painel de origem também rola (ex.: setas no teclado).
    pub include_source: bool,
}

#[derive(Clone, Debug)]
pub struct Annotation {
    pub id: u64,
    pub range: Range<u64>,
    /// Caminho automático do nó (e `@campo`), calculado na criação.
    pub local: String,
    /// Observação livre do usuário (pode ser vazia).
    pub observacao: String,
}

/// Local de um intervalo: caminho do nó mais profundo que contém o início do
/// intervalo, mais `@campo` quando o intervalo é exatamente um campo desse nó.
/// Vazio se o arquivo não tem estrutura reconhecida (ou o offset cai fora dela).
pub fn local_da_faixa(roots: &[Node], range: &Range<u64>) -> String {
    let Some(n) = node_at_offset(roots, range.start) else { return String::new() };
    let campo = n.fields.iter().find(|f| f.offset == range.start && f.offset.saturating_add(f.size) == range.end);
    match campo {
        Some(f) => format!("{}@{}", n.path, f.name),
        None => n.path.clone(),
    }
}

/// Estado do painel "Perfis" para um documento.
#[derive(Default)]
pub struct EstadoAvaliacao {
    pub expandidos: HashSet<ChaveNo>,
    pub selecionado: Option<ChaveNo>,
    /// Linhas visíveis em cache e a chave que as gerou
    /// (versão dos resultados, filtro, perfis ativos, versão da expansão).
    pub linhas: Vec<Linha>,
    pub chave_cache: Option<(u64, [bool; 5], Vec<u64>, u64)>,
    pub exp_versao: u64,
}

/// SHA-256 da evidência, calculado em segundo plano.
pub enum Hash {
    Calculando { rx: Receiver<Option<(String, String)>>, cancelar: Arc<AtomicBool> },
    Pronto { sha512: String, sha256: String },
    Falhou,
}

impl Drop for Hash {
    fn drop(&mut self) {
        if let Hash::Calculando { cancelar, .. } = self {
            cancelar.store(true, Ordering::Relaxed);
        }
    }
}

pub struct Document {
    pub id: u64,
    pub loaded: Arc<Loaded>,
    pub selection: Selection,
    pub annotations: Vec<Annotation>,
    next_annotation: u64,
    /// Há anotações alteradas desde o último salvamento (ou carga).
    pub anotacoes_sujas: bool,
    pub hash: Hash,
    /// Arquivo de anotações lido, à espera do hash para ser conferido.
    pub carga_pendente: Option<ArquivoAnotacoes>,
    /// Onde as anotações estão guardadas agora.
    pub onde: Onde,
    /// Caso (pasta) em que as anotações deste documento já foram consultadas.
    pub consultado_no_caso: Option<std::path::PathBuf>,
    /// Anotações do caso à espera de o usuário pedir a mesclagem.
    pub oferta_caso: Option<ArquivoAnotacoes>,
    /// Quantas anotações foram carregadas automaticamente do caso.
    pub carregadas_do_caso: Option<usize>,

    pub tree_expanded: HashSet<u32>,
    pub tree_rows: Vec<TreeRow>,
    pub fields_open: HashSet<u32>,
    pub struct_rows: Vec<StructRow>,
    pub node_row: Vec<u32>,

    pub reveal: Reveal,
    seen: [u64; Panel::TOTAL],

    // Estado de rolagem do hex (linha do topo e resto fracionário).
    pub hex_top: u64,
    pub hex_frac: f32,
    /// Arrasto em andamento no hex: (byte âncora, começou na coluna ASCII).
    pub hex_arrasto: Option<(u64, bool)>,

    // Busca
    pub search_job: Option<SearchJob>,
    pub search_results: Option<SearchResults>,

    // Perfis: resultados por id de perfil, avaliação em segundo plano.
    pub resultados: Vec<(u64, Resultado)>,
    pub aval_versao: u64,
    pub aval_job: Option<Receiver<Vec<(u64, Resultado)>>>,
    pub aval: EstadoAvaliacao,
}

impl Document {
    pub fn new(id: u64, loaded: Loaded) -> Self {
        let loaded = Arc::new(loaded);
        let mut tree_expanded = HashSet::new();
        // Começa com a raiz aberta, para ver logo a estrutura de topo.
        for n in &loaded.parsed.root {
            tree_expanded.insert(n.id);
        }
        let mut d = Document {
            id,
            loaded,
            selection: Selection::default(),
            annotations: Vec::new(),
            next_annotation: 1,
            anotacoes_sujas: false,
            hash: Hash::Falhou,
            carga_pendente: None,
            onde: Onde::NaoSalvas,
            consultado_no_caso: None,
            oferta_caso: None,
            carregadas_do_caso: None,
            tree_expanded,
            tree_rows: Vec::new(),
            fields_open: HashSet::new(),
            struct_rows: Vec::new(),
            node_row: Vec::new(),
            reveal: Reveal { seq: 0, source: Panel::Barra, include_source: false },
            seen: [0; Panel::TOTAL],
            hex_top: 0,
            hex_frac: 0.0,
            hex_arrasto: None,
            search_job: None,
            search_results: None,
            resultados: Vec::new(),
            aval_versao: 0,
            aval_job: None,
            aval: EstadoAvaliacao::default(),
        };
        d.rebuild_tree_rows();
        d.rebuild_struct_rows();
        d
    }

    pub fn rebuild_tree_rows(&mut self) {
        self.tree_rows = flatten_tree(&self.loaded.parsed.root, &self.tree_expanded);
    }

    pub fn rebuild_struct_rows(&mut self) {
        let (rows, node_row) =
            flatten_structure(&self.loaded.parsed.root, &self.fields_open, self.loaded.node_count());
        self.struct_rows = rows;
        self.node_row = node_row;
    }

    pub fn toggle_tree(&mut self, id: u32) {
        if !self.tree_expanded.remove(&id) {
            self.tree_expanded.insert(id);
        }
        self.rebuild_tree_rows();
    }

    pub fn expand_all(&mut self) {
        let mut all = HashSet::new();
        for r in &self.loaded.parsed.root {
            r.walk(&mut |n, _| {
                if !n.children.is_empty() {
                    all.insert(n.id);
                }
            });
        }
        self.tree_expanded = all;
        self.rebuild_tree_rows();
    }

    pub fn collapse_all(&mut self) {
        self.tree_expanded.clear();
        self.rebuild_tree_rows();
    }

    pub fn toggle_fields(&mut self, id: u32) {
        if !self.fields_open.remove(&id) {
            self.fields_open.insert(id);
        }
        self.rebuild_struct_rows();
    }

    /// Posição (na lista visível do Explorador) da linha do nó.
    pub fn tree_row_of(&self, id: u32) -> Option<usize> {
        let p = self.tree_rows.partition_point(|r| r.id < id);
        (self.tree_rows.get(p)?.id == id).then_some(p)
    }

    /// Posição (na lista de Estrutura) da linha do nó ou do campo.
    pub fn struct_row_of(&self, id: u32, field: Option<u32>) -> Option<usize> {
        let base = *self.node_row.get(id as usize)? as usize;
        match field {
            Some(f) if self.fields_open.contains(&id) => Some(base + 1 + f as usize),
            _ => Some(base),
        }
    }

    fn expand_ancestors(&mut self, id: u32) {
        let mut changed = false;
        let mut p = self.loaded.index.parent.get(id as usize).copied().unwrap_or(SEM_PAI);
        while p != SEM_PAI {
            changed |= self.tree_expanded.insert(p);
            p = self.loaded.index.parent[p as usize];
        }
        if changed {
            self.rebuild_tree_rows();
        }
    }

    fn set_selection(&mut self, sel: Selection, source: Panel, include_source: bool) {
        if let Some(id) = sel.node {
            self.expand_ancestors(id);
        }
        self.selection = sel;
        self.reveal = Reveal { seq: self.reveal.seq + 1, source, include_source };
    }

    /// Verdadeiro uma única vez por painel quando há uma seleção nova vinda de
    /// outro painel (ou do próprio, se `include_source`).
    pub fn take_reveal(&mut self, me: Panel) -> bool {
        let slot = &mut self.seen[me as usize];
        if self.reveal.seq > *slot {
            *slot = self.reveal.seq;
            self.reveal.include_source || self.reveal.source != me
        } else {
            false
        }
    }

    /// Faz o próximo `take_reveal` do próprio painel de origem valer também.
    pub fn include_source_in_reveal(&mut self) {
        self.reveal.include_source = true;
    }

    pub fn select_node(&mut self, id: u32, source: Panel) {
        let loaded = self.loaded.clone();
        let Some(n) = loaded.node(id) else { return };
        self.set_selection(
            Selection { node: Some(id), field: None, range: Some(n.offset..n.offset + n.size) },
            source,
            false,
        );
    }

    pub fn select_field(&mut self, id: u32, field: u32, source: Panel) {
        let loaded = self.loaded.clone();
        let Some(n) = loaded.node(id) else { return };
        let Some(f) = n.fields.get(field as usize) else {
            return self.select_node(id, source);
        };
        self.set_selection(
            Selection { node: Some(id), field: Some(field), range: Some(f.offset..f.offset + f.size) },
            source,
            false,
        );
    }

    /// Seleciona o nó (e campo) mais profundos que contêm `pos`.
    pub fn select_offset(&mut self, pos: u64, source: Panel) {
        self.select_range(pos..pos.saturating_add(1), source, true);
    }

    /// Seleciona um intervalo arbitrário; nó/campo vêm do início do intervalo.
    /// Com `snap`, o intervalo passa a ser o do campo (ou nó) encontrado.
    pub fn select_range(&mut self, range: Range<u64>, source: Panel, snap: bool) {
        let loaded = self.loaded.clone();
        let node = node_at_offset(&loaded.parsed.root, range.start);
        let (node_id, field, range) = match node {
            Some(n) => {
                let f = field_at(n, range.start);
                let r = if snap {
                    match f {
                        Some(i) => n.fields[i].offset..n.fields[i].offset + n.fields[i].size,
                        None => n.offset..n.offset + n.size,
                    }
                } else {
                    range
                };
                (Some(n.id), f.map(|i| i as u32), r)
            }
            None => (None, None, range),
        };
        self.set_selection(Selection { node: node_id, field, range: Some(range) }, source, false);
    }

    pub fn add_annotation(&mut self, range: Range<u64>, observacao: String) {
        let local = local_da_faixa(&self.loaded.parsed.root, &range);
        let id = self.next_annotation;
        self.next_annotation += 1;
        self.annotations.push(Annotation { id, range, local, observacao });
        self.anotacoes_sujas = true;
    }

    pub fn remove_annotation(&mut self, id: u64) {
        let antes = self.annotations.len();
        self.annotations.retain(|a| a.id != id);
        if self.annotations.len() != antes {
            self.anotacoes_sujas = true;
        }
    }

    /// Calcula SHA-512 e SHA-256 da evidência (uma passada) em thread de fundo.
    pub fn iniciar_hash(&mut self, acordar: impl Fn() + Send + 'static) {
        let (tx, rx) = std::sync::mpsc::channel();
        let cancelar = Arc::new(AtomicBool::new(false));
        let (l, c) = (self.loaded.clone(), cancelar.clone());
        std::thread::spawn(move || {
            let _ = tx.send(crate::anotacoes_io::hashes_hex(l.bytes(), &c));
            acordar();
        });
        self.hash = Hash::Calculando { rx, cancelar };
    }

    /// Recolhe o resultado do cálculo do hash, se já terminou.
    pub fn sondar_hash(&mut self) {
        let Hash::Calculando { rx, .. } = &self.hash else { return };
        let novo = match rx.try_recv() {
            Ok(Some((sha512, sha256))) => Hash::Pronto { sha512, sha256 },
            Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => Hash::Falhou,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
        };
        self.hash = novo;
    }

    pub fn sha256(&self) -> Option<&str> {
        match &self.hash {
            Hash::Pronto { sha256, .. } => Some(sha256),
            _ => None,
        }
    }

    pub fn sha512(&self) -> Option<&str> {
        match &self.hash {
            Hash::Pronto { sha512, .. } => Some(sha512),
            _ => None,
        }
    }

    pub fn anotacoes_salvas(&self) -> Vec<AnotacaoSalva> {
        self.annotations
            .iter()
            .map(|a| AnotacaoSalva { offset: a.range.start, tamanho: a.range.end - a.range.start, local: a.local.clone(), observacao: a.observacao.clone(), legenda: None })
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Testes
// ---------------------------------------------------------------------------

#[cfg(test)]
pub mod testes {
    use super::*;
    use vfsa_core::{Field, Value};

    pub fn no(name: &str, offset: u64, size: u64, children: Vec<Node>) -> Node {
        Node {
            id: 0,
            name: name.into(),
            path: String::new(),
            offset,
            size,
            header_size: 8,
            fields: vec![
                Field { name: "a".into(), value: Value::UInt(1), offset: offset + 8, size: 2, note: None },
                Field { name: "b".into(), value: Value::UInt(2), offset: offset + 10, size: 2, note: None },
            ],
            children,
        }
    }

    /// ftyp[0,32) · moov[32,132){ mvhd[40,80), trak[80,132){ tkhd[88,120) } } · mdat[132,232)
    pub fn amostra() -> ParsedFile {
        let mut p = ParsedFile {
            format: "teste".into(),
            size: 232,
            root: vec![
                no("ftyp", 0, 32, vec![]),
                no("moov", 32, 100, vec![no("mvhd", 40, 40, vec![]), no("trak", 80, 52, vec![no("tkhd", 88, 32, vec![])])]),
                no("mdat", 132, 100, vec![]),
            ],
            diagnostics: vec![],
        };
        p.finalize();
        p
    }

    #[test]
    fn ids_sao_preordem_e_find_by_id_acha_todos() {
        let p = amostra();
        let mut vistos = vec![];
        for r in &p.root {
            r.walk(&mut |n, _| vistos.push(n.id));
        }
        assert_eq!(vistos, (0..6).collect::<Vec<_>>());
        for id in 0..6 {
            assert_eq!(find_by_id(&p.root, id).unwrap().id, id);
        }
        assert!(find_by_id(&p.root, 6).is_none());
    }

    #[test]
    fn indice_da_arvore() {
        let p = amostra();
        let idx = TreeIndex::build(&p.root);
        assert_eq!(idx.len(), 6);
        // ids: ftyp0 moov1 mvhd2 trak3 tkhd4 mdat5
        assert_eq!(idx.parent, vec![SEM_PAI, SEM_PAI, 1, 1, 3, SEM_PAI]);
        assert_eq!(idx.depth, vec![0, 0, 1, 1, 2, 0]);
        assert_eq!(idx.end, vec![1, 5, 3, 5, 5, 6]);
    }

    #[test]
    fn no_por_offset_desce_ate_o_mais_profundo() {
        let p = amostra();
        let nome = |o| node_at_offset(&p.root, o).map(|n| n.name.as_str());
        assert_eq!(nome(0), Some("ftyp"));
        assert_eq!(nome(31), Some("ftyp"));
        assert_eq!(nome(32), Some("moov")); // cabeçalho do contêiner
        assert_eq!(nome(40), Some("mvhd"));
        assert_eq!(nome(79), Some("mvhd"));
        assert_eq!(nome(80), Some("trak"));
        assert_eq!(nome(100), Some("tkhd"));
        assert_eq!(nome(120), Some("trak")); // depois do tkhd, ainda no trak
        assert_eq!(nome(131), Some("trak"));
        assert_eq!(nome(132), Some("mdat"));
        assert_eq!(nome(231), Some("mdat"));
        assert_eq!(nome(232), None);
    }

    #[test]
    fn campo_por_offset() {
        let p = amostra();
        let n = node_at_offset(&p.root, 41).unwrap();
        assert_eq!(field_at(n, 49), Some(0));
        assert_eq!(field_at(n, 50), Some(1));
        assert_eq!(field_at(n, 41), None); // cabeçalho
    }

    #[test]
    fn achatamento_da_arvore_respeita_expansao() {
        let p = amostra();
        let mut aberto = HashSet::new();
        let ids = |r: Vec<TreeRow>| r.iter().map(|x| x.id).collect::<Vec<_>>();
        assert_eq!(ids(flatten_tree(&p.root, &aberto)), vec![0, 1, 5]);
        aberto.insert(1);
        assert_eq!(ids(flatten_tree(&p.root, &aberto)), vec![0, 1, 2, 3, 5]);
        aberto.insert(3);
        let r = flatten_tree(&p.root, &aberto);
        assert_eq!(ids(r.clone()), vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(r[4].depth, 2);
        // Filho de nó recolhido não aparece mesmo que esteja "aberto".
        aberto.remove(&1);
        assert_eq!(ids(flatten_tree(&p.root, &aberto)), vec![0, 1, 5]);
    }

    #[test]
    fn achatamento_da_estrutura_com_campos_inline() {
        let p = amostra();
        let (rows, pos) = flatten_structure(&p.root, &HashSet::new(), 6);
        assert_eq!(rows.len(), 6);
        assert_eq!(pos, vec![0, 1, 2, 3, 4, 5]);
        let mut abertos = HashSet::new();
        abertos.insert(1);
        let (rows, pos) = flatten_structure(&p.root, &abertos, 6);
        assert_eq!(rows.len(), 8);
        assert_eq!(rows[2], StructRow { id: 1, field: 0 });
        assert_eq!(rows[3], StructRow { id: 1, field: 1 });
        assert_eq!(pos, vec![0, 1, 4, 5, 6, 7]);
    }

    #[test]
    fn diagnosticos_marcam_nos_que_contem_o_offset() {
        let p = amostra();
        let d = |sev, off| vfsa_core::Diagnostic { severity: sev, code: "X".into(), message: "m".into(), offset: off };
        let diags = vec![d(Severity::Warning, 100), d(Severity::Error, 100), d(Severity::Info, 10)];
        let m = mark_diagnostics(&p.root, &diags, 6);
        assert_eq!(m[0], Some(Severity::Info)); // ftyp
        assert_eq!(m[1], Some(Severity::Error)); // moov (ancestral)
        assert_eq!(m[3], Some(Severity::Error)); // trak
        assert_eq!(m[4], Some(Severity::Error)); // tkhd
        assert_eq!(m[2], None);
        assert_eq!(m[5], None);
    }

    #[test]
    fn local_da_faixa_caminho_e_campo() {
        let p = amostra();
        // O nó "mvhd" tem campos a[48,50) e b[50,52); caminhos vêm de finalize().
        let mvhd = p.find("moov/mvhd").unwrap();
        assert_eq!(local_da_faixa(&p.root, &(mvhd.offset..mvhd.offset + 4)), mvhd.path);
        assert_eq!(local_da_faixa(&p.root, &(48..50)), format!("{}@a", mvhd.path));
        assert_eq!(local_da_faixa(&p.root, &(50..52)), format!("{}@b", mvhd.path));
        assert_eq!(local_da_faixa(&p.root, &(48..51)), mvhd.path); // não é exatamente um campo
        assert_eq!(local_da_faixa(&p.root, &(500..501)), "");
        assert_eq!(local_da_faixa(&[], &(0..1)), "");
    }

    #[test]
    fn categorias() {
        assert_eq!(category("mdat", false), Category::Dados);
        assert_eq!(category("moov", true), Category::Conteiner);
        assert_eq!(category("stts", false), Category::TabelaAmostras);
        assert_eq!(category("xyzw", false), Category::Outro);
        // RIFF
        for n in ["fmt ", "avih", "strh", "strf", "bext", "ds64", "fact"] {
            assert_eq!(category(n, false), Category::Cabecalho, "{n}");
        }
        assert_eq!(category("data", false), Category::Dados);
        for n in ["00dc", "01db", "01wb"] {
            assert_eq!(category(n, false), Category::Dados, "{n}");
        }
        assert_eq!(category("xxdc", false), Category::Outro);
        assert_eq!(category("JUNK", false), Category::Preenchimento);
        assert_eq!(category("PAD ", false), Category::Preenchimento);
        assert_eq!(category("idx1", false), Category::TabelaAmostras);
        assert_eq!(category("RIFF:WAVE", true), Category::Conteiner);
        assert_eq!(category("LIST:movi", true), Category::Conteiner);
        // Matroska
        assert_eq!(category("EBML", true), Category::Conteiner);
        assert_eq!(category("Segment", true), Category::Conteiner);
        assert_eq!(category("Cluster", true), Category::Conteiner);
        assert_eq!(category("SeekHead", true), Category::Conteiner);
        assert_eq!(category("Cues", true), Category::Conteiner);
        assert_eq!(category("SimpleBlock", false), Category::Dados);
        assert_eq!(category("Block", false), Category::Dados);
        assert_eq!(category("Void", false), Category::Preenchimento);
        assert_eq!(category("CRC-32", false), Category::TabelaAmostras);
        assert_eq!(category("Seek", true), Category::TabelaAmostras);
        assert_eq!(category("CueTime", false), Category::TabelaAmostras);
        assert_eq!(category("CodecID", false), Category::Codec);
        assert_eq!(category("CodecPrivate", false), Category::Codec);
        assert_eq!(category("DocType", false), Category::Outro);
        // Dahua DAV
        assert_eq!(category("DHAV", false), Category::Dados);
        assert_eq!(category("cabecalho-DAHUA", false), Category::Cabecalho);
        // Ogg
        assert_eq!(category("OggS", false), Category::Dados);
        assert_eq!(category("OggS", true), Category::Conteiner);
        assert_eq!(category("identification", false), Category::Codec);
        assert_eq!(category("comments", false), Category::Cabecalho);
        // MP3
        for n in ["ID3v2", "ID3v1", "APEv2"] {
            assert_eq!(category(n, false), Category::Cabecalho, "{n}");
        }
        assert_eq!(category("ID3v2", true), Category::Cabecalho);
        assert_eq!(category("TIT2", false), Category::Cabecalho);
        assert_eq!(category("APIC", false), Category::Cabecalho);
        assert_eq!(category("frame", false), Category::Dados);
        assert_eq!(category("Xing", false), Category::Cabecalho);
        assert_eq!(category("Info", false), Category::Cabecalho);
        assert_eq!(category("Info", true), Category::Conteiner); // mestre Matroska
        assert_eq!(category("EBML", true), Category::Conteiner);
        // JPEG
        assert_eq!(category("SOI", false), Category::Identificacao);
        assert_eq!(category("EOI", false), Category::Identificacao);
        for n in ["APP0", "APP1", "APP15", "COM"] {
            assert_eq!(category(n, false), Category::Cabecalho, "{n}");
        }
        assert_eq!(category("DQT", false), Category::TabelaAmostras);
        assert_eq!(category("DHT", false), Category::TabelaAmostras);
        for n in ["SOF0", "SOF2", "SOF15"] {
            assert_eq!(category(n, false), Category::Codec, "{n}");
        }
        assert_eq!(category("SOS", false), Category::Dados);
        assert_eq!(category("dados-apos-EOI", false), Category::Preenchimento);
        for n in ["IFD0", "ExifIFD", "GPS", "IFD1"] {
            assert_eq!(category(n, false), Category::Cabecalho, "{n}");
        }
        assert_eq!(category("APPx", false), Category::Outro);
        // MPEG-TS
        assert_eq!(category("resumo", false), Category::Identificacao);
        assert_eq!(category("bloco", true), Category::Conteiner);
        assert_eq!(category("bloco", false), Category::Conteiner);
        for n in ["PAT", "PMT", "SDT"] {
            assert_eq!(category(n, false), Category::Cabecalho, "{n}");
        }
        assert_eq!(category("PES", false), Category::Dados);
    }

    #[test]
    fn resumo_usa_campos_chave() {
        let mut n = no("mvhd", 0, 10, vec![]);
        n.fields = vec![
            Field { name: "version".into(), value: Value::UInt(0), offset: 8, size: 1, note: None },
            Field { name: "creation_time".into(), value: Value::UInt(0), offset: 12, size: 4, note: Some("data".into()) },
            Field { name: "timescale".into(), value: Value::UInt(1000), offset: 16, size: 4, note: None },
            Field { name: "duration".into(), value: Value::UInt(5000), offset: 20, size: 4, note: None },
        ];
        assert_eq!(summary(&n), "mvhd  timescale=1000  duration=5000");
    }

    #[test]
    fn formatacao_de_offset() {
        assert_eq!(format_offset(255, true), "0x000000FF");
        assert_eq!(format_offset(255, false), "255");
        assert_eq!(format_offset(0x1_0000_0000, true), "0x100000000");
    }
}
