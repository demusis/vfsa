//! Perfis do usuário lembrados entre sessões: a lista dos arquivos de perfil
//! carregados fica em `%APPDATA%\VFSA\perfis.txt`, um caminho por linha. Só o
//! caminho é guardado; o perfil é relido do arquivo a cada abertura.

use std::path::{Path, PathBuf};

const NOME_ARQUIVO: &str = "perfis.txt";

/// `%APPDATA%\VFSA\perfis.txt` (None se a variável não existe).
pub fn caminho_padrao() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("VFSA").join(NOME_ARQUIVO))
}

/// Caminhos lembrados, sem linhas vazias nem repetidas. Arquivo ausente ou
/// ilegível: lista vazia (a lista é só conveniência).
pub fn ler(caminho: &Path) -> Vec<PathBuf> {
    let Ok(texto) = std::fs::read_to_string(caminho) else { return Vec::new() };
    let mut v: Vec<PathBuf> = Vec::new();
    for l in texto.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let p = PathBuf::from(l);
        if !v.contains(&p) {
            v.push(p);
        }
    }
    v
}

/// Grava a lista (cria a pasta se preciso), via arquivo temporário vizinho.
pub fn gravar(caminho: &Path, perfis: &[PathBuf]) -> Result<(), String> {
    if let Some(dir) = caminho.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Não foi possível criar {}: {e}", dir.display()))?;
    }
    let mut texto = String::new();
    for p in perfis {
        texto.push_str(&p.to_string_lossy());
        texto.push('\n');
    }
    let tmp = caminho.with_extension("txt.tmp");
    std::fs::write(&tmp, texto).map_err(|e| format!("Não foi possível gravar {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, caminho).map_err(|e| format!("Não foi possível gravar {}: {e}", caminho.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ida_e_volta_sem_repetidos() {
        let dir = std::env::temp_dir().join(format!("vfsa-perfis-lembrados-{}", std::process::id()));
        let arq = dir.join("sub").join(NOME_ARQUIVO);
        assert!(ler(&arq).is_empty());
        let lista = vec![PathBuf::from(r"C:\perfis\a.yaml"), PathBuf::from(r"D:\b ç.yml")];
        gravar(&arq, &lista).unwrap();
        assert_eq!(ler(&arq), lista);
        std::fs::write(&arq, "x.yaml\n\n  x.yaml  \ny.xml\n").unwrap();
        assert_eq!(ler(&arq), vec![PathBuf::from("x.yaml"), PathBuf::from("y.xml")]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
