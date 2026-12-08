//! Assinatura estrutural de um arquivo e comparação com referências.
//!
//! A ideia vem da literatura de análise de contêineres (Gloe et al. 2014;
//! Iuliani et al. 2019; Yang et al. 2020): equipamentos e programas gravam os
//! mesmos nós, na mesma ordem, com os mesmos valores em campos que não
//! dependem do conteúdo. A assinatura guarda esses dois aspectos:
//!
//! - `estrutura`: a sequência dos nós, em ordem de arquivo;
//! - `campos`: valores de campos de identidade (marcas, nomes de manipulador,
//!   nome do codificador etc.).
//!
//! A similaridade é uma medida de proximidade para orientar o exame; não é
//! uma probabilidade e não identifica a origem por si só. Os pesos entre
//! estrutura e campos são uma escolha deste programa, não um valor validado.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vfsa_core::{Node, ParsedFile};

/// Níveis com mais filhos que isto são resumidos (páginas Ogg, chunks de
/// `movi`, fragmentos): entram os primeiros filhos e um resumo dos demais.
const MAX_FILHOS: usize = 64;
const FILHOS_DETALHADOS: usize = 4;
const MAX_PROFUNDIDADE: usize = 12;
/// Limite do tamanho da sequência usada na comparação.
const MAX_SEQUENCIA: usize = 2000;

pub const PESO_ESTRUTURA: f64 = 0.6;
pub const PESO_CAMPOS: f64 = 0.4;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Assinatura {
    pub formato: String,
    /// Caminhos dos nós sem índices, em ordem de arquivo.
    pub estrutura: Vec<String>,
    /// Pares (caminho@campo, valor) dos campos de identidade, em ordem.
    pub campos: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Similaridade {
    /// Combinação ponderada, de 0 a 1.
    pub total: f64,
    pub estrutura: f64,
    /// `None` quando nenhum dos dois arquivos tem campos de identidade.
    pub campos: Option<f64>,
}

/// O nó pai (item do `ilst` nomeado pela chave) é de fabricante, modelo ou programa.
fn chave_de_identidade(caminho: &str) -> bool {
    let Some(pai) = caminho.rsplit('/').nth(1) else { return false };
    let chave = pai.split('[').next().unwrap_or(pai).to_lowercase();
    [".make", ".model", ".manufacturer", ".software"].iter().any(|s| chave.ends_with(s))
}

/// Campos que identificam quem gravou o arquivo e não dependem do conteúdo.
fn campo_de_identidade(formato: &str, no: &str, caminho: &str, campo: &str) -> bool {
    match formato {
        "ISO-BMFF" => match no {
            "ftyp" | "styp" => true,
            "hdlr" => matches!(campo, "component_type" | "handler_type" | "manufacturer" | "name"),
            "mdhd" => matches!(campo, "timescale" | "language"),
            "mvhd" => campo == "timescale",
            "tkhd" => matches!(campo, "layer" | "alternate_group" | "volume"),
            "elst" | "stsd" | "dref" => campo == "entry_count",
            "vmhd" => campo == "graphicsmode",
            "avcC" => matches!(campo, "AVCProfileIndication" | "AVCLevelIndication"),
            "colr" | "pasp" => true,
            _ if matches!(campo, "compressorname" | "vendor") => true,
            // Fabricante e modelo: átomos próprios (Canon) e metadados QuickTime (Apple).
            "manu" | "modl" => campo == "content",
            // Chaves como com.apple.quicktime.make, com.android.manufacturer, …software.
            "data" if chave_de_identidade(caminho) => campo == "value",
            "keys" => campo.starts_with("key["),
            _ => campo == "value" && ["©too", "©swr", "©enc", "©mak", "©mod"].iter().any(|t| caminho.contains(t)),
        },
        "RIFF" => match no {
            "fmt " => matches!(campo, "wFormatTag" | "nChannels" | "wBitsPerSample" | "nBlockAlign"),
            "strh" => matches!(campo, "fccType" | "fccHandler"),
            "strf" => matches!(campo, "biCompression" | "wFormatTag" | "biBitCount"),
            "avih" => matches!(campo, "dwFlags" | "dwStreams"),
            "bext" => campo == "Originator",
            "ISFT" => campo == "value",
            _ => false,
        },
        "Matroska" => {
            campo == "value"
                && matches!(no, "DocType" | "DocTypeVersion" | "DocTypeReadVersion" | "EBMLVersion" | "TimecodeScale" | "MuxingApp" | "WritingApp" | "CodecID" | "TrackType" | "FlagLacing")
        }
        "MP3" => match no {
            "TSSE" | "TENC" => campo == "value",
            "Xing" | "Info" => matches!(campo, "tag" | "encoder"),
            "ID3v2" => campo == "version",
            _ => false,
        },
        "JPEG" => match no {
            "IFD0" => matches!(campo, "Make" | "Model" | "Software" | "YCbCrPositioning" | "ResolutionUnit"),
            "ExifIFD" => matches!(campo, "ExifVersion" | "ColorSpace"),
            "APP0" => matches!(campo, "identifier" | "version" | "density_units"),
            // As tabelas de quantização caracterizam o codificador e o nível de qualidade.
            "DQT" => true,
            n if n.starts_with("SOF") => campo.starts_with("component") || campo == "precision",
            n if n.starts_with("APP") => campo == "identifier",
            _ => false,
        },
        "MPEG-TS" => match no {
            "SDT" => matches!(campo, "service_provider" | "service_name"),
            "PMT" => campo.starts_with("stream") || campo == "pcr_pid",
            "resumo" => campo == "packet_size",
            _ => false,
        },
        "Ogg" => match no {
            "identification" => matches!(campo, "codec" | "audio_channels" | "channel_count" | "pre_skip" | "channel_mapping_family"),
            "comments" => matches!(campo, "vendor" | "ENCODER"),
            _ => false,
        },
        _ => false,
    }
}

pub fn extrair(arquivo: &ParsedFile) -> Assinatura {
    let mut a = Assinatura { formato: arquivo.format.clone(), ..Default::default() };
    nivel(&arquivo.root, "", 0, &mut a);
    // Do fluxo de vídeo entra só o texto que o codificador deixa no primeiro SEI.
    let texto_do_codificador = arquivo
        .root
        .iter()
        .filter(|n| n.name == "mdat")
        .flat_map(|m| m.children.iter().take(64))
        .flat_map(|q| &q.children)
        .find_map(|nal| nal.field("user_data").map(|f| f.value.to_string()));
    if let Some(t) = texto_do_codificador {
        // Só o início identifica o codificador; o resto são opções que variam por arquivo.
        a.campos.push(("mdat/quadro/SEI@user_data".into(), t.chars().take(24).collect()));
    }
    a
}

fn nivel(nos: &[Node], prefixo: &str, profundidade: usize, a: &mut Assinatura) {
    if profundidade > MAX_PROFUNDIDADE {
        return;
    }
    let resumir = nos.len() > MAX_FILHOS;
    let detalhados = if resumir { FILHOS_DETALHADOS } else { nos.len() };
    for n in &nos[..detalhados] {
        let caminho = if prefixo.is_empty() { n.name.clone() } else { format!("{prefixo}/{}", n.name) };
        a.estrutura.push(caminho.clone());
        for f in &n.fields {
            if campo_de_identidade(&a.formato, &n.name, &caminho, &f.name) {
                a.campos.push((format!("{caminho}@{}", f.name), f.value.to_string()));
            }
        }
        // O interior do mdat (quadros e unidades NAL) depende do conteúdo
        // gravado, não de quem gravou: fica fora da assinatura.
        if n.name != "mdat" {
            nivel(&n.children, &caminho, profundidade + 1, a);
        }
    }
    if resumir {
        let mut nomes: Vec<&str> = nos[detalhados..].iter().map(|n| n.name.as_str()).collect();
        nomes.sort_unstable();
        nomes.dedup();
        a.estrutura.push(format!("{prefixo}/{{{}}}*", nomes.join(",")));
    }
}

impl Assinatura {
    /// Identificador curto da estrutura: arquivos com o mesmo valor têm
    /// exatamente a mesma sequência de nós.
    pub fn grupo(&self) -> String {
        let mut h = Sha256::new();
        h.update(self.formato.as_bytes());
        for e in &self.estrutura {
            h.update([0]);
            h.update(e.as_bytes());
        }
        h.finalize()[..4].iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn similaridade(&self, outra: &Assinatura) -> Similaridade {
        if self.formato != outra.formato {
            return Similaridade { total: 0.0, estrutura: 0.0, campos: None };
        }
        let estrutura = dice_lcs(&self.estrutura, &outra.estrutura);
        let campos = (!self.campos.is_empty() || !outra.campos.is_empty()).then(|| dice_multiconjunto(&self.campos, &outra.campos));
        let total = match campos {
            Some(c) => PESO_ESTRUTURA * estrutura + PESO_CAMPOS * c,
            None => estrutura,
        };
        Similaridade { total, estrutura, campos }
    }
}

/// 2·LCS / (|a| + |b|): sensível à ordem dos nós.
fn dice_lcs(a: &[String], b: &[String]) -> f64 {
    let (a, b) = (&a[..a.len().min(MAX_SEQUENCIA)], &b[..b.len().min(MAX_SEQUENCIA)]);
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let mut anterior = vec![0u32; b.len() + 1];
    let mut atual = vec![0u32; b.len() + 1];
    for x in a {
        for (j, y) in b.iter().enumerate() {
            atual[j + 1] = if x == y { anterior[j] + 1 } else { anterior[j + 1].max(atual[j]) };
        }
        std::mem::swap(&mut anterior, &mut atual);
    }
    2.0 * anterior[b.len()] as f64 / (a.len() + b.len()) as f64
}

/// 2·|a ∩ b| / (|a| + |b|), contando repetições.
fn dice_multiconjunto(a: &[(String, String)], b: &[(String, String)]) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let mut restantes: Vec<&(String, String)> = b.iter().collect();
    let mut comuns = 0;
    for x in a {
        if let Some(i) = restantes.iter().position(|y| *y == x) {
            restantes.swap_remove(i);
            comuns += 1;
        }
    }
    2.0 * comuns as f64 / (a.len() + b.len()) as f64
}

/// Arquivo de origem conhecida usado como exemplo de uma referência.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Exemplar {
    pub arquivo: String,
    pub sha256: String,
    pub assinatura: Assinatura,
}

/// Assinatura de referência: um nome (equipamento, aplicativo) e os arquivos
/// de origem conhecida que a definem.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Referencia {
    pub formato_versao: u32,
    pub nome: String,
    pub descricao: String,
    pub criada_em: String,
    pub exemplares: Vec<Exemplar>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Proximidade {
    pub referencia: String,
    /// Exemplar mais parecido dentro da referência.
    pub exemplar: String,
    pub similaridade: Similaridade,
}

impl Referencia {
    /// Menor similaridade entre os exemplares: indica o quanto a própria
    /// referência varia. `None` com menos de dois exemplares.
    pub fn consistencia(&self) -> Option<f64> {
        let mut menor: Option<f64> = None;
        for (i, a) in self.exemplares.iter().enumerate() {
            for b in &self.exemplares[i + 1..] {
                let s = a.assinatura.similaridade(&b.assinatura).total;
                menor = Some(menor.map_or(s, |m| m.min(s)));
            }
        }
        menor
    }

    /// Similaridade com o exemplar mais próximo.
    pub fn comparar(&self, a: &Assinatura) -> Option<Proximidade> {
        self.exemplares
            .iter()
            .map(|e| (e, e.assinatura.similaridade(a)))
            .max_by(|x, y| x.1.total.total_cmp(&y.1.total))
            .map(|(e, s)| Proximidade { referencia: self.nome.clone(), exemplar: e.arquivo.clone(), similaridade: s })
    }
}

/// Referências ordenadas da mais para a menos parecida; só as do mesmo formato.
pub fn mais_proximas(referencias: &[Referencia], a: &Assinatura) -> Vec<Proximidade> {
    let mut v: Vec<Proximidade> = referencias.iter().filter_map(|r| r.comparar(a)).filter(|p| p.similaridade.total > 0.0).collect();
    v.sort_by(|x, y| y.similaridade.total.total_cmp(&x.similaridade.total));
    v
}

/// Lê todas as referências (`*.json`) de uma pasta. Arquivos inválidos são
/// devolvidos como erros, não ignorados.
pub fn carregar_biblioteca(dir: &std::path::Path) -> (Vec<Referencia>, Vec<String>) {
    let (mut refs, mut erros) = (Vec::new(), Vec::new());
    let Ok(entradas) = std::fs::read_dir(dir) else {
        return (refs, erros); // pasta ainda não existe: biblioteca vazia
    };
    let mut caminhos: Vec<_> = entradas.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    caminhos.sort();
    for p in caminhos {
        match std::fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<Referencia>(&t).map_err(|e| e.to_string())) {
            Ok(r) => refs.push(r),
            Err(e) => erros.push(format!("{}: {e}", p.display())),
        }
    }
    (refs, erros)
}

/// Pasta padrão da biblioteca de referências do usuário.
pub fn biblioteca_padrao() -> Option<std::path::PathBuf> {
    std::env::var_os("APPDATA").map(|a| std::path::Path::new(&a).join("VFSA").join("assinaturas"))
}

#[cfg(test)]
mod testes_de_chave {
    use super::*;

    #[test]
    fn chaves_de_fabricante_modelo_e_programa() {
        for c in ["com.apple.quicktime.make", "com.apple.quicktime.model[2]", "com.android.manufacturer", "com.android.model", "com.apple.quicktime.software"] {
            assert!(campo_de_identidade("ISO-BMFF", "data", &format!("moov/meta/ilst/{c}/data"), "value"), "{c}");
        }
        for c in ["com.apple.quicktime.creationdate", "com.apple.quicktime.location.ISO6709"] {
            assert!(!campo_de_identidade("ISO-BMFF", "data", &format!("moov/meta/ilst/{c}/data"), "value"), "{c}");
        }
    }
}
