//! Comando `regressao`: grava e confere um instantâneo da análise de uma pasta
//! de amostras, para detectar mudanças de comportamento dos leitores e das
//! regras entre versões do programa.
//!
//! O instantâneo não usa a MediaInfo (depende da DLL): as regras que precisam
//! dela ficam como "não avaliada", de forma estável.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use vfsa_batch::util::sha256_hex;
use vfsa_batch::{listar_arquivos, rotulo_estado, VERSAO};
use vfsa_core::{Evidence, ParsedFile};
use vfsa_rules::{avaliar, Documento, Estado, Resultado};

const FORMATO_BASE: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Base {
    pub formato_da_base: u32,
    pub versao_do_programa: String,
    /// Chave: caminho relativo à pasta de amostras, com `/`.
    pub arquivos: BTreeMap<String, Registro>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Registro {
    pub formato: String,
    pub sha256: String,
    pub nos: usize,
    /// SHA-256 da serialização canônica da árvore (caminhos, offsets, tamanhos, campos e valores).
    pub arvore: String,
    /// `CODIGO@offset`, na ordem emitida pelo leitor.
    pub diagnosticos: Vec<String>,
    /// `perfil/grupo/regra` → estado.
    pub regras: BTreeMap<String, String>,
}

/// Resumo estável da árvore: não depende de ordem de hash nem de versão da MediaInfo.
fn resumo_da_arvore(f: &ParsedFile) -> (usize, String) {
    let mut s = String::new();
    let mut nos = 0;
    for r in &f.root {
        r.walk(&mut |n, _| {
            nos += 1;
            s.push_str(&format!("N|{}|{}|{}|{}\n", n.path, n.offset, n.size, n.header_size));
            for c in &n.fields {
                s.push_str(&format!("F|{}|{}|{}|{}\n", c.name, c.value, c.offset, c.size));
            }
        });
    }
    (nos, sha256_hex(s.as_bytes()))
}

fn achatar(prefixo: &str, r: &Resultado, out: &mut BTreeMap<String, String>) {
    let caminho = if prefixo.is_empty() { r.nome.clone() } else { format!("{prefixo}/{}", r.nome) };
    if r.filhos.is_empty() {
        let mut chave = caminho.clone();
        let mut n = 1;
        while out.contains_key(&chave) {
            n += 1;
            chave = format!("{caminho}#{n}");
        }
        out.insert(chave, rotulo_estado(r.estado).to_string());
    } else {
        for f in &r.filhos {
            achatar(&caminho, f, out);
        }
    }
}

pub fn registrar(dados: &[u8]) -> Registro {
    let estrutura = vfsa_core::parse(dados);
    let (nos, arvore) = resumo_da_arvore(&estrutura);
    let doc = Documento { arquivo: &estrutura, fatos: None };
    let mut regras = BTreeMap::new();
    for p in vfsa_rules::embutidos() {
        let r = avaliar(&p, &doc);
        // Perfil de outro formato: não se aplica ao arquivo, não entra.
        if r.estado == Estado::NaoAplicavel && r.filhos.is_empty() {
            continue;
        }
        achatar("", &r, &mut regras);
    }
    Registro {
        formato: estrutura.format.clone(),
        sha256: sha256_hex(dados),
        nos,
        arvore,
        diagnosticos: estrutura.diagnostics.iter().map(|d| format!("{}@{}", d.code, d.offset)).collect(),
        regras,
    }
}

/// Diferenças entre a base gravada e a análise atual, uma linha cada, em ordem estável.
pub fn comparar(base: &Base, atual: &Base) -> Vec<String> {
    let mut l = Vec::new();
    for (nome, a) in &atual.arquivos {
        let Some(b) = base.arquivos.get(nome) else {
            l.push(format!("{nome}: arquivo novo (ausente da base)"));
            continue;
        };
        if a == b {
            continue;
        }
        let mut n = Vec::new();
        if a.sha256 != b.sha256 {
            n.push("o conteúdo do arquivo mudou (SHA-256 diferente)".to_string());
        }
        if a.formato != b.formato {
            n.push(format!("formato mudou: {} → {}", b.formato, a.formato));
        }
        let conjunto = |v: &[String]| v.iter().cloned().collect::<BTreeSet<_>>();
        let (da, db) = (conjunto(&a.diagnosticos), conjunto(&b.diagnosticos));
        for d in da.difference(&db) {
            n.push(format!("diagnóstico surgiu: {d}"));
        }
        for d in db.difference(&da) {
            n.push(format!("diagnóstico sumiu: {d}"));
        }
        if da == db && a.diagnosticos != b.diagnosticos {
            n.push("diagnósticos mudaram de ordem".to_string());
        }
        let mut chaves: BTreeSet<&String> = a.regras.keys().collect();
        chaves.extend(b.regras.keys());
        let mut regras_mudaram = false;
        for c in chaves {
            match (b.regras.get(c), a.regras.get(c)) {
                (Some(x), Some(y)) if x != y => n.push(format!("regra {c}: {x} → {y}")),
                (None, Some(y)) => n.push(format!("regra nova {c}: {y}")),
                (Some(x), None) => n.push(format!("regra ausente {c} (antes: {x})")),
                _ => continue,
            }
            regras_mudaram = true;
        }
        if a.arvore != b.arvore && da == db && !regras_mudaram {
            n.push(format!("a árvore mudou ({} → {} nós) sem mudar diagnósticos nem regras", b.nos, a.nos));
        } else if a.arvore != b.arvore && a.nos != b.nos {
            n.push(format!("nós: {} → {}", b.nos, a.nos));
        }
        for x in n {
            l.push(format!("{nome}: {x}"));
        }
    }
    for nome in base.arquivos.keys().filter(|n| !atual.arquivos.contains_key(*n)) {
        l.push(format!("{nome}: arquivo ausente da pasta (presente na base)"));
    }
    l
}

fn relativo(raiz: &Path, p: &Path) -> String {
    let r = p.strip_prefix(raiz).unwrap_or(p);
    r.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/")
}

fn analisar_pasta(pasta: &Path, recursivo: bool) -> Result<Base, String> {
    let arquivos = listar_arquivos(&[pasta.to_path_buf()], recursivo).map_err(|e| e.0)?;
    if arquivos.is_empty() {
        return Err(format!("regressao: nenhum arquivo em '{}'.", pasta.display()));
    }
    let mut base = Base { formato_da_base: FORMATO_BASE, versao_do_programa: VERSAO.to_string(), arquivos: BTreeMap::new() };
    for a in arquivos {
        let ev = Evidence::open(&a).map_err(|e| format!("Não foi possível abrir '{}': {e}", a.display()))?;
        base.arquivos.insert(relativo(pasta, &a), registrar(ev.bytes()));
    }
    Ok(base)
}

/// Caminho absoluto do arquivo-base, resolvendo a pasta pai (o arquivo pode não existir ainda).
fn caminho_da_base(base: &str) -> Result<PathBuf, String> {
    let p = Path::new(base);
    let nome = p.file_name().ok_or_else(|| format!("--base: '{base}' não é um arquivo."))?;
    let pai = match p.parent() {
        Some(x) if !x.as_os_str().is_empty() => x,
        _ => Path::new("."),
    };
    let pai = pai.canonicalize().map_err(|e| format!("--base: pasta de '{base}' inacessível: {e}"))?;
    Ok(pai.join(nome))
}

pub fn executar(args: &[String]) -> ExitCode {
    match executar_(args) {
        Ok(c) => ExitCode::from(c),
        Err(e) if e.starts_with("USO:") => crate::uso(&e[4..]),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

fn executar_(args: &[String]) -> Result<u8, String> {
    let (mut pasta, mut base, mut gravar, mut recursivo) = (None, None, false, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--gravar" => gravar = true,
            "--recursivo" => recursivo = true,
            "--base" => base = Some(it.next().ok_or("USO:--base exige um arquivo.")?.clone()),
            o if o.starts_with("--") => return Err(format!("USO:Opção desconhecida: {o}")),
            p if pasta.is_none() => pasta = Some(p.to_string()),
            _ => return Err("USO:regressao: informe uma única pasta de amostras.".into()),
        }
    }
    let pasta = pasta.ok_or("USO:regressao: informe a pasta de amostras.")?;
    let base = base.ok_or("USO:regressao: informe o arquivo da base com --base.")?;
    let pasta = Path::new(&pasta).canonicalize().map_err(|e| format!("Pasta '{pasta}' inacessível: {e}"))?;
    if !pasta.is_dir() {
        return Err(format!("'{}' não é uma pasta.", pasta.display()));
    }
    let caminho_base = caminho_da_base(&base)?;
    if caminho_base.starts_with(&pasta) {
        return Err("A base não pode ficar dentro da pasta de amostras; escolha outro local para --base.".into());
    }
    let atual = analisar_pasta(&pasta, recursivo)?;

    if gravar {
        let json = serde_json::to_string_pretty(&atual).map_err(|e| e.to_string())?;
        std::fs::write(&caminho_base, json + "\n").map_err(|e| format!("Não foi possível gravar '{base}': {e}"))?;
        println!("Base gravada em {base}: {} arquivo(s), versão {VERSAO}.", atual.arquivos.len());
        return Ok(0);
    }

    let texto = std::fs::read_to_string(&caminho_base).map_err(|e| format!("Não foi possível ler a base '{base}': {e}"))?;
    let gravada: Base = serde_json::from_str(&texto).map_err(|e| format!("Base '{base}' inválida: {e}"))?;
    if gravada.formato_da_base != FORMATO_BASE {
        return Err(format!("Base '{base}' tem formato {} (esperado {FORMATO_BASE}); grave-a de novo com --gravar.", gravada.formato_da_base));
    }
    let dif = comparar(&gravada, &atual);
    if gravada.versao_do_programa != atual.versao_do_programa {
        println!("Base gravada na versão {}; versão atual {}.", gravada.versao_do_programa, atual.versao_do_programa);
    }
    if dif.is_empty() {
        println!("Sem diferenças em {} arquivo(s).", atual.arquivos.len());
        Ok(0)
    } else {
        for l in &dif {
            println!("{l}");
        }
        println!("\n{} diferença(s) em relação à base.", dif.len());
        Ok(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(formato: &str, arvore: &str, diag: &[&str], regras: &[(&str, &str)]) -> Registro {
        Registro {
            formato: formato.into(),
            sha256: "aa".into(),
            nos: 3,
            arvore: arvore.into(),
            diagnosticos: diag.iter().map(|s| s.to_string()).collect(),
            regras: regras.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    fn base(itens: Vec<(&str, Registro)>) -> Base {
        Base { formato_da_base: FORMATO_BASE, versao_do_programa: "x".into(), arquivos: itens.into_iter().map(|(k, v)| (k.to_string(), v)).collect() }
    }

    #[test]
    fn comparacao_pura() {
        let antes = base(vec![
            ("a.mp4", reg("ISO-BMFF", "h1", &["X@1"], &[("P/r1", "sem achado"), ("P/r2", "FALHA")])),
            ("b.jpg", reg("JPEG", "h2", &[], &[])),
            ("c.avi", reg("AVI", "h3", &[], &[])),
            ("d.ogg", reg("Ogg", "h4", &[], &[])),
        ]);
        let depois = base(vec![
            ("a.mp4", reg("ISO-BMFF", "h1", &["Y@2"], &[("P/r1", "INDÍCIO"), ("P/r2", "FALHA")])),
            ("b.jpg", reg("JPEG", "h9", &[], &[])),
            ("c.avi", reg("RIFF", "h3", &[], &[])),
            ("e.png", reg("PNG", "h5", &[], &[])),
        ]);
        let l = comparar(&antes, &depois);
        assert_eq!(
            l,
            vec![
                "a.mp4: diagnóstico surgiu: Y@2",
                "a.mp4: diagnóstico sumiu: X@1",
                "a.mp4: regra P/r1: sem achado → INDÍCIO",
                "b.jpg: a árvore mudou (3 → 3 nós) sem mudar diagnósticos nem regras",
                "c.avi: formato mudou: AVI → RIFF",
                "e.png: arquivo novo (ausente da base)",
                "d.ogg: arquivo ausente da pasta (presente na base)",
            ]
        );
        assert!(comparar(&antes, &antes).is_empty());
    }

    #[test]
    fn comando_com_pasta_temporaria() {
        let raiz = std::env::temp_dir().join(format!("vfsa-regressao-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&raiz);
        let amostras = raiz.join("amostras");
        std::fs::create_dir_all(&amostras).unwrap();
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 0xFF, 0xD9];
        std::fs::write(amostras.join("a.jpg"), jpeg).unwrap();
        std::fs::write(amostras.join("b.bin"), b"nada reconhecivel aqui").unwrap();
        let base_json = raiz.join("base.json");
        let a = |extra: &[&str]| -> Vec<String> {
            [amostras.to_str().unwrap(), "--base", base_json.to_str().unwrap()].iter().chain(extra).map(|s| s.to_string()).collect()
        };

        assert_eq!(executar_(&a(&[])).unwrap_err().contains("Não foi possível ler a base"), true);
        assert_eq!(executar_(&a(&["--gravar"])), Ok(0));
        let texto = std::fs::read_to_string(&base_json).unwrap();
        assert!(texto.contains("\"a.jpg\"") && texto.contains("\"b.bin\"") && !texto.contains(raiz.to_str().unwrap().replace('\\', "\\\\").as_str()));
        assert_eq!(executar_(&a(&[])), Ok(0));

        std::fs::write(amostras.join("a.jpg"), [&jpeg[..20], &[0xFF, 0xFE, 0, 4, 1, 2], &jpeg[20..]].concat()).unwrap();
        std::fs::remove_file(amostras.join("b.bin")).unwrap();
        assert_eq!(executar_(&a(&[])), Ok(1));

        // A base dentro da pasta de amostras é recusada.
        let dentro = amostras.join("base.json");
        let args = vec![amostras.to_str().unwrap().to_string(), "--base".into(), dentro.to_str().unwrap().into(), "--gravar".into()];
        assert!(executar_(&args).unwrap_err().contains("dentro da pasta"));
        assert!(!dentro.exists());
        let _ = std::fs::remove_dir_all(&raiz);
    }
}
