//! Trecho hexadecimal (hex + ASCII) de uma anotação, lido do arquivo original.

use std::io::{Read, Seek, SeekFrom};

/// Máximo de bytes exibidos por anotação.
pub const MAX_BYTES: u64 = 256;

/// Formato clássico: 16 bytes por linha, com offset absoluto (`base` é o offset
/// do primeiro byte de `dados` no arquivo).
pub fn formatar(dados: &[u8], base: u64) -> String {
    let mut s = String::new();
    for (i, bloco) in dados.chunks(16).enumerate() {
        let mut hex = String::new();
        for (j, b) in bloco.iter().enumerate() {
            if j == 8 {
                hex.push_str("  ");
            } else if j > 0 {
                hex.push(' ');
            }
            hex.push_str(&format!("{b:02X}"));
        }
        let ascii: String = bloco.iter().map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '.' }).collect();
        s.push_str(&format!("{:08X}  {hex:<48}  |{ascii}|\n", base.saturating_add(i as u64 * 16)));
    }
    s
}

fn inacessivel(e: std::io::Error) -> String {
    format!("arquivo original não acessível na geração do relatório ({e})")
}

/// Confere que o arquivo em disco ainda é o analisado: tamanho e SHA-256
/// iguais aos registrados. Feita uma vez por arquivo, antes dos trechos.
pub fn conferir(caminho: &str, tamanho_registrado: u64, sha256_registrado: &str) -> Result<(), String> {
    let atual = std::fs::metadata(caminho).map_err(inacessivel)?.len();
    if atual != tamanho_registrado {
        return Err(format!("o arquivo mudou desde a análise (tamanho atual {atual} bytes; registrado {tamanho_registrado} bytes)"));
    }
    if sha256_registrado.is_empty() {
        return Err("a análise não registrou o SHA-256 do arquivo, e sem ele não há como conferir que é o mesmo arquivo".into());
    }
    let sha = vfsa_batch::util::sha256_arquivo(std::path::Path::new(caminho)).map_err(inacessivel)?;
    if !sha.eq_ignore_ascii_case(sha256_registrado) {
        return Err(format!("o arquivo em disco não é mais o analisado (SHA-256 atual {sha}; registrado {sha256_registrado})"));
    }
    Ok(())
}

/// Lê o início do intervalo, somente leitura, conferindo de novo o tamanho
/// (o SHA-256 é conferido antes, por `conferir`).
pub fn ler(caminho: &str, tamanho_registrado: u64, offset: u64, tamanho: u64) -> Result<Vec<u8>, String> {
    let mut f = std::fs::File::open(caminho).map_err(inacessivel)?;
    let atual = f.metadata().map_err(inacessivel)?.len();
    if atual != tamanho_registrado {
        return Err(format!("o arquivo mudou desde a análise (tamanho atual {atual} bytes; registrado {tamanho_registrado} bytes)"));
    }
    if offset >= atual {
        return Err(format!("o intervalo começa além do fim do arquivo ({atual} bytes)"));
    }
    let n = tamanho.min(MAX_BYTES).min(atual - offset) as usize;
    let mut buf = vec![0u8; n];
    f.seek(SeekFrom::Start(offset)).and_then(|_| f.read_exact(&mut buf)).map_err(|e| format!("falha ao ler o arquivo original ({e})"))?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bloco_conhecido() {
        let t = formatar(b"Hello World!\x00\x01\x02\x03AB", 0x40);
        assert_eq!(
            t,
            "00000040  48 65 6C 6C 6F 20 57 6F  72 6C 64 21 00 01 02 03  |Hello World!....|\n\
             00000050  41 42                                             |AB|\n"
        );
    }

    fn temp(nome: &str, dados: &[u8]) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("vfsa-hex-{}-{nome}", std::process::id()));
        std::fs::write(&p, dados).unwrap();
        p
    }

    #[test]
    fn leitura_e_falhas() {
        let dados: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        let p = temp("a.bin", &dados);
        let c = p.to_str().unwrap();
        assert_eq!(ler(c, 1000, 10, 4).unwrap(), &dados[10..14]);
        assert_eq!(ler(c, 1000, 10, 900).unwrap().len(), 256);
        assert_eq!(ler(c, 1000, 995, 50).unwrap().len(), 5);
        assert!(ler(c, 999, 0, 4).unwrap_err().contains("mudou"));
        assert!(ler(c, 1000, 1000, 4).unwrap_err().contains("além do fim"));
        let sha = vfsa_batch::util::sha256_hex(&dados);
        assert_eq!(conferir(c, 1000, &sha), Ok(()));
        assert!(conferir(c, 1000, &sha.to_uppercase()).is_ok());
        assert!(conferir(c, 999, &sha).unwrap_err().contains("mudou"));
        // Mesmo tamanho, conteúdo diferente: só o hash revela.
        assert!(conferir(c, 1000, &"0".repeat(64)).unwrap_err().contains("não é mais o analisado"));
        assert!(conferir(c, 1000, "").is_err());
        let _ = std::fs::remove_file(&p);
        assert!(ler(c, 1000, 0, 4).unwrap_err().contains("não acessível"));
        assert!(conferir(c, 1000, &sha).unwrap_err().contains("não acessível"));
    }
}
