//! Credenciais de conteúdo C2PA, guardadas em caixas JUMBF (ISO/IEC 19566-5).
//!
//! O leitor só descreve a estrutura: não decodifica CBOR nem valida
//! assinaturas (isso fica com `c2pa_validacao`). Os rótulos legíveis (manifestos, gerador declarado, asserções,
//! ações) vêm dos rótulos das caixas `jumd` e de busca de texto dentro das
//! caixas `cbor` e `json`.
//!
//! O conteúdo JUMBF pode chegar remontado de vários trechos do arquivo (no
//! JPEG, vários segmentos APP11). Offsets de nós e campos são traduzidos para
//! a posição real no arquivo; os tamanhos são os do conteúdo remontado, de modo
//! que um nó que atravessa a divisa entre dois trechos começa no lugar certo,
//! mas seu fim aparente inclui o cabeçalho repetido do trecho seguinte.

use crate::isobmff::fourcc_str;
use crate::model::{Diagnostic, Field, Node, Severity, Value, BYTES_PREVIEW};
use crate::reader::as_text;

/// Tipo (usertype) da caixa `uuid` que guarda o C2PA em arquivos ISO-BMFF.
pub const UUID_ISOBMFF: [u8; 16] = [0xD8, 0xFE, 0xC3, 0xD6, 0x1B, 0x0E, 0x48, 0x3C, 0x92, 0x97, 0x58, 0x28, 0x87, 0x7E, 0xC4, 0x81];

const MAX_PROFUNDIDADE: u32 = 16;
const MAX_CAIXAS: usize = 4096;
const MAX_ROTULOS: usize = 64;

fn field(name: impl Into<String>, value: Value, offset: u64, size: u64, note: Option<String>) -> Field {
    Field { name: name.into(), value, offset, size, note }
}

fn be(b: &[u8]) -> u64 {
    b.iter().fold(0u64, |a, x| (a << 8) | *x as u64)
}

/// UUID no formato 8-4-4-4-12.
pub fn uuid_texto(b: &[u8]) -> String {
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    if h.len() != 32 {
        return h;
    }
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// Texto até o NUL (ou o fim), e a posição logo após o NUL.
fn cstr(b: &[u8], i: usize) -> (String, usize) {
    let r = b.get(i..).unwrap_or(&[]);
    let n = r.iter().position(|c| *c == 0).unwrap_or(r.len());
    (String::from_utf8_lossy(&r[..n]).chars().take(1024).collect(), i + n + 1)
}

/// String de texto CBOR (tipo maior 3) em `b[i..]`: (texto, início, tamanho).
fn texto_cbor(b: &[u8], i: usize) -> Option<(String, usize, usize)> {
    let h = *b.get(i)?;
    if h >> 5 != 3 {
        return None;
    }
    let (n, ini) = match h & 31 {
        n @ 0..=23 => (n as usize, i + 1),
        24 => (*b.get(i + 1)? as usize, i + 2),
        25 => (be(b.get(i + 1..i + 3)?) as usize, i + 3),
        _ => return None,
    };
    // Só o começo é validado e lido: o custo por ocorrência fica limitado.
    let s = b.get(ini..ini + n)?;
    let s = &s[..n.min(4096)];
    let t = match std::str::from_utf8(s) {
        Ok(t) => t,
        Err(e) if e.error_len().is_none() && n > s.len() => std::str::from_utf8(&s[..e.valid_up_to()]).ok()?,
        Err(_) => return None,
    };
    Some((t.chars().take(1024).collect(), ini, n))
}

/// Valor de texto JSON após a chave `"chave"` em `b[i..]` (i aponta o fim da chave).
fn texto_json(b: &[u8], mut i: usize) -> Option<(String, usize, usize)> {
    let max = i + 64;
    while i < max && matches!(b.get(i), Some(b' ' | b'\t' | b'\r' | b'\n' | b':')) {
        i += 1;
    }
    if b.get(i) != Some(&b'"') {
        return None;
    }
    let ini = i + 1;
    let n = b.get(ini..)?.iter().take(1024).position(|c| *c == b'"')?;
    Some((String::from_utf8_lossy(&b[ini..ini + n]).into_owned(), ini, n))
}

fn achar(b: &[u8], agulha: &[u8], de: usize) -> Option<usize> {
    b.get(de..)?.windows(agulha.len()).position(|w| w == agulha).map(|p| p + de)
}

/// Bytes JUMBF lidos do arquivo, talvez remontados de vários trechos.
struct Leitor<'a> {
    dados: &'a [u8],
    /// (offset no arquivo, tamanho) de cada trecho, na ordem de remontagem.
    partes: &'a [(u64, u64)],
    diags: &'a mut Vec<Diagnostic>,
    caixas: usize,
    c2pa: bool,
    /// (texto, offset no arquivo, tamanho) dos achados.
    manifestos: Vec<(String, u64, u64)>,
    geradores: Vec<(String, u64, u64)>,
    assercoes: Vec<String>,
    acoes: Vec<String>,
}

impl Leitor<'_> {
    /// Posição no arquivo de uma posição do conteúdo remontado.
    fn abs(&self, pos: usize) -> u64 {
        let mut ini = 0u64;
        for (o, n) in self.partes {
            if (pos as u64) < ini + n {
                return o + (pos as u64 - ini);
            }
            ini += n;
        }
        self.partes.last().map_or(0, |(o, n)| o + n)
    }

    fn f(&self, nome: &str, v: Value, pos: usize, n: usize, nota: Option<String>) -> Field {
        field(nome, v, self.abs(pos), n as u64, nota)
    }

    fn invalido(&mut self, pos: usize, m: String) {
        let offset = self.abs(pos);
        self.diags.push(Diagnostic { severity: Severity::Warning, code: "JUMBF-INVALIDO".into(), message: m, offset });
    }

    /// Caixas JUMBF em `[ini, fim)`. `pilha`: (tipo do jumd, rótulo) de cada superbox envolvente.
    fn caixas(&mut self, ini: usize, fim: usize, prof: u32, pilha: &mut Vec<([u8; 4], String)>) -> Vec<Node> {
        let mut out = Vec::new();
        if prof > MAX_PROFUNDIDADE {
            self.invalido(ini, "Aninhamento de caixas JUMBF além do limite; conteúdo não analisado.".into());
            return out;
        }
        let mut pos = ini;
        while pos < fim {
            let resto = &self.dados[pos..fim];
            if resto.len() < 8 {
                if resto.iter().any(|b| *b != 0) {
                    self.invalido(pos, format!("{} bytes no fim do conteúdo JUMBF não formam uma caixa.", resto.len()));
                }
                break;
            }
            self.caixas += 1;
            if self.caixas > MAX_CAIXAS {
                break;
            }
            let tipo: [u8; 4] = resto[4..8].try_into().unwrap();
            let (tam, cab) = match be(&resto[..4]) {
                0 => (resto.len() as u64, 8),
                1 if resto.len() >= 16 => (be(&resto[8..16]), 16),
                1 => (0, 16),
                n => (n, 8),
            };
            if tam < cab as u64 {
                self.invalido(pos, format!("Caixa JUMBF '{}' declara tamanho {tam}, menor que o cabeçalho; análise interrompida.", fourcc_str(&tipo)));
                break;
            }
            let tam = if tam > resto.len() as u64 {
                self.invalido(pos, format!("Caixa JUMBF '{}' declara {tam} bytes, mas só há {} disponíveis.", fourcc_str(&tipo), resto.len()));
                resto.len()
            } else {
                tam as usize
            };
            let mut node = Node { id: 0, name: fourcc_str(&tipo), path: String::new(), offset: self.abs(pos), size: tam as u64, header_size: cab as u64, fields: Vec::new(), children: Vec::new() };
            self.corpo(&mut node, &tipo, pos + cab, pos + tam, prof, pilha);
            out.push(node);
            pos += tam;
        }
        out
    }

    fn corpo(&mut self, node: &mut Node, tipo: &[u8; 4], ini: usize, fim: usize, prof: u32, pilha: &mut Vec<([u8; 4], String)>) {
        let dados = self.dados;
        let b = &dados[..fim];
        let c = &b[ini..];
        match tipo {
            b"jumb" => {
                // O rótulo vem do jumd, a primeira caixa do superbox.
                let (t, rotulo) = match c.get(4..8) {
                    Some(b"jumd") if c.len() >= 25 => {
                        let toggles = c[24];
                        let rotulo = if toggles & 0x02 != 0 { cstr(c, 25).0 } else { String::new() };
                        (c[8..12].try_into().unwrap(), rotulo)
                    }
                    _ => ([0; 4], String::new()),
                };
                if pilha.is_empty() && &t == b"c2pa" {
                    self.c2pa = true;
                }
                if &t == b"c2ma" || &t == b"c2um" {
                    self.manifestos.push((rotulo.clone(), node.offset, node.size));
                }
                if pilha.last().is_some_and(|(p, _)| p == b"c2as") && self.assercoes.len() < MAX_ROTULOS && !rotulo.is_empty() {
                    self.assercoes.push(rotulo.clone());
                }
                pilha.push((t, rotulo));
                node.children = self.caixas(ini, fim, prof + 1, pilha);
                pilha.pop();
            }
            b"jumd" => {
                let Some(u) = c.get(..16) else { return };
                let nota = u[..4].iter().all(|x| x.is_ascii_alphanumeric()).then(|| format!("tipo '{}'", fourcc_str(&u[..4])));
                node.fields.push(self.f("type", Value::Text(uuid_texto(u)), ini, 16, nota));
                let Some(&toggles) = c.get(16) else { return };
                node.fields.push(self.f("toggles", Value::UInt(toggles as u64), ini + 16, 1, Some(format!("0x{toggles:02X}"))));
                let mut i = 17;
                if toggles & 0x02 != 0 {
                    let (t, prox) = cstr(c, i);
                    node.fields.push(self.f("label", Value::Text(t), ini + i, prox.min(c.len()) - i, None));
                    i = prox;
                }
                if toggles & 0x04 != 0 {
                    if let Some(v) = c.get(i..i + 4) {
                        node.fields.push(self.f("id", Value::UInt(be(v)), ini + i, 4, None));
                    }
                    i += 4;
                }
                if toggles & 0x08 != 0 {
                    if let Some(v) = c.get(i..i + 32) {
                        node.fields.push(self.f("signature", Value::Bytes(v.to_vec()), ini + i, 32, None));
                    }
                }
            }
            b"bfdb" => {
                let Some(&toggles) = c.first() else { return };
                node.fields.push(self.f("toggles", Value::UInt(toggles as u64), ini, 1, None));
                let (t, prox) = cstr(c, 1);
                node.fields.push(self.f("media_type", Value::Text(t), ini + 1, prox.min(c.len()) - 1, None));
                if toggles & 0x01 != 0 && prox < c.len() {
                    let (n, fim_n) = cstr(c, prox);
                    node.fields.push(self.f("file_name", Value::Text(n), ini + prox, fim_n.min(c.len()) - prox, None));
                }
            }
            b"uuid" => {
                if let Some(u) = c.get(..16) {
                    node.fields.push(self.f("uuid", Value::Text(uuid_texto(u)), ini, 16, None));
                    node.fields.push(self.f("data", Value::Bytes(c[16..c.len().min(16 + BYTES_PREVIEW)].to_vec()), ini + 16, c.len() - 16, None));
                }
            }
            b"json" => {
                let v = as_text(c).map(Value::Text).unwrap_or_else(|| Value::Bytes(c[..c.len().min(BYTES_PREVIEW)].to_vec()));
                node.fields.push(self.f("content", v, ini, c.len(), None));
                self.textos(b, ini, pilha, true);
            }
            _ => {
                if !c.is_empty() {
                    node.fields.push(self.f("content", Value::Bytes(c[..c.len().min(BYTES_PREVIEW)].to_vec()), ini, c.len(), None));
                }
                if tipo == b"cbor" {
                    self.textos(b, ini, pilha, false);
                }
            }
        }
    }

    /// Busca, no conteúdo `b[ini..]` de uma caixa cbor ou json, o gerador
    /// declarado e, nas asserções de ações, os nomes das ações.
    fn textos(&mut self, b: &[u8], ini: usize, pilha: &[([u8; 4], String)], json: bool) {
        let mut i = ini;
        while let Some(p) = achar(b, b"claim_generator", i) {
            i = p + 15;
            let achado = if b[i..].starts_with(b"_info") {
                // Versão 2 da declaração: lista de mapas com "name" (e "version").
                // Só nos 64 bytes seguintes: buscar até o fim da caixa a cada ocorrência seria quadrático.
                achar(&b[..(i + 64 + 3).min(b.len())], b"name", i).and_then(|q| if json { texto_json(b, q + 5) } else { texto_cbor(b, q + 4) })
            } else if json {
                texto_json(b, i + 1)
            } else {
                texto_cbor(b, i)
            };
            if let Some((t, pos, n)) = achado {
                if !t.is_empty() && self.geradores.len() < MAX_ROTULOS && !self.geradores.iter().any(|g| g.0 == t) {
                    let off = self.abs(pos);
                    self.geradores.push((t, off, n as u64));
                }
            }
        }
        if !pilha.last().is_some_and(|(_, r)| r.starts_with("c2pa.actions")) {
            return;
        }
        // Valores da chave "action" de cada ação (c2pa.created, c2pa.edited…).
        let mut i = ini;
        while let Some(p) = achar(b, b"action", i) {
            i = p + 6;
            let achado = if json {
                (p > 0 && b[p - 1] == b'"' && b.get(p + 6) == Some(&b'"')).then(|| texto_json(b, p + 7)).flatten()
            } else {
                (p > 0 && b[p - 1] == 0x66).then(|| texto_cbor(b, p + 6)).flatten()
            };
            if let Some((nome, _, _)) = achado {
                if !nome.is_empty() && self.acoes.len() < MAX_ROTULOS && !self.acoes.contains(&nome) {
                    self.acoes.push(nome);
                }
            }
        }
    }
}

/// Lê o conteúdo JUMBF `dados`, formado pelos trechos do arquivo listados em
/// `partes` como (offset, tamanho). Devolve um nó "C2PA" (quando o superbox
/// de nível mais alto é o armazém de manifestos C2PA) ou "JUMBF", com as
/// caixas como filhos e, no C2PA, campos com os rótulos legíveis encontrados.
pub fn ler(dados: &[u8], partes: &[(u64, u64)], diags: &mut Vec<Diagnostic>) -> Node {
    let mut l = Leitor { dados, partes, diags, caixas: 0, c2pa: false, manifestos: Vec::new(), geradores: Vec::new(), assercoes: Vec::new(), acoes: Vec::new() };
    let filhos = l.caixas(0, dados.len(), 0, &mut Vec::new());
    let offset = l.abs(0);
    let size = dados.len() as u64;
    let mut node = Node { id: 0, name: if l.c2pa { "C2PA" } else { "JUMBF" }.into(), path: String::new(), offset, size, header_size: 0, fields: Vec::new(), children: filhos };
    if l.c2pa {
        let ativo = l.manifestos.last().map(|m| m.0.clone()).unwrap_or_default();
        let gerador = if l.geradores.is_empty() { "não identificado".to_string() } else { l.geradores.iter().map(|g| g.0.as_str()).collect::<Vec<_>>().join(" | ") };
        let mut resumo = format!("Manifesto C2PA presente ({} manifesto(s){}); gerador declarado: {gerador}", l.manifestos.len(), if ativo.is_empty() { String::new() } else { format!(", ativo: {ativo}") });
        if !l.acoes.is_empty() {
            resumo.push_str(&format!("; ações: {}", l.acoes.join(", ")));
        }
        let nota = if cfg!(feature = "c2pa-validacao") { "assinatura avaliada no nó Validação C2PA" } else { "assinaturas não validadas" };
        node.fields.push(field("credenciais", Value::Text(resumo), offset, size, Some(nota.into())));
        for (m, o, n) in &l.manifestos {
            node.fields.push(field("manifesto", Value::Text(m.clone()), *o, *n, None));
        }
        for (g, o, n) in &l.geradores {
            node.fields.push(field("claim_generator", Value::Text(g.clone()), *o, *n, None));
        }
        if !l.assercoes.is_empty() {
            node.fields.push(field("assertions", Value::Text(l.assercoes.join(", ")), offset, size, None));
        }
        if !l.acoes.is_empty() {
            node.fields.push(field("actions", Value::Text(l.acoes.join(", ")), offset, size, None));
        }
    }
    node
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn caixa(t: &[u8; 4], c: &[u8]) -> Vec<u8> {
        [&((c.len() + 8) as u32).to_be_bytes()[..], t, c].concat()
    }

    /// Superbox com jumd de tipo `t` (4 primeiros bytes do UUID) e rótulo.
    pub fn superbox(t: &[u8; 4], rotulo: &str, conteudo: &[u8]) -> Vec<u8> {
        let jumd = caixa(b"jumd", &[&t[..], &[0x00, 0x11, 0x00, 0x10, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71], &[0x03], rotulo.as_bytes(), &[0]].concat());
        caixa(b"jumb", &[jumd, conteudo.to_vec()].concat())
    }

    /// Armazém C2PA com um manifesto, a declaração (claim) e a asserção de ações.
    pub fn armazem() -> Vec<u8> {
        let claim = caixa(b"cbor", &[&[0xA2, 0x6F][..], b"claim_generator", &[0x74], b"Adobe Photoshop 26.0", &[0x63], b"alg", &[0x66], b"sha256"].concat());
        let acoes = caixa(b"cbor", &[&[0xA1, 0x67][..], b"actions", &[0x82, 0xA1, 0x66], b"action", &[0x6C], b"c2pa.created", &[0xA1, 0x66], b"action", &[0x6B], b"c2pa.edited"].concat());
        let assercoes = superbox(b"c2as", "c2pa.assertions", &superbox(b"cbor", "c2pa.actions", &acoes));
        let manifesto = superbox(b"c2ma", "urn:uuid:1234", &[assercoes, superbox(b"c2cl", "c2pa.claim", &claim)].concat());
        superbox(b"c2pa", "c2pa", &manifesto)
    }

    #[test]
    fn armazem_c2pa() {
        let a = armazem();
        let mut d = Vec::new();
        let n = ler(&a, &[(100, a.len() as u64)], &mut d);
        assert_eq!(d, vec![]);
        assert_eq!(n.name, "C2PA");
        assert_eq!(n.offset, 100);
        let txt = |c: &str| n.field(c).unwrap().value.to_string();
        assert_eq!(txt("manifesto"), "urn:uuid:1234");
        assert_eq!(txt("claim_generator"), "Adobe Photoshop 26.0");
        assert_eq!(txt("assertions"), "c2pa.actions");
        assert_eq!(txt("actions"), "c2pa.created, c2pa.edited");
        assert!(txt("credenciais").contains("gerador declarado: Adobe Photoshop 26.0"));
        let g = n.field("claim_generator").unwrap();
        let i = a.windows(20).position(|w| w == b"Adobe Photoshop 26.0").unwrap() as u64;
        assert_eq!((g.offset, g.size), (100 + i, 20));
        assert_eq!(n.children[0].name, "jumb");
        assert_eq!(n.children[0].children[0].field("label").unwrap().value.to_string(), "c2pa");
    }

    #[test]
    fn busca_de_texto_linear_em_caixa_hostil() {
        // Muitas chaves claim_generator_info sem "name" por perto: a busca de
        // "name" ia até o fim da caixa em cada uma (custo quadrático).
        let cbor = caixa(b"cbor", &b"claim_generator_info".repeat(50_000));
        let inicio = std::time::Instant::now();
        ler(&cbor, &[(0, cbor.len() as u64)], &mut Vec::new());
        assert!(inicio.elapsed() < std::time::Duration::from_secs(5), "{:?}", inicio.elapsed());
        // Chave com "name" logo adiante continua reconhecida.
        let c = caixa(b"cbor", &[&b"claim_generator_info"[..], &[0x81, 0xA1, 0x64], b"name", &[0x63], b"Gen"].concat());
        let mut l = Leitor { dados: &c, partes: &[(0, 100)], diags: &mut Vec::new(), caixas: 0, c2pa: false, manifestos: Vec::new(), geradores: Vec::new(), assercoes: Vec::new(), acoes: Vec::new() };
        l.textos(&c, 8, &[], false);
        assert_eq!(l.geradores.iter().map(|g| g.0.as_str()).collect::<Vec<_>>(), ["Gen"]);
    }

    #[test]
    fn offsets_em_trechos_e_corrupcao() {
        let a = armazem();
        // Dois trechos: 50 bytes em 1000 e o resto em 2000.
        let mut d = Vec::new();
        let n = ler(&a, &[(1000, 50), (2000, a.len() as u64 - 50)], &mut d);
        let g = n.field("claim_generator").unwrap();
        let i = a.windows(20).position(|w| w == b"Adobe Photoshop 26.0").unwrap() as u64;
        assert_eq!(g.offset, 2000 + i - 50);
        for k in 0..=a.len() {
            let _ = ler(&a[..k], &[(0, k as u64)], &mut d);
        }
        for k in 0..a.len() {
            let mut b = a.clone();
            b[k] ^= 0xFF;
            let _ = ler(&b, &[(0, b.len() as u64)], &mut d);
        }
    }
}
