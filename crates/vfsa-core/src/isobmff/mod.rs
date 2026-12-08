//! Parser estrutural da família ISO-BMFF / QuickTime (MP4, MOV, 3GP, M4A, HEIC).
//!
//! Este módulo é o molde para os demais formatos: um caminhador genérico que
//! registra offset e tamanho de cada nó, tolera corrupção (gera diagnóstico e
//! segue ou para, nunca entra em pânico) e decodifica campos por tabela.

mod amostras;
pub mod tables;

use crate::model::{Diagnostic, Field, Node, ParsedFile, Severity, Value, BYTES_PREVIEW};
use crate::reader::{as_text, Cur};
use tables::{Spec, F};

const MAX_DEPTH: u32 = 32;
const MAX_ELST_ENTRIES: u64 = 64;
/// Limites dos itens HEIF: lidos, detalhados em campos, e trechos (extents).
const MAX_ITENS: usize = 65_536;
const MAX_ITENS_DETALHADOS: usize = 4096;
const MAX_EXTENTS: usize = 100_000;
const MAX_EXTENTS_DETALHADOS: u64 = 64;
const MAX_IDS_DETALHADOS: usize = 1024;
/// Nós criados no mdat/idat para trechos de itens.
const MAX_NOS_ITENS: usize = 20_000;
/// Segundos entre 1904-01-01 (época QuickTime/ISO) e 1970-01-01.
const MAC_EPOCH_TO_UNIX: i64 = 2_082_844_800;

pub fn detect(data: &[u8]) -> bool {
    data.len() >= 8
        && matches!(
            &data[4..8],
            b"ftyp" | b"styp" | b"moov" | b"mdat" | b"free" | b"skip" | b"wide" | b"pnot" | b"moof" | b"sidx"
        )
}

pub fn parse(data: &[u8]) -> ParsedFile {
    let mut p = Parser { data, diags: Vec::new(), handler: String::new(), keys: Vec::new(), iref_versao: 0, itens: Vec::new(), locais: Vec::new(), idat: None, iloc_limitado: false };
    let mut root = p.walk(0, data.len() as u64, "", 0);
    // Itens antes das amostras: a conta de dados sem referência no mdat considera ambos.
    p.inserir_itens(&mut root);
    amostras::inserir(data, &mut root, &mut p.diags);
    let mut file = ParsedFile {
        format: "ISO-BMFF".into(),
        size: data.len() as u64,
        root,
        diagnostics: p.diags,
    };
    file.finalize();
    file
}

/// Estado de decodificação de uma caixa.
#[derive(Default)]
struct St {
    version: u8,
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes(b.try_into().unwrap())
}

/// Nome de nó para o item da chave `i`. O nome entra nos caminhos, então os
/// caracteres com significado neles (`/`, `[`, `]`, `@`) e os de controle são
/// trocados; o texto original da chave fica na caixa `keys`.
fn nome_de_chave(chave: &str, i: usize) -> String {
    let nome: String = chave.trim().chars().take(128).map(|c| if c.is_control() || "/[]@*".contains(c) { '_' } else { c }).collect();
    if nome.is_empty() {
        format!("item_{i}")
    } else {
        nome
    }
}

struct Parser<'a> {
    data: &'a [u8],
    diags: Vec<Diagnostic>,
    /// `handler_type` do `mdia/hdlr` mais recente; decide como ler o `stsd`.
    handler: String,
    /// Nomes da caixa `keys` mais recente (metadados QuickTime); os itens do
    /// `ilst` seguinte os referenciam por índice, a partir de 1.
    keys: Vec<String>,
    /// Versão do `iref` em leitura: decide a largura dos IDs nas referências.
    iref_versao: u8,
    /// Itens HEIF declarados no `iinf` e localizados no `iloc`.
    itens: Vec<Item>,
    locais: Vec<Local>,
    /// Início e fim dos dados da caixa `idat` (itens com construction_method 1).
    idat: Option<(u64, u64)>,
    /// O `iloc` tinha itens ou extents além dos limites de leitura.
    iloc_limitado: bool,
}

/// Item HEIF declarado em `iinf/infe`.
struct Item {
    id: u64,
    tipo: String,
    content_type: String,
}

/// Localização de um item segundo o `iloc`: extents já somados ao base_offset.
struct Local {
    id: u64,
    metodo: u64,
    /// (offset, tamanho); offset absoluto no método 0, relativo ao idat no 1.
    extents: Vec<(u64, u64)>,
}

impl<'a> Parser<'a> {
    fn diag(&mut self, severity: Severity, code: &str, offset: u64, message: String) {
        self.diags.push(Diagnostic { severity, code: code.into(), message, offset });
    }

    /// Lê a sequência de caixas em `[start, end)`.
    fn walk(&mut self, start: u64, end: u64, parent: &str, depth: u32) -> Vec<Node> {
        let mut out = Vec::new();
        if depth > MAX_DEPTH {
            self.diag(Severity::Error, "ISO-PROFUNDIDADE", start, "Aninhamento de caixas além do limite; conteúdo não analisado.".into());
            return out;
        }
        let mut pos = start;
        while pos < end {
            let left = end - pos;
            let slice = &self.data[pos as usize..end as usize];
            // No ilst de metadados QuickTime o "tipo" do item é o índice da chave.
            // Só vale com índice de chave existente e tamanho que cabe: terminador,
            // preenchimento e lixo continuam tratados como resíduo.
            let item_por_indice = parent == "ilst" && left >= 8 && !is_type(&slice[4..8]) && {
                let (tam, i) = (be32(&slice[0..4]) as u64, be32(&slice[4..8]) as usize);
                (1..=self.keys.len()).contains(&i) && (8..=left).contains(&tam)
            };
            if left < 8 || !(is_type(&slice[4..8]) || item_por_indice) {
                self.residue(pos, slice, depth);
                break;
            }
            let typ: [u8; 4] = slice[4..8].try_into().unwrap();
            let name = if item_por_indice {
                let i = u32::from_be_bytes(typ) as usize;
                nome_de_chave(&self.keys[i - 1], i)
            } else {
                fourcc_str(&typ)
            };
            let size32 = u32::from_be_bytes(slice[0..4].try_into().unwrap()) as u64;
            let (mut size, hdr) = match size32 {
                1 => {
                    if left < 16 {
                        self.diag(Severity::Error, "ISO-CABECALHO-TRUNCADO", pos, format!("Caixa '{name}' usa tamanho de 64 bits, mas o cabeçalho está incompleto."));
                        break;
                    }
                    (u64::from_be_bytes(slice[8..16].try_into().unwrap()), 16)
                }
                0 => (left, 8), // estende-se até o fim
                n => (n, 8),
            };
            if size < hdr {
                self.diag(Severity::Error, "ISO-TAMANHO-INVALIDO", pos, format!("Caixa '{name}' declara tamanho {size}, menor que o próprio cabeçalho; análise deste nível interrompida."));
                break;
            }
            if size > left {
                self.diag(Severity::Error, "ISO-CAIXA-TRUNCADA", pos, format!("Caixa '{name}' declara {size} bytes, mas só há {left} disponíveis."));
                size = left;
            }
            let mut node = Node {
                id: 0,
                name,
                path: String::new(),
                offset: pos,
                size,
                header_size: hdr,
                fields: Vec::new(),
                children: Vec::new(),
            };
            self.body(&mut node, &typ, parent, pos + hdr, pos + size, depth + 1);
            out.push(node);
            pos += size;
        }
        out
    }

    /// Bytes que não formam uma caixa, no fim de um nível.
    fn residue(&mut self, pos: u64, slice: &[u8], depth: u32) {
        let n = slice.len();
        // Terminador QuickTime: uma "caixa" de 8 bytes com tipo zero, no fim de um contêiner.
        if depth > 0 && slice == [0, 0, 0, 8, 0, 0, 0, 0] {
            return;
        }
        if slice.iter().all(|b| *b == 0) {
            // Poucos zeros no fim de um contêiner são terminador comum no QuickTime.
            if depth == 0 || n >= 8 {
                self.diag(Severity::Info, "ISO-PREENCHIMENTO-ZEROS", pos, format!("{n} bytes zerados após a última caixa."));
            }
        } else {
            let sev = if depth == 0 { Severity::Error } else { Severity::Warning };
            let onde = if depth == 0 { "do arquivo" } else { "do contêiner" };
            self.diag(sev, "ISO-DADOS-NAO-RECONHECIDOS", pos, format!("{n} bytes no fim {onde} não formam uma caixa válida."));
        }
    }

    fn body(&mut self, node: &mut Node, typ: &[u8; 4], parent: &str, start: u64, end: u64, depth: u32) {
        let mut cur = Cur::new(self.data, start, end);
        let mut st = St::default();

        // Casos em que o significado depende do pai.
        if parent == "udta" && typ[0] == 0xA9 {
            self.fields(node, &mut cur, &mut st, tables::QT_TEXT);
            return;
        }
        match parent {
            "ilst" => {
                node.children = self.walk(start, end, "ilst-item", depth);
                return;
            }
            "ilst-item" => {
                let spec = match typ {
                    b"data" => Some(tables::ILST_DATA),
                    b"mean" | b"name" => Some(tables::ILST_NAME),
                    _ => None,
                };
                if let Some(spec) = spec {
                    self.fields(node, &mut cur, &mut st, spec);
                }
                return;
            }
            "stsd" => {
                self.sample_entry(node, &mut cur, &mut st, depth);
                return;
            }
            "iref" => {
                self.referencia(node, &mut cur);
                return;
            }
            _ => {}
        }

        if tables::is_container(typ) || typ == b"ilst" {
            let name = node.name.clone();
            node.children = self.walk(start, end, &name, depth);
            return;
        }
        match typ {
            b"meta" => {
                // ISO: FullBox. QuickTime: caixas filhas direto, começando por 'hdlr'.
                let quicktime = end - start >= 8 && &self.data[start as usize + 4..start as usize + 8] == b"hdlr";
                if !quicktime {
                    self.fields(node, &mut cur, &mut st, &[("", F::VerFlags)]);
                }
                // As chaves valem só dentro do meta que as declara.
                let de_fora = std::mem::take(&mut self.keys);
                node.children = self.walk(cur.pos, end, "meta", depth);
                self.keys = de_fora;
            }
            b"stsd" | b"dref" => {
                if self.fields(node, &mut cur, &mut st, tables::spec(b"stts").unwrap()) {
                    let name = node.name.clone();
                    node.children = self.walk(cur.pos, end, &name, depth);
                }
            }
            b"keys" => {
                if self.fields(node, &mut cur, &mut st, tables::spec(b"stts").unwrap()) {
                    self.keys.clear();
                    while let (Some(size), Some(ns)) = (cur.uint_be(4), cur.take(4)) {
                        let off = cur.pos;
                        let Some(v) = cur.take(size.saturating_sub(8)) else { break };
                        let nome = String::from_utf8_lossy(v).into_owned();
                        node.fields.push(field(format!("key[{}]", self.keys.len() + 1), Value::Text(nome.clone()), off, v.len() as u64, Some(fourcc_str(ns))));
                        self.keys.push(nome);
                        if self.keys.len() >= 1024 {
                            break;
                        }
                    }
                }
            }
            b"elst" => {
                if self.fields(node, &mut cur, &mut st, tables::spec(typ).unwrap()) {
                    self.elst(node, &mut cur, &st);
                }
            }
            b"colr" => {
                if self.fields(node, &mut cur, &mut st, &[("colour_type", F::FourCC)]) {
                    let kind = node.fields[0].value.to_string();
                    let rest: Spec = match kind.as_str() {
                        "nclx" => &[("colour_primaries", F::U16), ("transfer_characteristics", F::U16), ("matrix_coefficients", F::U16), ("full_range_flag", F::U8)],
                        "nclc" => &[("colour_primaries", F::U16), ("transfer_characteristics", F::U16), ("matrix_coefficients", F::U16)],
                        _ => &[("profile", F::RestAuto)],
                    };
                    self.fields(node, &mut cur, &mut st, rest);
                }
            }
            b"pitm" => {
                if self.fields(node, &mut cur, &mut st, &[("", F::VerFlags)]) {
                    let spec: Spec = if st.version == 0 { &[("item_ID", F::U16)] } else { &[("item_ID", F::U32)] };
                    self.fields(node, &mut cur, &mut st, spec);
                }
            }
            b"iinf" => {
                if self.fields(node, &mut cur, &mut st, &[("", F::VerFlags)]) {
                    let spec: Spec = if st.version == 0 { &[("entry_count", F::U16)] } else { &[("entry_count", F::U32)] };
                    if self.fields(node, &mut cur, &mut st, spec) {
                        node.children = self.walk(cur.pos, end, "iinf", depth);
                    }
                }
            }
            b"infe" => self.infe(node, &mut cur, &mut st),
            b"iloc" => self.iloc(node, &mut cur, &mut st),
            b"iref" => {
                if self.fields(node, &mut cur, &mut st, &[("", F::VerFlags)]) {
                    self.iref_versao = st.version;
                    node.children = self.walk(cur.pos, end, "iref", depth);
                }
            }
            b"ipma" => self.ipma(node, &mut cur, &mut st),
            b"pixi" => {
                if self.fields(node, &mut cur, &mut st, &[("", F::VerFlags), ("num_channels", F::U8)]) {
                    let off = cur.pos;
                    let n = node.field("num_channels").map_or(0, |f| if let Value::UInt(n) = f.value { n } else { 0 });
                    let b = cur.take(n.min(cur.left())).unwrap_or(&[]);
                    let bits = b.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" ");
                    node.fields.push(field("bits_per_channel", Value::Text(bits), off, b.len() as u64, None));
                }
            }
            b"irot" | b"imir" => match cur.uint_be(1) {
                Some(b) if typ == b"irot" => node.fields.push(field("angle", Value::UInt((b & 3) * 90), start, 1, Some("graus, sentido anti-horário".into()))),
                Some(b) => node.fields.push(field("axis", Value::UInt(b & 1), start, 1, Some(if b & 1 == 0 { "eixo vertical: espelha esquerda e direita" } else { "eixo horizontal: espelha cima e baixo" }.into()))),
                None => self.diag(Severity::Warning, "ISO-CAMPOS-TRUNCADOS", node.offset, format!("Caixa '{}' é menor que o esperado para seus campos.", node.name)),
            },
            b"av1C" => match cur.take(4) {
                Some(h) => {
                    let mut add = |nome: &str, v: u8, i: u64| node.fields.push(field(nome, Value::UInt(v as u64), start + i, 1, None));
                    add("version", h[0] & 0x7F, 0);
                    add("seq_profile", h[1] >> 5, 1);
                    add("seq_level_idx_0", h[1] & 0x1F, 1);
                    add("seq_tier_0", h[2] >> 7, 2);
                    add("high_bitdepth", (h[2] >> 6) & 1, 2);
                    add("twelve_bit", (h[2] >> 5) & 1, 2);
                    add("monochrome", (h[2] >> 4) & 1, 2);
                }
                None => self.diag(Severity::Warning, "ISO-CAMPOS-TRUNCADOS", node.offset, "Caixa 'av1C' é menor que o esperado para seus campos.".into()),
            },
            b"idat" => {
                self.idat = Some((start, end));
                self.fields(node, &mut cur, &mut st, &[("data", F::RestAuto)]);
            }
            b"uuid" => self.uuid(node, &mut cur),
            _ => {
                if let Some(spec) = tables::spec(typ) {
                    self.fields(node, &mut cur, &mut st, spec);
                    if typ == b"hdlr" && parent == "mdia" {
                        self.handler = node.field("handler_type").map(|f| f.value.to_string()).unwrap_or_default();
                    }
                    if typ == b"ftyp" {
                        if let Some(f) = node.fields.iter_mut().find(|f| f.name == "major_brand") {
                            f.note = nome_da_marca(&f.value.to_string()).map(String::from);
                        }
                    }
                } else if parent == "udta" {
                    // Átomos próprios de fabricantes (Canon: manu, modl…): mostra o conteúdo.
                    self.fields(node, &mut cur, &mut st, &[("content", F::RestAuto)]);
                }
            }
        }
    }

    /// Decodifica `spec`; se os dados acabarem antes, registra aviso e devolve `false`.
    fn fields(&mut self, node: &mut Node, cur: &mut Cur, st: &mut St, spec: Spec) -> bool {
        let ok = decode(cur, st, spec, &mut node.fields);
        if !ok {
            self.diag(Severity::Warning, "ISO-CAMPOS-TRUNCADOS", node.offset, format!("Caixa '{}' é menor que o esperado para seus campos.", node.name));
        }
        ok
    }

    fn elst(&mut self, node: &mut Node, cur: &mut Cur, st: &St) {
        let count = match node.field("entry_count").map(|f| &f.value) {
            Some(Value::UInt(n)) => *n,
            _ => return,
        };
        let w = if st.version == 1 { 8 } else { 4 };
        for i in 0..count.min(MAX_ELST_ENTRIES) {
            let off = cur.pos;
            let (Some(dur), Some(mt), Some(rate)) = (cur.uint_be(w), cur.uint_be(w), cur.uint_be(4)) else {
                self.diag(Severity::Warning, "ISO-CAMPOS-TRUNCADOS", node.offset, "Lista de edição 'elst' incompleta.".into());
                return;
            };
            let media_time = if w == 8 { mt as i64 } else { mt as u32 as i32 as i64 };
            node.fields.push(field(format!("entry[{i}].segment_duration"), Value::UInt(dur), off, w, None));
            node.fields.push(field(
                format!("entry[{i}].media_time"),
                Value::Int(media_time),
                off + w,
                w,
                (media_time == -1).then(|| "edição vazia".to_string()),
            ));
            node.fields.push(field(format!("entry[{i}].media_rate"), Value::Float(rate as f64 / 65536.0), off + 2 * w, 4, None));
        }
    }

    fn sample_entry(&mut self, node: &mut Node, cur: &mut Cur, st: &mut St, depth: u32) {
        if !self.fields(node, cur, st, tables::SAMPLE_ENTRY) {
            return;
        }
        match self.handler.as_str() {
            "vide" => {
                if !self.fields(node, cur, st, tables::VISUAL_ENTRY) {
                    return;
                }
            }
            "soun" => {
                if !self.fields(node, cur, st, tables::AUDIO_ENTRY) {
                    return;
                }
                // Versões 1 e 2 do QuickTime acrescentam campos antes das caixas filhas.
                let extra: Option<Spec> = match node.field("version").map(|f| &f.value) {
                    Some(Value::UInt(1)) => Some(&[("qt_extension", F::Bytes(16))]),
                    Some(Value::UInt(2)) => Some(&[("qt_extension", F::Bytes(36))]),
                    _ => None,
                };
                if let Some(spec) = extra {
                    if !self.fields(node, cur, st, spec) {
                        return;
                    }
                }
            }
            _ => return, // outros tipos de trilha: conteúdo mantido opaco
        }
        node.children = self.walk(cur.pos, cur.end, "sample-entry", depth);
    }

    fn truncada(&mut self, node: &Node) {
        self.diag(Severity::Warning, "ISO-CAMPOS-TRUNCADOS", node.offset, format!("Caixa '{}' é menor que o esperado para seus campos.", node.name));
    }

    /// Referência entre itens (filho de `iref`; o tipo da caixa é o tipo da referência).
    fn referencia(&mut self, node: &mut Node, cur: &mut Cur) {
        let w = if self.iref_versao == 0 { 2 } else { 4 };
        let off = cur.pos;
        let (Some(de), Some(n)) = (cur.uint_be(w), cur.uint_be(2)) else { return self.truncada(node) };
        node.fields.push(field("from_item_ID", Value::UInt(de), off, w, None));
        node.fields.push(field("reference_count", Value::UInt(n), off + w, 2, None));
        let ini = cur.pos;
        let mut ids = Vec::new();
        for _ in 0..n {
            let Some(id) = cur.uint_be(w) else { break };
            if ids.len() < MAX_IDS_DETALHADOS {
                ids.push(id.to_string());
            }
        }
        node.fields.push(field("to_item_ID", Value::Text(ids.join(" ")), ini, cur.pos - ini, None));
        if (cur.pos - ini) < n * w {
            self.truncada(node);
        }
    }

    fn infe(&mut self, node: &mut Node, cur: &mut Cur, st: &mut St) {
        if !self.fields(node, cur, st, &[("", F::VerFlags)]) {
            return;
        }
        let spec: Spec = match st.version {
            0 | 1 => &[("item_ID", F::U16), ("item_protection_index", F::U16), ("item_name", F::CStr), ("content_type", F::CStr)],
            2 => &[("item_ID", F::U16), ("item_protection_index", F::U16), ("item_type", F::FourCC), ("item_name", F::CStr)],
            _ => &[("item_ID", F::U32), ("item_protection_index", F::U16), ("item_type", F::FourCC), ("item_name", F::CStr)],
        };
        if !self.fields(node, cur, st, spec) {
            return;
        }
        let texto = |n: &Node, c: &str| n.field(c).map(|f| f.value.to_string()).unwrap_or_default();
        let tipo = texto(node, "item_type");
        match tipo.as_str() {
            "mime" => self.fields(node, cur, st, &[("content_type", F::CStr)]),
            "uri " => self.fields(node, cur, st, &[("item_uri_type", F::CStr)]),
            _ => true,
        };
        if cur.left() > 0 && (tipo == "mime" || st.version < 2) {
            self.fields(node, cur, st, &[("content_encoding", F::CStr)]);
        }
        let id = match node.field("item_ID").map(|f| &f.value) {
            Some(Value::UInt(n)) => *n,
            _ => return,
        };
        if self.itens.len() < MAX_ITENS {
            let content_type = texto(node, "content_type");
            self.itens.push(Item { id, tipo, content_type });
        }
    }

    /// Localização dos itens. Extents no próprio arquivo (construction_method 0)
    /// que passam do fim dele geram diagnóstico.
    fn iloc(&mut self, node: &mut Node, cur: &mut Cur, st: &mut St) {
        if !self.fields(node, cur, st, &[("", F::VerFlags)]) {
            return;
        }
        let v = st.version;
        let off = cur.pos;
        let (Some(a), Some(b)) = (cur.uint_be(1), cur.uint_be(1)) else { return self.truncada(node) };
        let (os, ls, bs, is) = (a >> 4, a & 15, b >> 4, if v >= 1 { b & 15 } else { 0 });
        node.fields.push(field("offset_size", Value::UInt(os), off, 1, None));
        node.fields.push(field("length_size", Value::UInt(ls), off, 1, None));
        node.fields.push(field("base_offset_size", Value::UInt(bs), off + 1, 1, None));
        if v >= 1 {
            node.fields.push(field("index_size", Value::UInt(is), off + 1, 1, None));
        }
        if [os, ls, bs, is].iter().any(|s| !matches!(s, 0 | 4 | 8)) || v > 2 {
            self.diag(Severity::Warning, "ISO-ILOC-INVALIDO", node.offset, format!("Caixa 'iloc' versão {v} com tamanhos de campo inválidos ({os}, {ls}, {bs}, {is}); localização dos itens não analisada."));
            return;
        }
        let spec: Spec = if v < 2 { &[("item_count", F::U16)] } else { &[("item_count", F::U32)] };
        if !self.fields(node, cur, st, spec) {
            return;
        }
        let n = match node.field("item_count").map(|f| &f.value) {
            Some(Value::UInt(n)) => *n,
            _ => return,
        };
        let w = if v < 2 { 2 } else { 4 };
        let tamanho = self.data.len() as u64;
        let (mut lidos, mut fora, mut primeiro_fora) = (0usize, 0u64, None);
        self.iloc_limitado |= n > MAX_ITENS as u64;
        'itens: for i in 0..n.min(MAX_ITENS as u64) {
            let ini = cur.pos;
            let id = cur.uint_be(w);
            let metodo = if v >= 1 { cur.uint_be(2).map(|m| m & 0xF) } else { Some(0) };
            let p_ref = cur.pos;
            let (Some(id), Some(metodo), Some(dri)) = (id, metodo, cur.uint_be(2)) else {
                self.truncada(node);
                break;
            };
            let p_base = cur.pos;
            let (Some(base), Some(ne)) = (cur.uint_be(bs), cur.uint_be(2)) else {
                self.truncada(node);
                break;
            };
            let detalhar = (i as usize) < MAX_ITENS_DETALHADOS;
            if detalhar {
                let p = format!("item[{i}]");
                node.fields.push(field(format!("{p}.item_ID"), Value::UInt(id), ini, w, None));
                if v >= 1 {
                    let nota = match metodo {
                        0 => "no arquivo",
                        1 => "na caixa idat",
                        2 => "em outro item",
                        _ => "desconhecido",
                    };
                    node.fields.push(field(format!("{p}.construction_method"), Value::UInt(metodo), ini + w, 2, Some(nota.into())));
                }
                node.fields.push(field(format!("{p}.data_reference_index"), Value::UInt(dri), p_ref, 2, (dri != 0).then(|| "dados em outro arquivo".to_string())));
                node.fields.push(field(format!("{p}.base_offset"), Value::UInt(base), p_base, bs, None));
                node.fields.push(field(format!("{p}.extent_count"), Value::UInt(ne), p_base + bs, 2, None));
            }
            let mut extents = Vec::new();
            for j in 0..ne {
                if lidos >= MAX_EXTENTS {
                    self.iloc_limitado = true;
                    break 'itens;
                }
                lidos += 1;
                let pe = cur.pos;
                let (Some(ix), Some(eo), Some(el)) = (cur.uint_be(is), cur.uint_be(os), cur.uint_be(ls)) else {
                    self.truncada(node);
                    break 'itens;
                };
                if detalhar && j < MAX_EXTENTS_DETALHADOS {
                    let p = format!("item[{i}].extent[{j}]");
                    if is > 0 {
                        node.fields.push(field(format!("{p}.index"), Value::UInt(ix), pe, is, None));
                    }
                    node.fields.push(field(format!("{p}.offset"), Value::UInt(eo), pe + is, os, None));
                    node.fields.push(field(format!("{p}.length"), Value::UInt(el), pe + is + os, ls, None));
                }
                let abs = base.checked_add(eo);
                // Tamanho 0 significa "até o fim dos dados": nada a conferir.
                if metodo == 0 && dri == 0 && el > 0 && abs.and_then(|x| x.checked_add(el)).is_none_or(|f| f > tamanho) {
                    fora += 1;
                    primeiro_fora.get_or_insert(pe);
                }
                extents.push((abs.unwrap_or(u64::MAX), el));
            }
            if dri == 0 {
                self.locais.push(Local { id, metodo, extents });
            }
        }
        if let Some(off) = primeiro_fora {
            self.diag(
                Severity::Error,
                "ISO-ITEM-FORA-DO-ARQUIVO",
                off,
                format!("{fora} trecho(s) de itens localizados pelo iloc passam do fim do arquivo: os dados da imagem estão incompletos ou o índice não corresponde ao arquivo."),
            );
        }
    }

    /// Associação de itens a propriedades: índices em `ipco`, a partir de 1.
    fn ipma(&mut self, node: &mut Node, cur: &mut Cur, st: &mut St) {
        if !self.fields(node, cur, st, &[("", F::VerFlags), ("entry_count", F::U32)]) {
            return;
        }
        let largo = matches!(node.field("flags").map(|f| &f.value), Some(Value::UInt(x)) if x & 1 == 1);
        let n = match node.field("entry_count").map(|f| &f.value) {
            Some(Value::UInt(n)) => *n,
            _ => return,
        };
        let w = if st.version < 1 { 2 } else { 4 };
        for i in 0..n.min(MAX_ITENS_DETALHADOS as u64) {
            let off = cur.pos;
            let (Some(id), Some(k)) = (cur.uint_be(w), cur.uint_be(1)) else { return self.truncada(node) };
            let mut v = Vec::new();
            for _ in 0..k {
                let Some(a) = cur.uint_be(if largo { 2 } else { 1 }) else { return self.truncada(node) };
                let bits = if largo { 15 } else { 7 };
                let (essencial, idx) = (a >> bits, a & ((1 << bits) - 1));
                v.push(if essencial == 1 { format!("{idx}*") } else { idx.to_string() });
            }
            node.fields.push(field(format!("item[{i}]"), Value::Text(format!("item {id}: {}", v.join(" "))), off, cur.pos - off, Some("índices das propriedades em ipco; * = essencial".into())));
        }
    }

    /// Caixa `uuid`: C2PA (credenciais de conteúdo) e XMP são detalhados.
    fn uuid(&mut self, node: &mut Node, cur: &mut Cur) {
        let off = cur.pos;
        let Some(u) = cur.take(16) else { return self.truncada(node) };
        let c2pa = u == crate::c2pa::UUID_ISOBMFF;
        let nota = if c2pa {
            Some("C2PA (credenciais de conteúdo)")
        } else if u == UUID_XMP {
            Some("XMP")
        } else {
            None
        };
        node.fields.push(field("usertype", Value::Text(crate::c2pa::uuid_texto(u)), off, 16, nota.map(String::from)));
        if u == UUID_XMP {
            let ini = cur.pos;
            crate::jpeg::xmp(node, cur.rest(), ini);
            return;
        }
        if !c2pa {
            let mut st = St::default();
            decode(cur, &mut st, &[("content", F::RestAuto)], &mut node.fields);
            return;
        }
        let mut st = St::default();
        if !self.fields(node, cur, &mut st, &[("", F::VerFlags), ("purpose", F::CStr)]) {
            return;
        }
        // "manifest" (e demais, exceto "merkle"): offset de 8 bytes e os dados JUMBF.
        if node.field("purpose").is_some_and(|f| f.value.to_string() == "merkle") {
            decode(cur, &mut st, &[("merkle", F::RestAuto)], &mut node.fields);
            return;
        }
        let p = cur.pos;
        let Some(o) = cur.uint_be(8) else { return self.truncada(node) };
        node.fields.push(field("merkle_offset", Value::UInt(o), p, 8, None));
        let ini = cur.pos;
        let dados = cur.rest();
        if !dados.is_empty() {
            let no = crate::c2pa::ler(dados, &[(ini, dados.len() as u64)], &mut self.diags);
            node.children.push(no);
        }
    }

    /// Cria, dentro do `mdat` (ou do `idat`) que contém seus dados, um nó por
    /// trecho (extent) de cada item HEIF; os itens Exif e XMP de um só trecho
    /// são detalhados. Extent de tamanho 0 vai até o fim dos dados (ISO/IEC
    /// 14496-12, 8.11.3): do `mdat` que o contém, ou do `idat`.
    fn inserir_itens(&mut self, root: &mut [Node]) {
        if self.locais.is_empty() {
            return;
        }
        let tipos: std::collections::HashMap<u64, &Item> = self.itens.iter().rev().map(|i| (i.id, i)).collect();
        let tamanho = self.data.len() as u64;
        // (início dos dados, fim, índice na raiz) de cada mdat, em ordem de arquivo.
        let mut mdats: Vec<(u64, u64, usize)> = root.iter().enumerate().filter(|(_, n)| n.name == "mdat").map(|(k, n)| (n.offset.saturating_add(n.header_size), n.offset.saturating_add(n.size), k)).collect();
        mdats.sort_unstable();
        let mdat_de = |abs: u64| mdats.get(mdats.partition_point(|m| m.0 <= abs).checked_sub(1)?).filter(|m| abs < m.1).copied();
        let mut vistos = std::collections::HashSet::new();
        let mut novos: Vec<(Option<usize>, Node)> = Vec::new();
        let (mut excedentes, mut primeiro_excedente) = (0u64, None::<u64>);
        let mut diags = Vec::new();
        for l in &self.locais {
            // Item repetido no iloc: vale a primeira localização.
            if !vistos.insert(l.id) {
                continue;
            }
            let it = tipos.get(&l.id);
            let k = l.extents.len();
            for (j, &(off, el)) in l.extents.iter().enumerate() {
                let (abs, alvo) = match (l.metodo, self.idat) {
                    (0, _) => match mdat_de(off) {
                        Some(m) => (off, Some(m)),
                        None => continue,
                    },
                    (1, Some((i0, _))) => match i0.checked_add(off) {
                        Some(a) => (a, None),
                        None => continue,
                    },
                    _ => continue,
                };
                let limite = match alvo {
                    Some(m) => m.1,
                    None => self.idat.map_or(0, |i| i.1),
                };
                let n = if el == 0 { limite.saturating_sub(abs) } else { el };
                if n == 0 || abs.checked_add(n).is_none_or(|f| f > limite.min(tamanho)) {
                    continue;
                }
                if novos.len() >= MAX_NOS_ITENS {
                    excedentes += 1;
                    primeiro_excedente.get_or_insert(abs);
                    continue;
                }
                let tipo = it.map_or("", |i| i.tipo.as_str());
                let xmp = it.is_some_and(|i| i.tipo == "mime" && (i.content_type.contains("xmp") || i.content_type.contains("rdf+xml")));
                let nome = match tipo {
                    "Exif" => "Exif",
                    _ if xmp => "XMP",
                    _ => "item",
                };
                let mut no = Node { id: 0, name: nome.into(), path: String::new(), offset: abs, size: n, header_size: 0, fields: Vec::new(), children: Vec::new() };
                no.fields.push(field("item_ID", Value::UInt(l.id), abs, 0, None));
                if it.is_some() {
                    no.fields.push(field("item_type", Value::Text(tipo.into()), abs, 0, None));
                }
                if k > 1 {
                    no.fields.push(field("extent", Value::UInt(j as u64), abs, 0, Some(format!("trecho {} de {k}", j + 1))));
                }
                if el == 0 {
                    no.fields.push(field("extent_length", Value::UInt(0), abs, 0, Some("0: até o fim dos dados".into())));
                }
                let dados = &self.data[abs as usize..(abs + n) as usize];
                if k == 1 && nome == "Exif" && dados.len() >= 4 {
                    // Os 4 primeiros bytes dão a distância até o cabeçalho TIFF.
                    let desl = be32(&dados[..4]) as u64;
                    no.fields.push(field("exif_tiff_header_offset", Value::UInt(desl), abs, 4, None));
                    if let Some(t) = dados.get((4 + desl) as usize..) {
                        crate::jpeg::exif(&mut no, t, abs + 4 + desl, &mut diags);
                    }
                } else if k == 1 && xmp {
                    crate::jpeg::xmp(&mut no, dados, abs);
                }
                novos.push((alvo.map(|m| m.2), no));
            }
        }
        self.diags.extend(diags);
        if excedentes > 0 || self.iloc_limitado {
            let causa = if excedentes > 0 { format!("{excedentes} trecho(s) de itens além do limite de {MAX_NOS_ITENS} nós não foram detalhados") } else { "o índice de itens (iloc) tem itens ou trechos além do limite de leitura".into() };
            self.diag(Severity::Info, "ISO-ITENS-LIMITADOS", primeiro_excedente.unwrap_or(0), format!("Análise de itens limitada: {causa}; a análise de dados não referenciados do mdat não foi feita."));
        }
        for (mdat, no) in novos {
            let alvo = match mdat {
                Some(k) => Some(&mut root[k]),
                None => root.iter_mut().find(|n| n.name == "meta").and_then(|m| m.children.iter_mut().find(|c| c.name == "idat")),
            };
            if let Some(a) = alvo {
                a.children.push(no);
            }
        }
        for n in root.iter_mut().filter(|n| n.name == "mdat") {
            n.children.sort_by_key(|c| c.offset);
        }
    }
}

const UUID_XMP: [u8; 16] = [0xBE, 0x7A, 0xCF, 0xCB, 0x97, 0xA9, 0x42, 0xE8, 0x9C, 0x71, 0x99, 0x94, 0x91, 0xE3, 0xAF, 0xAC];

/// Descrição das marcas de imagem HEIF/AVIF no `ftyp`.
fn nome_da_marca(marca: &str) -> Option<&'static str> {
    Some(match marca {
        "heic" | "heix" | "heim" | "heis" => "HEIF com HEVC (imagem HEIC)",
        "hevc" | "hevx" => "HEIF com HEVC (sequência de imagens)",
        "mif1" => "HEIF (imagem)",
        "msf1" => "HEIF (sequência de imagens)",
        "avif" => "AVIF (imagem)",
        "avis" => "AVIF (sequência de imagens)",
        _ => return None,
    })
}

fn field(name: impl Into<String>, value: Value, offset: u64, size: u64, note: Option<String>) -> Field {
    Field { name: name.into(), value, offset, size, note }
}

fn decode(cur: &mut Cur, st: &mut St, spec: Spec, out: &mut Vec<Field>) -> bool {
    spec.iter().all(|(name, f)| decode_one(cur, st, name, *f, out).is_some())
}

fn decode_one(cur: &mut Cur, st: &mut St, name: &str, f: F, out: &mut Vec<Field>) -> Option<()> {
    let off = cur.pos;
    let mut note = None;
    let value = match f {
        F::VerFlags => {
            let v = cur.uint_be(1)?;
            let flags = cur.uint_be(3)?;
            st.version = v as u8;
            out.push(field("version", Value::UInt(v), off, 1, None));
            out.push(field("flags", Value::UInt(flags), off + 1, 3, Some(format!("0x{flags:06X}"))));
            return Some(());
        }
        F::U8 => Value::UInt(cur.uint_be(1)?),
        F::U16 => Value::UInt(cur.uint_be(2)?),
        F::U32 => Value::UInt(cur.uint_be(4)?),
        F::I16 => Value::Int(cur.uint_be(2)? as u16 as i16 as i64),
        F::I32 => Value::Int(cur.uint_be(4)? as u32 as i32 as i64),
        F::CStr => {
            let b = &cur.data[cur.pos as usize..cur.end as usize];
            let n = b.iter().position(|c| *c == 0).map_or(b.len(), |i| i + 1);
            let b = cur.take(n as u64)?;
            Value::Text(String::from_utf8_lossy(b.strip_suffix(&[0]).unwrap_or(b)).chars().take(4096).collect())
        }
        F::VU => Value::UInt(cur.uint_be(if st.version == 1 { 8 } else { 4 })?),
        F::VTime => {
            let v = cur.uint_be(if st.version == 1 { 8 } else { 4 })?;
            note = Some(mac_time(v));
            Value::UInt(v)
        }
        F::Fx1616 => Value::Float(cur.uint_be(4)? as f64 / 65536.0),
        F::Fx88 => Value::Float(cur.uint_be(2)? as f64 / 256.0),
        F::FourCC => Value::Text(fourcc_str(cur.take(4)?)),
        F::FourCCRest => {
            let mut v = Vec::new();
            while let Some(b) = cur.take(4) {
                v.push(fourcc_str(b));
            }
            Value::Text(v.join(" "))
        }
        F::Lang => {
            let v = cur.uint_be(2)?;
            if (0x400..0x7FFF).contains(&v) {
                let c = |s: u64| (((v >> s) & 0x1F) as u8 + 0x60) as char;
                Value::Text([c(10), c(5), c(0)].iter().collect())
            } else {
                note = Some(if v == 0x7FFF { "não especificado" } else { "código de idioma QuickTime" }.to_string());
                Value::UInt(v)
            }
        }
        F::Bytes(n) => {
            let b = cur.take(n)?;
            Value::Bytes(b[..b.len().min(BYTES_PREVIEW)].to_vec())
        }
        F::Skip(n) => {
            cur.take(n)?;
            return Some(());
        }
        F::PStr(n) => {
            let b = cur.take(n)?;
            let len = (*b.first()? as usize).min(b.len() - 1);
            Value::Text(String::from_utf8_lossy(&b[1..1 + len]).into_owned())
        }
        F::NameRest => {
            let b = cur.rest();
            let pascal = b.len() > 1 && b[0] as usize == b.len() - 1;
            let b = if pascal { &b[1..] } else { b };
            let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
            Value::Text(String::from_utf8_lossy(&b[..end]).into_owned())
        }
        F::RestAuto => {
            let b = cur.rest();
            if b.is_empty() {
                return Some(());
            }
            match as_text(b) {
                Some(t) => Value::Text(t),
                None => Value::Bytes(b[..b.len().min(BYTES_PREVIEW)].to_vec()),
            }
        }
    };
    out.push(field(name, value, off, cur.pos - off, note));
    Some(())
}

/// Um tipo de caixa plausível: ASCII imprimível, ou '©' na primeira posição.
fn is_type(b: &[u8]) -> bool {
    b.iter().enumerate().all(|(i, c)| (0x20..=0x7E).contains(c) || (i == 0 && *c == 0xA9))
}

/// FourCC como texto: Latin-1 para '©', `\xNN` para bytes não imprimíveis,
/// vazio se os quatro bytes forem zero.
pub fn fourcc_str(b: &[u8]) -> String {
    if b.iter().all(|c| *c == 0) {
        return String::new();
    }
    let mut s = String::new();
    for c in b {
        match *c {
            0x20..=0x7E => s.push(*c as char),
            0xA9 => s.push('©'),
            other => s.push_str(&format!("\\x{other:02X}")),
        }
    }
    s
}

/// Segundos desde 1904-01-01 UTC para data ISO 8601.
pub fn mac_time(secs: u64) -> String {
    if secs == 0 {
        return "não definido (0)".into();
    }
    if secs > u32::MAX as u64 * 16 {
        return "fora do intervalo plausível".into();
    }
    let unix = secs as i64 - MAC_EPOCH_TO_UNIX;
    let (days, rem) = (unix.div_euclid(86_400), unix.rem_euclid(86_400));
    // Algoritmo civil_from_days (Howard Hinnant).
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests;
