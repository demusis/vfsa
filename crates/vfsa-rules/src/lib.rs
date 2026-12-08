//! Perfis de verificação: árvores de regras avaliadas sobre a estrutura do
//! arquivo (`ParsedFile`) e sobre os metadados do MediaInfo (`MediaFacts`).
//!
//! Diferenças deliberadas em relação às políticas do MediaConch:
//! - toda regra termina em um de cinco estados, e "não aplicável" (alvo
//!   ausente, valor não comparável, MediaInfo indisponível) nunca se confunde
//!   com "passa" nem com "falha";
//! - comparações são tipadas: inteiros com inteiros, sem arredondamento;
//! - perfil inválido é erro de carga, com o nome da regra e o motivo.

mod avaliar;
mod carga;
mod escrita;
pub mod mediaconch;
mod seletor;

pub use avaliar::{avaliar, Documento, Estado, Evidencia, Resultado};
pub use escrita::{escrever, ItemTexto, PerfilTexto, RegraTexto, TipoTeste};
pub use seletor::Padrao;

use regex::Regex;
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub struct ErroPerfil(pub String);

impl fmt::Display for ErroPerfil {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ErroPerfil {}

#[derive(Debug, Clone)]
pub struct Perfil {
    pub nome: String,
    pub versao: String,
    pub descricao: String,
    /// Formatos (`ParsedFile::format`) a que o perfil se aplica; vazio = todos.
    pub aplica_a: Vec<String>,
    pub itens: Vec<Item>,
}

#[derive(Debug, Clone)]
pub enum Item {
    Grupo { nome: String, descricao: String, tipo: TipoGrupo, itens: Vec<Item> },
    Regra(Regra),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TipoGrupo {
    /// Todas as regras aplicáveis precisam passar.
    E,
    /// Basta uma passar.
    Ou,
}

/// O que uma regra não satisfeita representa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nivel {
    Erro,
    Aviso,
    Info,
}

#[derive(Debug, Clone)]
pub struct Regra {
    /// O que a regra examina, em termos neutros ("Software de edição nos metadados").
    pub nome: String,
    pub descricao: String,
    pub nivel: Nivel,
    pub teste: Teste,
    /// Frase do resultado quando a regra é satisfeita; vazio = frase padrão.
    pub se_passa: String,
    /// Frase do resultado quando a regra não é satisfeita; vazio = descrição automática.
    pub se_falha: String,
    /// Critério em palavras; vazio = frase gerada a partir do operador e do valor.
    pub criterio: String,
}

#[derive(Debug, Clone)]
pub enum Teste {
    Valor { alvo: Alvo, operador: Operador, esperado: Esperado, quantificador: Quantificador },
    /// O primeiro nó deve aparecer no arquivo antes do segundo.
    Ordem { primeiro: Padrao, segundo: Padrao },
    /// O parser não pode ter emitido nenhum destes códigos de diagnóstico.
    SemDiagnostico(Vec<String>),
    /// Regra que este motor não sabe avaliar; resulta em "não aplicável".
    Indisponivel(String),
}

#[derive(Debug, Clone)]
pub enum Alvo {
    /// Campo de nó estrutural: `moov/trak/tkhd@creation_time`.
    Campo { caminho: Padrao, campo: String },
    /// Nó estrutural: `moov/udta`.
    No(Padrao),
    /// Campo do MediaInfo: `Video[1].Height`; sem índice = todas as trilhas do tipo.
    MediaInfo { trilha: String, ocorrencia: Option<u32>, campo: String },
}

impl fmt::Display for Alvo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Alvo::Campo { caminho, campo } => write!(f, "{caminho}@{campo}"),
            Alvo::No(p) => write!(f, "{p}"),
            Alvo::MediaInfo { trilha, ocorrencia: Some(n), campo } => write!(f, "{trilha}[{n}].{campo}"),
            Alvo::MediaInfo { trilha, ocorrencia: None, campo } => write!(f, "{trilha}.{campo}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operador {
    Existe,
    NaoExiste,
    Igual,
    Diferente,
    Menor,
    MenorIgual,
    Maior,
    MaiorIgual,
    /// Texto, sem distinguir maiúsculas.
    ComecaCom,
    NaoComecaCom,
    Contem,
    NaoContem,
    /// Expressão regular (sintaxe do crate `regex`; use `(?i)` para ignorar maiúsculas).
    Regex,
    NaoRegex,
    Em,
    NaoEm,
}

impl Operador {
    pub fn nome(self) -> &'static str {
        use Operador::*;
        match self {
            Existe => "existe",
            NaoExiste => "nao_existe",
            Igual => "igual",
            Diferente => "diferente",
            Menor => "menor",
            MenorIgual => "menor_igual",
            Maior => "maior",
            MaiorIgual => "maior_igual",
            ComecaCom => "comeca_com",
            NaoComecaCom => "nao_comeca_com",
            Contem => "contem",
            NaoContem => "nao_contem",
            Regex => "regex",
            NaoRegex => "nao_regex",
            Em => "em",
            NaoEm => "nao_em",
        }
    }

    pub fn de_nome(s: &str) -> Option<Self> {
        use Operador::*;
        [Existe, NaoExiste, Igual, Diferente, Menor, MenorIgual, Maior, MaiorIgual, ComecaCom, NaoComecaCom, Contem, NaoContem, Regex, NaoRegex, Em, NaoEm]
            .into_iter()
            .find(|o| o.nome() == s)
    }
}

/// Como combinar os resultados quando o alvo casa com vários valores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quantificador {
    Todos,
    Algum,
}

#[derive(Debug, Clone)]
pub enum Esperado {
    Nenhum,
    Literal(Dado),
    Lista(Vec<Dado>),
    /// Valor lido de outro alvo do mesmo arquivo.
    De(Alvo),
    Regex(Regex),
}

/// Um valor comparável: sempre tem texto; `int` e `num` existem quando o
/// valor é (ou parece) numérico.
#[derive(Debug, Clone, PartialEq)]
pub struct Dado {
    pub texto: String,
    pub int: Option<i128>,
    pub num: Option<f64>,
}

impl Dado {
    pub fn de_texto(s: &str) -> Self {
        let t = s.trim();
        let parece_numero = t.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.'));
        let int = parece_numero.then(|| t.parse::<i128>().ok()).flatten();
        let num = parece_numero.then(|| t.parse::<f64>().ok().filter(|f| f.is_finite())).flatten();
        Dado { texto: s.to_string(), int, num }
    }

    pub fn de_int(v: i128) -> Self {
        Dado { texto: v.to_string(), int: Some(v), num: Some(v as f64) }
    }

    pub fn de_float(v: f64) -> Self {
        Dado { texto: v.to_string(), int: None, num: Some(v) }
    }

    pub fn igual(&self, o: &Dado) -> bool {
        match (self.int, o.int, self.num, o.num) {
            (Some(a), Some(b), _, _) => a == b,
            (_, _, Some(a), Some(b)) => a == b,
            _ => self.texto == o.texto,
        }
    }

    /// `None` se algum dos dois não for numérico.
    pub fn ordem(&self, o: &Dado) -> Option<std::cmp::Ordering> {
        match (self.int, o.int, self.num, o.num) {
            (Some(a), Some(b), _, _) => Some(a.cmp(&b)),
            (_, _, Some(a), Some(b)) => a.partial_cmp(&b),
            _ => None,
        }
    }
}

impl Perfil {
    /// Carrega um perfil em YAML. Ver `perfis/*.yaml` para o formato.
    pub fn de_yaml(texto: &str) -> Result<Perfil, ErroPerfil> {
        carga::de_yaml(texto)
    }
}

/// Perfis que acompanham o aplicativo.
pub fn embutidos() -> Vec<Perfil> {
    [
        include_str!("../perfis/indicios-edicao-isobmff.yaml"),
        include_str!("../perfis/integridade-estrutural.yaml"),
        include_str!("../perfis/indicios-edicao-riff.yaml"),
        include_str!("../perfis/integridade-riff.yaml"),
        include_str!("../perfis/indicios-edicao-ogg.yaml"),
        include_str!("../perfis/integridade-ogg.yaml"),
        include_str!("../perfis/indicios-edicao-matroska.yaml"),
        include_str!("../perfis/integridade-matroska.yaml"),
        include_str!("../perfis/integridade-dav.yaml"),
        include_str!("../perfis/indicios-edicao-mp3.yaml"),
        include_str!("../perfis/integridade-mp3.yaml"),
        include_str!("../perfis/indicios-edicao-jpeg.yaml"),
        include_str!("../perfis/integridade-jpeg.yaml"),
        include_str!("../perfis/integridade-ts.yaml"),
        include_str!("../perfis/integridade-ps.yaml"),
        include_str!("../perfis/indicios-edicao-png.yaml"),
        include_str!("../perfis/integridade-png.yaml"),
        include_str!("../perfis/indicios-edicao-flac.yaml"),
        include_str!("../perfis/integridade-flac.yaml"),
        include_str!("../perfis/integridade-amr.yaml"),
        include_str!("../perfis/integridade-adts.yaml"),
    ]
        .iter()
        .map(|t| Perfil::de_yaml(t).expect("perfil embutido inválido"))
        .collect()
}

#[cfg(test)]
mod tests;
