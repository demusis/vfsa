//! Política única de gravação das saídas (extrações, CSVs, relatórios,
//! anotações, perfis). A evidência é somente leitura:
//!
//! - `destino_permitido` recusa o destino que seja um arquivo protegido (o
//!   analisado e, com caso aberto, cada item do caso), que fique na pasta de
//!   um deles ou em qualquer subpasta dela;
//! - `gravar` escreve num temporário na pasta do destino e só o renomeia no
//!   sucesso; em erro, apaga só o temporário. Sem `substituir`, recusa destino
//!   existente (as extrações nunca sobrescrevem).

use std::ffi::OsStr;
use std::fmt::Display;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, ErrorKind, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Tira o prefixo `\\?\` que `canonicalize` põe no Windows (para comparar, exibir e gravar).
pub fn sem_prefixo_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    let simples = match (s.strip_prefix(r"\\?\UNC\"), s.strip_prefix(r"\\?\")) {
        (Some(r), _) => Some(PathBuf::from(format!(r"\\{r}"))),
        (None, Some(r)) => Some(PathBuf::from(r)),
        _ => None,
    };
    drop(s);
    simples.unwrap_or(p)
}

/// Componentes comparáveis: sem o prefixo `\\?\` e, no Windows, sem distinguir maiúsculas.
fn componentes(p: &Path) -> Vec<String> {
    sem_prefixo_verbatim(p.to_path_buf())
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .map(|c| {
            let s = c.as_os_str().to_string_lossy().into_owned();
            if cfg!(windows) {
                s.to_lowercase()
            } else {
                s
            }
        })
        .collect()
}

/// Caminho real (atalhos resolvidos); se o arquivo não existe mais, o absoluto.
fn real(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()))
}

/// Caminho absoluto do destino, recusado se for um dos `protegidos` (arquivo
/// analisado, itens do caso) ou ficar na pasta de algum deles ou em subpasta
/// dela. A pasta do destino precisa existir.
pub fn destino_permitido(protegidos: &[PathBuf], destino: &Path) -> Result<PathBuf, String> {
    let nome = destino.file_name().ok_or_else(|| format!("'{}' não é um arquivo.", destino.display()))?;
    let pai = match destino.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let pai = pai.canonicalize().map_err(|e| format!("Pasta de destino '{}' inacessível: {e}", pai.display()))?;
    let alvo = pai.join(nome);
    // Destino já existente (talvez um atalho): vale também o caminho real.
    let candidatos = [componentes(&alvo), componentes(&real(&alvo))];
    for p in protegidos {
        let ev = real(p);
        let c_ev = componentes(&ev);
        if candidatos.iter().any(|c| *c == c_ev) {
            return Err("O destino é o próprio arquivo analisado (ou um item do caso); ele nunca é sobrescrito.".into());
        }
        let Some(dir) = ev.parent() else { continue };
        let c_dir = componentes(dir);
        if !c_dir.is_empty() && candidatos.iter().any(|c| c.starts_with(&c_dir)) {
            return Err(format!(
                "O destino fica na pasta do arquivo analisado ({}) ou em subpasta dela. A evidência é somente leitura: escolha outra pasta.",
                sem_prefixo_verbatim(dir.to_path_buf()).display()
            ));
        }
    }
    Ok(sem_prefixo_verbatim(alvo))
}

/// Arquivos gerados ao lado de `principal` (mesmo nome, outras extensões,
/// como o DOCX e o PDF do relatório) que já existem e seriam substituídos.
pub fn existentes_ao_lado(principal: &Path, extensoes: &[&str]) -> Vec<PathBuf> {
    extensoes.iter().map(|e| principal.with_extension(e)).filter(|p| p.symlink_metadata().is_ok()).collect()
}

fn ja_existe(destino: &Path) -> String {
    format!("'{}' já existe; a gravação nunca substitui um arquivo existente. Escolha outro nome.", destino.display())
}

static SEQUENCIA: AtomicU64 = AtomicU64::new(0);

fn temporario(pasta: &Path, nome: &OsStr) -> Result<(PathBuf, File), String> {
    for _ in 0..100 {
        let n = SEQUENCIA.fetch_add(1, Ordering::Relaxed);
        let t = pasta.join(format!(".{}.{}-{n}.vfsa-parcial", nome.to_string_lossy(), std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&t) {
            Ok(f) => return Ok((t, f)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Não foi possível criar arquivo temporário em '{}': {e}", pasta.display())),
        }
    }
    Err(format!("Não foi possível criar arquivo temporário em '{}'.", pasta.display()))
}

/// Grava `destino` com `escrever`, passando por um temporário na mesma pasta,
/// renomeado só no sucesso. Sem `substituir`, destino existente é erro (antes
/// e depois de escrever). Em erro, o destino fica como estava.
pub fn gravar<T, E: Display>(destino: &Path, substituir: bool, escrever: impl FnOnce(&mut BufWriter<File>) -> Result<T, E>) -> Result<T, String> {
    let existe = |p: &Path| p.symlink_metadata().is_ok();
    if !substituir && existe(destino) {
        return Err(ja_existe(destino));
    }
    let nome = destino.file_name().ok_or_else(|| format!("'{}' não é um arquivo.", destino.display()))?;
    let pasta = match destino.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let (tmp, f) = temporario(pasta, nome)?;
    let mut w = BufWriter::new(f);
    let falha = |e: &dyn Display| format!("Não foi possível gravar '{}': {e}", destino.display());
    let r = escrever(&mut w).map_err(|e| e.to_string()).and_then(|t| {
        let f = w.into_inner().map_err(|e| falha(e.error()))?;
        f.sync_all().map_err(|e| falha(&e))?;
        Ok(t)
    });
    let r = r.and_then(|t| {
        if !substituir && existe(destino) {
            return Err(ja_existe(destino));
        }
        std::fs::rename(&tmp, destino).map_err(|e| falha(&e))?;
        Ok(t)
    });
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// `gravar` com o conteúdo pronto.
pub fn gravar_bytes(destino: &Path, dados: &[u8], substituir: bool) -> Result<(), String> {
    gravar(destino, substituir, |w| w.write_all(dados))
}

#[cfg(test)]
mod testes {
    use super::*;

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn pasta(nome: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("vfsa-saida-{nome}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }

    #[test]
    fn recusa_arquivo_pasta_e_subpastas_dos_protegidos() {
        let t = pasta("regra");
        let (ev_dir, item_dir, livre) = (t.0.join("ev"), t.0.join("outro").join("caso"), t.0.join("saida"));
        for d in [ev_dir.join("sub").join("fundo"), item_dir.clone(), livre.clone()] {
            std::fs::create_dir_all(d).unwrap();
        }
        let ev = ev_dir.join("b.jpg");
        std::fs::write(&ev, b"evidencia").unwrap();
        std::fs::write(ev_dir.join("sub").join("a.jpg"), b"outra").unwrap();
        let item = item_dir.join("c.mp4");
        std::fs::write(&item, b"item").unwrap();
        let so_ev = [ev.clone()];

        assert!(destino_permitido(&so_ev, &ev).unwrap_err().contains("próprio arquivo"));
        let e = destino_permitido(&so_ev, &ev_dir.join("novo.bin")).unwrap_err();
        assert!(e.contains("pasta do arquivo analisado") && !e.contains(r"\\?\"), "{e}");
        // Subpastas da pasta da evidência (caso reproduzido: outra evidência em sub/).
        assert!(destino_permitido(&so_ev, &ev_dir.join("sub").join("a.jpg")).is_err());
        assert!(destino_permitido(&so_ev, &ev_dir.join("sub").join("fundo").join("x.csv")).is_err());
        assert!(destino_permitido(&so_ev, &ev_dir.join("sub").join("..").join("novo.bin")).is_err());
        if cfg!(windows) {
            let maiusc = PathBuf::from(ev_dir.to_string_lossy().to_uppercase()).join("sub").join("y.bin");
            assert!(destino_permitido(&so_ev, &maiusc).is_err());
        }
        // Itens do caso também protegem a pasta deles, mesmo que já não existam.
        let todos = [ev.clone(), item.clone(), t.0.join("sumido").join("d.mp4")];
        assert!(destino_permitido(&todos, &item_dir.join("r.html")).is_err());
        assert!(destino_permitido(&todos, &item).unwrap_err().contains("próprio arquivo"));
        // Pasta livre: caminho absoluto, sem prefixo `\\?\`.
        let ok = destino_permitido(&todos, &livre.join("r.html")).unwrap();
        assert_eq!(ok, sem_prefixo_verbatim(livre.canonicalize().unwrap()).join("r.html"));
        assert!(!ok.to_string_lossy().starts_with(r"\\?\"));
        // A pasta "outro" contém a do item, mas não está dentro dela.
        assert!(destino_permitido(&todos, &t.0.join("outro").join("r.html")).is_ok());
        assert!(destino_permitido(&so_ev, &t.0.join("nao-existe").join("a.bin")).is_err());
        assert_eq!(sem_prefixo_verbatim(PathBuf::from(r"\\?\UNC\srv\a\b.bin")), PathBuf::from(r"\\srv\a\b.bin"));
    }

    #[test]
    fn gravacao_por_temporario_nunca_trunca_o_existente() {
        let t = pasta("gravar");
        let existente = t.0.join("importante.txt");
        std::fs::write(&existente, b"conteudo antigo").unwrap();
        // Sem substituir: recusa e não toca no arquivo.
        let e = gravar_bytes(&existente, b"novo", false).unwrap_err();
        assert!(e.contains("já existe"), "{e}");
        assert_eq!(std::fs::read(&existente).unwrap(), b"conteudo antigo");
        // Com substituir, mas a escrita falha: o existente continua intacto e não sobra temporário.
        let r: Result<(), String> = gravar(&existente, true, |w| {
            w.write_all(b"parcial")?;
            Err::<(), std::io::Error>(std::io::Error::other("falhou no meio"))
        });
        assert!(r.unwrap_err().contains("falhou no meio"));
        assert_eq!(std::fs::read(&existente).unwrap(), b"conteudo antigo");
        assert_eq!(std::fs::read_dir(&t.0).unwrap().count(), 1);
        // Sucesso: substitui de uma vez.
        gravar_bytes(&existente, b"novo", true).unwrap();
        assert_eq!(std::fs::read(&existente).unwrap(), b"novo");
        // Destino novo; em erro, nada é criado.
        let novo = t.0.join("novo.bin");
        assert!(gravar(&novo, false, |_| Err::<(), _>("erro")).is_err());
        assert!(!novo.exists());
        gravar_bytes(&novo, b"abc", false).unwrap();
        assert_eq!(std::fs::read(&novo).unwrap(), b"abc");
        assert_eq!(std::fs::read_dir(&t.0).unwrap().count(), 2);
        // DOCX/PDF ao lado do HTML.
        std::fs::write(t.0.join("r.docx"), b"").unwrap();
        assert_eq!(existentes_ao_lado(&t.0.join("r.html"), &["docx", "pdf"]), [t.0.join("r.docx")]);
        assert!(existentes_ao_lado(&t.0.join("r.html"), &["pdf"]).is_empty());
    }
}
