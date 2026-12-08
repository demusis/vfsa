//! Extração de dados do arquivo para exame em outros programas.
//!
//! Funções puras: recebem os bytes do arquivo e a árvore já montada, e
//! escrevem num destino escolhido por quem chama. Nada é gravado junto da
//! evidência.
//!
//! Além da cópia crua de um intervalo, tratam do vídeo H.264/H.265 de
//! MP4/MOV: os trechos do `mdat` que o índice não referencia podem ser
//! convertidos em fluxo elementar Annex B (códigos de início `00 00 00 01`),
//! reproduzível por programas comuns, e uma trilha inteira (ou uma faixa das
//! suas amostras) pode ser exportada do mesmo modo para conferência.

use crate::gop::TipoQuadro;
use crate::model::{Node, ParsedFile, Value};
use crate::nal::{self, Codec};
use std::fmt;
use std::io::Write;

/// Trechos não referenciados menores que isto são alinhamento (como em `isobmff`).
const LACUNA_MINIMA: u64 = 16;
/// Até onde procurar, em cada trecho, o início de uma unidade NAL.
const LIMITE_BUSCA: u64 = 4 << 20;
/// Unidades plausíveis seguidas para aceitar um ponto de sincronismo.
const MINIMO_ENCADEADAS: usize = 3;
const CODIGO_DE_INICIO: [u8; 4] = [0, 0, 0, 1];

#[derive(Debug)]
pub enum ErroExtracao {
    ForaDoArquivo { offset: u64, tamanho: u64, arquivo: u64 },
    SemVideo(String),
    AnaliseLimitada,
    Escrita(std::io::Error),
}

impl fmt::Display for ErroExtracao {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErroExtracao::ForaDoArquivo { offset, tamanho, arquivo } => {
                write!(f, "O intervalo de {tamanho} bytes a partir de 0x{offset:X} passa do fim do arquivo ({arquivo} bytes).")
            }
            ErroExtracao::SemVideo(m) => f.write_str(m),
            ErroExtracao::AnaliseLimitada => f.write_str("O arquivo tem amostras ou itens demais para o detalhamento completo; os trechos não referenciados não foram determinados."),
            ErroExtracao::Escrita(e) => write!(f, "Falha ao gravar a saída: {e}"),
        }
    }
}

impl std::error::Error for ErroExtracao {}

impl From<std::io::Error> for ErroExtracao {
    fn from(e: std::io::Error) -> Self {
        ErroExtracao::Escrita(e)
    }
}

/// Copia `tamanho` bytes a partir de `offset`, sem interpretação.
pub fn extrair_intervalo(dados: &[u8], offset: u64, tamanho: u64, saida: &mut impl Write) -> Result<(), ErroExtracao> {
    let arquivo = dados.len() as u64;
    match offset.checked_add(tamanho) {
        Some(fim) if fim <= arquivo => {
            saida.write_all(&dados[offset as usize..fim as usize])?;
            Ok(())
        }
        _ => Err(ErroExtracao::ForaDoArquivo { offset, tamanho, arquivo }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Intervalo {
    pub offset: u64,
    pub tamanho: u64,
}

/// Trechos do `mdat` que nenhuma amostra do índice nem trecho de item HEIF
/// referencia (a partir de 16 bytes), em ordem de arquivo. Num arquivo sem
/// índice, o `mdat` inteiro.
pub fn intervalos_nao_referenciados(arquivo: &ParsedFile) -> Result<Vec<Intervalo>, ErroExtracao> {
    // Os nós do mdat são as amostras do índice e os trechos de itens HEIF (iloc).
    if arquivo.diagnostics.iter().any(|d| d.code == "ISO-AMOSTRAS-LIMITADAS" || d.code == "ISO-ITENS-LIMITADOS") {
        return Err(ErroExtracao::AnaliseLimitada);
    }
    let mut out = Vec::new();
    for mdat in arquivo.root.iter().filter(|n| n.name == "mdat") {
        let (ini, fim) = (mdat.offset.saturating_add(mdat.header_size), mdat.offset.saturating_add(mdat.size));
        let mut usados: Vec<(u64, u64)> = mdat.children.iter().map(|c| (c.offset, c.offset.saturating_add(c.size))).collect();
        usados.sort_unstable();
        let mut cursor = ini;
        for (de, ate) in usados.into_iter().chain([(fim, fim)]) {
            let de = de.min(fim);
            if de > cursor && de - cursor >= LACUNA_MINIMA {
                out.push(Intervalo { offset: cursor, tamanho: de - cursor });
            }
            cursor = cursor.max(ate);
        }
    }
    Ok(out)
}

/// Trilha de vídeo H.264/H.265 do MP4/MOV e a sua configuração.
struct TrilhaVideo<'a> {
    track: u64,
    codec: Codec,
    cfg: nal::Configuracao<'a>,
}

fn uint(n: &Node, campo: &str) -> Option<u64> {
    match n.field(campo).map(|f| &f.value) {
        Some(Value::UInt(v)) => Some(*v),
        _ => None,
    }
}

fn filho<'a>(n: &'a Node, caminho: &[&str]) -> Option<&'a Node> {
    caminho.iter().try_fold(n, |n, nome| n.children.iter().find(|c| c.name == *nome))
}

fn trilha_de_video<'a>(dados: &'a [u8], arquivo: &ParsedFile, trilha: Option<u64>) -> Result<TrilhaVideo<'a>, ErroExtracao> {
    let moov = arquivo.root.iter().find(|n| n.name == "moov");
    for trak in moov.iter().flat_map(|m| &m.children).filter(|n| n.name == "trak") {
        let track = filho(trak, &["tkhd"]).and_then(|n| uint(n, "track_ID")).unwrap_or(0);
        if trilha.is_some_and(|t| t != track) {
            continue;
        }
        let Some(entrada) = filho(trak, &["mdia", "minf", "stbl", "stsd"]).and_then(|s| s.children.first()) else { continue };
        let (codec, caixa) = match entrada.name.as_str() {
            "avc1" | "avc3" => (Codec::H264, "avcC"),
            "hvc1" | "hev1" => (Codec::H265, "hvcC"),
            _ => continue,
        };
        let Some(c) = entrada.children.iter().find(|c| c.name == caixa) else { continue };
        let fim = c.offset.saturating_add(c.size).min(dados.len() as u64);
        let ini = c.offset.saturating_add(c.header_size).min(fim);
        let Some(cfg) = nal::configuracao(codec, &dados[ini as usize..fim as usize]) else {
            return Err(ErroExtracao::SemVideo(format!("A configuração {caixa} da trilha {track} está incompleta; sem ela não há como montar o fluxo.")));
        };
        return Ok(TrilhaVideo { track, codec, cfg });
    }
    Err(ErroExtracao::SemVideo(match trilha {
        Some(t) => format!("A trilha {t} não existe ou não é vídeo H.264/H.265 com configuração avcC/hvcC."),
        None => "O arquivo não tem trilha de vídeo H.264/H.265 com configuração avcC/hvcC; sem os conjuntos de parâmetros e o tamanho do prefixo das unidades não há como montar um fluxo reproduzível.".into(),
    }))
}

/// Próxima unidade prefixada pelo tamanho em `pos` (corpo e tamanho do corpo),
/// se couber até `fim` e, com `verificar`, se o cabeçalho for plausível.
fn proxima(dados: &[u8], pos: u64, fim: u64, lp: u64, codec: Codec, verificar: bool) -> Option<(u64, u64)> {
    let corpo = pos.checked_add(lp)?;
    if corpo >= fim {
        return None;
    }
    let n = dados.get(pos as usize..corpo as usize)?.iter().fold(0u64, |a, b| (a << 8) | *b as u64);
    if n == 0 || n > fim - corpo {
        return None;
    }
    let c = dados.get(corpo as usize..(corpo + n) as usize)?;
    (!verificar || nal::cabecalho_plausivel(codec, c)).then_some((corpo, n))
}

/// Primeiro deslocamento a partir de `pos` em que começa uma cadeia de
/// unidades plausíveis: ao menos `MINIMO_ENCADEADAS`, ou menos que isso se a
/// cadeia termina exatamente em `fim`.
fn sincronizar(dados: &[u8], pos: u64, fim: u64, lp: u64, codec: Codec) -> Option<u64> {
    let ate = fim.min(pos.saturating_add(LIMITE_BUSCA));
    (pos..ate).find(|&s| {
        let mut p = s;
        for _ in 0..MINIMO_ENCADEADAS {
            match proxima(dados, p, fim, lp, codec, true) {
                Some((corpo, n)) if corpo + n == fim => return true,
                Some((corpo, n)) => p = corpo + n,
                None => return false,
            }
        }
        true
    })
}

fn escrever_unidade(saida: &mut impl Write, corpo: &[u8]) -> std::io::Result<()> {
    saida.write_all(&CODIGO_DE_INICIO)?;
    saida.write_all(corpo)
}

fn nome_do_codec(c: Codec) -> &'static str {
    match c {
        Codec::H264 => "H.264",
        Codec::H265 => "H.265",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelatorioIntervalo {
    pub offset: u64,
    pub tamanho: u64,
    /// Unidades NAL recuperadas.
    pub unidades: usize,
    /// Bytes do trecho que pertencem às unidades recuperadas (prefixos incluídos).
    pub aproveitados: u64,
    pub descartados: u64,
    /// Tipos de unidade encontrados e quantas de cada, na ordem do primeiro aparecimento.
    pub tipos: Vec<(String, usize)>,
    /// Há ao menos um quadro-chave (IDR, CRA, BLA ou fatia I).
    pub quadro_chave: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelatorioRecuperacao {
    pub trilha: u64,
    pub codec: &'static str,
    /// Conjuntos de parâmetros (VPS/SPS/PPS) escritos no início da saída.
    pub conjuntos_de_parametros: usize,
    pub intervalos: Vec<RelatorioIntervalo>,
}

/// Converte os trechos não referenciados do `mdat` em fluxo elementar Annex B,
/// com os conjuntos de parâmetros da trilha de vídeo no início. Em cada
/// trecho, procura o primeiro ponto a partir do qual há unidades NAL
/// prefixadas pelo tamanho coerentes (o trecho pode começar no meio de uma)
/// e segue a cadeia; depois de uma incoerência, procura de novo.
pub fn recuperar_nao_referenciados(dados: &[u8], arquivo: &ParsedFile, saida: &mut impl Write) -> Result<RelatorioRecuperacao, ErroExtracao> {
    let v = trilha_de_video(dados, arquivo, None)?;
    let intervalos = intervalos_nao_referenciados(arquivo)?;
    let mut ctx = nal::Contexto::default();
    for u in &v.cfg.unidades {
        escrever_unidade(saida, u)?;
        nal::nome_da_unidade(v.codec, u, &mut ctx);
    }
    let lp = v.cfg.tamanho_prefixo as u64;
    let mut relatorio = RelatorioRecuperacao { trilha: v.track, codec: nome_do_codec(v.codec), conjuntos_de_parametros: v.cfg.unidades.len(), intervalos: Vec::new() };
    for it in intervalos {
        let fim = (it.offset + it.tamanho).min(dados.len() as u64);
        let mut r = RelatorioIntervalo { offset: it.offset, tamanho: it.tamanho, unidades: 0, aproveitados: 0, descartados: 0, tipos: Vec::new(), quadro_chave: false };
        let mut pos = it.offset;
        while pos < fim {
            let Some(s) = sincronizar(dados, pos, fim, lp, v.codec) else { break };
            pos = s;
            while let Some((corpo, n)) = proxima(dados, pos, fim, lp, v.codec, true) {
                let c = &dados[corpo as usize..(corpo + n) as usize];
                escrever_unidade(saida, c)?;
                let nome = nal::nome_da_unidade(v.codec, c, &mut ctx);
                r.quadro_chave |= TipoQuadro::do_nome(&nome).is_some_and(TipoQuadro::chave);
                match r.tipos.iter_mut().find(|t| t.0 == nome) {
                    Some(t) => t.1 += 1,
                    None => r.tipos.push((nome, 1)),
                }
                r.unidades += 1;
                r.aproveitados += corpo + n - pos;
                pos = corpo + n;
            }
        }
        r.descartados = it.tamanho - r.aproveitados;
        relatorio.intervalos.push(r);
    }
    Ok(relatorio)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelatorioExportacao {
    pub trilha: u64,
    pub codec: &'static str,
    pub amostras: usize,
    pub unidades: usize,
    /// Amostras cujas unidades não puderam ser lidas por inteiro (tamanho incoerente).
    pub amostras_incoerentes: usize,
    /// O detalhamento das amostras foi limitado; só as detalhadas foram exportadas.
    pub limitado: bool,
}

/// Exporta como Annex B as amostras de uma trilha de vídeo do índice (a
/// primeira trilha H.264/H.265, se `trilha` for `None`), todas ou só as da
/// `faixa` (índices na ordem de arquivo, base 0), com os conjuntos de
/// parâmetros no início.
pub fn exportar_trilha(dados: &[u8], arquivo: &ParsedFile, trilha: Option<u64>, faixa: Option<std::ops::Range<usize>>, saida: &mut impl Write) -> Result<RelatorioExportacao, ErroExtracao> {
    let v = trilha_de_video(dados, arquivo, trilha)?;
    for u in &v.cfg.unidades {
        escrever_unidade(saida, u)?;
    }
    let lp = v.cfg.tamanho_prefixo as u64;
    let limitado = arquivo.diagnostics.iter().any(|d| d.code == "ISO-AMOSTRAS-LIMITADAS");
    let mut r = RelatorioExportacao { trilha: v.track, codec: nome_do_codec(v.codec), amostras: 0, unidades: 0, amostras_incoerentes: 0, limitado };
    let faixa = faixa.unwrap_or(0..usize::MAX);
    let amostras = arquivo.root.iter().filter(|n| n.name == "mdat").flat_map(|m| &m.children).filter(|a| uint(a, "track") == Some(v.track));
    for a in amostras.skip(faixa.start).take(faixa.end.saturating_sub(faixa.start)) {
        let fim = a.offset.saturating_add(a.size).min(dados.len() as u64);
        let mut pos = a.offset;
        while let Some((corpo, n)) = proxima(dados, pos, fim, lp, v.codec, false) {
            escrever_unidade(saida, &dados[corpo as usize..(corpo + n) as usize])?;
            r.unidades += 1;
            pos = corpo + n;
        }
        if pos != fim {
            r.amostras_incoerentes += 1;
        }
        r.amostras += 1;
    }
    Ok(r)
}
