//! Comandos `lote` e `assinatura`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use vfsa_batch::assinatura::{biblioteca_padrao, carregar_biblioteca};
use vfsa_batch::{executar, listar_arquivos, rotulo_estado, saida, Caso, Motor};

/// Destino aceito pela política de saídas, com os itens do caso protegidos.
pub fn destino_do_caso(caso: &Caso, destino: &Path) -> Result<PathBuf, String> {
    saida::destino_permitido(&caso.caminhos_dos_itens().map_err(|e| e.to_string())?, destino)
}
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
        let destino = destino_do_caso(&caso, Path::new(destino))?;
        saida::gravar_bytes(&destino, vfsa_batch::csv(&analises).as_bytes(), true)?;
        caso.registrar("csv_exportado", serde_json::json!({ "destino": destino.display().to_string(), "linhas": analises.len() })).map_err(|e| e.to_string())?;
        println!("Tabela comparativa gravada em {}", destino.display());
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
    let a = separar(args, &["--caso", "--saida", "--itens", "--filtro"], &["--pdf", "--docx", "--so-achados", "--trechos-hex", "--sobrescrever"])?;
    if !a.pos.is_empty() {
        return Err(format!("relatorio: argumento inesperado '{}'.", a.pos[0]));
    }
    let marca = |n: &str| a.marcas.iter().any(|m| m == n);
    let dir = PathBuf::from(a.valor("--caso").ok_or("relatorio: informe a pasta do caso com --caso.")?);
    let saida = PathBuf::from(a.valor("--saida").ok_or("relatorio: informe o arquivo de saída (.html) com --saida.")?);
    let caso = Caso::abrir(&dir).map_err(|e| e.to_string())?;
    let saida = destino_do_caso(&caso, &saida)?;
    // O DOCX e o PDF vão ao lado do HTML, com o mesmo nome: só substituem o que já existe se pedido.
    let ao_lado: Vec<&str> = [("docx", marca("--docx")), ("pdf", marca("--pdf"))].into_iter().filter(|x| x.1).map(|x| x.0).collect();
    let existentes = saida::existentes_ao_lado(&saida, &ao_lado);
    if !existentes.is_empty() && !marca("--sobrescrever") {
        let lista: Vec<String> = existentes.iter().map(|p| p.display().to_string()).collect();
        return Err(format!("relatorio: já existe {}. Use --sobrescrever para substituir, ou escolha outro nome com --saida.", lista.join(" e ")));
    }
    let (meta, analises, auditoria) = (caso.meta().map_err(|e| e.to_string())?, caso.analises().map_err(|e| e.to_string())?, caso.auditoria().map_err(|e| e.to_string())?);
    if analises.is_empty() {
        return Err("relatorio: o caso não tem arquivos analisados.".into());
    }
    let prefixos: Vec<String> = a.valores.iter().filter(|(k, _)| k == "--itens").flat_map(|(_, v)| v.split(',')).map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
    let filtro = a.valor("--filtro");
    let itens = if prefixos.is_empty() && filtro.is_none() { None } else { Some(vfsa_report::selecionar_itens(&analises, &prefixos, filtro).map_err(|e| format!("relatorio: {e}"))?) };
    let opcoes = vfsa_report::Opcoes { so_achados: marca("--so-achados"), trechos_hex: marca("--trechos-hex") };
    let anotacoes = caso.todas_anotacoes().map_err(|e| e.to_string())?;
    let figuras = caso.figuras().map_err(|e| e.to_string())?;
    let agora = vfsa_batch::util::agora_utc();
    let pedido = vfsa_report::Pedido { caso: &meta, analises: &analises, anotacoes: &anotacoes, auditoria: &auditoria, figuras: &figuras, gerado_em: &agora, opcoes, itens: itens.as_deref() };
    let html = vfsa_report::html_pedido(&pedido)?;
    saida::gravar_bytes(&saida, html.as_bytes(), true)?;
    let sha = vfsa_batch::util::sha512_hex(html.as_bytes());
    let incluidos = itens.as_ref().map_or(analises.len(), |i| analises.iter().filter(|x| i.contains(&x.caminho)).count());
    let shas: Vec<&str> = analises.iter().filter(|x| itens.as_ref().is_none_or(|i| i.contains(&x.caminho))).map(|x| x.sha256.as_str()).collect();
    caso.registrar(
        "relatorio_gerado",
        serde_json::json!({
            "destino": saida.display().to_string(), "sha512": sha, "arquivos": incluidos, "itens_total": analises.len(),
            "parcial": incluidos < analises.len(), "itens_sha256": if incluidos < analises.len() { serde_json::json!(shas) } else { serde_json::Value::Null },
            "so_achados": opcoes.so_achados, "trechos_hex": opcoes.trechos_hex, "figuras": figuras.len(),
        }),
    )
    .map_err(|e| e.to_string())?;
    println!("Relatório gravado em {}
SHA-512: {sha}", saida.display());
    if incluidos < analises.len() {
        println!("Relatório parcial: {incluidos} de {} itens.", analises.len());
    }

    if marca("--docx") {
        let docx = saida.with_extension("docx");
        let bytes = vfsa_report::docx_pedido(&pedido)?;
        saida::gravar_bytes(&docx, &bytes, true)?;
        let sha = vfsa_batch::util::sha512_hex(&bytes);
        caso.registrar("docx_gerado", serde_json::json!({ "destino": docx.display().to_string(), "sha512": sha, "arquivos": incluidos, "itens_total": analises.len() })).map_err(|e| e.to_string())?;
        println!("DOCX gravado em {}
SHA-512: {sha}", docx.display());
    }
    if marca("--pdf") {
        let pdf = saida.with_extension("pdf");
        vfsa_report::pdf_via_edge(&saida, &pdf)?;
        let bytes = std::fs::read(&pdf).map_err(|e| format!("PDF não encontrado após a conversão: {e}"))?;
        let sha = vfsa_batch::util::sha512_hex(&bytes);
        caso.registrar("pdf_gerado", serde_json::json!({ "destino": pdf.display().to_string(), "sha512": sha })).map_err(|e| e.to_string())?;
        println!("PDF gravado em {}
SHA-512: {sha}", pdf.display());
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

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn saidas_do_caso_respeitam_a_politica() {
        let raiz = std::env::temp_dir().join(format!("vfsa-cli-saidas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&raiz);
        let (ev, sub, out, bib, caso) = (raiz.join("ev"), raiz.join("ev").join("sub"), raiz.join("out"), raiz.join("bib"), raiz.join("caso"));
        for d in [&sub, &out, &bib] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(ev.join("a.bin"), b"conteudo qualquer").unwrap();
        let s = |p: &Path| p.display().to_string();
        let v = |x: &[&str]| x.iter().map(|a| a.to_string()).collect::<Vec<_>>();

        // CSV do lote em subpasta da pasta de um item: recusado, nada gravado.
        let csv = sub.join("t.csv");
        let e = lote_(&v(&[&s(&ev.join("a.bin")), "--caso", &s(&caso), "--biblioteca", &s(&bib), "--csv", &s(&csv)])).unwrap_err();
        assert!(e.contains("pasta do arquivo analisado"), "{e}");
        assert!(!csv.exists());
        // Linha do tempo do caso, idem.
        assert!(crate::caso_cmd::caso_(&v(&["datas", "--caso", &s(&caso), "--csv", &s(&ev.join("d.csv"))])).is_err());
        assert!(!ev.join("d.csv").exists());

        // Relatório: na pasta de um item, recusado.
        assert!(relatorio_(&v(&["--caso", &s(&caso), "--saida", &s(&sub.join("r.html"))])).is_err());
        // DOCX de mesmo nome já existe: sem --sobrescrever, recusa antes de gravar qualquer coisa.
        let (html, docx) = (out.join("r.html"), out.join("r.docx"));
        std::fs::write(&docx, b"docx antigo").unwrap();
        let e = relatorio_(&v(&["--caso", &s(&caso), "--saida", &s(&html), "--docx"])).unwrap_err();
        assert!(e.contains("--sobrescrever"), "{e}");
        assert!(!html.exists());
        assert_eq!(std::fs::read(&docx).unwrap(), b"docx antigo");
        relatorio_(&v(&["--caso", &s(&caso), "--saida", &s(&html), "--docx", "--sobrescrever"])).unwrap();
        assert!(html.exists() && std::fs::read(&docx).unwrap().starts_with(b"PK"));
        let _ = std::fs::remove_dir_all(&raiz);
    }
}
