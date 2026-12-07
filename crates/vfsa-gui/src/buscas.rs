//! Buscas salvas: modelo, mescla das embutidas com as do usuário, validação de
//! nome e persistência em JSON sob `%APPDATA%\VFSA\buscas.json`. Nada aqui
//! grava fora dessa pasta; a evidência nunca é tocada.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::search::SearchMode;

pub const NOME_ARQUIVO: &str = "buscas.json";
const VERSAO: u32 = 1;
const MAX_NOME: usize = 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuscaSalva {
    pub nome: String,
    pub modo: SearchMode,
    pub consulta: String,
    pub embutida: bool,
}

/// Identificador estável do modo no JSON (independente do rótulo exibido).
pub fn codigo_modo(m: SearchMode) -> &'static str {
    match m {
        SearchMode::NomeNo => "nome_no",
        SearchMode::ValorCampo => "valor_campo",
        SearchMode::TextoBytes => "texto_bytes",
        SearchMode::HexBytes => "hex_bytes",
    }
}

pub fn modo_do_codigo(c: &str) -> Option<SearchMode> {
    SearchMode::TODOS.into_iter().find(|m| codigo_modo(*m) == c)
}

fn embutida(nome: &str, modo: SearchMode, consulta: &str) -> BuscaSalva {
    BuscaSalva { nome: nome.into(), modo, consulta: consulta.into(), embutida: true }
}

/// Buscas que sempre existem e não podem ser removidas.
pub fn embutidas() -> Vec<BuscaSalva> {
    use SearchMode::{HexBytes, TextoBytes};
    vec![
        embutida("Lavf", TextoBytes, "Lavf"),
        embutida("x264", TextoBytes, "x264"),
        embutida("Adobe", TextoBytes, "Adobe"),
        embutida("HandBrake", TextoBytes, "HandBrake"),
        embutida("Bandicut", TextoBytes, "Bandicut"),
        embutida("início de JPEG", HexBytes, "FF D8 FF"),
        embutida("ftyp", HexBytes, "66 74 79 70"),
        embutida("SPS H.264", HexBytes, "00 00 00 01 67"),
    ]
}

/// Embutidas primeiro, depois as do usuário. Uma entrada do usuário com o nome
/// de uma embutida (arquivo editado à mão) é ignorada, para que as embutidas
/// não possam ser substituídas nem removidas.
pub fn mesclar(usuario: &[BuscaSalva]) -> Vec<BuscaSalva> {
    let mut todas = embutidas();
    for u in usuario {
        if !todas.iter().any(|t| t.nome.eq_ignore_ascii_case(&u.nome)) {
            todas.push(BuscaSalva { embutida: false, ..u.clone() });
        }
    }
    todas
}

/// Rótulo exibido no menu: nome, modo e consulta.
pub fn rotulo(b: &BuscaSalva) -> String {
    format!("{}{} — {}: {}", b.nome, if b.embutida { " (embutida)" } else { "" }, b.modo.rotulo(), b.consulta)
}

/// Valida e normaliza o nome de uma busca nova. `existentes` é a lista mesclada.
pub fn validar_nome(nome: &str, existentes: &[BuscaSalva]) -> Result<String, String> {
    let n = nome.trim();
    if n.is_empty() {
        return Err("Informe um nome para a busca.".into());
    }
    if n.chars().count() > MAX_NOME {
        return Err(format!("O nome pode ter no máximo {MAX_NOME} caracteres."));
    }
    if n.chars().any(|c| c.is_control()) {
        return Err("O nome não pode conter caracteres de controle.".into());
    }
    if existentes.iter().any(|b| b.nome.to_lowercase() == n.to_lowercase()) {
        return Err(format!("Já existe uma busca chamada \"{n}\"."));
    }
    Ok(n.to_string())
}

// ---------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct Arquivo {
    versao: u32,
    buscas: Vec<Registro>,
}

#[derive(Serialize, Deserialize)]
struct Registro {
    nome: String,
    modo: String,
    consulta: String,
}

/// Serializa só as buscas do usuário (as embutidas nunca vão para o arquivo).
pub fn para_json(usuario: &[BuscaSalva]) -> String {
    let a = Arquivo {
        versao: VERSAO,
        buscas: usuario
            .iter()
            .filter(|b| !b.embutida)
            .map(|b| Registro { nome: b.nome.clone(), modo: codigo_modo(b.modo).into(), consulta: b.consulta.clone() })
            .collect(),
    };
    serde_json::to_string_pretty(&a).unwrap_or_else(|_| String::from("{}"))
}

pub fn de_json(texto: &str) -> Result<Vec<BuscaSalva>, String> {
    let a: Arquivo = serde_json::from_str(texto.trim_start_matches('\u{FEFF}')).map_err(|e| format!("JSON inválido: {e}"))?;
    if a.versao > VERSAO {
        return Err(format!("Versão {} do arquivo é mais nova que a suportada ({VERSAO}).", a.versao));
    }
    a.buscas
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let modo = modo_do_codigo(&r.modo).ok_or_else(|| format!("Busca {} (\"{}\"): modo desconhecido \"{}\".", i + 1, r.nome, r.modo))?;
            Ok(BuscaSalva { nome: r.nome, modo, consulta: r.consulta, embutida: false })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Arquivo
// ---------------------------------------------------------------------------

/// `%APPDATA%\VFSA\buscas.json`.
pub fn caminho_padrao() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(base).join("VFSA").join(NOME_ARQUIVO))
}

/// Lê o arquivo. Ausente: lista vazia, sem aviso. Ilegível ou malformado: lista
/// vazia e o motivo (o arquivo ruim é renomeado para não ser sobrescrito sem aviso).
pub fn carregar_de(caminho: &Path) -> (Vec<BuscaSalva>, Option<String>) {
    let texto = match std::fs::read_to_string(caminho) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Vec::new(), None),
        Err(e) => return (Vec::new(), Some(format!("Não foi possível ler as buscas salvas em {}:\n{e}", caminho.display()))),
    };
    match de_json(&texto) {
        Ok(v) => (v, None),
        Err(e) => {
            let bak = caminho.with_extension("invalido.json");
            let nota = match std::fs::rename(caminho, &bak) {
                Ok(()) => format!("O arquivo foi preservado como {}.", bak.display()),
                Err(_) => "O arquivo foi mantido e será substituído ao salvar uma busca.".to_string(),
            };
            (Vec::new(), Some(format!("As buscas salvas em {} não puderam ser lidas e foram ignoradas:\n{e}\n{nota}", caminho.display())))
        }
    }
}

/// Grava (cria a pasta se preciso), via arquivo temporário vizinho.
pub fn gravar_em(caminho: &Path, usuario: &[BuscaSalva]) -> Result<(), String> {
    if let Some(dir) = caminho.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Não foi possível criar {}: {e}", dir.display()))?;
    }
    let tmp = caminho.with_extension("json.tmp");
    std::fs::write(&tmp, para_json(usuario)).map_err(|e| format!("Não foi possível gravar {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, caminho).map_err(|e| format!("Não foi possível gravar {}: {e}", caminho.display()))
}

/// Estado das buscas salvas no aplicativo.
pub struct EstadoBuscas {
    pub usuario: Vec<BuscaSalva>,
    /// Caminho do arquivo (None se `%APPDATA%` não existe: só vale na sessão).
    pub caminho: Option<PathBuf>,
    /// Diálogo "Salvar busca atual": (nome digitado, erro) enquanto aberto.
    pub dialogo: Option<(String, Option<String>)>,
}

impl EstadoBuscas {
    /// Carrega do disco; o motivo de uma falha vem junto, para a janela de erro.
    pub fn carregar() -> (Self, Option<String>) {
        let caminho = caminho_padrao();
        let (usuario, erro) = match &caminho {
            Some(c) => carregar_de(c),
            None => (Vec::new(), Some("A variável APPDATA não está definida; as buscas salvas valem só nesta sessão.".to_string())),
        };
        (EstadoBuscas { usuario, caminho, dialogo: None }, erro)
    }

    pub fn todas(&self) -> Vec<BuscaSalva> {
        mesclar(&self.usuario)
    }

    /// Persiste a lista atual.
    pub fn gravar(&self) -> Result<(), String> {
        match &self.caminho {
            Some(c) => gravar_em(c, &self.usuario),
            None => Ok(()),
        }
    }

    pub fn adicionar(&mut self, nome: &str, modo: SearchMode, consulta: &str) -> Result<(), String> {
        let nome = validar_nome(nome, &self.todas())?;
        if consulta.trim().is_empty() {
            return Err("A consulta está vazia.".into());
        }
        self.usuario.push(BuscaSalva { nome, modo, consulta: consulta.to_string(), embutida: false });
        Ok(())
    }

    /// Remove uma busca do usuário pelo nome (as embutidas não saem).
    pub fn remover(&mut self, nome: &str) -> bool {
        let antes = self.usuario.len();
        self.usuario.retain(|b| b.nome != nome);
        self.usuario.len() != antes
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn usuario(nome: &str) -> BuscaSalva {
        BuscaSalva { nome: nome.into(), modo: SearchMode::NomeNo, consulta: "moov".into(), embutida: false }
    }

    #[test]
    fn embutidas_conforme_o_pedido() {
        let e = embutidas();
        assert_eq!(e.len(), 8);
        assert!(e.iter().all(|b| b.embutida));
        let hex: Vec<_> = e.iter().filter(|b| b.modo == SearchMode::HexBytes).map(|b| b.consulta.as_str()).collect();
        assert_eq!(hex, ["FF D8 FF", "66 74 79 70", "00 00 00 01 67"]);
        let txt: Vec<_> = e.iter().filter(|b| b.modo == SearchMode::TextoBytes).map(|b| b.consulta.as_str()).collect();
        assert_eq!(txt, ["Lavf", "x264", "Adobe", "HandBrake", "Bandicut"]);
        // Todas as consultas hex são válidas.
        for b in e.iter().filter(|b| b.modo == SearchMode::HexBytes) {
            assert!(crate::search::parse_hex_input(&b.consulta).is_ok(), "{}", b.consulta);
        }
    }

    #[test]
    fn mescla_embutidas_e_usuario() {
        let m = mesclar(&[usuario("minha"), usuario("LAVF"), usuario("minha")]);
        assert_eq!(m.len(), 9); // 8 embutidas + "minha" (a duplicada e a que colide são ignoradas)
        assert!(m[..8].iter().all(|b| b.embutida));
        assert_eq!(m[8].nome, "minha");
        assert!(!m[8].embutida);
        assert!(rotulo(&m[0]).contains("(embutida)"));
        assert!(!rotulo(&m[8]).contains("(embutida)"));
        assert!(rotulo(&m[0]).contains("Texto nos bytes"));
    }

    #[test]
    fn nomes_validos_e_invalidos() {
        let ex = mesclar(&[usuario("minha")]);
        assert_eq!(validar_nome("  nova  ", &ex).unwrap(), "nova");
        assert!(validar_nome("", &ex).is_err());
        assert!(validar_nome("   ", &ex).is_err());
        assert!(validar_nome("MINHA", &ex).is_err());
        assert!(validar_nome("x264", &ex).is_err());
        assert!(validar_nome(&"a".repeat(61), &ex).is_err());
        assert!(validar_nome(&"a".repeat(60), &ex).is_ok());
        assert!(validar_nome("a\nb", &ex).is_err());
    }

    #[test]
    fn ida_e_volta_json() {
        let v = vec![
            BuscaSalva { nome: "a \"q\"".into(), modo: SearchMode::HexBytes, consulta: "FF D8".into(), embutida: false },
            BuscaSalva { nome: "ç".into(), modo: SearchMode::ValorCampo, consulta: "x;y".into(), embutida: false },
        ];
        let j = para_json(&v);
        assert_eq!(de_json(&j).unwrap(), v);
        // Embutidas não são gravadas.
        assert_eq!(de_json(&para_json(&embutidas())).unwrap(), vec![]);
        // BOM tolerado.
        assert_eq!(de_json(&format!("\u{FEFF}{j}")).unwrap(), v);
    }

    #[test]
    fn json_malformado() {
        assert!(de_json("{").is_err());
        assert!(de_json("").is_err());
        assert!(de_json("{\"versao\":1,\"buscas\":[{\"nome\":\"a\",\"modo\":\"zzz\",\"consulta\":\"q\"}]}").unwrap_err().contains("modo desconhecido"));
        assert!(de_json("{\"versao\":9,\"buscas\":[]}").is_err());
    }

    #[test]
    fn arquivo_ausente_malformado_e_gravacao() {
        let dir = std::env::temp_dir().join(format!("vfsa_buscas_teste_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let f = dir.join("sub").join(NOME_ARQUIVO);
        // Ausente: vazio e sem aviso.
        assert_eq!(carregar_de(&f), (vec![], None));
        // Grava criando a pasta e relê.
        let v = vec![usuario("minha")];
        gravar_em(&f, &v).unwrap();
        assert_eq!(carregar_de(&f), (v, None));
        // Malformado: vazio, com motivo, e o arquivo é preservado.
        std::fs::write(&f, "lixo").unwrap();
        let (l, e) = carregar_de(&f);
        assert!(l.is_empty());
        assert!(e.unwrap().contains("JSON inválido"));
        assert!(f.with_extension("invalido.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn estado_adiciona_e_remove() {
        let mut s = EstadoBuscas { usuario: vec![], caminho: None, dialogo: None };
        assert!(s.adicionar("uma", SearchMode::TextoBytes, "abc").is_ok());
        assert!(s.adicionar("uma", SearchMode::TextoBytes, "abc").is_err());
        assert!(s.adicionar("outra", SearchMode::TextoBytes, "  ").is_err());
        assert_eq!(s.todas().len(), 9);
        assert!(!s.remover("Lavf"));
        assert!(s.remover("uma"));
        assert_eq!(s.todas().len(), 8);
        assert!(s.gravar().is_ok()); // sem caminho: não faz nada
    }
}
