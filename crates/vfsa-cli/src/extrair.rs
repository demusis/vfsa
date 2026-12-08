//! Comandos `extrair` (intervalo de bytes, trechos não referenciados do `mdat`
//! como Annex B, trilha de vídeo) e `quadros` (estrutura de GOP).

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use vfsa_batch::saida;
use vfsa_batch::util::{linha_csv, sha256_hex};
use vfsa_core::extracao::{self, ErroExtracao};
use vfsa_core::gop::{self, Quadro, ResumoGop, TipoQuadro};
use vfsa_core::Evidence;

pub const AVISO_RECUPERACAO: &str = "O fluxo recuperado pode não ser reproduzível se faltar quadro-chave no trecho. Recuperar zero unidades NAL não prova ausência de conteúdo residual: o trecho pode ter outro formato ou estar fragmentado.";
pub const AVISO_GOP: &str = "GOP fora do padrão é compatível com corte ou emenda sem recodificação integral, mas também ocorre com detecção de mudança de cena, gravadores de CFTV (eventos, troca de taxa) e transmissões.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Modo {
    Intervalo { offset: u64, tamanho: u64 },
    NaoReferenciados,
    Trilha(Option<u64>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgsExtrair {
    pub arquivo: String,
    pub modo: Modo,
    pub saida: String,
    pub json: bool,
}

/// Número decimal ou hexadecimal com `0x`.
pub fn numero(s: &str) -> Result<u64, String> {
    let t = s.trim().replace('_', "");
    let r = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(h) => u64::from_str_radix(h, 16),
        None => t.parse(),
    };
    r.map_err(|_| format!("Número inválido: '{s}' (use decimal ou 0x…)."))
}

/// Erros com o prefixo `USO:` são de uso (mostram a ajuda).
pub fn analisar_extrair(args: &[String]) -> Result<ArgsExtrair, String> {
    let (mut arquivo, mut saida, mut json) = (None, None, false);
    let (mut offset, mut tamanho, mut nao_ref, mut trilha): (Option<u64>, Option<u64>, bool, Option<Option<u64>>) = (None, None, false, None);
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let valor = |i: usize| args.get(i + 1).cloned().ok_or(format!("USO:{a} exige um valor."));
        match a {
            "--json" => json = true,
            "--nao-referenciados" => nao_ref = true,
            "--offset" => {
                offset = Some(numero(&valor(i)?).map_err(|e| format!("USO:--offset: {e}"))?);
                i += 1;
            }
            "--tamanho" => {
                tamanho = Some(numero(&valor(i)?).map_err(|e| format!("USO:--tamanho: {e}"))?);
                i += 1;
            }
            "--saida" => {
                saida = Some(valor(i)?);
                i += 1;
            }
            "--trilha" => {
                // O número da trilha é opcional.
                let n = args.get(i + 1).filter(|v| !v.starts_with("--")).and_then(|v| numero(v).ok());
                if n.is_some() {
                    i += 1;
                }
                trilha = Some(n);
            }
            o if o.starts_with("--") => return Err(format!("USO:Opção desconhecida: {o}")),
            p if arquivo.is_none() => arquivo = Some(p.to_string()),
            _ => return Err("USO:extrair: informe um único arquivo.".into()),
        }
        i += 1;
    }
    let arquivo = arquivo.ok_or("USO:extrair: informe o arquivo analisado.")?;
    let saida = saida.ok_or("USO:extrair: informe o arquivo de saída com --saida.")?;
    let intervalo = offset.is_some() || tamanho.is_some();
    let modo = match (intervalo, nao_ref, trilha) {
        (true, false, None) => match (offset, tamanho) {
            (Some(offset), Some(tamanho)) => Modo::Intervalo { offset, tamanho },
            _ => return Err("USO:extrair: --offset e --tamanho vão juntos.".into()),
        },
        (false, true, None) => Modo::NaoReferenciados,
        (false, false, Some(t)) => Modo::Trilha(t),
        (false, false, None) => return Err("USO:extrair: escolha --offset/--tamanho, --nao-referenciados ou --trilha.".into()),
        _ => return Err("USO:extrair: use só um dos modos (--offset/--tamanho, --nao-referenciados, --trilha).".into()),
    };
    Ok(ArgsExtrair { arquivo, modo, saida, json })
}

/// Destino aceito pela política de saídas, com o arquivo analisado protegido.
fn destino_permitido(evidencia: &Path, destino: &Path) -> Result<PathBuf, String> {
    saida::destino_permitido(&[evidencia.to_path_buf()], destino)
}

pub fn extrair(args: &[String]) -> ExitCode {
    codigo(analisar_extrair(args).and_then(|a| executar_extrair(&a, &mut io::stdout().lock())))
}

pub fn quadros(args: &[String]) -> ExitCode {
    codigo(analisar_quadros(args).and_then(|a| executar_quadros(&a, &mut io::stdout().lock())))
}

fn codigo(r: Result<u8, String>) -> ExitCode {
    match r {
        Ok(c) => ExitCode::from(c),
        Err(e) if e.starts_with("USO:") => crate::uso(&e[4..]),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

fn abrir(arquivo: &str) -> Result<Evidence, String> {
    Evidence::open(arquivo).map_err(|e| format!("Não foi possível abrir '{arquivo}': {e}"))
}

/// Grava com `escrever` um arquivo novo (a extração nunca sobrescreve), por
/// meio de temporário renomeado só no sucesso; devolve também o SHA-256 da saída.
fn gravar<T>(destino: &Path, escrever: impl FnOnce(&mut BufWriter<File>) -> Result<T, ErroExtracao>) -> Result<(T, String), String> {
    let r = saida::gravar(destino, false, escrever)?;
    let sha = Evidence::open(destino).map(|e| sha256_hex(e.bytes())).map_err(|e| format!("Não foi possível reler '{}': {e}", destino.display()))?;
    Ok((r, sha))
}

pub fn executar_extrair(a: &ArgsExtrair, out: &mut impl Write) -> Result<u8, String> {
    let ev = abrir(&a.arquivo)?;
    let destino = destino_permitido(&ev.path, Path::new(&a.saida))?;
    let dados = ev.bytes();
    let saida = destino.display().to_string();
    let esc = |e: io::Error| e.to_string();
    match &a.modo {
        Modo::Intervalo { offset, tamanho } => {
            // Confere antes de criar o arquivo.
            extracao::extrair_intervalo(dados, *offset, *tamanho, &mut io::sink()).map_err(|e| e.to_string())?;
            let ((), sha) = gravar(&destino, |w| extracao::extrair_intervalo(dados, *offset, *tamanho, w))?;
            if a.json {
                let j = serde_json::json!({ "arquivo": a.arquivo, "offset": offset, "tamanho": tamanho, "saida": saida, "sha256": sha });
                writeln!(out, "{}", serde_json::to_string_pretty(&j).map_err(|e| e.to_string())?).map_err(esc)?;
            } else {
                writeln!(out, "{tamanho} bytes a partir de 0x{offset:X} gravados em {saida}\nSHA-256: {sha}").map_err(esc)?;
            }
        }
        Modo::NaoReferenciados => {
            let parsed = vfsa_core::parse(dados);
            if extracao::intervalos_nao_referenciados(&parsed).map_err(|e| e.to_string())?.is_empty() {
                if a.json {
                    writeln!(out, "{}", serde_json::json!({ "arquivo": a.arquivo, "saida": null, "intervalos": [] })).map_err(esc)?;
                } else {
                    writeln!(out, "O índice referencia todo o conteúdo do mdat (ou o arquivo não é MP4/MOV): nada a recuperar; nenhuma saída gravada.").map_err(esc)?;
                }
                return Ok(0);
            }
            let (r, sha) = gravar(&destino, |w| extracao::recuperar_nao_referenciados(dados, &parsed, w))?;
            if a.json {
                let intervalos: Vec<_> = r
                    .intervalos
                    .iter()
                    .map(|i| {
                        serde_json::json!({
                            "offset": i.offset, "tamanho": i.tamanho, "unidades": i.unidades, "aproveitados": i.aproveitados,
                            "descartados": i.descartados, "quadro_chave": i.quadro_chave,
                            "tipos": i.tipos.iter().map(|(t, n)| serde_json::json!({ "tipo": t, "quantidade": n })).collect::<Vec<_>>(),
                        })
                    })
                    .collect();
                let j = serde_json::json!({
                    "arquivo": a.arquivo, "saida": saida, "sha256": sha, "trilha": r.trilha, "codec": r.codec,
                    "conjuntos_de_parametros": r.conjuntos_de_parametros, "intervalos": intervalos, "aviso": AVISO_RECUPERACAO,
                });
                writeln!(out, "{}", serde_json::to_string_pretty(&j).map_err(|e| e.to_string())?).map_err(esc)?;
            } else {
                texto_recuperacao(out, &r, &saida, &sha).map_err(esc)?;
            }
        }
        Modo::Trilha(t) => {
            let parsed = vfsa_core::parse(dados);
            let (r, sha) = gravar(&destino, |w| extracao::exportar_trilha(dados, &parsed, *t, None, w))?;
            if a.json {
                let j = serde_json::json!({
                    "arquivo": a.arquivo, "saida": saida, "sha256": sha, "trilha": r.trilha, "codec": r.codec, "amostras": r.amostras,
                    "unidades": r.unidades, "amostras_incoerentes": r.amostras_incoerentes, "limitado": r.limitado,
                });
                writeln!(out, "{}", serde_json::to_string_pretty(&j).map_err(|e| e.to_string())?).map_err(esc)?;
            } else {
                writeln!(out, "Trilha {} ({}): {} amostras, {} unidades NAL.", r.trilha, r.codec, r.amostras, r.unidades).map_err(esc)?;
                if r.amostras_incoerentes > 0 {
                    writeln!(out, "{} amostra(s) com tamanhos de unidade incoerentes (lidas só em parte).", r.amostras_incoerentes).map_err(esc)?;
                }
                if r.limitado {
                    writeln!(out, "O detalhamento das amostras foi limitado: só as amostras detalhadas foram exportadas.").map_err(esc)?;
                }
                writeln!(out, "Saída: {saida}\nSHA-256: {sha}").map_err(esc)?;
            }
        }
    }
    Ok(0)
}

fn texto_recuperacao(out: &mut impl Write, r: &extracao::RelatorioRecuperacao, saida: &str, sha: &str) -> io::Result<()> {
    writeln!(out, "Trilha {} ({}): {} conjunto(s) de parâmetros no início da saída.", r.trilha, r.codec, r.conjuntos_de_parametros)?;
    let (mut un, mut ap, mut de) = (0, 0, 0);
    for i in &r.intervalos {
        let tipos: Vec<String> = i.tipos.iter().map(|(t, n)| format!("{t} ×{n}")).collect();
        writeln!(
            out,
            "  0x{:08X}  {} bytes: {} unidade(s) NAL{}, {} aproveitados, {} descartados, {}",
            i.offset,
            i.tamanho,
            i.unidades,
            if tipos.is_empty() { String::new() } else { format!(" ({})", tipos.join(", ")) },
            i.aproveitados,
            i.descartados,
            if i.quadro_chave { "com quadro-chave" } else { "sem quadro-chave" }
        )?;
        (un, ap, de) = (un + i.unidades, ap + i.aproveitados, de + i.descartados);
    }
    writeln!(out, "Total: {} trecho(s), {un} unidade(s) NAL, {ap} bytes aproveitados, {de} descartados.", r.intervalos.len())?;
    writeln!(out, "Saída: {saida}\nSHA-256: {sha}\n\nAviso: {AVISO_RECUPERACAO}")
}

// ---------------------------------------------------------------------------
// quadros
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgsQuadros {
    pub arquivo: String,
    pub json: bool,
    pub csv: Option<String>,
}

pub fn analisar_quadros(args: &[String]) -> Result<ArgsQuadros, String> {
    let (mut arquivo, mut json, mut csv) = (None, false, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json = true,
            "--csv" => csv = Some(it.next().ok_or("USO:--csv exige um arquivo.")?.clone()),
            o if o.starts_with("--") => return Err(format!("USO:Opção desconhecida: {o}")),
            p if arquivo.is_none() => arquivo = Some(p.to_string()),
            _ => return Err("USO:quadros: informe um único arquivo.".into()),
        }
    }
    Ok(ArgsQuadros { arquivo: arquivo.ok_or("USO:quadros: informe o arquivo.")?, json, csv })
}

pub fn rotulo_tipo(t: TipoQuadro) -> &'static str {
    match t {
        TipoQuadro::Idr => "IDR",
        TipoQuadro::I => "I",
        TipoQuadro::P => "P",
        TipoQuadro::B => "B",
        TipoQuadro::Desconhecido => "?",
    }
}

/// Sequência de quadros em CSV (`;`): número no fluxo (base 1), GOP no fluxo
/// (base 1; vazio antes do primeiro quadro-chave), tipo, offset, tamanho e nó.
pub fn csv_quadros(quadros: &[Quadro]) -> String {
    let mut s = linha_csv(&["fluxo", "numero", "gop", "tipo", "offset", "tamanho", "no"].map(String::from));
    let mut cont: Vec<(u64, usize, usize)> = Vec::new();
    for q in quadros {
        let pos = match cont.iter().position(|c| c.0 == q.fluxo) {
            Some(p) => p,
            None => {
                cont.push((q.fluxo, 0, 0));
                cont.len() - 1
            }
        };
        let c = &mut cont[pos];
        c.1 += 1;
        if q.tipo.chave() {
            c.2 += 1;
        }
        let gop = if c.2 == 0 { String::new() } else { c.2.to_string() };
        s.push_str(&linha_csv(&[q.fluxo.to_string(), c.1.to_string(), gop, rotulo_tipo(q.tipo).into(), q.offset.to_string(), q.tamanho.to_string(), q.caminho.clone()]));
    }
    s
}

fn abreviar(c: &str, max: usize) -> String {
    if c.chars().count() <= max {
        c.to_string()
    } else {
        format!("{}…", c.chars().take(max).collect::<String>())
    }
}

fn texto_gop(out: &mut impl Write, resumos: &[ResumoGop]) -> io::Result<()> {
    for r in resumos {
        writeln!(out, "Fluxo {}: {} quadros, {} GOP(s)", r.fluxo, r.quadros, r.gops.len())?;
        match &r.padrao {
            Some(p) => writeln!(out, "  Padrão predominante: {} ({} de {} GOPs completos)", p.descricao, p.ocorrencias, r.gops.len().saturating_sub(1))?,
            None => writeln!(out, "  Sem padrão predominante (menos de dois GOPs completos ou nenhum formato com mais da metade).")?,
        }
        if r.sem_chave_inicial > 0 {
            writeln!(out, "  {} quadro(s) antes do primeiro quadro-chave (gravação iniciada no meio de um GOP).", r.sem_chave_inicial)?;
        }
        if r.ultimo_curto {
            writeln!(out, "  Último GOP mais curto que o padrão, como é natural no fim de uma gravação.")?;
        }
        writeln!(out, "  GOPs fora do padrão: {}", r.desvios.len())?;
        for d in &r.desvios {
            let g = &r.gops[d.gop];
            writeln!(out, "    0x{:08X}  GOP {}  {} quadros  {}  — {}", d.offset, d.gop + 1, g.comprimento, abreviar(&g.cadeia, 40), d.motivo)?;
        }
    }
    Ok(())
}

pub fn executar_quadros(a: &ArgsQuadros, out: &mut impl Write) -> Result<u8, String> {
    let ev = abrir(&a.arquivo)?;
    let destino_csv = match &a.csv {
        Some(c) => Some(destino_permitido(&ev.path, Path::new(c))?),
        None => None,
    };
    let parsed = vfsa_core::parse(ev.bytes());
    let qs = gop::quadros(&parsed.root);
    let resumos = gop::resumir(&qs);
    let esc = |e: io::Error| e.to_string();
    let sha_csv = match &destino_csv {
        Some(d) => {
            let texto = csv_quadros(&qs);
            saida::gravar_bytes(d, texto.as_bytes(), true)?;
            Some(sha256_hex(texto.as_bytes()))
        }
        None => None,
    };
    if a.json {
        let j = serde_json::json!({
            "arquivo": a.arquivo, "quadros": qs.len(), "fluxos": resumos,
            "csv": destino_csv.as_ref().map(|d| d.display().to_string()), "sha256_csv": sha_csv, "observacao": AVISO_GOP,
        });
        writeln!(out, "{}", serde_json::to_string_pretty(&j).map_err(|e| e.to_string())?).map_err(esc)?;
    } else if qs.is_empty() {
        writeln!(out, "Nenhum quadro de vídeo H.264/H.265 detalhado neste arquivo (formato: {}).", parsed.format).map_err(esc)?;
    } else {
        texto_gop(out, &resumos).map_err(esc)?;
        writeln!(out, "\nObservação: {AVISO_GOP}").map_err(esc)?;
    }
    if let (Some(d), Some(sha)) = (&destino_csv, &sha_csv) {
        if !a.json {
            writeln!(out, "CSV: {}\nSHA-256: {sha}", d.display()).map_err(esc)?;
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn numeros_e_argumentos() {
        assert_eq!(numero("0x1F"), Ok(31));
        assert_eq!(numero("1_000"), Ok(1000));
        assert!(numero("1F").is_err());
        let a = analisar_extrair(&args(&["x.mp4", "--offset", "0x10", "--tamanho", "32", "--saida", "o.bin"])).unwrap();
        assert_eq!(a.modo, Modo::Intervalo { offset: 16, tamanho: 32 });
        assert_eq!((a.arquivo.as_str(), a.saida.as_str(), a.json), ("x.mp4", "o.bin", false));
        let a = analisar_extrair(&args(&["--nao-referenciados", "x.mp4", "--saida", "o.h264", "--json"])).unwrap();
        assert_eq!((a.modo, a.json), (Modo::NaoReferenciados, true));
        assert_eq!(analisar_extrair(&args(&["x.mp4", "--trilha", "--saida", "o"])).unwrap().modo, Modo::Trilha(None));
        assert_eq!(analisar_extrair(&args(&["x.mp4", "--trilha", "2", "--saida", "o"])).unwrap().modo, Modo::Trilha(Some(2)));
        // Arquivo depois de --trilha sem número.
        let a = analisar_extrair(&args(&["--trilha", "x.mp4", "--saida", "o"])).unwrap();
        assert_eq!((a.modo, a.arquivo.as_str()), (Modo::Trilha(None), "x.mp4"));
        for ruim in [
            &["x.mp4", "--offset", "1", "--saida", "o"][..],
            &["x.mp4", "--nao-referenciados"],
            &["x.mp4", "--saida", "o"],
            &["x.mp4", "--trilha", "--nao-referenciados", "--saida", "o"],
            &["x.mp4", "y.mp4", "--trilha", "--saida", "o"],
            &["x.mp4", "--offset", "zz", "--tamanho", "1", "--saida", "o"],
            &["x.mp4", "--xyz"],
        ] {
            assert!(analisar_extrair(&args(ruim)).unwrap_err().starts_with("USO:"), "{ruim:?}");
        }
        let q = analisar_quadros(&args(&["x.mp4", "--json", "--csv", "q.csv"])).unwrap();
        assert_eq!(q, ArgsQuadros { arquivo: "x.mp4".into(), json: true, csv: Some("q.csv".into()) });
        assert!(analisar_quadros(&args(&["--csv"])).is_err());
    }

    // --- MP4 sintético (como em vfsa-core/src/isobmff/tests.rs) ---

    fn bx(typ: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut v = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(typ);
        v.extend_from_slice(payload);
        v
    }

    fn cat(parts: &[&[u8]]) -> Vec<u8> {
        parts.concat()
    }

    /// MP4 com uma trilha H.264 (avcC com SPS e PPS), duas amostras (IDR e P)
    /// e `orfao` no fim do `mdat`, fora do índice.
    fn mp4(orfao: &[u8]) -> Vec<u8> {
        let u = |v: u32| v.to_be_bytes().to_vec();
        let ftyp = bx(b"ftyp", &cat(&[b"isom", &0x200u32.to_be_bytes(), b"isom", b"mp42"]));
        let a1 = cat(&[&u(5), &[0x67, 100, 0, 40, 0xAC], &u(2), &[0x65, 0x88]]);
        let a2 = cat(&[&u(2), &[0x41, 0x98]]);
        let mdat = bx(b"mdat", &cat(&[&a1, &a2, orfao]));
        let base = (ftyp.len() + 8) as u32;
        let mut mv = vec![0u8; 100];
        mv[12..16].copy_from_slice(&u(1000));
        mv[20..24].copy_from_slice(&u(0x0001_0000));
        mv[96..100].copy_from_slice(&u(2));
        let mut tk = vec![0u8; 84];
        tk[12..16].copy_from_slice(&u(1));
        let mut md = vec![0u8; 24];
        md[12..16].copy_from_slice(&u(1000));
        let hdlr = cat(&[&[0; 8], b"vide", &[0; 12], b"V "]);
        let mut ve = vec![0u8; 78];
        ve[7] = 1;
        let avcc = bx(b"avcC", &[1, 100, 0, 40, 0xFF, 0xE1, 0, 5, 0x67, 100, 0, 40, 0xAC, 1, 0, 2, 0x68, 0xEE]);
        let avc1 = bx(b"avc1", &cat(&[&ve, &avcc]));
        let stbl = bx(
            b"stbl",
            &cat(&[
                &bx(b"stsd", &cat(&[&[0, 0, 0, 0, 0, 0, 0, 1], &avc1])),
                &bx(b"stts", &cat(&[&u(0), &u(1), &u(2), &u(40)])),
                &bx(b"stsc", &cat(&[&u(0), &u(1), &u(1), &u(2), &u(1)])),
                &bx(b"stsz", &cat(&[&u(0), &u(0), &u(2), &u(a1.len() as u32), &u(a2.len() as u32)])),
                &bx(b"stco", &cat(&[&u(0), &u(1), &u(base)])),
                &bx(b"stss", &cat(&[&u(0), &u(1), &u(1)])),
            ]),
        );
        let mdia = bx(b"mdia", &cat(&[&bx(b"mdhd", &md), &bx(b"hdlr", &hdlr), &bx(b"minf", &stbl)]));
        let moov = bx(b"moov", &cat(&[&bx(b"mvhd", &mv), &bx(b"trak", &cat(&[&bx(b"tkhd", &tk), &mdia]))]));
        cat(&[&ftyp, &mdat, &moov])
    }

    #[test]
    fn extracao_com_mp4_sintetico_em_pasta_temporaria() {
        let raiz = std::env::temp_dir().join(format!("vfsa-cli-extrair-{}", std::process::id()));
        let (pasta_ev, pasta_saida) = (raiz.join("evidencia"), raiz.join("saida"));
        std::fs::create_dir_all(&pasta_ev).unwrap();
        std::fs::create_dir_all(&pasta_saida).unwrap();
        let u = |v: u32| v.to_be_bytes().to_vec();
        let orfao = cat(&[&[0x12, 0x34], &u(3), &[0x65, 0x88, 0x84], &u(2), &[0x41, 0x9A], &u(2), &[0x41, 0x9A]]);
        let dados = mp4(&orfao);
        let ev = pasta_ev.join("video.mp4");
        std::fs::write(&ev, &dados).unwrap();
        let s = |p: &Path| p.display().to_string();

        // Recusa na pasta da evidência e sobre a própria evidência.
        let a = analisar_extrair(&args(&[&s(&ev), "--trilha", "--saida", &s(&pasta_ev.join("x.h264"))])).unwrap();
        assert!(executar_extrair(&a, &mut Vec::new()).unwrap_err().contains("pasta do arquivo analisado"));
        let a = analisar_extrair(&args(&[&s(&ev), "--offset", "0", "--tamanho", "4", "--saida", &s(&ev)])).unwrap();
        assert!(executar_extrair(&a, &mut Vec::new()).unwrap_err().contains("próprio arquivo"));
        assert!(!pasta_ev.join("x.h264").exists());
        assert_eq!(std::fs::read(&ev).unwrap(), dados);
        // Subpasta da pasta da evidência: outra evidência ali não pode ser truncada.
        std::fs::create_dir_all(pasta_ev.join("sub")).unwrap();
        let outra = pasta_ev.join("sub").join("a.jpg");
        std::fs::write(&outra, b"outra evidencia").unwrap();
        let a = analisar_extrair(&args(&[&s(&ev), "--offset", "0", "--tamanho", "4", "--saida", &s(&outra)])).unwrap();
        assert!(executar_extrair(&a, &mut Vec::new()).unwrap_err().contains("pasta do arquivo analisado"));
        assert_eq!(std::fs::read(&outra).unwrap(), b"outra evidencia");
        // Destino existente: erro claro, e o arquivo fica intacto (também quando a extração falharia).
        let importante = pasta_saida.join("importante.txt");
        std::fs::write(&importante, b"nao apagar").unwrap();
        for modo in [&["--trilha", "9"][..], &["--offset", "0", "--tamanho", "4"]] {
            let mut v: Vec<String> = vec![s(&ev)];
            v.extend(modo.iter().map(|x| x.to_string()));
            v.extend(["--saida".to_string(), s(&importante)]);
            let a = analisar_extrair(&v).unwrap();
            assert!(executar_extrair(&a, &mut Vec::new()).unwrap_err().contains("já existe"));
            assert_eq!(std::fs::read(&importante).unwrap(), b"nao apagar");
        }
        std::fs::remove_file(&importante).unwrap();

        // Intervalo cru.
        let saida = pasta_saida.join("ftyp.bin");
        let a = analisar_extrair(&args(&[&s(&ev), "--offset", "0x0", "--tamanho", "8", "--saida", &s(&saida)])).unwrap();
        let mut out = Vec::new();
        assert_eq!(executar_extrair(&a, &mut out), Ok(0));
        assert_eq!(std::fs::read(&saida).unwrap(), &dados[..8]);
        assert!(String::from_utf8(out).unwrap().contains(&sha256_hex(&dados[..8])));
        // Fora do arquivo: erro e nenhuma saída.
        let fora = pasta_saida.join("fora.bin");
        let a = analisar_extrair(&args(&[&s(&ev), "--offset", "0", "--tamanho", "99999", "--saida", &s(&fora)])).unwrap();
        assert!(executar_extrair(&a, &mut Vec::new()).is_err());
        assert!(!fora.exists());
        // Trilha inexistente: a falha acontece durante a gravação e não deixa temporário.
        let a = analisar_extrair(&args(&[&s(&ev), "--trilha", "9", "--saida", &s(&fora)])).unwrap();
        assert!(executar_extrair(&a, &mut Vec::new()).is_err());
        assert_eq!(std::fs::read_dir(&pasta_saida).unwrap().count(), 1, "só o ftyp.bin");

        // Trechos não referenciados como Annex B, com relatório em JSON.
        let saida = pasta_saida.join("rec.h264");
        let a = analisar_extrair(&args(&[&s(&ev), "--nao-referenciados", "--saida", &s(&saida), "--json"])).unwrap();
        let mut out = Vec::new();
        assert_eq!(executar_extrair(&a, &mut out), Ok(0));
        let gravado = std::fs::read(&saida).unwrap();
        let sc = [0u8, 0, 0, 1];
        let esperado = cat(&[&sc, &[0x67, 100, 0, 40, 0xAC], &sc, &[0x68, 0xEE], &sc, &[0x65, 0x88, 0x84], &sc, &[0x41, 0x9A], &sc, &[0x41, 0x9A]]);
        assert_eq!(gravado, esperado);
        let j: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(j["sha256"], sha256_hex(&esperado));
        assert_eq!(j["intervalos"][0]["unidades"], 3);
        assert_eq!(j["intervalos"][0]["descartados"], 2);
        assert_eq!(j["intervalos"][0]["quadro_chave"], true);

        // Trilha inteira.
        let saida = pasta_saida.join("trilha.h264");
        let a = analisar_extrair(&args(&[&s(&ev), "--trilha", "1", "--saida", &s(&saida)])).unwrap();
        let mut out = Vec::new();
        assert_eq!(executar_extrair(&a, &mut out), Ok(0));
        assert!(String::from_utf8(out).unwrap().contains("2 amostras, 3 unidades NAL"));

        // Quadros: resumo e CSV.
        let csv = pasta_saida.join("q.csv");
        let a = analisar_quadros(&args(&[&s(&ev), "--csv", &s(&csv)])).unwrap();
        let mut out = Vec::new();
        assert_eq!(executar_quadros(&a, &mut out), Ok(0));
        let texto = String::from_utf8(out).unwrap();
        assert!(texto.contains("2 quadros, 1 GOP(s)"), "{texto}");
        let linhas: Vec<String> = std::fs::read_to_string(&csv).unwrap().lines().map(String::from).collect();
        assert_eq!(linhas.len(), 3);
        assert!(linhas[1].starts_with("1;1;1;IDR;"), "{}", linhas[1]);
        assert!(linhas[2].starts_with("1;2;1;P;"), "{}", linhas[2]);
        let a = analisar_quadros(&args(&[&s(&ev), "--csv", &s(&pasta_ev.join("q.csv"))])).unwrap();
        assert!(executar_quadros(&a, &mut Vec::new()).is_err());

        let _ = std::fs::remove_dir_all(&raiz);
    }
}
