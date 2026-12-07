//! Acesso à evidência: sempre somente leitura.

use memmap2::Mmap;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

pub struct Evidence {
    pub path: PathBuf,
    map: Option<Mmap>,
}

impl Evidence {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let file = File::open(&path)?; // somente leitura
        let map = if file.metadata()?.len() == 0 {
            None // arquivo vazio não pode ser mapeado
        } else {
            // SAFETY: mapeamento somente leitura; se outro processo alterar o
            // arquivo durante a análise o conteúdo lido pode mudar, mas não há
            // escrita nem acesso fora dos limites.
            Some(unsafe { Mmap::map(&file)? })
        };
        Ok(Evidence { path, map })
    }

    pub fn bytes(&self) -> &[u8] {
        self.map.as_deref().unwrap_or(&[])
    }
}
