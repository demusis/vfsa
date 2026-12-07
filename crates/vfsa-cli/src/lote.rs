//! Comandos `lote` e `assinatura`.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use vfsa_batch::assinatura::{biblioteca_padrao, carregar_biblioteca};
use vfsa_batch::{executar, listar_arquivos, rotulo_estado, Caso, Motor};
use vfsa_mediainfo::MediaInfo;
use vfsa_rules::Estado;

/// Argumentos separados em posicionais, opções com valor e opções sem valor.
struct Args {
    pos: Vec<String>,
    valores: Vec<(String, String)>,
    marcas: Vec<String>,
}

fn separar(args: &[String], com_valor: &[&str], sem_valor: &[&str]) -> Result<Args, String> {
    let mut a = Args { pos: Vec::new(), valores: Vec::new(), marcas: Vec::new() };
    let mut it = args.iter();
    while let Some(x) = it.next() {
        if com_valor.contains(&x.as_str()) {
            let v = it.next().ok_or_else(|| format!("{x} exige um valor."))?;
            a.valores.push((x.clone(), v.clone()));
        } else if sem_valor.contains(&x.as_str()) {
            a.marcas.push(x.clone());
        } else if x.starts_with("--") {
            return Err(format!("Opção desconhecida: {x}"));
        } else {
            a.pos.push(x.clone());
        }
    }
    Ok(a)
}

impl Args {
    fn valor(&self, nome: &str) -> Option<&str> {
        self.valores.iter().rev().find(|(k, _)| k == nome).map(|(_, v)| v.as_str())
    }
}

fn biblioteca(a: &Args) -> Result<PathBuf, String> {
    match a.valor("--biblioteca") {
        Some(d) => Ok(PathBuf::from(d)),
        None => biblioteca_padrao().ok_or_else(|| "Pasta da biblioteca não definida; use --biblioteca.".to_string()),
    }
}

pub fn lote(args: &[String]) -> ExitCode {
    match lote_(args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

fn lote_(args: &[String]) -> Result<ExitCode, String> {
    let a = separar(args, &["--caso", "--nome", "--numero", "--perito", "--perfil", "--csv", "--biblioteca"], &["--recursivo"])?;
    if a.pos.is_empty() {
        return Err("lote: informe ao menos um arquivo ou pasta.".into());
    }
    let dir = PathBuf::from(a.valor("--caso").ok_or("lote: informe a pasta do caso com --caso.")?);
    let dir = std::path::absolute(&dir).unwrap_or(dir);
    let mut perfis = Vec::new();
    for (_, c) in a.valores.iter().filter(|(k, _)| k == "--perfil") {
        perfis.push(crate::verificar::carregar_perfil(c)?);
    }
    if perfis.is_empty() {
        perfis = vfsa_rules::embutidos();
    }
    let mediainfo = match MediaInfo::load() {
        Ok(m) => Some(Arc::new(m)),
        Err(e) => {
            eprintln!("Aviso: {e}\nRegras e colunas que dependem do MediaInfo ficarão vazias.");
            None
        }
    };
    let (referencias, erros) = carregar_biblioteca(&biblioteca(&a)?);
    for e in &erros {
        eprintln!("Aviso: referência ignorada: {e}");
    }
    let motor = Motor { perfis, mediainfo, referencias };

    let caminhos: Vec<PathBuf> = a.pos.iter().map(PathBuf::from).collect();
    let arquivos = listar_arquivos(&caminhos, a.marcas.iter().any(|m| m == "--recursivo")).map_err(|e| e.to_string())?;
    if arquivos.is_empty() {
        return Err("lote: nenhum arquivo encontrado.".into());
    }
    let mut caso = if Caso::existe(&dir) {
        Caso::abrir(&dir)
    } else {
        Caso::criar(&dir, a.valor("--nome").unwrap_or(""), a.valor("--numero").unwrap_or(""), a.valor("--perito").unwrap_or(""))
    }
    .map_err(|e| e.to_string())?;

    let progresso = |p: vfsa_batch::Progresso| {
        eprintln!("[{}/{}] {}{}", p.concluidos, p.total, p.arquivo, if p.reaproveitada { " (análise reaproveitada do caso)" } else { "" });
    };
    let analises = executar(&mut caso, &motor, &arquivos, &progresso, &AtomicBool::new(false)).map_err(|e| e.to_string())?;

    println!("{:<8} {:<10} {:<9} {:<28} arquivo", "estado", "formato", "estrutura", "referência mais próxima");
    for x in &analises {
        let estado = match (&x.erro, x.pior_estado()) {
            (Some(_), _) => "ERRO",
            (None, Some(e)) => rotulo_estado(e),
            (None, None) => "-",
        };
        let origem = x.origem.first().map_or("-".to_string(), |o| format!("{} ({:.0}%)", o.referencia, o.similaridade.total * 100.0));
        println!("{:<8} {:<10} {:<9} {:<28} {}", estado, x.formato, if x.grupo.is_empty() { "-" } else { &x.grupo }, origem, x.caminho);
        if let Some(e) = &x.erro {
            println!("         {e}");
        }
    }
    println!("\n{} arquivo(s); caso em {}", analises.len(), caso.dir.display());
    if let Some(destino) = a.valor("--csv") {
        std::fs::write(destino, vfsa_batch::csv(&analises)).map_err(|e| format!("Não foi possível gravar '{destino}': {e}"))?;
        caso.registrar("csv_exportado", serde_json::json!({ "destino": destino, "linhas": analises.len() })).map_err(|e| e.to_string())?;
        println!("Tabela comparativa gravada em {destino}");
    }
    let falhou = analises.iter().any(|x| x.erro.is_some() || x.pior_estado() == Some(Estado::Falha));
    Ok(ExitCode::from(falhou as u8))
}

pub fn assinatura(args: &[String]) -> ExitCode {
    match assinatura_(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

/// Nome de arquivo seguro derivado do nome da referência.
fn nome_de_arquivo(nome: &str) -> String {
    let s: String = nome.trim().chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }).collect();
    format!("{}.json", if s.is_empty() { "referencia" } else { &s })
}

fn assinatura_(args: &[String]) -> Result<(), String> {
    let (sub, resto) = args.split_first().ok_or("assinatura: use 'criar' ou 'listar'.")?;
    let a = separar(resto, &["--biblioteca", "--descricao"], &["--substituir"])?;
    let dir = biblioteca(&a)?;
    match sub.as_str() {
        "listar" => {
            let (refs, erros) = carregar_biblioteca(&dir);
            println!("Biblioteca: {}", dir.display());
            for r in &refs {
                let formato = r.exemplares.first().map_or("", |e| e.assinatura.formato.as_str());
                let consistencia = r.consistencia().map_or("-".to_string(), |c| format!("{:.0}%", c * 100.0));
                println!("  {}  [{}]  {} exemplar(es), consistência {}  {}", r.nome, formato, r.exemplares.len(), consistencia, r.descricao);
            }
            if refs.is_empty() {
                println!("  (nenhuma referência)");
            }
            for e in erros {
                eprintln!("Aviso: referência ilegível: {e}");
            }
            Ok(())
        }
        "criar" => {
            let (nome, arquivos) = a.pos.split_first().ok_or("assinatura criar: informe o nome e ao menos um arquivo.")?;
            let arquivos: Vec<PathBuf> = arquivos.iter().map(PathBuf::from).collect();
            let r = Motor::criar_referencia(nome, a.valor("--descricao").unwrap_or(""), &arquivos).map_err(|e| e.to_string())?;
            let destino = dir.join(nome_de_arquivo(nome));
            if destino.exists() && !a.marcas.iter().any(|m| m == "--substituir") {
                return Err(format!("Já existe '{}'. Use --substituir para regravar.", destino.display()));
            }
            std::fs::create_dir_all(&dir).map_err(|e| format!("Não foi possível criar '{}': {e}", dir.display()))?;
            let json = serde_json::to_string_pretty(&r).map_err(|e| e.to_string())?;
            std::fs::write(&destino, json).map_err(|e| format!("Não foi possível gravar '{}': {e}", destino.display()))?;
            println!("Referência '{}' gravada em {} ({} exemplar(es)).", r.nome, destino.display(), r.exemplares.len());
            if let Some(c) = r.consistencia() {
                println!("Consistência entre os exemplares: {:.0}% (menor similaridade entre dois deles).", c * 100.0);
                if c < 0.9 {
                    println!("Atenção: os exemplares diferem bastante entre si; confira se são mesmo da mesma origem e configuração.");
                }
            }
            Ok(())
        }
        o => Err(format!("assinatura: subcomando '{o}' desconhecido; use 'criar' ou 'listar'.")),
    }
}

pub fn relatorio(args: &[String]) -> ExitCode {
    match relatorio_(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

fn relatorio_(args: &[String]) -> Result<(), String> {
    let a = separar(args, &["--caso", "--saida"], &["--pdf", "--so-achados"])?;
    if !a.pos.is_empty() {
        return Err(format!("relatorio: argumento inesperado '{}'.", a.pos[0]));
    }
    let dir = PathBuf::from(a.valor("--caso").ok_or("relatorio: informe a pasta do caso com --caso.")?);
    let saida = PathBuf::from(a.valor("--saida").ok_or("relatorio: informe o arquivo de saída (.html) com --saida.")?);
    let saida = std::path::absolute(&saida).unwrap_or(saida);
    let caso = Caso::abrir(&dir).map_err(|e| e.to_string())?;
    let (meta, analises, auditoria) = (caso.meta().map_err(|e| e.to_string())?, caso.analises().map_err(|e| e.to_string())?, caso.auditoria().map_err(|e| e.to_string())?);
    if analises.is_empty() {
        return Err("relatorio: o caso não tem arquivos analisados.".into());
    }
    let opcoes = vfsa_report::Opcoes { so_achados: a.marcas.iter().any(|m| m == "--so-achados") };
    let anotacoes = caso.todas_anotacoes().map_err(|e| e.to_string())?;
    let html = vfsa_report::html_com_anotacoes(&meta, &analises, &anotacoes, &auditoria, &vfsa_batch::util::agora_utc(), opcoes)?;
    std::fs::write(&saida, &html).map_err(|e| format!("Não foi possível gravar '{}': {e}", saida.display()))?;
    let sha = vfsa_batch::util::sha512_hex(html.as_bytes());
    caso.registrar("relatorio_gerado", serde_json::json!({ "destino": saida.display().to_string(), "sha512": sha, "arquivos": analises.len(), "so_achados": opcoes.so_achados }))
        .map_err(|e| e.to_string())?;
    println!("Relatório gravado em {}\nSHA-512: {sha}", saida.display());

    if a.marcas.iter().any(|m| m == "--pdf") {
        let pdf = saida.with_extension("pdf");
        vfsa_report::pdf_via_edge(&saida, &pdf)?;
        let bytes = std::fs::read(&pdf).map_err(|e| format!("PDF não encontrado após a conversão: {e}"))?;
        let sha = vfsa_batch::util::sha512_hex(&bytes);
        caso.registrar("pdf_gerado", serde_json::json!({ "destino": pdf.display().to_string(), "sha512": sha })).map_err(|e| e.to_string())?;
        println!("PDF gravado em {}\nSHA-512: {sha}", pdf.display());
    }
    Ok(())
}

pub fn comparar(args: &[String]) -> ExitCode {
    match comparar_(args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

fn comparar_(args: &[String]) -> Result<ExitCode, String> {
    use vfsa_batch::comparar::Tipo;
    let a = separar(args, &[], &["--json"])?;
    let [pa, pb] = a.pos.as_slice() else {
        return Err("comparar: informe exatamente dois arquivos.".into());
    };
    let abrir = |p: &String| vfsa_core::Evidence::open(p).map_err(|e| format!("Não foi possível abrir '{p}': {e}"));
    let (ea, eb) = (abrir(pa)?, abrir(pb)?);
    let c = vfsa_batch::comparar::comparar(&vfsa_core::parse(ea.bytes()), &vfsa_core::parse(eb.bytes()));
    if a.marcas.iter().any(|m| m == "--json") {
        println!("{}", serde_json::to_string_pretty(&c).map_err(|e| e.to_string())?);
    } else {
        println!("A: {pa}  ({})
B: {pb}  ({})", c.formato_a, c.formato_b);
        println!("{} nós pareados, {} deles com todos os campos iguais; {} diferença(s){}", c.nos_pareados, c.nos_iguais, c.diferencas.len(), if c.limitada { " (lista cortada)" } else { "" });
        let pos = |i: Option<(u64, u64)>| i.map_or("          ".to_string(), |(o, _)| format!("0x{o:08X}"));
        for d in &c.diferencas {
            match d.tipo {
                Tipo::SoEmA => println!("  só em A   {}  {}", pos(d.a), d.caminho),
                Tipo::SoEmB => println!("  só em B   {}  {}", pos(d.b), d.caminho),
                Tipo::PosicaoDiferente => println!("  posição   {}  {}  (em B: {})", pos(d.a), d.caminho, pos(d.b)),
                Tipo::CampoDiferente => println!("  difere    {}  {}@{}
              A: {}
              B: {}", pos(d.a), d.caminho, d.campo, d.valor_a, d.valor_b),
                Tipo::CampoSoEmA => println!("  campo só em A  {}  {}@{} = {}", pos(d.a), d.caminho, d.campo, d.valor_a),
                Tipo::CampoSoEmB => println!("  campo só em B  {}  {}@{} = {}", pos(d.b), d.caminho, d.campo, d.valor_b),
                Tipo::ContagemDiferente => println!("  contagem  {}
              A: {}
              B: {}", d.caminho, d.valor_a, d.valor_b),
            }
        }
    }
    Ok(ExitCode::from(!c.diferencas.is_empty() as u8))
}
