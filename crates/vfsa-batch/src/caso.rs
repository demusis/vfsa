//! Caso pericial: uma pasta com `caso.sqlite`.
//!
//! Tabelas: `meta` (identificação do caso), `itens` (arquivos incluídos, na
//! ordem de inclusão), `analises` (uma por conteúdo, indexada pelo SHA-256) e
//! `auditoria` (log somente de acréscimo). Acrescentadas depois do esquema 1,
//! criadas ao abrir casos antigos: `anotacoes`, `datas` (datas declaradas, por
//! item) e `figuras` (gráficos escolhidos para o relatório).

use crate::{util, Analise, Erro, VERSAO};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const ARQUIVO: &str = "caso.sqlite";

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Meta {
    pub nome: String,
    pub numero: String,
    pub perito: String,
    pub criado_em: String,
    pub vfsa_versao: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Evento {
    pub quando: String,
    pub evento: String,
    pub detalhe: serde_json::Value,
}

/// Tabelas posteriores ao esquema 1. Só acrescentam: casos antigos continuam
/// abrindo e as recebem vazias.
const TABELAS_NOVAS_SQL: &str = "
    CREATE TABLE IF NOT EXISTS anotacoes (sha256 TEXT PRIMARY KEY, json TEXT NOT NULL, atualizado_em TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS datas (caminho TEXT PRIMARY KEY, chave_analise TEXT NOT NULL, json TEXT NOT NULL, gravado_em TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS figuras (id INTEGER PRIMARY KEY AUTOINCREMENT, sha256 TEXT NOT NULL, titulo TEXT NOT NULL,
                                        nota TEXT NOT NULL, rotulo_x TEXT NOT NULL, rotulo_y TEXT NOT NULL,
                                        pontos TEXT NOT NULL, destacados TEXT NOT NULL, criada_em TEXT NOT NULL);";

/// Grupo de itens com o mesmo conteúdo (SHA-256) em caminhos diferentes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GrupoDuplicado {
    pub sha256: String,
    /// Caminhos dos itens, na ordem de inclusão no caso.
    pub caminhos: Vec<String>,
}

/// Uma anotação do perito: intervalo de bytes, onde fica e a observação.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Anotacao {
    pub offset: u64,
    pub tamanho: u64,
    #[serde(default)]
    pub local: String,
    #[serde(default)]
    pub observacao: String,
}

/// Lê a lista `anotacoes` de um documento de anotações do VFSA.
pub fn anotacoes_do_json(json: &str) -> Result<Vec<Anotacao>, String> {
    #[derive(Deserialize)]
    struct Doc {
        anotacoes: Vec<Anotacao>,
    }
    serde_json::from_str::<Doc>(json).map(|d| d.anotacoes).map_err(|e| e.to_string())
}

pub struct Caso {
    pub(crate) conn: Connection,
    pub dir: PathBuf,
}

pub(crate) fn db(e: rusqlite::Error) -> Erro {
    Erro(format!("Banco do caso: {e}"))
}

impl Caso {
    pub fn existe(dir: &Path) -> bool {
        dir.join(ARQUIVO).is_file()
    }

    /// Cria um caso novo em `dir` (a pasta é criada se preciso). Falha se já houver um.
    pub fn criar(dir: &Path, nome: &str, numero: &str, perito: &str) -> Result<Caso, Erro> {
        if Self::existe(dir) {
            return Err(Erro(format!("Já existe um caso em '{}'.", dir.display())));
        }
        std::fs::create_dir_all(dir).map_err(|e| Erro(format!("Não foi possível criar '{}': {e}", dir.display())))?;
        let conn = Connection::open(dir.join(ARQUIVO)).map_err(db)?;
        conn.execute_batch(
            "CREATE TABLE meta (chave TEXT PRIMARY KEY, valor TEXT NOT NULL);
             CREATE TABLE itens (ordem INTEGER PRIMARY KEY AUTOINCREMENT, caminho TEXT NOT NULL UNIQUE,
                                 chave_analise TEXT NOT NULL, adicionado_em TEXT NOT NULL);
             CREATE TABLE analises (chave_analise TEXT PRIMARY KEY, json TEXT NOT NULL);
             CREATE TABLE auditoria (id INTEGER PRIMARY KEY AUTOINCREMENT, quando TEXT NOT NULL,
                                     evento TEXT NOT NULL, detalhe TEXT NOT NULL);",
        )
        .map_err(db)?;
        conn.execute_batch(TABELAS_NOVAS_SQL).map_err(db)?;
        let caso = Caso { conn, dir: dir.to_path_buf() };
        let meta = Meta { nome: nome.into(), numero: numero.into(), perito: perito.into(), criado_em: util::agora_utc(), vfsa_versao: VERSAO.into() };
        let json = serde_json::to_string(&meta).map_err(|e| Erro(e.to_string()))?;
        caso.conn.execute("INSERT INTO meta VALUES ('caso', ?1), ('esquema', '1')", params![json]).map_err(db)?;
        caso.registrar("caso_criado", serde_json::to_value(&meta).unwrap_or_default())?;
        Ok(caso)
    }

    pub fn abrir(dir: &Path) -> Result<Caso, Erro> {
        if !Self::existe(dir) {
            return Err(Erro(format!("Não há caso em '{}'.", dir.display())));
        }
        let conn = Connection::open(dir.join(ARQUIVO)).map_err(db)?;
        let esquema: String = conn.query_row("SELECT valor FROM meta WHERE chave = 'esquema'", [], |r| r.get(0)).map_err(db)?;
        if esquema != "1" {
            return Err(Erro(format!("O caso usa o esquema {esquema}, que esta versão do VFSA não conhece.")));
        }
        // Tabelas acrescentadas depois do esquema 1; casos antigos as recebem ao abrir.
        conn.execute_batch(TABELAS_NOVAS_SQL).map_err(db)?;
        Ok(Caso { conn, dir: dir.to_path_buf() })
    }

    /// Anotações do perito para o arquivo de SHA-256 `sha256`: o documento
    /// JSON no formato dos arquivos de anotações do VFSA.
    pub fn anotacoes(&self, sha256: &str) -> Result<Option<String>, Erro> {
        use rusqlite::OptionalExtension;
        self.conn.query_row("SELECT json FROM anotacoes WHERE sha256 = ?1", params![sha256], |r| r.get(0)).optional().map_err(db)
    }

    /// Grava (substituindo) as anotações de um arquivo e registra o evento.
    pub fn gravar_anotacoes(&self, sha256: &str, json: &str) -> Result<(), Erro> {
        let itens = anotacoes_do_json(json).map_err(|e| Erro(format!("Anotações inválidas: {e}")))?;
        self.conn
            .execute(
                "INSERT INTO anotacoes (sha256, json, atualizado_em) VALUES (?1, ?2, ?3)
                 ON CONFLICT(sha256) DO UPDATE SET json = excluded.json, atualizado_em = excluded.atualizado_em",
                params![sha256, json, util::agora_utc()],
            )
            .map_err(db)?;
        self.registrar("anotacoes_gravadas", serde_json::json!({ "sha256": sha256, "anotacoes": itens.len() }))
    }

    /// Anotações de todos os arquivos do caso, por SHA-256.
    pub fn todas_anotacoes(&self) -> Result<HashMap<String, Vec<Anotacao>>, Erro> {
        let mut st = self.conn.prepare("SELECT sha256, json FROM anotacoes").map_err(db)?;
        let linhas = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(db)?;
        let mut out = HashMap::new();
        for l in linhas {
            let (sha, json) = l.map_err(db)?;
            out.insert(sha, anotacoes_do_json(&json).unwrap_or_default());
        }
        Ok(out)
    }

    pub fn meta(&self) -> Result<Meta, Erro> {
        let json: String = self.conn.query_row("SELECT valor FROM meta WHERE chave = 'caso'", [], |r| r.get(0)).map_err(db)?;
        serde_json::from_str(&json).map_err(|e| Erro(format!("Identificação do caso ilegível: {e}")))
    }

    /// Acrescenta um evento ao log de auditoria.
    pub fn registrar(&self, evento: &str, detalhe: serde_json::Value) -> Result<(), Erro> {
        self.conn
            .execute("INSERT INTO auditoria (quando, evento, detalhe) VALUES (?1, ?2, ?3)", params![util::agora_utc(), evento, detalhe.to_string()])
            .map(|_| ())
            .map_err(db)
    }

    pub fn auditoria(&self) -> Result<Vec<Evento>, Erro> {
        let mut st = self.conn.prepare("SELECT quando, evento, detalhe FROM auditoria ORDER BY id").map_err(db)?;
        let linhas = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))).map_err(db)?;
        linhas
            .map(|l| l.map_err(db).map(|(quando, evento, d)| Evento { quando, evento, detalhe: serde_json::from_str(&d).unwrap_or(serde_json::Value::String(d)) }))
            .collect()
    }

    /// Chave de armazenamento de uma análise: o SHA-256 do conteúdo, ou o
    /// caminho quando o arquivo não pôde ser lido.
    pub(crate) fn chave_analise(a: &Analise) -> String {
        if a.sha256.is_empty() {
            format!("erro:{}", a.caminho)
        } else {
            a.sha256.clone()
        }
    }

    /// Grava (ou substitui) análises e inclui seus arquivos entre os itens do
    /// caso, em uma única transação.
    pub fn gravar(&mut self, analises: &[Analise]) -> Result<(), Erro> {
        let agora = util::agora_utc();
        let tx = self.conn.transaction().map_err(db)?;
        for a in analises {
            let chave = Self::chave_analise(a);
            let json = serde_json::to_string(a).map_err(|e| Erro(e.to_string()))?;
            tx.execute("INSERT INTO analises VALUES (?1, ?2) ON CONFLICT(chave_analise) DO UPDATE SET json = excluded.json", params![chave, json]).map_err(db)?;
            tx.execute(
                "INSERT INTO itens (caminho, chave_analise, adicionado_em) VALUES (?1, ?2, ?3)
                 ON CONFLICT(caminho) DO UPDATE SET chave_analise = excluded.chave_analise",
                params![a.caminho, chave, agora],
            )
            .map_err(db)?;
        }
        tx.commit().map_err(db)
    }

    /// Análises dos itens do caso, na ordem de inclusão, com o caminho de cada item.
    pub fn analises(&self) -> Result<Vec<Analise>, Erro> {
        let mut st = self
            .conn
            .prepare("SELECT i.caminho, a.json FROM itens i JOIN analises a ON a.chave_analise = i.chave_analise ORDER BY i.ordem")
            .map_err(db)?;
        let linhas = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(db)?;
        let mut out = Vec::new();
        for l in linhas {
            let (caminho, json) = l.map_err(db)?;
            let mut a: Analise = serde_json::from_str(&json).map_err(|e| Erro(format!("Análise de '{caminho}' ilegível: {e}")))?;
            // Dois itens de mesmo conteúdo compartilham a análise; o caminho é o do item.
            a.nome = Path::new(&caminho).file_name().map_or_else(|| caminho.clone(), |n| n.to_string_lossy().into_owned());
            a.caminho = caminho;
            out.push(a);
        }
        Ok(out)
    }

    pub(crate) fn analises_por_hash(&self) -> Result<HashMap<String, Analise>, Erro> {
        let mut st = self.conn.prepare("SELECT chave_analise, json FROM analises").map_err(db)?;
        let linhas = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(db)?;
        let mut out = HashMap::new();
        for l in linhas {
            let (chave, json) = l.map_err(db)?;
            // Uma análise ilegível (de versão antiga, por exemplo) é só refeita.
            if let Ok(a) = serde_json::from_str::<Analise>(&json) {
                out.insert(chave, a);
            }
        }
        Ok(out)
    }

    /// Remove um item do caso (a análise permanece para reaproveitamento).
    pub fn remover_item(&self, caminho: &str) -> Result<bool, Erro> {
        let n = self.conn.execute("DELETE FROM itens WHERE caminho = ?1", params![caminho]).map_err(db)?;
        if n > 0 {
            self.registrar("item_removido", serde_json::json!({ "caminho": caminho }))?;
        }
        Ok(n > 0)
    }

    /// Caminhos e chaves de análise dos itens, na ordem de inclusão.
    pub(crate) fn itens(&self) -> Result<Vec<(String, String)>, Erro> {
        let mut st = self.conn.prepare("SELECT caminho, chave_analise FROM itens ORDER BY ordem").map_err(db)?;
        let linhas = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(db)?;
        linhas.map(|l| l.map_err(db)).collect()
    }

    /// Caminhos dos itens, na ordem de inclusão (para proteger suas pastas nas gravações).
    pub fn caminhos_dos_itens(&self) -> Result<Vec<PathBuf>, Erro> {
        Ok(self.itens()?.into_iter().map(|(c, _)| PathBuf::from(c)).collect())
    }

    /// Itens de conteúdo idêntico (mesmo SHA-256) em caminhos diferentes, em
    /// grupos de dois ou mais, na ordem em que o primeiro de cada grupo entrou.
    pub fn duplicados(&self) -> Result<Vec<GrupoDuplicado>, Erro> {
        let mut grupos: Vec<GrupoDuplicado> = Vec::new();
        let mut indice: HashMap<String, usize> = HashMap::new();
        for (caminho, chave) in self.itens()? {
            // Itens que não puderam ser lidos não têm hash.
            if chave.starts_with("erro:") {
                continue;
            }
            let i = *indice.entry(chave.clone()).or_insert_with(|| {
                grupos.push(GrupoDuplicado { sha256: chave, caminhos: Vec::new() });
                grupos.len() - 1
            });
            grupos[i].caminhos.push(caminho);
        }
        grupos.retain(|g| g.caminhos.len() > 1);
        Ok(grupos)
    }
}
