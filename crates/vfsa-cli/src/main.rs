mod lote;
mod verificar;

use std::io::{self, BufWriter, Write};
use std::process::ExitCode;
use vfsa_core::{Evidence, Node, ParsedFile, Severity};

const USO: &str = "\
vfsa — analisador forense de estrutura de arquivos de mídia

Uso:
  vfsa dump <arquivo> [--json] [--sem-campos]
  vfsa verificar <arquivo>... [--perfil <arquivo>]... [--json] [--so-achados]
  vfsa perfis
  vfsa lote <arquivos e pastas>... --caso <pasta> [opções]
  vfsa assinatura criar <nome> <arquivos de referência>... [--descricao <texto>] [--substituir]
  vfsa assinatura listar
  vfsa relatorio --caso <pasta> --saida <arquivo.html> [--pdf] [--so-achados]
  vfsa comparar <arquivo A> <arquivo B> [--json]

  dump          Mostra a árvore estrutural do arquivo, com offsets e campos.
    --json        Saída em JSON (árvore completa e diagnósticos).
    --sem-campos  Na saída em texto, mostra só os nós.

  verificar     Aplica perfis de verificação a um ou mais arquivos.
    --perfil <arquivo>  Perfil em YAML do VFSA ou política XML do MediaConch.
                        Pode ser repetido. Sem esta opção, usa os perfis embutidos.
    --json        Saída em JSON.
    --so-achados  Na saída em texto, omite as regras que passaram.

  perfis        Lista os perfis embutidos.

  lote          Analisa vários arquivos (hashes, estrutura, MediaInfo, perfis,
                assinatura estrutural) e grava tudo em um caso. Reexecutar
                reaproveita as análises de arquivos que não mudaram.
    --caso <pasta>      Pasta do caso (criada se não existir). Obrigatória.
    --nome, --numero, --perito <texto>  Identificação, ao criar o caso.
    --recursivo         Percorre também as subpastas.
    --perfil <arquivo>  Como em verificar.
    --csv <arquivo>     Grava a tabela comparativa (separador ';').

  relatorio     Gera o relatório do caso em HTML (pronto para imprimir em A4):
                identificação, método, quadro geral, resultados por arquivo com
                hashes e evidências, e o registro de auditoria.
    --pdf         Também grava um PDF ao lado do HTML (usa o Microsoft Edge).
    --so-achados  Omite as regras que passaram.

  comparar      Compara a estrutura de dois arquivos: nós presentes só em um
                deles e campos com valores diferentes. Código de saída 1 se
                houver diferenças.

  assinatura    Referências de origem: arquivos de origem conhecida (um
                equipamento, um aplicativo) com os quais o lote compara a
                estrutura de cada arquivo analisado.
    --biblioteca <pasta>  Pasta das referências (padrão: %APPDATA%\\VFSA\\assinaturas).
                          Vale também para lote.

Código de saída: 0 sem erros/falhas, 1 com erros estruturais (dump) ou regras
em falha (verificar), 2 falha de uso ou de leitura.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        Some((cmd, resto)) if cmd == "dump" => dump(resto),
        Some((cmd, resto)) if cmd == "verificar" => verificar::executar(resto),
        Some((cmd, _)) if cmd == "perfis" => verificar::listar(),
        Some((cmd, resto)) if cmd == "lote" => lote::lote(resto),
        Some((cmd, resto)) if cmd == "assinatura" => lote::assinatura(resto),
        Some((cmd, resto)) if cmd == "relatorio" => lote::relatorio(resto),
        Some((cmd, resto)) if cmd == "comparar" => lote::comparar(resto),
        Some((cmd, _)) if !matches!(cmd.as_str(), "--help" | "-h" | "ajuda") => uso(&format!("Comando desconhecido: {cmd}")),
        _ => {
            println!("{USO}");
            ExitCode::SUCCESS
        }
    }
}

pub(crate) fn uso(msg: &str) -> ExitCode {
    eprintln!("{msg}\n\n{USO}");
    ExitCode::from(2)
}

fn dump(args: &[String]) -> ExitCode {
    let flags: Vec<&str> = args.iter().filter(|a| a.starts_with("--")).map(String::as_str).collect();
    let pos: Vec<&str> = args.iter().filter(|a| !a.starts_with("--")).map(String::as_str).collect();
    if let Some(desconhecida) = flags.iter().find(|f| !matches!(**f, "--json" | "--sem-campos")) {
        return uso(&format!("Opção desconhecida: {desconhecida}"));
    }
    let [path] = pos[..] else {
        return uso("dump: informe exatamente um arquivo.");
    };
    let evidence = match Evidence::open(path) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("Não foi possível abrir '{path}': {e}");
            return ExitCode::from(2);
        }
    };
    let parsed = vfsa_core::parse(evidence.bytes());
    let mut out = BufWriter::new(io::stdout().lock());
    let written = if flags.contains(&"--json") {
        serde_json::to_writer_pretty(&mut out, &parsed).map_err(io::Error::from).and_then(|_| writeln!(out))
    } else {
        print_text(&mut out, &parsed, !flags.contains(&"--sem-campos"))
    };
    if let Err(e) = written.and_then(|_| out.flush()) {
        if e.kind() != io::ErrorKind::BrokenPipe {
            eprintln!("Erro de escrita: {e}");
            return ExitCode::from(2);
        }
    }
    let has_error = parsed.diagnostics.iter().any(|d| d.severity == Severity::Error);
    ExitCode::from(has_error as u8)
}

fn print_text(out: &mut impl Write, parsed: &ParsedFile, with_fields: bool) -> io::Result<()> {
    writeln!(out, "Formato: {}   Tamanho: {} bytes", parsed.format, parsed.size)?;
    writeln!(out, "{:>12}  {:>12}  nó", "offset", "tamanho")?;
    let mut result = Ok(());
    for root in &parsed.root {
        root.walk(&mut |n: &Node, depth| {
            if result.is_ok() {
                result = print_node(out, n, depth, with_fields);
            }
        });
    }
    result?;
    if !parsed.diagnostics.is_empty() {
        writeln!(out, "\nDiagnósticos:")?;
        for d in &parsed.diagnostics {
            let sev = match d.severity {
                Severity::Error => "ERRO ",
                Severity::Warning => "AVISO",
                Severity::Info => "INFO ",
            };
            writeln!(out, "  {sev} 0x{:08X}  {}  {}", d.offset, d.code, d.message)?;
        }
    }
    Ok(())
}

fn print_node(out: &mut impl Write, n: &Node, depth: usize, with_fields: bool) -> io::Result<()> {
    let pad = "  ".repeat(depth);
    writeln!(out, "  0x{:08X}  {:>12}  {pad}{}", n.offset, n.size, n.name)?;
    if with_fields {
        for f in &n.fields {
            let note = f.note.as_deref().map(|s| format!("  ({s})")).unwrap_or_default();
            writeln!(out, "  {:>10}  {:>12}  {pad}  · {} = {}{note}", "", "", f.name, f.value)?;
        }
    }
    Ok(())
}
