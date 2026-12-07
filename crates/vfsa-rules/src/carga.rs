//! Leitura e validação de perfis em YAML.

use crate::seletor::{alvo_campo, alvo_mediainfo};
use crate::{Alvo, Dado, ErroPerfil, Esperado, Item, Nivel, Operador, Padrao, Perfil, Quantificador, Regra, Teste, TipoGrupo};
use serde::Deserialize;
use serde_yaml_ng::Value as Yaml;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PerfilBruto {
    nome: String,
    #[serde(default)]
    versao: Yaml,
    #[serde(default)]
    descricao: String,
    #[serde(default)]
    aplica_a: Vec<String>,
    regras: Vec<ItemBruto>,
}

/// Uma entrada da lista `regras`: grupo ou regra, conforme as chaves presentes.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ItemBruto {
    nome: String,
    #[serde(default)]
    descricao: String,
    nivel: Option<String>,
    #[serde(default)]
    se_passa: String,
    #[serde(default)]
    se_falha: String,
    #[serde(default)]
    criterio: String,
    // grupo
    grupo: Option<String>,
    itens: Option<Vec<ItemBruto>>,
    // regra de valor
    campo: Option<String>,
    no: Option<String>,
    mediainfo: Option<String>,
    operador: Option<String>,
    valor: Option<Yaml>,
    valor_de: Option<String>,
    quantificador: Option<String>,
    // outras regras
    ordem: Option<Vec<String>>,
    sem_diagnostico: Option<Yaml>,
}

pub fn de_yaml(texto: &str) -> Result<Perfil, ErroPerfil> {
    let bruto: PerfilBruto = serde_yaml_ng::from_str(texto).map_err(|e| ErroPerfil(format!("perfil inválido: {e}")))?;
    let versao = match &bruto.versao {
        Yaml::Null => String::new(),
        Yaml::String(s) => s.clone(),
        Yaml::Number(n) => n.to_string(),
        _ => return Err(ErroPerfil("perfil inválido: 'versao' deve ser texto ou número".into())),
    };
    if bruto.regras.is_empty() {
        return Err(ErroPerfil(format!("perfil '{}': lista 'regras' vazia", bruto.nome)));
    }
    let itens = bruto.regras.into_iter().map(item).collect::<Result<_, _>>()?;
    Ok(Perfil { nome: bruto.nome, versao, descricao: bruto.descricao, aplica_a: bruto.aplica_a, itens })
}

fn item(b: ItemBruto) -> Result<Item, ErroPerfil> {
    let nome = b.nome.clone();
    converte(b).map_err(|e| ErroPerfil(format!("regra '{nome}': {}", e.0)))
}

fn converte(b: ItemBruto) -> Result<Item, ErroPerfil> {
    let erro = |m: &str| Err(ErroPerfil(m.to_string()));
    let tem_valor = b.campo.is_some() || b.no.is_some() || b.mediainfo.is_some();
    let extras_de_valor = b.operador.is_some() || b.valor.is_some() || b.valor_de.is_some() || b.quantificador.is_some();
    let tipos = [b.grupo.is_some() || b.itens.is_some(), tem_valor, b.ordem.is_some(), b.sem_diagnostico.is_some()];
    match tipos.iter().filter(|t| **t).count() {
        0 => return erro("falta o teste: use 'campo', 'no', 'mediainfo', 'ordem', 'sem_diagnostico' ou 'grupo'"),
        1 => {}
        _ => return erro("mistura mais de um tipo de teste na mesma entrada"),
    }
    if !tem_valor && extras_de_valor {
        return erro("'operador', 'valor', 'valor_de' e 'quantificador' só valem com 'campo', 'no' ou 'mediainfo'");
    }

    if tipos[0] {
        if b.nivel.is_some() || !b.se_passa.is_empty() || !b.se_falha.is_empty() || !b.criterio.is_empty() {
            return erro("'nivel', 'se_passa', 'se_falha' e 'criterio' não se aplicam a grupos");
        }
        let tipo = match b.grupo.as_deref() {
            Some("e") | None => TipoGrupo::E,
            Some("ou") => TipoGrupo::Ou,
            Some(o) => return Err(ErroPerfil(format!("grupo '{o}' desconhecido; use 'e' ou 'ou'"))),
        };
        let itens = b.itens.unwrap_or_default();
        if itens.is_empty() {
            return erro("grupo sem 'itens'");
        }
        let itens = itens.into_iter().map(item).collect::<Result<_, _>>()?;
        return Ok(Item::Grupo { nome: b.nome, descricao: b.descricao, tipo, itens });
    }

    let nivel = match b.nivel.as_deref() {
        None | Some("erro") => Nivel::Erro,
        Some("aviso") => Nivel::Aviso,
        Some("info") => Nivel::Info,
        Some(o) => return Err(ErroPerfil(format!("nivel '{o}' desconhecido; use 'erro', 'aviso' ou 'info'"))),
    };

    let teste = if let Some(o) = b.ordem {
        match o.as_slice() {
            [a, z] => Teste::Ordem { primeiro: Padrao::novo(a)?, segundo: Padrao::novo(z)? },
            _ => return erro("'ordem' precisa de exatamente dois caminhos: [primeiro, segundo]"),
        }
    } else if let Some(d) = b.sem_diagnostico {
        let codigos = match d {
            Yaml::String(s) => vec![s],
            Yaml::Sequence(v) => v
                .into_iter()
                .map(|x| x.as_str().map(str::to_string).ok_or_else(|| ErroPerfil("'sem_diagnostico' deve listar códigos em texto".into())))
                .collect::<Result<_, _>>()?,
            _ => return erro("'sem_diagnostico' deve ser um código ou uma lista de códigos"),
        };
        Teste::SemDiagnostico(codigos)
    } else {
        teste_de_valor(&b)?
    };
    Ok(Item::Regra(Regra { nome: b.nome, descricao: b.descricao, nivel, teste, se_passa: b.se_passa, se_falha: b.se_falha, criterio: b.criterio }))
}

fn teste_de_valor(b: &ItemBruto) -> Result<Teste, ErroPerfil> {
    let erro = |m: String| Err(ErroPerfil(m));
    let alvo = match (&b.campo, &b.no, &b.mediainfo) {
        (Some(c), None, None) => alvo_campo(c)?,
        (None, Some(n), None) => Alvo::No(Padrao::novo(n)?),
        (None, None, Some(m)) => alvo_mediainfo(m)?,
        _ => return erro("use apenas um entre 'campo', 'no' e 'mediainfo'".into()),
    };
    let op_nome = b.operador.as_deref().ok_or_else(|| ErroPerfil("falta 'operador'".into()))?;
    let operador = Operador::de_nome(op_nome).ok_or_else(|| ErroPerfil(format!("operador '{op_nome}' desconhecido")))?;
    let quantificador = match b.quantificador.as_deref() {
        None | Some("todos") => Quantificador::Todos,
        Some("algum") => Quantificador::Algum,
        Some(o) => return erro(format!("quantificador '{o}' desconhecido; use 'todos' ou 'algum'")),
    };
    if matches!(alvo, Alvo::No(_)) && !matches!(operador, Operador::Existe | Operador::NaoExiste) {
        return erro("'no' só aceita os operadores 'existe' e 'nao_existe'; para valores use 'campo'".into());
    }

    use Operador::*;
    let esperado = match operador {
        Existe | NaoExiste => {
            if b.valor.is_some() || b.valor_de.is_some() {
                return erro(format!("operador '{op_nome}' não usa 'valor'"));
            }
            Esperado::Nenhum
        }
        Regex | NaoRegex => match &b.valor {
            Some(Yaml::String(s)) if b.valor_de.is_none() => {
                Esperado::Regex(regex::Regex::new(s).map_err(|e| ErroPerfil(format!("expressão regular inválida: {e}")))?)
            }
            _ => return erro(format!("operador '{op_nome}' exige 'valor' com a expressão regular em texto")),
        },
        Em | NaoEm => match &b.valor {
            Some(Yaml::Sequence(v)) if !v.is_empty() && b.valor_de.is_none() => {
                Esperado::Lista(v.iter().map(dado).collect::<Result<_, _>>()?)
            }
            _ => return erro(format!("operador '{op_nome}' exige 'valor' com uma lista não vazia")),
        },
        _ => match (&b.valor, &b.valor_de) {
            (Some(v), None) => Esperado::Literal(dado(v)?),
            (None, Some(de)) => Esperado::De(if de.contains('@') { alvo_campo(de)? } else { alvo_mediainfo(de)? }),
            (None, None) => return erro(format!("operador '{op_nome}' exige 'valor' ou 'valor_de'")),
            (Some(_), Some(_)) => return erro("use 'valor' ou 'valor_de', não os dois".into()),
        },
    };
    Ok(Teste::Valor { alvo, operador, esperado, quantificador })
}

fn dado(v: &Yaml) -> Result<Dado, ErroPerfil> {
    match v {
        Yaml::String(s) => Ok(Dado::de_texto(s)),
        Yaml::Number(n) => Ok(match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => Dado::de_int(i as i128),
            (_, Some(u), _) => Dado::de_int(u as i128),
            (_, _, Some(f)) => Dado::de_float(f),
            _ => Dado::de_texto(&n.to_string()),
        }),
        _ => Err(ErroPerfil("'valor' deve ser texto ou número (ou lista deles, para 'em')".into())),
    }
}
