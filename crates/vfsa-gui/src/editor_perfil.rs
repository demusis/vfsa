//! Editor de perfis de verificação: janela própria com a lista de regras à
//! esquerda, o formulário da regra no centro e a prévia ao vivo (a regra
//! avaliada contra o arquivo ativo) à direita. Cada alteração reconstrói a
//! regra e a valida pelo mesmo código da carga de um arquivo YAML.
//!
//! O perfil só é gravado em arquivo `.yaml` escolhido pelo usuário (nunca na
//! pasta de um arquivo em análise) e, salvo, entra na lista de perfis
//! carregados como se tivesse sido carregado pelo menu.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{self, Id, RichText, TextEdit, Ui};
use vfsa_core::{Node, ParsedFile, Severity, Value};
use vfsa_rules::{ItemTexto, Nivel, Operador, Padrao, Perfil, PerfilTexto, Quantificador, RegraTexto, Resultado, TipoGrupo, TipoTeste};

use crate::app::{active_doc, AppState};
use crate::avaliacao;
use crate::document::{format_offset, Loaded, Panel};
use crate::panels::{cor_estado, cor_severidade, mono};

/// Acima deste número de nós a prévia é avaliada só por botão.
const LIMITE_PREVIA_AUTOMATICA: usize = 200_000;

const AJUDA_CAMINHO: &str = "Caminho do nó, como na Estrutura (ex.: moov/trak/tkhd). \
`trak[2]` casa só com a segunda trilha; `trak` sem índice casa com todas; \
`*` casa com qualquer nome (`SOF*`: nomes que começam com SOF); `**` casa com qualquer número de níveis.";

const LIMITES: &str = "Grupos: as regras de um grupo são editadas normalmente e novos grupos \
começam com uma regra; mover uma regra para dentro ou para fora de um grupo exige editar o YAML. \
Comentários e âncoras de um YAML escrito à mão não são preservados ao salvar.";

// ---------------------------------------------------------------------------
// Rótulos e sugestões (lógica pura, testada)
// ---------------------------------------------------------------------------

pub const NIVEIS: [Nivel; 3] = [Nivel::Erro, Nivel::Aviso, Nivel::Info];

/// Nível na interface: os mesmos nomes dos estados da aba Perfis.
pub fn rotulo_nivel(n: Nivel) -> &'static str {
    match n {
        Nivel::Erro => "Falha",
        Nivel::Aviso => "Indício",
        Nivel::Info => "Observação",
    }
}

fn dica_nivel(n: Nivel) -> &'static str {
    match n {
        Nivel::Erro => "Defeito de integridade da estrutura (no YAML: erro).",
        Nivel::Aviso => "Traço que costuma acompanhar edição ou reprocessamento; ponto a examinar (no YAML: aviso).",
        Nivel::Info => "Característica a considerar, de pouco peso isolado (no YAML: info).",
    }
}

pub fn rotulo_operador(o: Operador) -> &'static str {
    use Operador::*;
    match o {
        Existe => "existe",
        NaoExiste => "não existe",
        Igual => "é igual a",
        Diferente => "é diferente de",
        Menor => "é menor que",
        MenorIgual => "é menor ou igual a",
        Maior => "é maior que",
        MaiorIgual => "é maior ou igual a",
        ComecaCom => "começa com",
        NaoComecaCom => "não começa com",
        Contem => "contém",
        NaoContem => "não contém",
        Regex => "corresponde à expressão regular",
        NaoRegex => "não corresponde à expressão regular",
        Em => "pertence ao conjunto",
        NaoEm => "não pertence ao conjunto",
    }
}

pub const TIPOS: [TipoTeste; 5] = [TipoTeste::Campo, TipoTeste::No, TipoTeste::MediaInfo, TipoTeste::Ordem, TipoTeste::Diagnostico];

pub fn rotulo_tipo(t: TipoTeste) -> &'static str {
    match t {
        TipoTeste::Campo => "Campo de um nó",
        TipoTeste::No => "Existência de um nó",
        TipoTeste::MediaInfo => "Valor do MediaInfo",
        TipoTeste::Ordem => "Ordem entre dois nós",
        TipoTeste::Diagnostico => "Diagnóstico do leitor da estrutura",
    }
}

/// Tipo do valor examinado, para oferecer só os operadores que fazem sentido.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TipoValor {
    Numero,
    Texto,
    /// Desconhecido (ou texto que pode ser número, como no MediaInfo).
    Qualquer,
}

pub fn tipo_de_valor(v: &Value) -> TipoValor {
    match v {
        Value::UInt(_) | Value::Int(_) | Value::Float(_) => TipoValor::Numero,
        Value::Text(_) | Value::Bytes(_) => TipoValor::Texto,
    }
}

pub fn operadores_validos(tipo: TipoTeste, tv: TipoValor) -> Vec<Operador> {
    use Operador::*;
    match tipo {
        TipoTeste::No => vec![Existe, NaoExiste],
        TipoTeste::Ordem | TipoTeste::Diagnostico => vec![],
        TipoTeste::Campo | TipoTeste::MediaInfo => match tv {
            TipoValor::Numero => vec![Igual, Diferente, Menor, MenorIgual, Maior, MaiorIgual, Em, NaoEm, Existe, NaoExiste],
            TipoValor::Texto => {
                vec![Igual, Diferente, ComecaCom, NaoComecaCom, Contem, NaoContem, Regex, NaoRegex, Em, NaoEm, Existe, NaoExiste]
            }
            TipoValor::Qualquer => vec![
                Igual, Diferente, Menor, MenorIgual, Maior, MaiorIgual, ComecaCom, NaoComecaCom, Contem, NaoContem, Regex,
                NaoRegex, Em, NaoEm, Existe, NaoExiste,
            ],
        },
    }
}

/// `moov/trak[2]/tkhd` -> `moov/trak/tkhd`: todos os nós deste tipo.
pub fn generalizar(caminho: &str) -> String {
    caminho
        .split('/')
        .map(|s| match s.strip_suffix(']').and_then(|x| x.rsplit_once('[')) {
            Some((nome, idx)) if !nome.is_empty() && idx.chars().all(|c| c.is_ascii_digit()) => nome,
            _ => s,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// O que a regra examina, em minúsculas ("o campo x de moov/mvhd").
fn sujeito(r: &RegraTexto) -> String {
    match r.tipo {
        TipoTeste::Campo => format!("o campo {} de {}", r.campo, r.caminho),
        TipoTeste::MediaInfo => format!("o campo {} do MediaInfo ({})", r.campo, r.caminho),
        _ => format!("o nó {}", r.caminho),
    }
}

fn maiuscula(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(p) => p.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

fn entre_aspas(s: &str) -> String {
    format!("\"{s}\"")
}

/// Afirmação e negação de cada operador, para as frases de resultado.
fn par_operador(o: Operador) -> (&'static str, &'static str) {
    use Operador::*;
    match o {
        Igual => ("é igual a", "não é igual a"),
        Diferente => ("é diferente de", "é igual a"),
        Menor => ("é menor que", "não é menor que"),
        MenorIgual => ("é menor ou igual a", "é maior que"),
        Maior => ("é maior que", "não é maior que"),
        MaiorIgual => ("é maior ou igual a", "é menor que"),
        ComecaCom => ("começa com", "não começa com"),
        NaoComecaCom => ("não começa com", "começa com"),
        Contem => ("contém", "não contém"),
        NaoContem => ("não contém", "contém"),
        Regex => ("corresponde à expressão", "não corresponde à expressão"),
        NaoRegex => ("não corresponde à expressão", "corresponde à expressão"),
        Em => ("é um de:", "não é nenhum de:"),
        NaoEm => ("não é nenhum de:", "é um de:"),
        Existe => ("existe", "não existe"),
        NaoExiste => ("não existe", "existe"),
    }
}

/// Frases sugeridas (`se_passa`, `se_falha`), geradas do critério.
pub fn sugerir_frases(r: &RegraTexto) -> (String, String) {
    let lista = || r.linhas().iter().map(|l| entre_aspas(l)).collect::<Vec<_>>().join(", ");
    match r.tipo {
        TipoTeste::Ordem => (
            format!("O nó {} vem antes de {}.", r.caminho, r.segundo),
            format!("O nó {} não vem antes de {}.", r.caminho, r.segundo),
        ),
        TipoTeste::Diagnostico => {
            let c = r.linhas().join(", ");
            (format!("O leitor da estrutura não registrou {c}."), format!("O leitor da estrutura registrou {c}."))
        }
        _ => {
            let s = sujeito(r);
            match r.operador {
                Operador::Existe => (format!("{} está presente.", maiuscula(&s)), format!("{} não foi encontrado.", maiuscula(&s))),
                Operador::NaoExiste => (format!("{} não está presente.", maiuscula(&s)), format!("{} está presente.", maiuscula(&s))),
                op => {
                    let v = if r.valor_de {
                        format!("o valor de {}", r.valor)
                    } else if matches!(op, Operador::Em | Operador::NaoEm) {
                        lista()
                    } else {
                        entre_aspas(&r.valor)
                    };
                    let (sim, nao) = par_operador(op);
                    // "igual a o valor de" -> "igual ao valor de".
                    let contrai = |t: String| t.replace(" a o valor de ", " ao valor de ").replace(" de o valor de ", " do valor de ");
                    let (p, f) = match r.quantificador {
                        Quantificador::Todos => (format!("{} {sim} {v}.", maiuscula(&s)), format!("{} {nao} {v}.", maiuscula(&s))),
                        Quantificador::Algum => {
                            (format!("Em ao menos uma ocorrência, {s} {sim} {v}."), format!("Em nenhuma ocorrência {s} {sim} {v}."))
                        }
                    };
                    (contrai(p), contrai(f))
                }
            }
        }
    }
}

/// Nome sugerido para uma regra nova.
pub fn sugerir_nome(r: &RegraTexto) -> String {
    match (r.tipo, r.operador) {
        (TipoTeste::Campo, _) => format!("{} em {}", r.campo, r.caminho),
        (TipoTeste::MediaInfo, _) => format!("{} ({}, MediaInfo)", r.campo, r.caminho),
        (TipoTeste::No, Operador::NaoExiste) => format!("Ausência de {}", r.caminho),
        (TipoTeste::No, _) => format!("Presença de {}", r.caminho),
        (TipoTeste::Ordem, _) => format!("{} antes de {}", r.caminho, r.segundo),
        (TipoTeste::Diagnostico, _) => "Diagnósticos do leitor".to_string(),
    }
}

/// Nome de arquivo sugerido a partir do nome do perfil.
pub fn nome_de_arquivo(nome: &str) -> String {
    let s: String = nome.trim().chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '-' } else { c }).collect();
    let s = s.trim_matches(['.', ' ']);
    format!("{}.yaml", if s.is_empty() { "perfil" } else { s })
}

/// Formatos oferecidos: os dos perfis carregados, os do próprio perfil e o do arquivo ativo.
pub fn formatos_conhecidos<'a>(fontes: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for f in fontes {
        if !f.is_empty() && f != "desconhecido" && !v.iter().any(|x| x.eq_ignore_ascii_case(f)) {
            v.push(f.to_string());
        }
    }
    v
}

/// Onde mostrar um erro de validação.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Onde {
    Nome,
    Caminho,
    Campo,
    Operador,
    Valor,
    Geral,
}

pub fn onde_erro(msg: &str, r: &RegraTexto) -> Onde {
    let min = msg.to_lowercase();
    let tem = |s: &str| min.contains(s);
    if tem("nome à regra") {
        Onde::Nome
    } else if r.valor_de && !r.valor.is_empty() && tem(&r.valor) {
        Onde::Valor
    } else if tem("expressão regular") || tem("'valor'") || tem("valor_de") || tem("sem_diagnostico") {
        Onde::Valor
    } else if tem("operador") {
        Onde::Operador
    } else if tem("caminho@campo") || tem("trilha.campo") {
        if r.campo.trim().is_empty() {
            Onde::Campo
        } else {
            Onde::Caminho
        }
    } else if tem("caminho '") || tem("'ordem'") {
        Onde::Caminho
    } else {
        Onde::Geral
    }
}

// ---------------------------------------------------------------------------
// Estado
// ---------------------------------------------------------------------------

/// Uma regra no editor: o texto e o que o editor sabe dela.
#[derive(Clone)]
pub struct RegraEd {
    pub r: RegraTexto,
    /// Nome e frases ainda acompanham o critério.
    nome_auto: bool,
    frases_auto: bool,
    /// Caminho exato do nó de onde a regra foi criada, quando tem índices
    /// (permite alternar entre "este nó" e "todos os nós deste tipo").
    no_exato: Option<String>,
    /// Tipo do valor, quando a regra nasceu de um campo.
    tipo_valor: Option<TipoValor>,
    /// (id do documento, alvo, tipo) inferido no arquivo ativo.
    tipo_cache: Option<(u64, String, TipoValor)>,
    validacao: Option<(RegraTexto, Result<(), String>)>,
}

impl RegraEd {
    fn existente(r: RegraTexto) -> Self {
        RegraEd { r, nome_auto: false, frases_auto: false, no_exato: None, tipo_valor: None, tipo_cache: None, validacao: None }
    }

    fn nova(r: RegraTexto, no_exato: Option<String>, tipo_valor: Option<TipoValor>) -> Self {
        let mut e = RegraEd {
            nome_auto: true,
            frases_auto: true,
            no_exato: no_exato.filter(|c| c.contains('[')),
            tipo_valor,
            ..RegraEd::existente(r)
        };
        e.atualizar_auto();
        e
    }

    fn em_branco() -> Self {
        let mut e = RegraEd::existente(RegraTexto { nome: "Nova regra".into(), ..Default::default() });
        e.frases_auto = true;
        e
    }

    fn atualizar_auto(&mut self) {
        if self.nome_auto {
            self.r.nome = sugerir_nome(&self.r);
        }
        if self.frases_auto {
            (self.r.se_passa, self.r.se_falha) = sugerir_frases(&self.r);
        }
    }

    /// Valida pelo código da carga; o resultado fica guardado até o texto mudar.
    pub fn validar(&mut self) -> Result<(), String> {
        match &self.validacao {
            Some((r, v)) if *r == self.r => v.clone(),
            _ => {
                let v = if self.r.nome.trim().is_empty() {
                    Err("Dê um nome à regra: é o que aparece na aba Perfis.".to_string())
                } else {
                    self.r.validar().map(|_| ()).map_err(|e| maiuscula(&e.0))
                };
                self.validacao = Some((self.r.clone(), v.clone()));
                v
            }
        }
    }
}

/// Regra pré-preenchida a partir de um campo do nó (Propriedades).
pub fn regra_de_campo(no: &Node, campo: usize) -> Option<RegraEd> {
    let f = no.fields.get(campo)?;
    let r = RegraTexto {
        tipo: TipoTeste::Campo,
        caminho: no.path.clone(),
        campo: f.name.clone(),
        operador: Operador::Igual,
        valor: f.value.to_string(),
        ..Default::default()
    };
    Some(RegraEd::nova(r, Some(no.path.clone()), Some(tipo_de_valor(&f.value))))
}

/// Regra "este nó deve (ou não deve) existir".
pub fn regra_de_no(no: &Node, existe: bool) -> RegraEd {
    let r = RegraTexto {
        tipo: TipoTeste::No,
        caminho: no.path.clone(),
        operador: if existe { Operador::Existe } else { Operador::NaoExiste },
        ..Default::default()
    };
    RegraEd::nova(r, Some(no.path.clone()), None)
}

#[derive(Clone)]
enum NoEd {
    Regra(RegraEd),
    Grupo { nome: String, descricao: String, tipo: TipoGrupo, itens: Vec<NoEd> },
}

impl NoEd {
    fn de_texto(i: ItemTexto) -> NoEd {
        match i {
            ItemTexto::Regra(r) => NoEd::Regra(RegraEd::existente(r)),
            ItemTexto::Grupo { nome, descricao, tipo, itens } => {
                NoEd::Grupo { nome, descricao, tipo, itens: itens.into_iter().map(NoEd::de_texto).collect() }
            }
        }
    }

    fn texto(&self) -> ItemTexto {
        match self {
            NoEd::Regra(e) => ItemTexto::Regra(e.r.clone()),
            NoEd::Grupo { nome, descricao, tipo, itens } => ItemTexto::Grupo {
                nome: nome.clone(),
                descricao: descricao.clone(),
                tipo: *tipo,
                itens: itens.iter().map(NoEd::texto).collect(),
            },
        }
    }

    fn nome(&self) -> &str {
        match self {
            NoEd::Regra(e) => &e.r.nome,
            NoEd::Grupo { nome, .. } => nome,
        }
    }

    /// Primeiro erro de validação (de regra) neste item ou abaixo dele.
    fn primeiro_erro(&mut self) -> Option<(String, String)> {
        match self {
            NoEd::Regra(e) => e.validar().err().map(|m| (e.r.nome.clone(), m)),
            NoEd::Grupo { itens, .. } => itens.iter_mut().find_map(NoEd::primeiro_erro),
        }
    }
}

fn lista_mut<'a>(itens: &'a mut Vec<NoEd>, pai: &[usize]) -> Option<&'a mut Vec<NoEd>> {
    let mut l = itens;
    for &i in pai {
        l = match l.get_mut(i)? {
            NoEd::Grupo { itens, .. } => itens,
            NoEd::Regra(_) => return None,
        };
    }
    Some(l)
}

fn no_mut<'a>(itens: &'a mut Vec<NoEd>, caminho: &[usize]) -> Option<&'a mut NoEd> {
    let (ult, pai) = caminho.split_last()?;
    lista_mut(itens, pai)?.get_mut(*ult)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    NovaRegra,
    NovoGrupo,
    Subir,
    Descer,
    Duplicar,
    Remover,
}

/// O perfil aberto no editor.
pub struct Edicao {
    nome: String,
    versao: String,
    descricao: String,
    aplica_a: Vec<String>,
    itens: Vec<NoEd>,
    /// Arquivo `.yaml` de onde veio (perfil do usuário); `None` = novo ou cópia.
    origem: Option<PathBuf>,
    /// O que está gravado (para saber se há alterações não salvas).
    salvo: PerfilTexto,
    sel: Option<Vec<usize>>,
    /// Último item removido, com sua posição.
    removido: Option<(Vec<usize>, NoEd)>,
    /// (é erro, texto) mostrado no rodapé.
    mensagem: Option<(bool, String)>,
    /// (id do documento, item avaliado, resultado).
    previa: Option<(u64, ItemTexto, Result<Resultado, String>)>,
}

impl Edicao {
    fn nova(formato: Option<&str>, itens: Vec<NoEd>) -> Self {
        let aplica_a = formatos_conhecidos(formato);
        Edicao {
            nome: "Novo perfil".into(),
            versao: "1".into(),
            descricao: String::new(),
            aplica_a,
            sel: (!itens.is_empty()).then(|| vec![0]),
            itens,
            origem: None,
            salvo: PerfilTexto::default(),
            removido: None,
            mensagem: None,
            previa: None,
        }
    }

    /// Abre um perfil carregado. Sem `origem`, é uma cópia (nome com "(cópia)").
    fn de_perfil(p: &Perfil, origem: Option<PathBuf>, sel: &[u32]) -> Result<Self, String> {
        let t = PerfilTexto::de_perfil(p).map_err(|e| e.0)?;
        let mut e = Edicao {
            nome: t.nome.clone(),
            versao: t.versao.clone(),
            descricao: t.descricao.clone(),
            aplica_a: t.aplica_a.clone(),
            itens: t.itens.iter().cloned().map(NoEd::de_texto).collect(),
            salvo: if origem.is_some() { t } else { PerfilTexto::default() },
            origem,
            sel: None,
            removido: None,
            mensagem: None,
            previa: None,
        };
        if e.origem.is_none() {
            e.nome.push_str(" (cópia)");
        }
        let sel: Vec<usize> = sel.iter().map(|i| *i as usize).collect();
        e.sel = if !sel.is_empty() && no_mut(&mut e.itens, &sel).is_some() {
            Some(sel)
        } else {
            (!e.itens.is_empty()).then(|| vec![0])
        };
        Ok(e)
    }

    fn para_texto(&self) -> PerfilTexto {
        PerfilTexto {
            nome: self.nome.clone(),
            versao: self.versao.clone(),
            descricao: self.descricao.clone(),
            aplica_a: self.aplica_a.clone(),
            itens: self.itens.iter().map(NoEd::texto).collect(),
        }
    }

    fn sujo(&self) -> bool {
        self.para_texto() != self.salvo
    }

    fn adicionar(&mut self, n: NoEd) {
        self.itens.push(n);
        self.sel = Some(vec![self.itens.len() - 1]);
    }

    fn operar(&mut self, op: Op) {
        let sel = self.sel.clone().unwrap_or_default();
        if sel.is_empty() {
            match op {
                Op::NovaRegra => self.adicionar(NoEd::Regra(RegraEd::em_branco())),
                Op::NovoGrupo => self.adicionar(novo_grupo()),
                _ => {}
            }
            return;
        }
        if op == Op::NovoGrupo {
            let i = (sel[0] + 1).min(self.itens.len());
            self.itens.insert(i, novo_grupo());
            self.sel = Some(vec![i]);
            return;
        }
        let (&i, pai) = sel.split_last().expect("seleção não vazia");
        let Some(l) = lista_mut(&mut self.itens, pai) else { return };
        let mut nova = pai.to_vec();
        match op {
            Op::NovaRegra => {
                let j = (i + 1).min(l.len());
                l.insert(j, NoEd::Regra(RegraEd::em_branco()));
                nova.push(j);
            }
            _ if i >= l.len() => return,
            Op::Subir if i > 0 => {
                l.swap(i, i - 1);
                nova.push(i - 1);
            }
            Op::Descer if i + 1 < l.len() => {
                l.swap(i, i + 1);
                nova.push(i + 1);
            }
            Op::Duplicar => {
                let mut c = l[i].clone();
                match &mut c {
                    NoEd::Regra(e) => {
                        e.r.nome.push_str(" (cópia)");
                        e.nome_auto = false;
                    }
                    NoEd::Grupo { nome, .. } => nome.push_str(" (cópia)"),
                }
                l.insert(i + 1, c);
                nova.push(i + 1);
            }
            Op::Remover => {
                let n = l.remove(i);
                let restam = l.len();
                self.removido = Some((sel.clone(), n));
                self.sel = if restam > 0 {
                    nova.push(i.min(restam - 1));
                    Some(nova)
                } else if pai.is_empty() {
                    None
                } else {
                    Some(pai.to_vec())
                };
                return;
            }
            _ => return,
        }
        self.sel = Some(nova);
    }

    fn desfazer_remocao(&mut self) {
        let Some((c, n)) = self.removido.take() else { return };
        let Some((&i, pai)) = c.split_last() else { return };
        if let Some(l) = lista_mut(&mut self.itens, pai) {
            let i = i.min(l.len());
            l.insert(i, n);
            let mut s = pai.to_vec();
            s.push(i);
            self.sel = Some(s);
        }
    }

    /// Primeiro erro que impede salvar, ou o perfil validado pela carga.
    fn preparar(&mut self) -> Result<(PerfilTexto, Perfil), String> {
        if self.nome.trim().is_empty() {
            return Err("Dê um nome ao perfil.".into());
        }
        if self.itens.is_empty() {
            return Err("O perfil precisa de ao menos uma regra.".into());
        }
        if let Some((nome, m)) = self.itens.iter_mut().find_map(NoEd::primeiro_erro) {
            return Err(format!("Regra \"{nome}\": {m}"));
        }
        let t = self.para_texto();
        let p = t.validar().map_err(|e| maiuscula(&e.0))?;
        Ok((t, p))
    }
}

fn novo_grupo() -> NoEd {
    NoEd::Grupo { nome: "Novo grupo".into(), descricao: String::new(), tipo: TipoGrupo::E, itens: vec![NoEd::Regra(RegraEd::em_branco())] }
}

/// Estado do editor no aplicativo.
#[derive(Default)]
pub struct EstadoEditor {
    ed: Option<Edicao>,
    /// Edição pedida enquanto a atual tem alterações não salvas.
    pendente: Option<Edicao>,
    confirmar_fechar: bool,
    /// Pedido de um painel: abrir o perfil `id` na regra `índices`.
    pedido: Option<(u64, Vec<u32>)>,
}

impl EstadoEditor {
    fn abrir(&mut self, e: Edicao) {
        if self.ed.as_ref().is_some_and(Edicao::sujo) {
            self.pendente = Some(e);
        } else {
            self.ed = Some(e);
        }
    }

    pub fn novo_perfil(&mut self, formato: Option<&str>) {
        let mut e = Edicao::nova(formato, vec![NoEd::Regra(RegraEd::em_branco())]);
        e.salvo = e.para_texto();
        self.abrir(e);
    }

    /// Pede a edição (perfil do usuário) ou a cópia (embutido) do perfil `id`,
    /// com a regra de índices `regra` selecionada.
    pub fn pedir(&mut self, id: u64, regra: Vec<u32>) {
        self.pedido = Some((id, regra));
    }

    /// Acrescenta a regra ao perfil aberto no editor, ou a um perfil novo.
    pub fn adicionar_regra(&mut self, r: RegraEd, formato: &str) {
        match &mut self.ed {
            Some(e) => e.adicionar(NoEd::Regra(r)),
            None => self.ed = Some(Edicao::nova(Some(formato), vec![NoEd::Regra(r)])),
        }
    }
}

pub fn e_yaml(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml"))
}

/// Abre o perfil carregado `id`: edição se é do usuário e veio de um `.yaml`,
/// cópia nos demais casos (embutidos nunca são alterados).
pub fn abrir_perfil(st: &mut AppState, id: u64, regra: &[u32], duplicar: bool) {
    let Some(pc) = st.perfis.iter().find(|p| p.id == id) else { return };
    let origem = pc.origem.clone().filter(|o| !duplicar && e_yaml(o));
    let nome = pc.perfil.nome.clone();
    match Edicao::de_perfil(&pc.perfil, origem, regra) {
        Ok(e) => st.editor_perfil.abrir(e),
        Err(e) => st.erro("Editor de perfis", format!("O perfil \"{nome}\" não pode ser aberto no editor:\n{e}")),
    }
}

/// Itens do menu Perfis: "Novo perfil…" e o submenu "Editar perfil".
pub fn menu(ui: &mut Ui, st: &mut AppState) {
    if ui.button("Novo perfil…").clicked() {
        ui.close();
        let f = st.doc_ativo().map(|d| d.loaded.parsed.format.clone());
        st.editor_perfil.novo_perfil(f.as_deref());
    }
    let mut escolha = None;
    ui.menu_button("Editar perfil", |ui| {
        let mut algum = false;
        for p in st.perfis.iter().filter(|p| p.origem.as_deref().is_some_and(e_yaml)) {
            algum = true;
            let dica = p.origem.as_ref().map(|o| o.display().to_string()).unwrap_or_default();
            if ui.button(p.perfil.nome.as_str()).on_hover_text(dica).clicked() {
                escolha = Some((p.id, false));
            }
        }
        if !algum {
            ui.weak("Nenhum perfil do usuário (.yaml) carregado.");
        }
        ui.separator();
        ui.menu_button("Duplicar para editar", |ui| {
            for p in &st.perfis {
                let rotulo = if p.origem.is_none() { format!("{} (embutido)", p.perfil.nome) } else { p.perfil.nome.clone() };
                if ui.button(rotulo).clicked() {
                    escolha = Some((p.id, true));
                }
            }
        });
    });
    if let Some((id, dup)) = escolha {
        ui.close();
        abrir_perfil(st, id, &[], dup);
    }
}

// ---------------------------------------------------------------------------
// Janela
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Acoes {
    fechar: bool,
    forcar: bool,
    salvar: bool,
    salvar_como: bool,
    ir_para: Option<(u64, Option<u64>)>,
}

pub fn janela(ctx: &egui::Context, st: &mut AppState) {
    if let Some((id, regra)) = st.editor_perfil.pedido.take() {
        abrir_perfil(st, id, &regra, false);
    }
    if st.editor_perfil.ed.is_none() {
        return;
    }
    let ativo = active_doc(&mut st.entries, st.active).map(|d| (d.id, d.loaded.clone()));
    let mut fontes: Vec<String> = st.perfis.iter().flat_map(|p| p.perfil.aplica_a.iter().cloned()).collect();
    if let Some((_, l)) = &ativo {
        fontes.push(l.parsed.format.clone());
    }
    if let Some(e) = &st.editor_perfil.ed {
        fontes.extend(e.aplica_a.iter().cloned());
    }
    let formatos = formatos_conhecidos(fontes.iter().map(String::as_str));
    let hex = st.prefs.hex;
    let mut ac = Acoes::default();
    let mut aberta = true;
    let est = &mut st.editor_perfil;
    egui::Window::new("Editor de perfis")
        .id(Id::unique("janela_editor_perfil"))
        .open(&mut aberta)
        .default_size([1120.0, 680.0])
        .min_size([760.0, 420.0])
        .collapsible(false)
        .show(ctx, |ui| conteudo(ui, est, &formatos, ativo.as_ref(), hex, &mut ac));
    if !aberta {
        ac.fechar = true;
    }

    if ac.fechar {
        if !ac.forcar && st.editor_perfil.ed.as_ref().is_some_and(Edicao::sujo) {
            st.editor_perfil.confirmar_fechar = true;
        } else {
            st.editor_perfil = EstadoEditor::default();
            return;
        }
    }
    let protegidos = st.protegidos(&[]);
    if ac.salvar_como {
        if let Some(c) = escolher_destino(st.editor_perfil.ed.as_ref()) {
            salvar(st, c, &protegidos);
        }
    } else if ac.salvar {
        if let Some(c) = st.editor_perfil.ed.as_ref().and_then(|e| e.origem.clone()) {
            salvar(st, c, &protegidos);
        }
    }
    if let Some((off, tam)) = ac.ir_para {
        if let Some(doc) = st.doc_ativo() {
            match tam.filter(|t| *t > 0) {
                Some(t) => doc.select_range(off..off.saturating_add(t), Panel::Perfis, false),
                None => doc.select_offset(off, Panel::Perfis),
            }
            doc.include_source_in_reveal();
        }
    }
}

fn escolher_destino(ed: Option<&Edicao>) -> Option<PathBuf> {
    let ed = ed?;
    let mut d = rfd::FileDialog::new()
        .set_title("Salvar perfil")
        .add_filter("Perfil VFSA (.yaml)", &["yaml", "yml"])
        .set_file_name(nome_de_arquivo(&ed.nome));
    if let Some(dir) = ed.origem.as_ref().and_then(|o| o.parent().map(Path::to_path_buf)).or_else(crate::app::pasta_documentos) {
        d = d.set_directory(dir);
    }
    let mut c = d.save_file()?;
    if !e_yaml(&c) {
        c.set_extension("yaml");
    }
    Some(c)
}

fn salvar(st: &mut AppState, caminho: PathBuf, protegidos: &[PathBuf]) {
    let Some(ed) = st.editor_perfil.ed.as_mut() else { return };
    let (texto, perfil) = match ed.preparar() {
        Ok(x) => x,
        Err(m) => {
            ed.mensagem = Some((true, format!("Não salvo. {m}")));
            return;
        }
    };
    let caminho = match vfsa_batch::saida::destino_permitido(protegidos, &caminho) {
        Ok(c) => c,
        Err(e) => {
            ed.mensagem = Some((true, format!("Não salvo: {e}")));
            return;
        }
    };
    if let Err(e) = vfsa_batch::saida::gravar_bytes(&caminho, texto.yaml().as_bytes(), true) {
        ed.mensagem = Some((true, e));
        return;
    }
    ed.mensagem = Some((false, format!("Perfil salvo em {} e incluído na lista de perfis.", caminho.display())));
    ed.origem = Some(caminho.clone());
    ed.salvo = texto;
    st.adicionar_perfil(perfil, Some(caminho));
}

fn conteudo(ui: &mut Ui, est: &mut EstadoEditor, formatos: &[String], ativo: Option<&(u64, Arc<Loaded>)>, hex: bool, ac: &mut Acoes) {
    let cor_erro = cor_severidade(Severity::Error);
    if est.confirmar_fechar {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(cor_erro, "Há alterações não salvas neste perfil.");
            if ui.button("Fechar sem salvar").clicked() {
                ac.fechar = true;
                ac.forcar = true;
            }
            if ui.button("Continuar editando").clicked() {
                est.confirmar_fechar = false;
            }
        });
        ui.separator();
    }
    if let Some(outro) = est.pendente.as_ref().map(|p| p.nome.clone()) {
        let atual = est.ed.as_ref().map(|e| e.nome.clone()).unwrap_or_default();
        let (mut descartar, mut continuar) = (false, false);
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(cor_erro, format!("Há alterações não salvas em \"{atual}\"."));
            descartar = ui.button(format!("Descartar e abrir \"{outro}\"")).clicked();
            continuar = ui.button("Continuar editando").clicked();
        });
        if descartar {
            est.ed = est.pendente.take();
        } else if continuar {
            est.pendente = None;
        }
        ui.separator();
    }
    let Some(ed) = est.ed.as_mut() else { return };

    dados_do_perfil(ui, ed, formatos, ativo.map(|(_, l)| l.parsed.format.as_str()));
    ui.separator();

    egui::Panel::bottom("editor_perfil_rodape").show(ui, |ui| rodape(ui, ed, ac));

    let mut op = None;
    egui::Panel::left("editor_perfil_lista").resizable(true).default_size(270.0).min_size(200.0).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (rotulo, o, dica) in [
                ("Nova regra", Op::NovaRegra, "Acrescenta uma regra depois da selecionada"),
                ("Novo grupo", Op::NovoGrupo, "Acrescenta um grupo com uma regra"),
                ("Subir", Op::Subir, "Move o item selecionado para cima"),
                ("Descer", Op::Descer, "Move o item selecionado para baixo"),
                ("Duplicar", Op::Duplicar, "Cria uma cópia do item selecionado"),
                ("Remover", Op::Remover, "Remove o item selecionado (pode ser desfeito)"),
            ] {
                let pode = matches!(o, Op::NovaRegra | Op::NovoGrupo) || ed.sel.is_some();
                if ui.add_enabled(pode, egui::Button::new(rotulo).small()).on_hover_text(dica).clicked() {
                    op = Some(o);
                }
            }
        });
        if let Some((_, n)) = &ed.removido {
            let mut desfazer = false;
            ui.horizontal_wrapped(|ui| {
                ui.weak(format!("\"{}\" removido.", n.nome()));
                desfazer = ui.small_button("Desfazer").clicked();
            });
            if desfazer {
                ed.desfazer_remocao();
            }
        }
        ui.separator();
        egui::ScrollArea::vertical().id_salt("editor_perfil_lista_rolagem").auto_shrink([false, true]).max_height(ui.available_height() - 70.0).show(
            ui,
            |ui| {
                let mut clicado = None;
                lista(ui, &mut ed.itens, &mut Vec::new(), ed.sel.as_deref(), &mut clicado);
                if let Some(c) = clicado {
                    ed.sel = Some(c);
                }
            },
        );
        ui.separator();
        ui.add(egui::Label::new(RichText::new(LIMITES).weak().small()).wrap());
    });
    if let Some(o) = op {
        ed.operar(o);
    }

    egui::Panel::right("editor_perfil_previa").resizable(true).default_size(320.0).min_size(220.0).show(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("editor_perfil_previa_rolagem").auto_shrink([false, false]).show(ui, |ui| {
            previa(ui, ed, ativo, hex, ac);
        });
    });

    egui::ScrollArea::vertical().id_salt("editor_perfil_form").auto_shrink([false, false]).show(ui, |ui| {
        let sel = ed.sel.clone().unwrap_or_default();
        match no_mut(&mut ed.itens, &sel) {
            Some(NoEd::Regra(re)) => form_regra(ui, re, ativo),
            Some(NoEd::Grupo { nome, descricao, tipo, itens }) => form_grupo(ui, nome, descricao, tipo, itens.len()),
            None => {
                ui.weak("Selecione uma regra na lista, ou crie uma com \"Nova regra\".");
            }
        }
    });
}

fn titulo(ui: &mut Ui, t: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(t).weak());
}

fn erro_aqui(ui: &mut Ui, erro: Option<&(Onde, String)>, aqui: Onde) {
    if let Some((o, m)) = erro {
        if *o == aqui {
            ui.colored_label(cor_severidade(Severity::Error), m);
        }
    }
}

fn dados_do_perfil(ui: &mut Ui, ed: &mut Edicao, formatos: &[String], formato_ativo: Option<&str>) {
    egui::Grid::new("editor_perfil_dados").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
        ui.label("Nome do perfil");
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut ed.nome).desired_width(360.0));
            ui.label("Versão");
            ui.add(TextEdit::singleline(&mut ed.versao).desired_width(60.0));
        });
        ui.end_row();
        ui.label("Descrição");
        ui.add(TextEdit::multiline(&mut ed.descricao).desired_rows(2).desired_width(f32::INFINITY));
        ui.end_row();
        ui.label("Aplica-se a");
        ui.horizontal_wrapped(|ui| {
            for f in formatos {
                let mut marcado = ed.aplica_a.iter().any(|x| x.eq_ignore_ascii_case(f));
                let rotulo = if formato_ativo == Some(f.as_str()) { format!("{f} (arquivo ativo)") } else { f.clone() };
                if ui.checkbox(&mut marcado, rotulo).changed() {
                    if marcado {
                        ed.aplica_a.push(f.clone());
                    } else {
                        ed.aplica_a.retain(|x| !x.eq_ignore_ascii_case(f));
                    }
                }
            }
            ui.weak(if ed.aplica_a.is_empty() { "(nenhum marcado: todos os formatos)" } else { "" });
        });
        ui.end_row();
    });
}

fn rodape(ui: &mut Ui, ed: &mut Edicao, ac: &mut Acoes) {
    ui.add_space(2.0);
    if let Some((erro, m)) = &ed.mensagem {
        if *erro {
            ui.colored_label(cor_severidade(Severity::Error), m.as_str());
        } else {
            ui.label(m.as_str());
        }
    }
    let invalidas = ed.itens.iter_mut().filter_map(NoEd::primeiro_erro).count();
    ui.horizontal(|ui| {
        let r = ui.add_enabled(ed.origem.is_some(), egui::Button::new("Salvar"));
        let r = match &ed.origem {
            Some(o) => r.on_hover_text(format!("Grava em {}", o.display())),
            None => r.on_disabled_hover_text("Perfil novo ou cópia: use \"Salvar como…\"."),
        };
        if r.clicked() {
            ac.salvar = true;
        }
        if ui.button("Salvar como…").clicked() {
            ac.salvar_como = true;
        }
        if ui.button("Fechar").clicked() {
            ac.fechar = true;
        }
        if invalidas > 0 {
            ui.colored_label(cor_severidade(Severity::Error), "Há regras com erro (marcadas em vermelho na lista).");
        } else if ed.sujo() {
            ui.weak("Alterações não salvas.");
        }
    });
    ui.add_space(2.0);
}

fn lista(ui: &mut Ui, itens: &mut [NoEd], prefixo: &mut Vec<usize>, sel: Option<&[usize]>, clicado: &mut Option<Vec<usize>>) {
    for (i, n) in itens.iter_mut().enumerate() {
        prefixo.push(i);
        let marcado = sel == Some(&prefixo[..]);
        let recuo = (prefixo.len() - 1) as f32 * 14.0;
        match n {
            NoEd::Regra(re) => {
                let ok = re.validar().is_ok();
                ui.horizontal(|ui| {
                    ui.add_space(recuo);
                    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 14.0), egui::Sense::hover());
                    if !ok {
                        ui.painter().circle_filled(r.center(), 4.0, cor_severidade(Severity::Error));
                    }
                    let nome = if re.r.nome.trim().is_empty() { "(sem nome)" } else { re.r.nome.as_str() };
                    let mut t = RichText::new(nome);
                    if !ok {
                        t = t.color(cor_severidade(Severity::Error));
                    }
                    let resp = ui.add(egui::Button::selectable(marcado, t).truncate());
                    let resp = if ok { resp } else { resp.on_hover_text("Esta regra tem erro; selecione-a para ver.") };
                    if resp.clicked() {
                        *clicado = Some(prefixo.clone());
                    }
                });
            }
            NoEd::Grupo { nome, tipo, itens, .. } => {
                ui.horizontal(|ui| {
                    ui.add_space(recuo + 10.0);
                    let t = RichText::new(format!("Grupo: {nome} ({})", if *tipo == TipoGrupo::Ou { "basta uma" } else { "todas" })).strong();
                    if ui.add(egui::Button::selectable(marcado, t).truncate()).clicked() {
                        *clicado = Some(prefixo.clone());
                    }
                });
                lista(ui, itens, prefixo, sel, clicado);
            }
        }
        prefixo.pop();
    }
}

fn form_grupo(ui: &mut Ui, nome: &mut String, descricao: &mut String, tipo: &mut TipoGrupo, n: usize) {
    ui.heading("Grupo de regras");
    titulo(ui, "Nome");
    ui.add(TextEdit::singleline(nome).desired_width(f32::INFINITY));
    titulo(ui, "O que este grupo examina");
    ui.add(TextEdit::multiline(descricao).desired_rows(2).desired_width(f32::INFINITY));
    titulo(ui, "Como o grupo combina suas regras");
    ui.radio_value(tipo, TipoGrupo::E, "Todas as regras aplicáveis devem passar (e)");
    ui.radio_value(tipo, TipoGrupo::Ou, "Basta uma regra passar (ou)");
    ui.add_space(6.0);
    ui.weak(format!("{n} item(ns) neste grupo. Selecione uma regra do grupo na lista para editá-la."));
}

/// Tipo do valor do alvo no arquivo ativo (primeiro campo que casa).
fn tipo_no_arquivo(parsed: &ParsedFile, caminho: &str, campo: &str) -> TipoValor {
    let Ok(p) = Padrao::novo(caminho) else { return TipoValor::Qualquer };
    let mut tv = None;
    for raiz in &parsed.root {
        raiz.walk(&mut |n, _| {
            if tv.is_none() && p.casa(&n.path) {
                tv = n.field(campo).map(|f| tipo_de_valor(&f.value));
            }
        });
    }
    tv.unwrap_or(TipoValor::Qualquer)
}

fn tipo_valor(re: &mut RegraEd, ativo: Option<&(u64, Arc<Loaded>)>) -> TipoValor {
    if re.r.tipo != TipoTeste::Campo {
        return TipoValor::Qualquer;
    }
    if let Some(t) = re.tipo_valor {
        return t;
    }
    let Some((id, l)) = ativo else { return TipoValor::Qualquer };
    let alvo = re.r.alvo();
    match &re.tipo_cache {
        Some((i, a, t)) if i == id && *a == alvo => *t,
        _ => {
            let t = tipo_no_arquivo(&l.parsed, &re.r.caminho, &re.r.campo);
            re.tipo_cache = Some((*id, alvo, t));
            t
        }
    }
}

fn form_regra(ui: &mut Ui, re: &mut RegraEd, ativo: Option<&(u64, Arc<Loaded>)>) {
    re.atualizar_auto();
    let erro = re.validar().err().map(|m| (onde_erro(&m, &re.r), m));
    let erro = erro.as_ref();
    let tv = tipo_valor(re, ativo);
    let r = &mut re.r;

    erro_aqui(ui, erro, Onde::Geral);
    titulo(ui, "Nome (o que a regra examina, em termos neutros)");
    if ui.add(TextEdit::singleline(&mut r.nome).desired_width(f32::INFINITY)).changed() {
        re.nome_auto = false;
    }
    if re.nome_auto {
        ui.weak("Nome sugerido; acompanha o critério até ser editado.");
    }
    erro_aqui(ui, erro, Onde::Nome);
    titulo(ui, "O que esta regra examina");
    ui.add(TextEdit::multiline(&mut r.descricao).desired_rows(2).desired_width(f32::INFINITY));

    titulo(ui, "Resultado quando a regra não é satisfeita");
    ui.horizontal(|ui| {
        for n in NIVEIS {
            ui.radio_value(&mut r.nivel, n, rotulo_nivel(n)).on_hover_text(dica_nivel(n));
        }
    });

    titulo(ui, "Tipo de teste");
    let antes = r.tipo;
    egui::ComboBox::from_id_salt("editor_tipo_teste").width(260.0).selected_text(rotulo_tipo(r.tipo)).show_ui(ui, |ui| {
        for t in TIPOS {
            ui.selectable_value(&mut r.tipo, t, rotulo_tipo(t));
        }
    });
    if r.tipo != antes {
        if r.tipo == TipoTeste::No && !matches!(r.operador, Operador::Existe | Operador::NaoExiste) {
            r.operador = Operador::Existe;
        }
        re.tipo_cache = None;
    }

    match r.tipo {
        TipoTeste::Campo | TipoTeste::No => {
            titulo(ui, "Caminho do nó");
            ui.add(TextEdit::singleline(&mut r.caminho).font(mono()).desired_width(f32::INFINITY));
            if let Some(exato) = &re.no_exato {
                let geral = generalizar(exato);
                let mut este = r.caminho == *exato;
                ui.horizontal_wrapped(|ui| {
                    if ui.radio(este, format!("este nó ({exato})")).clicked() {
                        este = true;
                        r.caminho = exato.clone();
                    }
                    if ui.radio(!este && r.caminho == geral, format!("todos os nós deste tipo ({geral})")).clicked() {
                        r.caminho = geral.clone();
                    }
                });
            }
            ui.add(egui::Label::new(RichText::new(AJUDA_CAMINHO).weak().small()).wrap());
            erro_aqui(ui, erro, Onde::Caminho);
            if r.tipo == TipoTeste::Campo {
                titulo(ui, "Campo");
                ui.add(TextEdit::singleline(&mut r.campo).font(mono()).desired_width(260.0));
                erro_aqui(ui, erro, Onde::Campo);
            }
        }
        TipoTeste::MediaInfo => {
            titulo(ui, "Trilha");
            ui.add(TextEdit::singleline(&mut r.caminho).font(mono()).desired_width(200.0).hint_text("General, Video[1]…"));
            ui.add(
                egui::Label::new(
                    RichText::new("General, Video, Audio, Text…; Video[1] = a primeira trilha de vídeo; sem índice = todas as trilhas do tipo.")
                        .weak()
                        .small(),
                )
                .wrap(),
            );
            erro_aqui(ui, erro, Onde::Caminho);
            titulo(ui, "Campo (como na aba MediaInfo)");
            ui.add(TextEdit::singleline(&mut r.campo).font(mono()).desired_width(260.0));
            erro_aqui(ui, erro, Onde::Campo);
        }
        TipoTeste::Ordem => {
            titulo(ui, "Este nó…");
            ui.add(TextEdit::singleline(&mut r.caminho).font(mono()).desired_width(f32::INFINITY));
            titulo(ui, "…deve aparecer no arquivo antes deste");
            ui.add(TextEdit::singleline(&mut r.segundo).font(mono()).desired_width(f32::INFINITY));
            ui.add(egui::Label::new(RichText::new(AJUDA_CAMINHO).weak().small()).wrap());
            erro_aqui(ui, erro, Onde::Caminho);
        }
        TipoTeste::Diagnostico => {
            titulo(ui, "Códigos de diagnóstico que não devem ocorrer (um por linha, como na aba Mensagens)");
            ui.add(TextEdit::multiline(&mut r.valor).font(mono()).desired_rows(3).desired_width(f32::INFINITY));
            erro_aqui(ui, erro, Onde::Valor);
        }
    }

    if r.tipo == TipoTeste::No {
        titulo(ui, "A regra passa quando o nó");
        ui.horizontal(|ui| {
            ui.radio_value(&mut r.operador, Operador::Existe, "existe");
            ui.radio_value(&mut r.operador, Operador::NaoExiste, "não existe");
        });
    }
    if matches!(r.tipo, TipoTeste::Campo | TipoTeste::MediaInfo) {
        titulo(ui, "A regra passa quando o valor");
        let mut ops = operadores_validos(r.tipo, tv);
        if !ops.contains(&r.operador) {
            ops.insert(0, r.operador);
        }
        egui::ComboBox::from_id_salt("editor_operador").width(260.0).selected_text(rotulo_operador(r.operador)).show_ui(ui, |ui| {
            for o in ops {
                ui.selectable_value(&mut r.operador, o, rotulo_operador(o));
            }
        });
        if matches!(r.operador, Operador::Regex | Operador::NaoRegex | Operador::Em | Operador::NaoEm | Operador::Existe | Operador::NaoExiste) {
            r.valor_de = false;
        }
        erro_aqui(ui, erro, Onde::Operador);
        match r.operador {
            Operador::Existe | Operador::NaoExiste => {}
            Operador::Em | Operador::NaoEm => {
                titulo(ui, "Valores (um por linha)");
                ui.add(TextEdit::multiline(&mut r.valor).font(mono()).desired_rows(4).desired_width(f32::INFINITY));
            }
            Operador::Regex | Operador::NaoRegex => {
                titulo(ui, "Expressão regular");
                ui.add(TextEdit::singleline(&mut r.valor).font(mono()).desired_width(f32::INFINITY));
                ui.weak("Comece com (?i) para não distinguir maiúsculas.");
            }
            _ => {
                ui.checkbox(&mut r.valor_de, "Comparar com outro valor do próprio arquivo");
                if r.valor_de {
                    titulo(ui, "Alvo de referência (caminho@campo, ou Trilha.Campo do MediaInfo)");
                } else {
                    titulo(ui, "Valor");
                }
                ui.add(TextEdit::singleline(&mut r.valor).font(mono()).desired_width(f32::INFINITY));
            }
        }
        erro_aqui(ui, erro, Onde::Valor);
        if !matches!(r.operador, Operador::Existe | Operador::NaoExiste) {
            titulo(ui, "Quando o alvo tem várias ocorrências, a regra passa se");
            ui.horizontal(|ui| {
                ui.radio_value(&mut r.quantificador, Quantificador::Todos, "todas satisfazem");
                ui.radio_value(&mut r.quantificador, Quantificador::Algum, "ao menos uma satisfaz");
            });
        }
    }

    ui.add_space(4.0);
    ui.separator();
    titulo(ui, "Frase do resultado quando a regra passa");
    let mut editou = ui.add(TextEdit::multiline(&mut r.se_passa).desired_rows(1).desired_width(f32::INFINITY)).changed();
    titulo(ui, "Frase do resultado quando a regra não passa");
    editou |= ui.add(TextEdit::multiline(&mut r.se_falha).desired_rows(1).desired_width(f32::INFINITY)).changed();
    if editou {
        re.frases_auto = false;
    }
    ui.horizontal_wrapped(|ui| {
        if re.frases_auto {
            ui.weak("Frases sugeridas a partir do critério; acompanham-no até serem editadas.");
        } else if ui.small_button("Sugerir frases").on_hover_text("Substitui as frases pelas sugeridas a partir do critério").clicked() {
            re.frases_auto = true;
        }
    });
    titulo(ui, "Critério em palavras (opcional; vazio = gerado do operador e do valor)");
    ui.add(TextEdit::singleline(&mut re.r.criterio).desired_width(f32::INFINITY));
}

fn previa(ui: &mut Ui, ed: &mut Edicao, ativo: Option<&(u64, Arc<Loaded>)>, hex: bool, ac: &mut Acoes) {
    ui.strong("Prévia no arquivo ativo");
    let Some((id, loaded)) = ativo else {
        ui.weak("Abra um arquivo para ver a regra avaliada nele.");
        return;
    };
    let sel = ed.sel.clone().unwrap_or_default();
    let Some(item) = no_mut(&mut ed.itens, &sel).map(|n| n.texto()) else {
        ui.weak("Selecione uma regra.");
        return;
    };
    let atual = ed.previa.as_ref().is_some_and(|(i, it, _)| i == id && *it == item);
    let automatica = loaded.node_count() <= LIMITE_PREVIA_AUTOMATICA;
    let mut avaliar = !atual && automatica;
    if !automatica {
        ui.horizontal_wrapped(|ui| {
            ui.weak("Arquivo grande: a prévia é avaliada por botão.");
            avaliar |= ui.add_enabled(!atual, egui::Button::new("Avaliar")).clicked();
        });
    }
    if avaliar {
        let r = avaliar_item(&item, loaded);
        ed.previa = Some((*id, item.clone(), r));
    }
    if !ed.aplica_a.is_empty() && !ed.aplica_a.iter().any(|f| f.eq_ignore_ascii_case(&loaded.parsed.format)) {
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "O perfil se aplica a {}; o arquivo ativo é {}. Na aba Perfis, ele não será avaliado neste arquivo.",
                    ed.aplica_a.join(", "),
                    loaded.parsed.format
                ))
                .weak(),
            )
            .wrap(),
        );
    }
    let Some((_, it, r)) = &ed.previa else { return };
    if *it != item {
        ui.weak("A prévia mostrada é de uma versão anterior da regra.");
    }
    match r {
        Err(e) => {
            ui.colored_label(cor_severidade(Severity::Error), format!("A regra ainda não pode ser avaliada: {e}"));
        }
        Ok(r) => resultado(ui, r, hex, ac, 0),
    }
}

fn avaliar_item(item: &ItemTexto, loaded: &Loaded) -> Result<Resultado, String> {
    let p = PerfilTexto { nome: "prévia".into(), itens: vec![item.clone()], ..Default::default() }.validar().map_err(|e| maiuscula(&e.0))?;
    let doc = vfsa_rules::Documento { arquivo: &loaded.parsed, fatos: loaded.facts.as_ref() };
    vfsa_rules::avaliar(&p, &doc).filhos.into_iter().next().ok_or_else(|| "sem resultado".to_string())
}

fn resultado(ui: &mut Ui, r: &Resultado, hex: bool, ac: &mut Acoes, prof: usize) {
    ui.horizontal(|ui| {
        ui.add_space(prof as f32 * 12.0);
        ui.label(RichText::new(avaliacao::rotulo_estado(r.estado)).strong().color(cor_estado(r.estado)));
        if prof > 0 {
            ui.label(r.nome.as_str());
        }
    });
    if !r.resultado.is_empty() {
        ui.add(egui::Label::new(r.resultado.as_str()).wrap());
    }
    if !r.detalhe.trim().is_empty() {
        ui.add(egui::Label::new(RichText::new(format!("Critério: {}", r.detalhe.trim())).weak()).wrap());
    }
    if !r.evidencias.is_empty() {
        let passou = r.estado == vfsa_rules::Estado::Passa;
        ui.label(RichText::new(format!("{} ({})", if passou { "Valores examinados" } else { "Encontrado" }, r.evidencias.len())).weak());
        for e in &r.evidencias {
            match e.offset {
                Some(o) => {
                    let t = RichText::new(format!("{}  {}", format_offset(o, hex), e.texto)).font(mono());
                    if ui.add(egui::Button::selectable(false, t).wrap()).on_hover_text("Ir para este offset").clicked() {
                        ac.ir_para = Some((o, e.tamanho));
                    }
                }
                None => {
                    ui.add(egui::Label::new(RichText::new(format!("· {}", e.texto)).font(mono())).wrap());
                }
            }
        }
    }
    for f in &r.filhos {
        ui.add_space(4.0);
        resultado(ui, f, hex, ac, prof + 1);
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use vfsa_core::Field;

    fn no(path: &str, fields: Vec<(&str, Value)>) -> Node {
        Node {
            id: 0,
            name: path.rsplit('/').next().unwrap().split('[').next().unwrap().into(),
            path: path.into(),
            offset: 0,
            size: 8,
            header_size: 8,
            fields: fields.into_iter().map(|(n, v)| Field { name: n.into(), value: v, offset: 4, size: 4, note: None }).collect(),
            children: vec![],
        }
    }

    #[test]
    fn generalizacao_de_caminho() {
        assert_eq!(generalizar("moov/mvhd"), "moov/mvhd");
        assert_eq!(generalizar("moov/trak[2]/mdia/hdlr"), "moov/trak/mdia/hdlr");
        assert_eq!(generalizar("a[1]/b[10]/c"), "a/b/c");
        assert_eq!(generalizar("x/[3]"), "x/[3]");
        assert_eq!(generalizar("LIST:INFO/ISFT"), "LIST:INFO/ISFT");
        // Nó único: o caminho já vem sem índice, e não há o que alternar.
        let r = regra_de_campo(&no("moov/mvhd", vec![("timescale", Value::UInt(1000))]), 0).unwrap();
        assert_eq!(r.r.caminho, "moov/mvhd");
        assert!(r.no_exato.is_none());
        // Irmãos repetidos: começa em "este nó", com a opção "todos deste tipo".
        let r = regra_de_campo(&no("moov/trak[2]/tkhd", vec![("track_id", Value::UInt(2))]), 0).unwrap();
        assert_eq!(r.r.caminho, "moov/trak[2]/tkhd");
        assert_eq!(r.no_exato.as_deref(), Some("moov/trak[2]/tkhd"));
        assert_eq!(generalizar(r.no_exato.as_deref().unwrap()), "moov/trak/tkhd");
    }

    #[test]
    fn regra_criada_de_campo_e_valida_e_passa_no_proprio_valor() {
        let n = no("moov/mvhd", vec![("creation_time", Value::UInt(0)), ("nome", Value::Text("Lavf58".into()))]);
        let mut r = regra_de_campo(&n, 0).unwrap();
        assert_eq!((r.r.operador, r.r.valor.as_str(), r.r.campo.as_str()), (Operador::Igual, "0", "creation_time"));
        assert_eq!(r.tipo_valor, Some(TipoValor::Numero));
        assert_eq!(r.r.nome, "creation_time em moov/mvhd");
        assert_eq!(r.r.se_passa, "O campo creation_time de moov/mvhd é igual a \"0\".");
        assert_eq!(r.r.se_falha, "O campo creation_time de moov/mvhd não é igual a \"0\".");
        assert!(r.validar().is_ok());
        let mut t = regra_de_campo(&n, 1).unwrap();
        assert_eq!(t.tipo_valor, Some(TipoValor::Texto));
        assert!(t.validar().is_ok());
        assert!(regra_de_campo(&n, 9).is_none());
        // Avaliada contra um arquivo com esse nó, a regra passa.
        let arq = ParsedFile { format: "ISO-BMFF".into(), size: 8, root: vec![no("moov/mvhd", n.fields.iter().map(|f| (f.name.as_str(), f.value.clone())).collect())], diagnostics: vec![] };
        let p = PerfilTexto { nome: "p".into(), itens: vec![ItemTexto::Regra(r.r.clone())], ..Default::default() }.validar().unwrap();
        let res = vfsa_rules::avaliar(&p, &vfsa_rules::Documento { arquivo: &arq, fatos: None });
        assert_eq!(res.filhos[0].estado, vfsa_rules::Estado::Passa);
        assert_eq!(res.filhos[0].resultado, r.r.se_passa);
    }

    #[test]
    fn regra_de_existencia_de_no() {
        let n = no("moov/udta", vec![]);
        let mut a = regra_de_no(&n, true);
        assert_eq!((a.r.tipo, a.r.operador), (TipoTeste::No, Operador::Existe));
        assert_eq!(a.r.nome, "Presença de moov/udta");
        assert_eq!(a.r.se_falha, "O nó moov/udta não foi encontrado.");
        assert!(a.validar().is_ok());
        let b = regra_de_no(&n, false);
        assert_eq!(b.r.nome, "Ausência de moov/udta");
        assert_eq!((b.r.se_passa.as_str(), b.r.se_falha.as_str()), ("O nó moov/udta não está presente.", "O nó moov/udta está presente."));
    }

    #[test]
    fn sugestao_de_frases() {
        let base = RegraTexto { tipo: TipoTeste::MediaInfo, caminho: "Video[1]".into(), campo: "Height".into(), ..Default::default() };
        let r = RegraTexto { operador: Operador::Em, valor: "720\n1080\n".into(), ..base.clone() };
        assert_eq!(sugerir_frases(&r).0, "O campo Height do MediaInfo (Video[1]) é um de: \"720\", \"1080\".");
        let r = RegraTexto { operador: Operador::Maior, valor: "0".into(), quantificador: Quantificador::Algum, ..base.clone() };
        let (p, f) = sugerir_frases(&r);
        assert_eq!(p, "Em ao menos uma ocorrência, o campo Height do MediaInfo (Video[1]) é maior que \"0\".");
        assert_eq!(f, "Em nenhuma ocorrência o campo Height do MediaInfo (Video[1]) é maior que \"0\".");
        let r = RegraTexto { operador: Operador::Igual, valor_de: true, valor: "Video[1].Width".into(), ..base };
        assert!(sugerir_frases(&r).1.ends_with("não é igual ao valor de Video[1].Width."));
        let r = RegraTexto { tipo: TipoTeste::Ordem, caminho: "mdat".into(), segundo: "moov".into(), ..Default::default() };
        assert_eq!(sugerir_frases(&r).0, "O nó mdat vem antes de moov.");
        let r = RegraTexto { tipo: TipoTeste::Diagnostico, valor: "A\nB".into(), ..Default::default() };
        assert_eq!(sugerir_frases(&r).1, "O leitor da estrutura registrou A, B.");
        // Editar a frase desliga a sugestão; o nome sugerido acompanha o critério.
        let mut e = regra_de_no(&no("moov/udta", vec![]), true);
        e.r.caminho = "moov/meta".into();
        e.atualizar_auto();
        assert_eq!(e.r.nome, "Presença de moov/meta");
        e.frases_auto = false;
        e.r.se_passa = "minha".into();
        e.atualizar_auto();
        assert_eq!(e.r.se_passa, "minha");
    }

    #[test]
    fn mapeamento_de_niveis_e_operadores() {
        assert_eq!(NIVEIS.map(rotulo_nivel), ["Falha", "Indício", "Observação"]);
        assert_eq!(NIVEIS.map(Nivel::nome), ["erro", "aviso", "info"]);
        // Os rótulos dos níveis são os dos estados da aba Perfis.
        assert_eq!(rotulo_nivel(Nivel::Aviso), avaliacao::rotulo_estado(vfsa_rules::Estado::Aviso));
        assert_eq!(rotulo_nivel(Nivel::Erro), avaliacao::rotulo_estado(vfsa_rules::Estado::Falha));
        assert_eq!(rotulo_nivel(Nivel::Info), avaliacao::rotulo_estado(vfsa_rules::Estado::Info));
        // Todo operador tem rótulo próprio e volta pelo nome do YAML.
        let todos = operadores_validos(TipoTeste::Campo, TipoValor::Qualquer);
        assert_eq!(todos.len(), 16);
        let rotulos: std::collections::HashSet<_> = todos.iter().map(|o| rotulo_operador(*o)).collect();
        assert_eq!(rotulos.len(), 16);
        assert!(todos.iter().all(|o| Operador::de_nome(o.nome()) == Some(*o)));
        // Só os válidos para o tipo do valor.
        let num = operadores_validos(TipoTeste::Campo, TipoValor::Numero);
        assert!(num.contains(&Operador::Maior) && !num.contains(&Operador::Regex) && !num.contains(&Operador::Contem));
        let txt = operadores_validos(TipoTeste::Campo, TipoValor::Texto);
        assert!(txt.contains(&Operador::Regex) && !txt.contains(&Operador::Menor));
        assert_eq!(operadores_validos(TipoTeste::No, TipoValor::Qualquer), [Operador::Existe, Operador::NaoExiste]);
        assert!(operadores_validos(TipoTeste::Ordem, TipoValor::Qualquer).is_empty());
        assert_eq!(tipo_de_valor(&Value::Float(1.5)), TipoValor::Numero);
        assert_eq!(tipo_de_valor(&Value::Bytes(vec![1])), TipoValor::Texto);
    }

    #[test]
    fn erros_ao_lado_do_campo() {
        let mut r = RegraEd::existente(RegraTexto { nome: "r".into(), caminho: "moov".into(), campo: "x".into(), operador: Operador::Regex, valor: "(".into(), ..Default::default() });
        let e = r.validar().unwrap_err();
        assert!(e.starts_with("Expressão regular inválida"), "{e}");
        assert_eq!(onde_erro(&e, &r.r), Onde::Valor);
        r.r.operador = Operador::Igual;
        r.r.caminho = "a[0]".into();
        let e = r.validar().unwrap_err();
        assert_eq!(onde_erro(&e, &r.r), Onde::Caminho, "{e}");
        r.r.caminho = "a".into();
        r.r.campo = String::new();
        let e = r.validar().unwrap_err();
        assert_eq!(onde_erro(&e, &r.r), Onde::Campo, "{e}");
        r.r.campo = "x".into();
        r.r.nome = " ".into();
        let e = r.validar().unwrap_err();
        assert_eq!(onde_erro(&e, &r.r), Onde::Nome);
        r.r.nome = "r".into();
        assert!(r.validar().is_ok());
    }

    #[test]
    fn edicao_preserva_grupos_e_opera_na_lista() {
        let y = "nome: P\naplica_a: [ISO-BMFF]\nregras:\n  - nome: a\n    no: x\n    operador: existe\n  - nome: G\n    grupo: ou\n    itens:\n      - nome: b\n        no: y\n        operador: existe\n      - nome: c\n        no: z\n        operador: existe\n";
        let p = Perfil::de_yaml(y).unwrap();
        // Perfil do usuário: sem alterações, nada a salvar; a regra pedida fica selecionada.
        let mut e = Edicao::de_perfil(&p, Some(PathBuf::from("p.yaml")), &[1, 1]).unwrap();
        assert!(!e.sujo());
        assert_eq!(e.sel.as_deref(), Some(&[1, 1][..]));
        let (t, q) = e.preparar().unwrap();
        assert_eq!(format!("{p:?}"), format!("{q:?}"));
        assert_eq!(t, PerfilTexto::de_perfil(&p).unwrap());
        // Subir dentro do grupo, duplicar, remover e desfazer.
        e.operar(Op::Subir);
        assert_eq!(e.sel.as_deref(), Some(&[1, 0][..]));
        assert!(e.sujo());
        e.operar(Op::Duplicar);
        assert_eq!(e.sel.as_deref(), Some(&[1, 1][..]));
        e.operar(Op::Remover);
        assert!(e.removido.is_some());
        e.desfazer_remocao();
        let ItemTexto::Grupo { itens, tipo, .. } = &e.para_texto().itens[1] else { panic!() };
        assert_eq!(*tipo, TipoGrupo::Ou);
        let nomes: Vec<_> = itens.iter().map(|i| if let ItemTexto::Regra(r) = i { r.nome.clone() } else { String::new() }).collect();
        assert_eq!(nomes, ["c", "c (cópia)", "b"]);
        // Remover tudo de um grupo deixa o grupo selecionado; salvar acusa o grupo vazio.
        e.sel = Some(vec![1, 0]);
        for _ in 0..3 {
            e.operar(Op::Remover);
        }
        assert_eq!(e.sel.as_deref(), Some(&[1][..]));
        assert!(e.preparar().unwrap_err().contains("grupo sem 'itens'"));
        // Cópia de embutido: nome marcado, e há o que salvar.
        let c = Edicao::de_perfil(&p, None, &[]).unwrap();
        assert_eq!(c.nome, "P (cópia)");
        assert!(c.sujo());
        assert_eq!(c.sel.as_deref(), Some(&[0][..]));
    }

    #[test]
    fn nova_regra_vai_para_o_perfil_aberto_ou_para_um_novo() {
        let n = no("moov/udta", vec![]);
        let mut est = EstadoEditor::default();
        est.adicionar_regra(regra_de_no(&n, true), "ISO-BMFF");
        let e = est.ed.as_ref().unwrap();
        assert_eq!(e.aplica_a, ["ISO-BMFF"]);
        assert_eq!(e.itens.len(), 1);
        est.adicionar_regra(regra_de_no(&n, false), "ISO-BMFF");
        let e = est.ed.as_ref().unwrap();
        assert_eq!(e.itens.len(), 2);
        assert_eq!(e.sel.as_deref(), Some(&[1][..]));
        // Formato desconhecido não entra na lista.
        assert_eq!(formatos_conhecidos(["desconhecido", "", "PNG", "png"]), ["PNG"]);
    }

    #[test]
    fn nome_sugerido_do_arquivo() {
        assert_eq!(nome_de_arquivo("Meu perfil: MP4/MOV?"), "Meu perfil- MP4-MOV-.yaml");
        assert_eq!(nome_de_arquivo("  "), "perfil.yaml");
    }
}
