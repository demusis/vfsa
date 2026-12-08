//! Escrita de perfis em YAML, no formato que `carga.rs` lê, e a forma textual
//! de regras e perfis usada pelo editor da interface.
//!
//! A ida e volta é semântica: `Perfil::de_yaml(&escrever(p)?)` reconstrói o
//! mesmo perfil em memória, mas o que o tipo em memória não guarda não volta:
//! comentários; âncoras (`&editores` / `*editores` viram cópias do texto);
//! blocos dobrados (`>`) viram texto entre aspas com `\n`; um código único em
//! `sem_diagnostico` vira lista de um item; `nivel` e `grupo` omitidos voltam
//! explícitos; `valor` numérico volta como texto entre aspas. Este último não
//! muda nenhuma comparação (`Dado::de_texto` reconhece o número); só um real
//! de valor inteiro (`2.0`) volta como o inteiro `2`, igual a ele em toda
//! comparação. Itens de lista (`em`, `sem_diagnostico`) são um por linha no
//! editor: itens com quebra de linha ou só de espaços não se preservam.

use std::fmt::Write as _;

use crate::{Alvo, ErroPerfil, Esperado, Item, Nivel, Operador, Perfil, Quantificador, Regra, Teste, TipoGrupo};

impl Nivel {
    /// Nome no YAML.
    pub fn nome(self) -> &'static str {
        match self {
            Nivel::Erro => "erro",
            Nivel::Aviso => "aviso",
            Nivel::Info => "info",
        }
    }
}

/// O tipo de teste de uma regra, como o editor o escolhe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TipoTeste {
    /// Valor de um campo de nó da estrutura (`campo:`).
    Campo,
    /// Existência de um nó (`no:`).
    No,
    /// Valor informado pela MediaInfoLib (`mediainfo:`).
    MediaInfo,
    /// Um nó antes de outro (`ordem:`).
    Ordem,
    /// Códigos de diagnóstico que o leitor não pode ter emitido (`sem_diagnostico:`).
    Diagnostico,
}

/// Uma regra em forma de texto, campo a campo como no YAML. É o que o editor
/// manipula; `validar` a converte passando pelo mesmo código da carga.
#[derive(Debug, Clone, PartialEq)]
pub struct RegraTexto {
    pub nome: String,
    pub descricao: String,
    pub nivel: Nivel,
    pub se_passa: String,
    pub se_falha: String,
    pub criterio: String,
    pub tipo: TipoTeste,
    /// Caminho do nó (Campo, No, e o primeiro nó de Ordem) ou trilha do
    /// MediaInfo (`Video`, `Video[1]`).
    pub caminho: String,
    /// Nome do campo (Campo e MediaInfo).
    pub campo: String,
    /// Segundo nó de Ordem.
    pub segundo: String,
    pub operador: Operador,
    /// Valor literal, expressão regular, alvo de `valor_de`, ou lista (um
    /// por linha) para `em` / `nao_em` e para os códigos de diagnóstico.
    pub valor: String,
    /// `valor` é o alvo de onde ler o valor de referência (`valor_de`).
    pub valor_de: bool,
    pub quantificador: Quantificador,
}

impl Default for RegraTexto {
    fn default() -> Self {
        RegraTexto {
            nome: String::new(),
            descricao: String::new(),
            nivel: Nivel::Aviso,
            se_passa: String::new(),
            se_falha: String::new(),
            criterio: String::new(),
            tipo: TipoTeste::Campo,
            caminho: String::new(),
            campo: String::new(),
            segundo: String::new(),
            operador: Operador::Igual,
            valor: String::new(),
            valor_de: false,
            quantificador: Quantificador::Todos,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemTexto {
    Regra(RegraTexto),
    Grupo { nome: String, descricao: String, tipo: TipoGrupo, itens: Vec<ItemTexto> },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PerfilTexto {
    pub nome: String,
    pub versao: String,
    pub descricao: String,
    pub aplica_a: Vec<String>,
    pub itens: Vec<ItemTexto>,
}

/// Escreve o perfil em YAML. Falha só para regras que o motor não sabe
/// avaliar (importadas do MediaConch), que não têm forma em YAML.
pub fn escrever(p: &Perfil) -> Result<String, ErroPerfil> {
    Ok(PerfilTexto::de_perfil(p)?.yaml())
}

impl RegraTexto {
    /// O alvo como no YAML: `caminho@campo`, `caminho` ou `Trilha.Campo`.
    pub fn alvo(&self) -> String {
        let (c, f) = (&self.caminho, &self.campo);
        match self.tipo {
            TipoTeste::Campo => format!("{c}@{f}"),
            TipoTeste::MediaInfo => format!("{c}.{f}"),
            _ => c.clone(),
        }
    }

    /// Linhas de `valor` (listas e códigos), sem as só de espaços. Não se
    /// apara nada: há nomes com espaço significativo (o chunk RIFF `cue `).
    pub fn linhas(&self) -> Vec<&str> {
        self.valor.lines().filter(|l| !l.trim().is_empty()).collect()
    }

    pub fn de_regra(r: &Regra) -> Result<Self, ErroPerfil> {
        let mut t = RegraTexto {
            nome: r.nome.clone(),
            descricao: r.descricao.clone(),
            nivel: r.nivel,
            se_passa: r.se_passa.clone(),
            se_falha: r.se_falha.clone(),
            criterio: r.criterio.clone(),
            ..Default::default()
        };
        match &r.teste {
            Teste::Valor { alvo, operador, esperado, quantificador } => {
                match alvo {
                    Alvo::Campo { caminho, campo } => {
                        t.tipo = TipoTeste::Campo;
                        t.caminho = caminho.to_string();
                        t.campo = campo.clone();
                    }
                    Alvo::No(p) => {
                        t.tipo = TipoTeste::No;
                        t.caminho = p.to_string();
                    }
                    Alvo::MediaInfo { trilha, ocorrencia, campo } => {
                        t.tipo = TipoTeste::MediaInfo;
                        t.caminho = match ocorrencia {
                            Some(n) => format!("{trilha}[{n}]"),
                            None => trilha.clone(),
                        };
                        t.campo = campo.clone();
                    }
                }
                t.operador = *operador;
                t.quantificador = *quantificador;
                match esperado {
                    Esperado::Nenhum => {}
                    Esperado::Literal(d) => t.valor = d.texto.clone(),
                    Esperado::Lista(l) => t.valor = l.iter().map(|d| d.texto.as_str()).collect::<Vec<_>>().join("\n"),
                    Esperado::De(a) => {
                        t.valor = a.to_string();
                        t.valor_de = true;
                    }
                    Esperado::Regex(re) => t.valor = re.as_str().to_string(),
                }
            }
            Teste::Ordem { primeiro, segundo } => {
                t.tipo = TipoTeste::Ordem;
                t.caminho = primeiro.to_string();
                t.segundo = segundo.to_string();
            }
            Teste::SemDiagnostico(c) => {
                t.tipo = TipoTeste::Diagnostico;
                t.valor = c.join("\n");
            }
            Teste::Indisponivel(motivo) => {
                return Err(ErroPerfil(format!("regra '{}': não pode ser escrita em YAML ({motivo})", r.nome)))
            }
        }
        Ok(t)
    }

    /// Converte em `Regra` pelo mesmo caminho da carga de um arquivo. O erro
    /// vem sem o prefixo "regra '<nome>': ".
    pub fn validar(&self) -> Result<Regra, ErroPerfil> {
        let mut y = String::from("nome: x\nregras:\n");
        self.escrever_em(&mut y, 2);
        let prefixo = format!("regra '{}': ", self.nome);
        let p = Perfil::de_yaml(&y).map_err(|e| ErroPerfil(e.0.strip_prefix(&prefixo).map(str::to_string).unwrap_or(e.0)))?;
        match p.itens.into_iter().next() {
            Some(Item::Regra(r)) => Ok(r),
            _ => Err(ErroPerfil("a entrada não é uma regra".into())),
        }
    }

    fn pares(&self) -> Vec<(&'static str, Val<'_>)> {
        let mut v = vec![("nome", Val::Esc(texto(&self.nome)))];
        for (k, s) in [("descricao", &self.descricao)] {
            if !s.is_empty() {
                v.push((k, Val::Esc(texto(s))));
            }
        }
        v.push(("nivel", Val::Esc(self.nivel.nome().into())));
        for (k, s) in [("se_passa", &self.se_passa), ("se_falha", &self.se_falha), ("criterio", &self.criterio)] {
            if !s.is_empty() {
                v.push((k, Val::Esc(texto(s))));
            }
        }
        match self.tipo {
            TipoTeste::Ordem => {
                v.push(("ordem", Val::Esc(lista_fluxo(&[&self.caminho, &self.segundo]))));
            }
            TipoTeste::Diagnostico => v.push(("sem_diagnostico", Val::Esc(lista_fluxo(&self.linhas())))),
            TipoTeste::Campo | TipoTeste::No | TipoTeste::MediaInfo => {
                let chave = match self.tipo {
                    TipoTeste::Campo => "campo",
                    TipoTeste::No => "no",
                    _ => "mediainfo",
                };
                v.push((chave, Val::Esc(aspas(&self.alvo()))));
                v.push(("operador", Val::Esc(self.operador.nome().into())));
                match self.operador {
                    Operador::Existe | Operador::NaoExiste => {}
                    Operador::Em | Operador::NaoEm => v.push(("valor", Val::Bloco(self.linhas().iter().map(|l| aspas(l)).collect()))),
                    _ if self.valor_de => v.push(("valor_de", Val::Esc(aspas(&self.valor)))),
                    _ => v.push(("valor", Val::Esc(aspas(&self.valor)))),
                }
                if self.quantificador == Quantificador::Algum {
                    v.push(("quantificador", Val::Esc("algum".into())));
                }
            }
        }
        v
    }

    fn escrever_em(&self, out: &mut String, ind: usize) {
        emitir(out, ind, self.pares());
    }
}

impl ItemTexto {
    pub fn de_item(i: &Item) -> Result<Self, ErroPerfil> {
        Ok(match i {
            Item::Regra(r) => ItemTexto::Regra(RegraTexto::de_regra(r)?),
            Item::Grupo { nome, descricao, tipo, itens } => ItemTexto::Grupo {
                nome: nome.clone(),
                descricao: descricao.clone(),
                tipo: *tipo,
                itens: itens.iter().map(ItemTexto::de_item).collect::<Result<_, _>>()?,
            },
        })
    }

    fn escrever_em(&self, out: &mut String, ind: usize) {
        match self {
            ItemTexto::Regra(r) => r.escrever_em(out, ind),
            ItemTexto::Grupo { nome, descricao, tipo, itens } => {
                let mut v = vec![("nome", Val::Esc(texto(nome)))];
                if !descricao.is_empty() {
                    v.push(("descricao", Val::Esc(texto(descricao))));
                }
                v.push(("grupo", Val::Esc(if *tipo == TipoGrupo::Ou { "ou" } else { "e" }.into())));
                v.push(("itens", Val::Itens(itens)));
                emitir(out, ind, v);
            }
        }
    }
}

impl PerfilTexto {
    pub fn de_perfil(p: &Perfil) -> Result<Self, ErroPerfil> {
        Ok(PerfilTexto {
            nome: p.nome.clone(),
            versao: p.versao.clone(),
            descricao: p.descricao.clone(),
            aplica_a: p.aplica_a.clone(),
            itens: p.itens.iter().map(ItemTexto::de_item).collect::<Result<_, _>>()?,
        })
    }

    pub fn yaml(&self) -> String {
        let mut o = String::from("# Perfil de verificação do VFSA (formato descrito no guia de uso, em \"Perfis de verificação\").\n\n");
        let _ = writeln!(o, "nome: {}", texto(&self.nome));
        if !self.versao.is_empty() {
            let _ = writeln!(o, "versao: {}", aspas(&self.versao));
        }
        if !self.descricao.is_empty() {
            let _ = writeln!(o, "descricao: {}", texto(&self.descricao));
        }
        if !self.aplica_a.is_empty() {
            let v: Vec<&str> = self.aplica_a.iter().map(String::as_str).collect();
            let _ = writeln!(o, "aplica_a: {}", lista_fluxo(&v));
        }
        if self.itens.is_empty() {
            o.push_str("\nregras: []\n");
        } else {
            o.push_str("\nregras:\n");
        }
        for (n, i) in self.itens.iter().enumerate() {
            if n > 0 {
                o.push('\n');
            }
            i.escrever_em(&mut o, 2);
        }
        o
    }

    /// Converte em `Perfil` pelo mesmo caminho da carga de um arquivo.
    pub fn validar(&self) -> Result<Perfil, ErroPerfil> {
        Perfil::de_yaml(&self.yaml())
    }
}

// ---------------------------------------------------------------------------
// Emissão
// ---------------------------------------------------------------------------

enum Val<'a> {
    /// Escalar ou lista em fluxo, já formatado.
    Esc(String),
    /// Lista em bloco de escalares já formatados.
    Bloco(Vec<String>),
    Itens(&'a [ItemTexto]),
}

/// Uma entrada de lista: `- chave: valor` na coluna `ind`, demais chaves alinhadas.
fn emitir(out: &mut String, ind: usize, pares: Vec<(&'static str, Val<'_>)>) {
    let dentro = " ".repeat(ind + 2);
    for (n, (k, v)) in pares.into_iter().enumerate() {
        if n == 0 {
            let _ = write!(out, "{}- {k}:", " ".repeat(ind));
        } else {
            let _ = write!(out, "{dentro}{k}:");
        }
        match v {
            Val::Esc(s) => {
                let _ = writeln!(out, " {s}");
            }
            Val::Bloco(l) if l.is_empty() => out.push_str(" []\n"),
            Val::Bloco(l) => {
                out.push('\n');
                for x in l {
                    let _ = writeln!(out, "{dentro}  - {x}");
                }
            }
            Val::Itens(l) if l.is_empty() => out.push_str(" []\n"),
            Val::Itens(l) => {
                out.push('\n');
                for i in l {
                    i.escrever_em(out, ind + 4);
                }
            }
        }
    }
}

const RESERVADAS: [&str; 10] = ["true", "false", "yes", "no", "on", "off", "null", "~", "y", "n"];

/// Texto em prosa: sem aspas quando o YAML o lê sem ambiguidade, entre aspas
/// (com escapes) nos demais casos.
fn texto(s: &str) -> String {
    if plano_seguro(s) {
        s.to_string()
    } else {
        aspas(s)
    }
}

fn plano_seguro(s: &str) -> bool {
    let Some(c0) = s.chars().next() else { return false };
    if s.trim() != s || "-?:,[]{}#&*!|>'\"%@`+.".contains(c0) || c0.is_ascii_digit() {
        return false;
    }
    if s.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{FEFF}')) {
        return false;
    }
    if s.contains(": ") || s.contains(" #") || s.ends_with(':') {
        return false;
    }
    !RESERVADAS.contains(&s.to_ascii_lowercase().as_str())
}

/// Item de lista em fluxo sem aspas: só palavras simples (`ISO-BMFF`, `moov/udta`).
fn palavra(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))
        && !RESERVADAS.contains(&s.to_ascii_lowercase().as_str())
}

fn lista_fluxo(itens: &[&str]) -> String {
    let v: Vec<String> = itens.iter().map(|s| if palavra(s) { s.to_string() } else { aspas(s) }).collect();
    format!("[{}]", v.join(", "))
}

/// Escalar entre aspas duplas, em uma linha.
fn aspas(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            '\r' => o.push_str("\\r"),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{FEFF}') => {
                let _ = write!(o, "\\u{:04X}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

#[cfg(test)]
mod testes {
    use super::*;

    fn igual(a: &Perfil, b: &Perfil) -> bool {
        format!("{a:?}") == format!("{b:?}")
    }

    #[test]
    fn ida_e_volta_de_todos_os_embutidos() {
        let embutidos = crate::embutidos();
        assert!(embutidos.len() >= 20);
        for p in &embutidos {
            let y = escrever(p).unwrap();
            let q = Perfil::de_yaml(&y).unwrap_or_else(|e| panic!("{}: {e}\n{y}", p.nome));
            let (a, b) = (format!("{p:?}"), format!("{q:?}"));
            let i = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            let ini = a.floor_char_boundary(i.saturating_sub(150));
            assert!(a == b, "ida e volta de '{}' mudou o perfil:\n{}\n---\n{}", p.nome, &a[ini..a.floor_char_boundary(i + 100)], &b[b.floor_char_boundary(ini)..b.floor_char_boundary(i + 100)]);
            // Saída estável: escrever de novo dá o mesmo texto.
            assert_eq!(escrever(&q).unwrap(), y);
        }
    }

    #[test]
    fn textos_dificeis_voltam_intactos() {
        let dificeis = [
            "aspas \"duplas\" e 'simples'",
            "dois-pontos: no meio",
            "termina em dois-pontos:",
            "# começa com cerquilha",
            "tem # cerquilha",
            "linha 1\nlinha 2\n",
            "acentuação: ção, ã, é, ü, ©too",
            "  espaços nas pontas  ",
            "barra \\ invertida e \\n literal",
            "tab\taqui e \r retorno",
            "- parece item",
            "yes",
            "Null",
            "0",
            "-12",
            "1.5",
            "0x1F",
            "*alias",
            "&ancora",
            "{chaves}",
            "[colchetes]",
            "@arroba",
            "`crase`",
            "!etiqueta",
            "%diretiva",
            "| barra",
            "> maior",
            "",
            "controle \u{1} \u{85} \u{2028} \u{FEFF}",
            "Nada a apontar.",
        ];
        for s in dificeis {
            let r = RegraTexto {
                nome: s.to_string(),
                descricao: s.to_string(),
                se_passa: s.to_string(),
                se_falha: s.to_string(),
                criterio: s.to_string(),
                caminho: "moov".into(),
                campo: "x".into(),
                valor: s.to_string(),
                ..Default::default()
            };
            let p = PerfilTexto {
                nome: s.to_string(),
                versao: s.to_string(),
                descricao: s.to_string(),
                aplica_a: vec![s.to_string(), "ISO-BMFF".into()],
                itens: vec![ItemTexto::Regra(r)],
            };
            let q = p.validar().unwrap_or_else(|e| panic!("{s:?}: {e}\n{}", p.yaml()));
            assert_eq!(q.nome, s);
            assert_eq!(q.versao, s);
            assert_eq!(q.aplica_a, [s, "ISO-BMFF"]);
            let Item::Regra(r) = &q.itens[0] else { panic!() };
            assert_eq!((r.nome.as_str(), r.descricao.as_str(), r.se_passa.as_str()), (s, s, s));
            assert_eq!((r.se_falha.as_str(), r.criterio.as_str()), (s, s));
            let Teste::Valor { esperado: Esperado::Literal(d), .. } = &r.teste else { panic!() };
            assert_eq!(d.texto, s);
        }
        // Prosa simples fica sem aspas; o resto, entre aspas.
        assert_eq!(texto("Nada a apontar."), "Nada a apontar.");
        assert_eq!(texto("a: b"), "\"a: b\"");
        assert_eq!(texto("linha\n"), "\"linha\\n\"");
    }

    fn regra_de(yaml: &str) -> Regra {
        let p = Perfil::de_yaml(&format!("nome: t\nregras:\n  - nome: r\n{yaml}")).unwrap();
        let Item::Regra(r) = p.itens.into_iter().next().unwrap() else { panic!() };
        r
    }

    #[test]
    fn todas_as_formas_de_teste() {
        for y in [
            "    campo: \"moov/trak[2]/tkhd@creation_time\"\n    operador: maior\n    valor: 0\n    quantificador: algum\n",
            "    no: \"**/udta\"\n    operador: nao_existe\n",
            "    mediainfo: \"Video[1].Height\"\n    operador: em\n    valor: [720, \"1080\", a b]\n",
            "    mediainfo: \"General.Format\"\n    operador: igual\n    valor_de: \"moov/ftyp@major_brand\"\n",
            "    campo: \"a@b\"\n    operador: igual\n    valor_de: \"Video.Width\"\n",
            "    campo: \"a@b\"\n    operador: regex\n    valor: \"(?i)^x\\\\d+$\"\n",
            "    campo: \"a@b\"\n    operador: igual\n    valor: 2.5\n",
            "    ordem: [mdat, moov]\n",
            "    sem_diagnostico: UM_CODIGO\n",
            "    sem_diagnostico: [A, B]\n    nivel: info\n",
        ] {
            let r = regra_de(y);
            let t = RegraTexto::de_regra(&r).unwrap();
            let r2 = t.validar().unwrap();
            assert_eq!(format!("{r:?}"), format!("{r2:?}"), "{y}");
        }
    }

    #[test]
    fn grupos_aninhados_sao_preservados() {
        let y = "nome: g\nregras:\n  - nome: externo\n    grupo: ou\n    itens:\n      - nome: a\n        no: x\n        operador: existe\n      - nome: interno\n        itens:\n          - nome: b\n            no: y\n            operador: nao_existe\n";
        let p = Perfil::de_yaml(y).unwrap();
        let q = Perfil::de_yaml(&escrever(&p).unwrap()).unwrap();
        assert!(igual(&p, &q));
    }

    #[test]
    fn erros_de_validacao_sem_prefixo() {
        let r = RegraTexto { nome: "r".into(), caminho: "moov".into(), campo: "x".into(), operador: Operador::Regex, valor: "(".into(), ..Default::default() };
        let e = r.validar().unwrap_err().0;
        assert!(e.starts_with("expressão regular inválida"), "{e}");
        let r = RegraTexto { operador: Operador::Em, valor: "\n  \n".into(), ..r };
        assert!(r.validar().unwrap_err().0.contains("lista não vazia"));
        let r = RegraTexto { tipo: TipoTeste::No, caminho: "a[0]".into(), operador: Operador::Existe, ..r };
        assert!(r.validar().unwrap_err().0.contains("índice"));
    }

    #[test]
    fn indisponivel_nao_se_escreve() {
        let r = Regra {
            nome: "mmt".into(),
            descricao: String::new(),
            nivel: Nivel::Erro,
            teste: Teste::Indisponivel("não suportada".into()),
            se_passa: String::new(),
            se_falha: String::new(),
            criterio: String::new(),
        };
        assert!(RegraTexto::de_regra(&r).unwrap_err().0.contains("mmt"));
    }

    #[test]
    fn nomes_de_nivel() {
        assert_eq!([Nivel::Erro, Nivel::Aviso, Nivel::Info].map(Nivel::nome), ["erro", "aviso", "info"]);
    }
}
