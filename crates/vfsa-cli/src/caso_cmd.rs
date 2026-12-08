//! Comandos `caso` (reconferir, duplicados, datas) e `datas`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use vfsa_batch::datas::{self, DatasDoSistema, Fonte};
use vfsa_batch::reconferir::Situacao;
use vfsa_batch::{reconferir, Caso};

fn falha(r: Result<ExitCode, String>) -> ExitCode {
    r.unwrap_or_else(|e| {
        eprintln!("{e}");
        ExitCode::from(2)
    })
}

/// Separa (opção, valor), marcas e posicionais; recusa opções desconhecidas.
fn opcoes<'a>(args: &'a [String], com_valor: &[&str], sem_valor: &[&str]) -> Result<(Vec<(&'a str, &'a str)>, Vec<&'a str>, Vec<&'a str>), String> {
    let (mut valores, mut marcas, mut pos) = (Vec::new(), Vec::new(), Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if com_valor.contains(&a.as_str()) {
            valores.push((a.as_str(), it.next().ok_or_else(|| format!("{a} exige um valor."))?.as_str()));
        } else if sem_valor.contains(&a.as_str()) {
            marcas.push(a.as_str());
        } else if a.starts_with("--") {
            return Err(format!("Opção desconhecida: {a}"));
        } else {
            pos.push(a.as_str());
        }
    }
    Ok((valores, marcas, pos))
}

fn abrir_caso(valores: &[(&str, &str)], cmd: &str) -> Result<Caso, String> {
    let dir = valores.iter().rev().find(|(k, _)| *k == "--caso").map(|(_, v)| PathBuf::from(v)).ok_or(format!("caso {cmd}: informe a pasta do caso com --caso."))?;
    Caso::abrir(&dir).map_err(|e| e.to_string())
}

pub fn caso(args: &[String]) -> ExitCode {
    falha(caso_(args))
}

pub(crate) fn caso_(args: &[String]) -> Result<ExitCode, String> {
    let (sub, resto) = args.split_first().ok_or("caso: use 'reconferir', 'duplicados' ou 'datas'.")?;
    match sub.as_str() {
        "reconferir" => reconferir_(resto),
        "duplicados" => duplicados_(resto),
        "datas" => datas_do_caso(resto),
        o => Err(format!("caso: subcomando '{o}' desconhecido; use 'reconferir', 'duplicados' ou 'datas'.")),
    }
}

fn sem_posicionais(pos: &[&str], cmd: &str) -> Result<(), String> {
    match pos.first() {
        Some(p) => Err(format!("caso {cmd}: argumento inesperado '{p}'.")),
        None => Ok(()),
    }
}

fn reconferir_(args: &[String]) -> Result<ExitCode, String> {
    let (valores, marcas, pos) = opcoes(args, &["--caso"], &["--json"])?;
    sem_posicionais(&pos, "reconferir")?;
    let caso = abrir_caso(&valores, "reconferir")?;
    let progresso = |p: vfsa_batch::Progresso| eprintln!("[{}/{}] {}", p.concluidos, p.total, p.arquivo);
    let r = reconferir(&caso, &progresso, &AtomicBool::new(false)).map_err(|e| e.to_string())?;
    if marcas.contains(&"--json") {
        println!("{}", serde_json::to_string_pretty(&r).map_err(|e| e.to_string())?);
    } else {
        for i in &r.itens {
            match &i.situacao {
                Situacao::Integro => println!("íntegro       {}", i.caminho),
                Situacao::Ausente => println!("AUSENTE       {}", i.caminho),
                Situacao::SemReferencia => println!("sem hash      {}  (o arquivo não pôde ser lido na análise)", i.caminho),
                Situacao::ErroDeLeitura { mensagem } => println!("ERRO LEITURA  {}\n              {mensagem}", i.caminho),
                Situacao::Alterado { sha256_antigo, sha256_novo, tamanho_antigo, tamanho_novo, modificado_em, hashes_divergentes } => println!(
                    "ALTERADO      {}\n              {} diferem; SHA-256 guardado {sha256_antigo}\n              SHA-256 atual   {sha256_novo}\n              tamanho {tamanho_antigo} -> {tamanho_novo} bytes; modificado em {}",
                    i.caminho,
                    hashes_divergentes.join(", "),
                    modificado_em.as_deref().unwrap_or("?")
                ),
            }
        }
        let s = r.resumo();
        println!(
            "\n{} item(ns): {} íntegro(s), {} alterado(s), {} ausente(s), {} com erro de leitura, {} sem hash guardado.",
            r.itens.len(),
            s.integros,
            s.alterados,
            s.ausentes,
            s.erros_de_leitura,
            s.sem_referencia
        );
    }
    let algum_nao_integro = r.nao_integros().next().is_some();
    Ok(ExitCode::from(algum_nao_integro as u8))
}

fn duplicados_(args: &[String]) -> Result<ExitCode, String> {
    let (valores, _, pos) = opcoes(args, &["--caso"], &[])?;
    sem_posicionais(&pos, "duplicados")?;
    let caso = abrir_caso(&valores, "duplicados")?;
    let grupos = caso.duplicados().map_err(|e| e.to_string())?;
    for g in &grupos {
        println!("SHA-256 {}  ({} itens)", g.sha256, g.caminhos.len());
        for c in &g.caminhos {
            println!("  {c}");
        }
    }
    if grupos.is_empty() {
        println!("Nenhum item do caso tem conteúdo idêntico ao de outro.");
    }
    Ok(ExitCode::SUCCESS)
}

fn datas_do_caso(args: &[String]) -> Result<ExitCode, String> {
    let (valores, _, pos) = opcoes(args, &["--caso", "--csv"], &[])?;
    sem_posicionais(&pos, "datas")?;
    let caso = abrir_caso(&valores, "datas")?;
    let linha = caso.linha_do_tempo().map_err(|e| e.to_string())?;
    println!("{:<26} {:<34} {:<20} arquivo", "instante", "data", "fuso");
    for e in &linha.entradas {
        let d = &e.data;
        let instante = if d.nao_preenchida { "(não preenchida)".to_string() } else if d.instante.is_none() { format!("({})", d.texto) } else { d.instante_texto() };
        println!("{:<26} {:<34} {:<20} {}", instante, d.rotulo, if d.instante.is_some() { d.fuso.rotulo() } else { String::new() }, e.nome);
    }
    for c in &linha.sem_datas {
        println!("{:<26} {:<34} {:<20} {c}", "-", "reanalisar para obter datas", "");
    }
    if let Some(destino) = valores.iter().rev().find(|(k, _)| *k == "--csv").map(|(_, v)| *v) {
        let destino = crate::lote::destino_do_caso(&caso, Path::new(destino))?;
        vfsa_batch::saida::gravar_bytes(&destino, datas::csv(&linha).as_bytes(), true)?;
        caso.registrar("datas_exportadas", serde_json::json!({ "destino": destino.display().to_string(), "datas": linha.entradas.len(), "sem_datas": linha.sem_datas.len() }))
            .map_err(|e| e.to_string())?;
        println!("Linha do tempo gravada em {}", destino.display());
    }
    Ok(ExitCode::SUCCESS)
}

pub fn datas(args: &[String]) -> ExitCode {
    falha(datas_(args))
}

fn datas_(args: &[String]) -> Result<ExitCode, String> {
    let (_, _, pos) = opcoes(args, &[], &[])?;
    if pos.is_empty() {
        return Err("datas: informe ao menos um arquivo.".into());
    }
    let agora = vfsa_batch::util::agora_unix();
    for (k, p) in pos.iter().enumerate() {
        let ev = vfsa_core::Evidence::open(p).map_err(|e| format!("Não foi possível abrir '{p}': {e}"))?;
        let arvore = vfsa_core::parse(ev.bytes());
        let lista = datas::datas_do_arquivo(&arvore, &DatasDoSistema::ler(Path::new(p)));
        if k > 0 {
            println!();
        }
        println!("{p}  ({})", arvore.format);
        for d in &lista {
            let onde = match (d.fonte, d.offset) {
                (Fonte::SistemaDeArquivos, _) => "sistema de arquivos".to_string(),
                (_, Some(o)) => format!("0x{o:08X} {}", d.local()),
                (_, None) => d.local(),
            };
            let valor = if d.nao_preenchida { "(não preenchida)".to_string() } else if d.instante.is_none() { format!("({})", d.texto) } else { format!("{}  [{}]", d.instante_texto(), d.fuso.rotulo()) };
            println!("  {:<46} {valor}\n  {:<46} texto: {}  em {onde}{}", d.rotulo, "", d.texto, if d.nota.is_empty() { String::new() } else { format!("  ({})", d.nota) });
        }
        if lista.is_empty() {
            println!("  (nenhuma data declarada que o VFSA saiba ler)");
        }
        let inc = datas::incoerencias(&lista, agora);
        if !inc.is_empty() {
            println!("  Observações:");
            for i in inc {
                println!("  {} {}", if i.informativa { "·" } else { "!" }, i.texto);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}
