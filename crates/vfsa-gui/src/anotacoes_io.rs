//! Arquivo de anotações (JSON): modelo, validação, mesclagem, detecção de
//! divergência com a evidência, hashes e data/hora UTC. Lógica pura: nada
//! aqui depende do egui.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};

/// Versão do formato do arquivo de anotações.
pub const VERSAO_FORMATO: u32 = 2;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnotacaoSalva {
    pub offset: u64,
    pub tamanho: u64,
    /// Caminho automático (versão 2). Ausente nos arquivos da versão 1.
    #[serde(default)]
    pub local: String,
    #[serde(default)]
    pub observacao: String,
    /// Só existe na versão 1 (o texto único de então); nunca é gravado.
    #[serde(default, skip_serializing)]
    pub legenda: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArquivoAnotacoes {
    pub versao_formato: u32,
    pub versao_vfsa: String,
    /// Nome do arquivo de evidência, sem caminho.
    pub arquivo: String,
    pub tamanho: u64,
    /// SHA-256 da evidência, em hexadecimal minúsculo.
    pub sha256: String,
    /// SHA-512 da evidência (hexadecimal minúsculo). Ausente em arquivos
    /// salvos antes de existir; nesse caso a conferência usa o SHA-256.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha512: Option<String>,
    /// Momento do salvamento, UTC, ISO-8601 (`2025-01-31T12:00:00Z`).
    pub salvo_em: String,
    pub anotacoes: Vec<AnotacaoSalva>,
}

impl ArquivoAnotacoes {
    pub fn para_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
}

/// Interpreta e valida o conteúdo de um arquivo de anotações.
pub fn interpretar(texto: &str) -> Result<ArquivoAnotacoes, String> {
    // Verifica a versão antes do restante, para dar uma mensagem clara.
    let bruto: serde_json::Value =
        serde_json::from_str(texto).map_err(|e| format!("O arquivo não é um JSON válido: {e}"))?;
    let obj = bruto.as_object().ok_or("O arquivo não contém um objeto JSON de anotações.")?;
    match obj.get("versao_formato").and_then(|v| v.as_u64()) {
        None => return Err("O arquivo não informa \"versao_formato\"; não parece um arquivo de anotações do VFSA.".into()),
        Some(v) if v == 0 || v > VERSAO_FORMATO as u64 => {
            return Err(format!("Versão de formato não suportada: {v} (este VFSA lê as versões 1 a {VERSAO_FORMATO})."))
        }
        Some(_) => {}
    }
    serde_json::from_value::<ArquivoAnotacoes>(bruto).map_err(|e| format!("Arquivo de anotações inválido: {e}"))
}

/// Descreve, em texto, tudo que difere entre o arquivo de anotações e a
/// evidência ativa. Compara o SHA-512 quando o arquivo o traz; senão, o SHA-256.
/// Os hashes atuais são `None` quando ainda não estão disponíveis.
pub fn divergencias(arq: &ArquivoAnotacoes, tamanho: u64, sha512_atual: Option<&str>, sha256_atual: Option<&str>) -> Vec<String> {
    let mut v = Vec::new();
    if arq.tamanho != tamanho {
        v.push(format!("Tamanho: o arquivo de anotações registra {} bytes; o arquivo aberto tem {tamanho} bytes.", arq.tamanho));
    }
    let (nome, registrado, atual) = match &arq.sha512 {
        Some(h) => ("SHA-512", h.as_str(), sha512_atual),
        None => ("SHA-256", arq.sha256.as_str(), sha256_atual),
    };
    match atual {
        Some(h) if !h.eq_ignore_ascii_case(registrado.trim()) => v.push(format!(
            "{nome} registrado: {}\n{nome} do arquivo aberto: {h}",
            registrado.trim().to_ascii_lowercase()
        )),
        Some(_) => {}
        None => v.push(format!("{nome}: não foi possível calcular o hash do arquivo aberto para comparar.")),
    }
    v
}

/// Converte os itens lidos para o modelo atual, recalculando `local` com
/// `local_de(offset, tamanho)`. Na v1, a legenda vira observação só se diferir
/// do local recalculado (lá, nota vazia era gravada como o caminho do nó).
/// Devolve os itens e quantos tiveram o `local` gravado (v2) diferente do recalculado.
pub fn normalizar(arq: &ArquivoAnotacoes, local_de: impl Fn(u64, u64) -> String) -> (Vec<AnotacaoSalva>, usize) {
    let mut recalculados = 0;
    let itens = arq
        .anotacoes
        .iter()
        .map(|a| {
            let local = local_de(a.offset, a.tamanho);
            let observacao = if arq.versao_formato == 1 {
                a.legenda.clone().filter(|l| *l != local).unwrap_or_default()
            } else {
                if a.local != local {
                    recalculados += 1;
                }
                a.observacao.clone()
            };
            AnotacaoSalva { offset: a.offset, tamanho: a.tamanho, local, observacao, legenda: None }
        })
        .collect();
    (itens, recalculados)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Mescla {
    pub novas: Vec<AnotacaoSalva>,
    /// Ignoradas por cair (total ou parcialmente) fora do arquivo.
    pub fora: usize,
    /// Ignoradas por já existirem (mesmo offset, tamanho e observação).
    pub duplicadas: usize,
}

/// Decide quais anotações do arquivo entram, dado o que o documento já tem.
pub fn mesclar(existentes: &[AnotacaoSalva], do_arquivo: &[AnotacaoSalva], tamanho_evidencia: u64) -> Mescla {
    let mut vistos: HashSet<(u64, u64, &str)> =
        existentes.iter().map(|a| (a.offset, a.tamanho, a.observacao.as_str())).collect();
    let mut m = Mescla::default();
    for a in do_arquivo {
        let dentro = a.tamanho > 0 && a.offset.checked_add(a.tamanho).is_some_and(|fim| fim <= tamanho_evidencia);
        if !dentro {
            m.fora += 1;
        } else if !vistos.insert((a.offset, a.tamanho, a.observacao.as_str())) {
            m.duplicadas += 1;
        } else {
            m.novas.push(a.clone());
        }
    }
    m
}

pub fn hex(bytes: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(D[(b >> 4) as usize] as char);
        s.push(D[(b & 15) as usize] as char);
    }
    s
}

/// SHA-512 e SHA-256 em uma única passada, em blocos (a evidência pode ter
/// vários GB). `None` se cancelado. Devolve `(sha512, sha256)`.
pub fn hashes_hex(dados: &[u8], cancelar: &AtomicBool) -> Option<(String, String)> {
    let (mut s5, mut s2) = (Sha512::new(), Sha256::new());
    for bloco in dados.chunks(8 << 20) {
        if cancelar.load(Ordering::Relaxed) {
            return None;
        }
        s5.update(bloco);
        s2.update(bloco);
    }
    Some((hex(&s5.finalize()), hex(&s2.finalize())))
}

/// Segundos desde a época Unix -> `AAAA-MM-DDThh:mm:ssZ` (UTC).
pub fn iso_utc(segundos: i64) -> String {
    let dias = segundos.div_euclid(86_400);
    let resto = segundos.rem_euclid(86_400);
    // Dias -> data civil (algoritmo de Howard Hinnant).
    let z = dias + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dia = doy - (153 * mp + 2) / 5 + 1;
    let mes = if mp < 10 { mp + 3 } else { mp - 9 };
    let ano = yoe + era * 400 + i64::from(mes <= 2);
    format!("{ano:04}-{mes:02}-{dia:02}T{:02}:{:02}:{:02}Z", resto / 3600, resto % 3600 / 60, resto % 60)
}

pub fn agora_iso() -> String {
    let s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    iso_utc(s)
}

/// O que fazer, ao achar o hash de um documento, com as anotações que o caso guarda para ele.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcaoCaso {
    Nada,
    /// O documento não tem anotações: carrega as do caso sem marcá-lo como alterado.
    CarregarAuto,
    /// O documento já tem anotações próprias: só oferece mesclar.
    OferecerMesclar,
}

pub fn decidir_carga_caso(do_documento: usize, do_caso: usize) -> AcaoCaso {
    match (do_documento, do_caso) {
        (_, 0) => AcaoCaso::Nada,
        (0, _) => AcaoCaso::CarregarAuto,
        _ => AcaoCaso::OferecerMesclar,
    }
}

/// Onde as anotações do documento estão guardadas no momento.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Onde {
    #[default]
    NaoSalvas,
    /// Rótulo do caso (número e/ou nome).
    Caso(String),
    /// Nome do arquivo (sem pasta).
    Arquivo(String),
}

pub fn texto_onde(o: &Onde) -> String {
    match o {
        Onde::NaoSalvas => "Não salvas".into(),
        Onde::Caso(c) => format!("Salvas no caso {c}"),
        Onde::Arquivo(a) => format!("Salvas em {a}"),
    }
}

fn plural(n: usize, um: &str, varios: &str) -> String {
    if n == 1 {
        format!("1 {um}")
    } else {
        format!("{n} {varios}")
    }
}

pub fn texto_carregadas_do_caso(n: usize) -> String {
    format!("{} do caso", plural(n, "anotação carregada", "anotações carregadas"))
}

pub fn texto_oferta_caso(n: usize) -> String {
    if n == 1 {
        "O caso tem 1 anotação para este arquivo".into()
    } else {
        format!("O caso tem {n} anotações para este arquivo")
    }
}

/// Quantas anotações o caso guarda para cada SHA-256.
pub fn contagens_por_sha(todas: &std::collections::HashMap<String, Vec<vfsa_batch::Anotacao>>) -> std::collections::HashMap<String, usize> {
    todas.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.len())).collect()
}

/// Texto da coluna "Anotações" do Lote: vazio quando não há nenhuma.
pub fn texto_contagem(mapa: &std::collections::HashMap<String, usize>, sha256: &str) -> String {
    match mapa.get(&sha256.to_ascii_lowercase()) {
        Some(n) if *n > 0 => n.to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn a(o: u64, t: u64, l: &str) -> AnotacaoSalva {
        AnotacaoSalva { offset: o, tamanho: t, local: "L".into(), observacao: l.into(), legenda: None }
    }

    fn arq_v2() -> ArquivoAnotacoes {
        ArquivoAnotacoes {
            versao_formato: 2,
            versao_vfsa: "0.1.0".into(),
            arquivo: "a.mp4".into(),
            tamanho: 100,
            sha256: "AB".into(),
            sha512: None,
            salvo_em: "2025-01-01T00:00:00Z".into(),
            anotacoes: vec![a(0, 4, "ftyp")],
        }
    }

    #[test]
    fn ida_e_volta_json() {
        let x = arq_v2();
        assert_eq!(interpretar(&x.para_json()).unwrap(), x);
    }

    #[test]
    fn json_invalido_ou_versao_errada() {
        assert!(interpretar("não é json").unwrap_err().contains("JSON"));
        assert!(interpretar("[1,2]").is_err());
        assert!(interpretar("{}").is_err());
        let mut v: serde_json::Value = serde_json::from_str(&arq_v2().para_json()).unwrap();
        v["versao_formato"] = 3.into();
        assert!(interpretar(&v.to_string()).unwrap_err().contains("não suportada"));
        let mut v: serde_json::Value = serde_json::from_str(&arq_v2().para_json()).unwrap();
        v.as_object_mut().unwrap().remove("tamanho");
        assert!(interpretar(&v.to_string()).unwrap_err().contains("inválido"));
    }

    #[test]
    fn migracao_v1_e_recalculo_v2() {
        let v1 = r#"{"versao_formato":1,"versao_vfsa":"0","arquivo":"a","tamanho":10,"sha256":"x","salvo_em":"t",
            "anotacoes":[{"offset":0,"tamanho":2,"legenda":"moov/mvhd"},{"offset":2,"tamanho":2,"legenda":"nota minha"}]}"#;
        let arq = interpretar(v1).unwrap();
        let (itens, rec) = normalizar(&arq, |_, _| "moov/mvhd".into());
        assert_eq!(rec, 0);
        assert_eq!(itens[0].observacao, "");
        assert_eq!(itens[1].observacao, "nota minha");
        assert_eq!(itens[1].local, "moov/mvhd");

        let mut x = arq_v2();
        x.anotacoes = vec![a(0, 4, "obs"), AnotacaoSalva { local: "novo".into(), ..a(4, 2, "o2") }];
        let (itens, rec) = normalizar(&x, |_, _| "novo".into());
        assert_eq!(rec, 1);
        assert_eq!(itens[0].observacao, "obs");
        assert!(itens.iter().all(|i| i.local == "novo"));
        assert!(!x.para_json().contains("legenda"));
    }

    #[test]
    fn divergencias_tamanho_e_hash() {
        let x = arq_v2();
        // Sem SHA-512 no arquivo (salvo antes): compara o SHA-256 e ignora o SHA-512 atual.
        assert!(divergencias(&x, 100, Some("zz"), Some("ab")).is_empty());
        assert_eq!(divergencias(&x, 99, Some("zz"), Some("ab")).len(), 1);
        assert_eq!(divergencias(&x, 100, Some("zz"), Some("cd")).len(), 1);
        assert_eq!(divergencias(&x, 5, Some("zz"), Some("cd")).len(), 2);
        assert_eq!(divergencias(&x, 100, None, None).len(), 1);
        // Com SHA-512 no arquivo: ele manda; o SHA-256 diferente não gera aviso.
        let mut y = arq_v2();
        y.sha512 = Some("EF".into());
        assert!(divergencias(&y, 100, Some("ef"), Some("outro")).is_empty());
        let d = divergencias(&y, 100, Some("00"), Some("ab"));
        assert_eq!(d.len(), 1);
        assert!(d[0].starts_with("SHA-512 registrado: ef"));
        assert_eq!(divergencias(&y, 100, None, Some("ab")).len(), 1);
        // Arquivo antigo (sem o campo) carrega e não serializa o campo.
        let antigo = arq_v2().para_json();
        assert!(!antigo.contains("sha512"));
        assert_eq!(interpretar(&antigo).unwrap().sha512, None);
        assert!(y.para_json().contains("\"sha512\": \"EF\""));
    }

    #[test]
    fn mescla_ignora_fora_e_duplicadas() {
        let ex = vec![a(0, 4, "x")];
        let novas = vec![a(0, 4, "x"), a(0, 4, "y"), a(98, 2, "fim"), a(99, 2, "fora"), a(5, 0, "vazia"), a(u64::MAX, 2, "ov"), a(0, 4, "y")];
        let m = mesclar(&ex, &novas, 100);
        assert_eq!(m.novas, vec![a(0, 4, "y"), a(98, 2, "fim")]);
        assert_eq!(m.fora, 3);
        assert_eq!(m.duplicadas, 2);
    }

    #[test]
    fn hex_e_hashes() {
        assert_eq!(hex(&[0, 0xab, 0xff]), "00abff");
        let nao = AtomicBool::new(false);
        let (s5, s2) = hashes_hex(b"abc", &nao).unwrap();
        assert_eq!(s2, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(&s5[..32], "ddaf35a193617abacc417349ae204131");
        assert_eq!(s5.len(), 128);
        assert_eq!(hashes_hex(b"", &nao).unwrap().1, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hashes_hex(b"abc", &nao).unwrap().0, vfsa_batch::util::sha512_hex(b"abc"));
        assert!(hashes_hex(b"abc", &AtomicBool::new(true)).is_none());
    }

    #[test]
    fn decisao_de_carga_do_caso() {
        assert_eq!(decidir_carga_caso(0, 0), AcaoCaso::Nada);
        assert_eq!(decidir_carga_caso(3, 0), AcaoCaso::Nada);
        assert_eq!(decidir_carga_caso(0, 2), AcaoCaso::CarregarAuto);
        assert_eq!(decidir_carga_caso(1, 2), AcaoCaso::OferecerMesclar);
    }

    #[test]
    fn textos_de_situacao() {
        assert_eq!(texto_onde(&Onde::NaoSalvas), "Não salvas");
        assert_eq!(texto_onde(&Onde::Caso("12/2025 — X".into())), "Salvas no caso 12/2025 — X");
        assert_eq!(texto_onde(&Onde::Arquivo("a.json".into())), "Salvas em a.json");
        assert_eq!(texto_carregadas_do_caso(1), "1 anotação carregada do caso");
        assert_eq!(texto_carregadas_do_caso(4), "4 anotações carregadas do caso");
        assert_eq!(texto_oferta_caso(1), "O caso tem 1 anotação para este arquivo");
        assert_eq!(texto_oferta_caso(3), "O caso tem 3 anotações para este arquivo");
    }

    #[test]
    fn contagem_por_linha() {
        let mut todas = std::collections::HashMap::new();
        todas.insert("ABC".to_string(), vec![vfsa_batch::Anotacao::default(), vfsa_batch::Anotacao::default()]);
        todas.insert("def".to_string(), vec![]);
        let m = contagens_por_sha(&todas);
        assert_eq!(texto_contagem(&m, "abc"), "2");
        assert_eq!(texto_contagem(&m, "def"), "");
        assert_eq!(texto_contagem(&m, "zzz"), "");
        assert_eq!(texto_contagem(&m, ""), "");
    }

    #[test]
    fn data_utc() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso_utc(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(iso_utc(-1), "1969-12-31T23:59:59Z");
    }
}
