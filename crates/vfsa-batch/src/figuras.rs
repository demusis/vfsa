//! Figuras escolhidas pelo perito para o relatório: séries de pontos de um
//! arquivo do caso, com título, nota e pontos destacados.

use crate::caso::db;
use crate::{util, Caso, Erro};
use rusqlite::params;
use serde::{Deserialize, Serialize};

/// Mais pontos que isto são recusados: quem chama reduz a série antes.
pub const MAX_PONTOS: usize = 5000;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Figura {
    pub id: i64,
    /// SHA-256 do arquivo a que a figura se refere.
    pub sha256: String,
    pub titulo: String,
    pub nota: String,
    pub rotulo_x: String,
    pub rotulo_y: String,
    pub pontos: Vec<(f64, f64)>,
    /// Índices em `pontos`.
    pub destacados: Vec<usize>,
}

impl Caso {
    /// Guarda uma figura (o `id` informado é ignorado) e devolve o id atribuído.
    pub fn adicionar_figura(&self, f: &Figura) -> Result<i64, Erro> {
        if f.pontos.len() > MAX_PONTOS {
            return Err(Erro(format!("A figura tem {} pontos; o máximo é {MAX_PONTOS}. Reduza a série antes de guardá-la.", f.pontos.len())));
        }
        if f.pontos.iter().any(|(x, y)| !x.is_finite() || !y.is_finite()) {
            return Err(Erro("A figura tem pontos sem valor numérico finito.".into()));
        }
        if let Some(i) = f.destacados.iter().find(|i| **i >= f.pontos.len()) {
            return Err(Erro(format!("Ponto destacado {i} não existe na série de {} pontos.", f.pontos.len())));
        }
        let pontos = serde_json::to_string(&f.pontos).map_err(|e| Erro(e.to_string()))?;
        let destacados = serde_json::to_string(&f.destacados).map_err(|e| Erro(e.to_string()))?;
        self.conn
            .execute(
                "INSERT INTO figuras (sha256, titulo, nota, rotulo_x, rotulo_y, pontos, destacados, criada_em) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![f.sha256, f.titulo, f.nota, f.rotulo_x, f.rotulo_y, pontos, destacados, util::agora_utc()],
            )
            .map_err(db)?;
        let id = self.conn.last_insert_rowid();
        self.registrar("figura_adicionada", serde_json::json!({ "id": id, "sha256": f.sha256, "titulo": f.titulo, "pontos": f.pontos.len(), "destacados": f.destacados.len() }))?;
        Ok(id)
    }

    /// Figuras do caso, na ordem em que foram guardadas.
    pub fn figuras(&self) -> Result<Vec<Figura>, Erro> {
        let mut st = self.conn.prepare("SELECT id, sha256, titulo, nota, rotulo_x, rotulo_y, pontos, destacados FROM figuras ORDER BY id").map_err(db)?;
        let linhas = st
            .query_map([], |r| {
                Ok((Figura { id: r.get(0)?, sha256: r.get(1)?, titulo: r.get(2)?, nota: r.get(3)?, rotulo_x: r.get(4)?, rotulo_y: r.get(5)?, ..Default::default() }, r.get::<_, String>(6)?, r.get::<_, String>(7)?))
            })
            .map_err(db)?;
        let mut out = Vec::new();
        for l in linhas {
            let (mut f, pontos, destacados) = l.map_err(db)?;
            f.pontos = serde_json::from_str(&pontos).map_err(|e| Erro(format!("Pontos da figura {} ilegíveis: {e}", f.id)))?;
            f.destacados = serde_json::from_str(&destacados).map_err(|e| Erro(format!("Destaques da figura {} ilegíveis: {e}", f.id)))?;
            out.push(f);
        }
        Ok(out)
    }

    /// Remove uma figura; `false` se não existia.
    pub fn remover_figura(&self, id: i64) -> Result<bool, Erro> {
        let n = self.conn.execute("DELETE FROM figuras WHERE id = ?1", params![id]).map_err(db)?;
        if n > 0 {
            self.registrar("figura_removida", serde_json::json!({ "id": id }))?;
        }
        Ok(n > 0)
    }
}
