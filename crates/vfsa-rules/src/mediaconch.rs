//! Importa políticas XML do MediaConch (`<policy>` / `<rule>`).
//!
//! Regras com `scope="mmt"` (MediaTrace) não são avaliadas por este motor:
//! são importadas como "não aplicável", com o motivo, em vez de descartadas.

use crate::{Alvo, Dado, ErroPerfil, Esperado, Item, Nivel, Operador, Perfil, Quantificador, Regra, Teste, TipoGrupo};
use roxmltree::Node;

pub fn importar(xml: &str) -> Result<Perfil, ErroPerfil> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| ErroPerfil(format!("XML inválido: {e}")))?;
    let raiz = doc.root_element();
    if raiz.tag_name().name() != "policy" {
        return Err(ErroPerfil(format!("elemento raiz é <{}>; esperado <policy>", raiz.tag_name().name())));
    }
    let (nome, descricao, tipo, itens) = politica(raiz)?;
    // A raiz de um perfil é sempre "e"; uma política raiz "ou" vira um grupo.
    let itens = match tipo {
        TipoGrupo::E => itens,
        TipoGrupo::Ou => vec![Item::Grupo { nome: nome.clone(), descricao: String::new(), tipo, itens }],
    };
    Ok(Perfil { nome, versao: String::new(), descricao, aplica_a: Vec::new(), itens })
}

fn politica(n: Node) -> Result<(String, String, TipoGrupo, Vec<Item>), ErroPerfil> {
    let nome = n.attribute("name").unwrap_or("(sem nome)").to_string();
    let tipo = match n.attribute("type") {
        Some("and") | None => TipoGrupo::E,
        Some("or") => TipoGrupo::Ou,
        Some(o) => return Err(ErroPerfil(format!("política '{nome}': type='{o}' desconhecido"))),
    };
    let mut descricao = String::new();
    let mut itens = Vec::new();
    for c in n.children().filter(|c| c.is_element()) {
        match c.tag_name().name() {
            "description" => descricao = c.text().unwrap_or("").trim().to_string(),
            "policy" => {
                let (nome, descricao, tipo, filhos) = politica(c)?;
                itens.push(Item::Grupo { nome, descricao, tipo, itens: filhos });
            }
            "rule" => itens.push(Item::Regra(regra(c)?)),
            _ => {} // <tag> e outros metadados não afetam a avaliação
        }
    }
    Ok((nome, descricao, tipo, itens))
}

fn regra(n: Node) -> Result<Regra, ErroPerfil> {
    let nome = n.attribute("name").unwrap_or("(sem nome)").to_string();
    let nivel = match n.attribute("level") {
        Some("info") => Nivel::Info,
        Some("warn") => Nivel::Aviso,
        _ => Nivel::Erro,
    };
    let texto = n.text().unwrap_or("").trim();
    let teste = match (n.attribute("scope"), n.attribute("tracktype"), n.attribute("value")) {
        (Some("mmt"), _, _) => Teste::Indisponivel("regra sobre o MediaTrace (scope=\"mmt\"), não suportada".into()),
        (_, Some(trilha), Some(campo)) if !trilha.is_empty() && !campo.is_empty() => {
            let operador = match n.attribute("operator").unwrap_or("") {
                "" | "exists" => Operador::Existe,
                "must not exist" => Operador::NaoExiste,
                "=" => Operador::Igual,
                "!=" => Operador::Diferente,
                "<" => Operador::Menor,
                "<=" => Operador::MenorIgual,
                ">" => Operador::Maior,
                ">=" => Operador::MaiorIgual,
                "starts with" => Operador::ComecaCom,
                "must not start with" => Operador::NaoComecaCom,
                "contains" => Operador::Contem,
                "must not contain" => Operador::NaoContem,
                o => return Err(ErroPerfil(format!("regra '{nome}': operador '{o}' desconhecido"))),
            };
            let ocorrencia = match n.attribute("occurrence") {
                None | Some("") | Some("*") => None,
                Some(o) => Some(o.parse::<u32>().ok().filter(|v| *v >= 1).ok_or_else(|| ErroPerfil(format!("regra '{nome}': occurrence='{o}' inválido")))?),
            };
            let esperado = match operador {
                Operador::Existe | Operador::NaoExiste => Esperado::Nenhum,
                _ if texto == "compare" => {
                    return Ok(Regra { nome, descricao: String::new(), nivel, teste: Teste::Indisponivel("comparação com arquivo de referência não suportada".into()), se_passa: String::new(), se_falha: String::new(), criterio: String::new() })
                }
                _ => Esperado::Literal(Dado::de_texto(texto)),
            };
            Teste::Valor {
                alvo: Alvo::MediaInfo { trilha: trilha.to_string(), ocorrencia, campo: campo.to_string() },
                operador,
                esperado,
                quantificador: Quantificador::Todos,
            }
        }
        _ => Teste::Indisponivel("regra sem 'tracktype' ou 'value'".into()),
    };
    Ok(Regra { nome, descricao: String::new(), nivel, teste, se_passa: String::new(), se_falha: String::new(), criterio: String::new() })
}
