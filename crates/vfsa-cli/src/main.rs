mod caso_cmd;
mod extrair;
mod lote;
mod regressao;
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
  vfsa relatorio --caso <pasta> --saida <arquivo.html> [--pdf] [--docx] [--so-achados] [--trechos-hex]
                 [--sobrescrever]
                 [--itens <prefixos de SHA-256, separados por vírgula>] [--filtro <texto no caminho>]
  vfsa comparar <arquivo A> <arquivo B> [--json]
  vfsa regressao <pasta de amostras> --base <arquivo.json> [--gravar] [--recursivo]
  vfsa extrair <arquivo> --offset <n> --tamanho <n> --saida <arquivo> [--json]
  vfsa extrair <arquivo> --nao-referenciados --saida <arquivo.h264> [--json]
  vfsa extrair <arquivo> --trilha [n] --saida <arquivo> [--json]
  vfsa quadros <arquivo> [--json] [--csv <arquivo>]
  vfsa caso reconferir --caso <pasta> [--json]
  vfsa caso duplicados --caso <pasta>
  vfsa caso datas --caso <pasta> [--csv <arquivo>]
  vfsa datas <arquivo>...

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
    --docx        Também grava um .docx (Word) ao lado do HTML, com o mesmo conteúdo;
                  as figuras entram como tabela-resumo (o gráfico fica no HTML/PDF).
    --trechos-hex Inclui, para cada anotação com intervalo, até 256 bytes em hex + ASCII,
                  lidos do arquivo original (confere o tamanho e o SHA-256 registrados).
    --sobrescrever Substitui o .docx e o .pdf de mesmo nome que já existam ao lado do HTML.
    --itens <lista>  Só os itens cujo SHA-256 começa por um dos prefixos (mín. 4 caracteres).
    --filtro <texto> Só os itens com o texto no caminho. Com --itens, vale a união.
                  Sem seleção, todos entram; relatório parcial é indicado no texto e no registro.

  comparar      Compara a estrutura de dois arquivos: nós presentes só em um
                deles e campos com valores diferentes. Código de saída 1 se
                houver diferenças.

  regressao     Confere uma pasta de amostras com um instantâneo gravado: formato,
                SHA-256, resumo da árvore, diagnósticos e resultado das regras dos
                perfis embutidos (sem MediaInfo). Código de saída 1 se houver
                diferenças. A base não pode ficar dentro da pasta de amostras.
    --base <arquivo.json>  Arquivo do instantâneo. Obrigatório.
    --gravar      Grava (ou regrava) a base em vez de comparar.
    --recursivo   Percorre também as subpastas.

  extrair       Grava parte do arquivo para exame em outros programas e mostra o
                SHA-256 da saída. A saída não pode ficar na pasta do arquivo
                analisado (nem em subpasta dela) e nunca substitui um arquivo
                existente. Números em decimal ou 0x….
    --offset, --tamanho  Cópia crua do intervalo de bytes.
    --nao-referenciados  Trechos do mdat (MP4/MOV) que o índice não referencia,
                         convertidos em fluxo H.264/H.265 Annex B, com relatório
                         por trecho. Zero unidades recuperadas não prova ausência
                         de conteúdo residual.
    --trilha [n]  Trilha de vídeo H.264/H.265 (a primeira, sem n) como Annex B.

  quadros       Sequência de quadros (I/P/B) e estrutura de GOP de cada fluxo de
                vídeo H.264/H.265, com os GOPs que destoam do padrão.
    --csv <arquivo>  Grava a sequência completa de quadros (separador ';').

  caso reconferir  Recalcula os hashes de cada item do caso e compara com os
                guardados na análise: íntegro, alterado, ausente ou erro de
                leitura. Registra na auditoria. Código de saída 1 se algum item
                não estiver íntegro.
    --json        Saída em JSON.
  caso duplicados  Itens de conteúdo idêntico (mesmo SHA-256) em caminhos diferentes.
  caso datas    Linha do tempo do caso: as datas declaradas nos arquivos e as do
                sistema de arquivos, ordenadas. Itens analisados por versão
                anterior aparecem como \"reanalisar para obter datas\" (rode o lote).
    --csv <arquivo>  Grava a linha do tempo (separador ';').

  datas         Datas declaradas em arquivos avulsos (sem caso), com a referência
                de fuso, e as incoerências entre elas.

  assinatura   Referências de origem: arquivos de origem conhecida (um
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
        Some((cmd, resto)) if cmd == "regressao" => regressao::executar(resto),
        Some((cmd, resto)) if cmd == "extrair" => extrair::extrair(resto),
        Some((cmd, resto)) if cmd == "quadros" => extrair::quadros(resto),
        Some((cmd, resto)) if cmd == "caso" => caso_cmd::caso(resto),
        Some((cmd, resto)) if cmd == "datas" => caso_cmd::datas(resto),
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
