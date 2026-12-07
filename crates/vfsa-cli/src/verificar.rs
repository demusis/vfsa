//! Comandos `verificar` e `perfis`.

use serde::Serialize;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::process::ExitCode;
use vfsa_core::Evidence;
use vfsa_mediainfo::MediaInfo;
use vfsa_rules::{avaliar, Documento, Estado, Perfil, Resultado};

#[derive(Serialize)]
struct Saida {
    arquivo: String,
    formato: String,
    tamanho: u64,
    /// Versão da MediaInfoLib usada, ou o motivo de não ter sido usada.
    mediainfo: String,
    perfis: Vec<Resultado>,
}

pub fn listar() -> ExitCode {
    for p in vfsa_rules::embutidos() {
        println!("{} (versão {})\n  {}\n", p.nome, p.versao, p.descricao.trim());
    }
    ExitCode::SUCCESS
}

pub(crate) fn carregar_perfil(caminho: &str) -> Result<Perfil, String> {
    let texto = std::fs::read_to_string(caminho).map_err(|e| format!("Não foi possível ler o perfil '{caminho}': {e}"))?;
    let xml = Path::new(caminho).extension().is_some_and(|e| e.eq_ignore_ascii_case("xml"));
    let r = if xml { vfsa_rules::mediaconch::importar(&texto) } else { Perfil::de_yaml(&texto) };
    r.map_err(|e| format!("Perfil '{caminho}': {e}"))
}

pub fn executar(args: &[String]) -> ExitCode {
    let (mut arquivos, mut perfis, mut json, mut so_achados) = (Vec::new(), Vec::new(), false, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json = true,
            "--so-achados" => so_achados = true,
            "--perfil" => match it.next() {
                Some(c) => match carregar_perfil(c) {
                    Ok(p) => perfis.push(p),
                    Err(e) => {
                        eprintln!("{e}");
                        return ExitCode::from(2);
                    }
                },
                None => return crate::uso("--perfil exige um arquivo."),
            },
            o if o.starts_with("--") => return crate::uso(&format!("Opção desconhecida: {o}")),
            arq => arquivos.push(arq),
        }
    }
    if arquivos.is_empty() {
        return crate::uso("verificar: informe ao menos um arquivo.");
    }
    if perfis.is_empty() {
        perfis = vfsa_rules::embutidos();
    }
    let mi = MediaInfo::load();
    if let Err(e) = &mi {
        eprintln!("Aviso: {e}\nRegras que dependem do MediaInfo ficarão como não aplicáveis.");
    }

    let mut saidas = Vec::new();
    let mut falha_de_leitura = false;
    for arq in arquivos {
        let evidencia = match Evidence::open(arq) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("Não foi possível abrir '{arq}': {e}");
                falha_de_leitura = true;
                continue;
            }
        };
        let estrutura = vfsa_core::parse(evidencia.bytes());
        let (fatos, mediainfo) = match &mi {
            Ok(m) => match m.analyze(&evidencia.path) {
                Ok(r) => (Some(r.facts), m.version.clone()),
                Err(e) => (None, e.to_string()),
            },
            Err(_) => (None, "não disponível".to_string()),
        };
        let doc = Documento { arquivo: &estrutura, fatos: fatos.as_ref() };
        saidas.push(Saida {
            arquivo: arq.to_string(),
            formato: estrutura.format.clone(),
            tamanho: estrutura.size,
            mediainfo,
            perfis: perfis.iter().map(|p| avaliar(p, &doc)).collect(),
        });
    }

    let mut out = BufWriter::new(io::stdout().lock());
    let escrita = if json {
        serde_json::to_writer_pretty(&mut out, &saidas).map_err(io::Error::from).and_then(|_| writeln!(out))
    } else {
        saidas.iter().try_for_each(|s| texto(&mut out, s, so_achados))
    };
    if let Err(e) = escrita.and_then(|_| out.flush()) {
        if e.kind() != io::ErrorKind::BrokenPipe {
            eprintln!("Erro de escrita: {e}");
            return ExitCode::from(2);
        }
    }
    let falhou = saidas.iter().flat_map(|s| &s.perfis).any(|r| r.estado == Estado::Falha);
    ExitCode::from(if falha_de_leitura { 2 } else { falhou as u8 })
}

fn rotulo(e: Estado) -> &'static str {
    match e {
        Estado::Passa => "sem achado  ",
        Estado::Info => "OBSERVAÇÃO  ",
        Estado::Aviso => "INDÍCIO     ",
        Estado::Falha => "FALHA       ",
        Estado::NaoAplicavel => "não avaliada",
    }
}

fn texto(out: &mut impl Write, s: &Saida, so_achados: bool) -> io::Result<()> {
    writeln!(out, "== {}", s.arquivo)?;
    writeln!(out, "   Formato: {}   Tamanho: {} bytes   MediaInfo: {}", s.formato, s.tamanho, s.mediainfo)?;
    // Perfis de outros formatos são resumidos em uma linha no final.
    let de_outro_formato = |p: &&Resultado| p.estado == Estado::NaoAplicavel && p.filhos.is_empty();
    let outros = s.perfis.iter().filter(de_outro_formato).count();
    for p in s.perfis.iter().filter(|p| !de_outro_formato(p)) {
        let n = |e| p.contar(e);
        writeln!(
            out,
            "\n[{}] {}  (falha {}, indício {}, observação {}, sem achado {}, não avaliada {})",
            rotulo(p.estado).trim().to_uppercase(),
            p.nome,
            n(Estado::Falha),
            n(Estado::Aviso),
            n(Estado::Info),
            n(Estado::Passa),
            n(Estado::NaoAplicavel)
        )?;
        for f in &p.filhos {
            resultado(out, f, 1, so_achados, false)?;
        }
    }
    if outros > 0 {
        writeln!(out, "
{outros} perfil(is) não se aplicam ao formato {}.", s.formato)?;
    }
    writeln!(out)
}

/// `alternativa`: a regra pertence a um grupo "ou" já satisfeito por outra;
/// não ter passado, nesse caso, não é um achado.
fn resultado(out: &mut impl Write, r: &Resultado, nivel: usize, so_achados: bool, alternativa: bool) -> io::Result<()> {
    if so_achados && (r.estado == Estado::Passa || alternativa) {
        return Ok(());
    }
    let pad = "  ".repeat(nivel);
    let marca = if alternativa && r.estado != Estado::Passa { "     –      " } else { rotulo(r.estado) };
    writeln!(out, "{pad}{marca} {}", r.nome)?;
    if r.filhos.is_empty() {
        if r.estado != Estado::Passa && !alternativa {
            let recuo = format!("{pad}             ");
            writeln!(out, "{recuo}{}", r.resultado)?;
            for e in &r.evidencias {
                match e.offset {
                    Some(o) => writeln!(out, "{recuo}· 0x{o:08X}  {}", e.texto)?,
                    None => writeln!(out, "{recuo}· {}", e.texto)?,
                }
            }
            if !r.detalhe.is_empty() {
                writeln!(out, "{recuo}Critério: {}", r.detalhe)?;
            }
        }
    } else {
        let satisfeito = r.alternativas && r.estado == Estado::Passa;
        for f in &r.filhos {
            resultado(out, f, nivel + 1, so_achados, alternativa || satisfeito)?;
        }
    }
    Ok(())
}
