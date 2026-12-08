//! Relatório do caso em HTML autocontido, pronto para impressão em A4.
//!
//! O modelo (`relatorio.html`) recebe dados já preparados aqui; todo texto
//! vindo dos arquivos analisados é escapado pelo mecanismo de modelos.

mod docx;
mod figuras;
mod hex;

pub use figuras::Figura;
use serde::Serialize;
use std::collections::HashMap;
use vfsa_batch::{rotulo_estado, Analise, Anotacao, Evento, Meta, Proximidade, COLUNAS_RESUMO, VERSAO};
use vfsa_rules::{Estado, Resultado};

const MODELO: &str = include_str!("relatorio.html");

#[derive(Debug, Clone, Copy, Default)]
pub struct Opcoes {
    /// Omite as regras que passaram.
    pub so_achados: bool,
    /// Inclui, para cada anotação com intervalo de bytes, um trecho hex + ASCII
    /// (até 256 bytes) lido do arquivo original na geração.
    pub trechos_hex: bool,
}

/// Tudo o que o relatório usa. `analises` e `anotacoes` são os do caso inteiro;
/// `itens` restringe a um subconjunto (caminhos das análises, como devolve
/// `selecionar_itens`); `None` inclui todos.
pub struct Pedido<'a> {
    pub caso: &'a Meta,
    pub analises: &'a [Analise],
    pub anotacoes: &'a HashMap<String, Vec<Anotacao>>,
    pub auditoria: &'a [Evento],
    pub figuras: &'a [Figura],
    pub gerado_em: &'a str,
    pub opcoes: Opcoes,
    pub itens: Option<&'a [String]>,
}

#[derive(Serialize)]
struct Vm<'a> {
    caso: &'a Meta,
    vfsa: &'static str,
    gerado_em: &'a str,
    total: usize,
    mediainfo: Vec<String>,
    perfis: Vec<String>,
    referencias: Vec<String>,
    contagem: Contagem,
    parcial: Option<Parcial>,
    arquivos: Vec<Arquivo>,
    auditoria: Vec<Linha3>,
}

#[derive(Serialize)]
struct Parcial {
    incluidos: usize,
    total: usize,
    texto: String,
}

#[derive(Serialize)]
struct FiguraVm {
    n: usize,
    titulo: String,
    nota: String,
    /// SVG já pronto (marcado como seguro no modelo).
    svg: String,
    resumo: Vec<(String, String)>,
}

#[derive(Serialize)]
struct TrechoVm {
    cabecalho: String,
    hex: Option<String>,
    rodape: Option<String>,
}

#[derive(Serialize, Default)]
struct Contagem {
    falha: usize,
    aviso: usize,
    info: usize,
    passa: usize,
    sem_perfil: usize,
    erro: usize,
}

#[derive(Serialize)]
struct Linha3 {
    quando: String,
    evento: String,
    detalhe: String,
}

#[derive(Serialize)]
struct Arquivo {
    n: usize,
    nome: String,
    caminho: String,
    tamanho: u64,
    sha512: String,
    sha256: String,
    md5: String,
    formato: String,
    mediainfo: String,
    estado: String,
    classe: &'static str,
    resumo: Vec<(String, String)>,
    erros: usize,
    avisos: usize,
    infos: usize,
    grupo: String,
    origem: Vec<Origem>,
    perfis: Vec<PerfilVm>,
    omitidos: usize,
    erro: Option<String>,
    analisado_em: String,
    anotacoes: Vec<AnotVm>,
    figuras: Vec<FiguraVm>,
}

#[derive(Serialize)]
struct AnotVm {
    offset: String,
    tamanho: u64,
    local: String,
    observacao: String,
    trecho: Option<TrechoVm>,
}

#[derive(Serialize)]
struct Origem {
    referencia: String,
    exemplar: String,
    total: String,
    estrutura: String,
    campos: String,
}

#[derive(Serialize)]
struct PerfilVm {
    nome: String,
    estado: &'static str,
    classe: &'static str,
    contagens: String,
    linhas: Vec<Regra>,
}

#[derive(Serialize)]
struct Regra {
    /// A regra passou: o que se lista são os valores examinados, não achados.
    passou: bool,
    nivel: usize,
    nome: String,
    descricao: String,
    estado: &'static str,
    classe: &'static str,
    resultado: String,
    detalhe: String,
    evidencias: Vec<Ev>,
    grupo: bool,
}

#[derive(Serialize)]
struct Ev {
    offset: Option<String>,
    texto: String,
}

fn classe(e: Estado) -> &'static str {
    match e {
        Estado::Passa => "passa",
        Estado::Info => "info",
        Estado::Aviso => "aviso",
        Estado::Falha => "falha",
        Estado::NaoAplicavel => "neutro",
    }
}

fn pct(v: f64) -> String {
    format!("{:.1}%", v * 100.0).replace('.', ",")
}

fn origem(p: &Proximidade) -> Origem {
    Origem {
        referencia: p.referencia.clone(),
        exemplar: p.exemplar.clone(),
        total: pct(p.similaridade.total),
        estrutura: pct(p.similaridade.estrutura),
        campos: p.similaridade.campos.map_or("—".into(), pct),
    }
}

/// Achata a árvore de resultados. `alternativa`: a regra está em um grupo "ou"
/// já satisfeito por outra; não ter passado não é um achado.
fn linhas(r: &Resultado, nivel: usize, alternativa: bool, op: Opcoes, out: &mut Vec<Regra>) {
    let neutra = alternativa && r.estado != Estado::Passa;
    if op.so_achados && (r.estado == Estado::Passa || neutra) {
        return;
    }
    let folha = r.filhos.is_empty();
    out.push(Regra {
        passou: r.estado == Estado::Passa,
        nivel,
        nome: r.nome.clone(),
        descricao: r.descricao.trim().to_string(),
        estado: if neutra { "–" } else { rotulo_estado(r.estado) },
        classe: if neutra { "neutro" } else { classe(r.estado) },
        resultado: if neutra { "Alternativa não utilizada.".into() } else { r.resultado.clone() },
        // O critério só interessa nas regras; nos grupos, `detalhe` diz como combinam os itens.
        detalhe: if neutra { String::new() } else { r.detalhe.clone() },
        evidencias: if neutra {
            Vec::new()
        } else {
            r.evidencias.iter().map(|e| Ev { offset: e.offset.map(|o| format!("0x{o:08X}")), texto: e.texto.clone() }).collect()
        },
        grupo: !folha,
    });
    let satisfeito = r.alternativas && r.estado == Estado::Passa;
    for f in &r.filhos {
        linhas(f, nivel + 1, alternativa || satisfeito, op, out);
    }
}

/// `conferencia`: resultado de `hex::conferir` para o arquivo (uma vez por arquivo).
fn trecho(a: &Analise, x: &Anotacao, conferencia: &Result<(), String>) -> Option<TrechoVm> {
    if x.tamanho == 0 {
        return None;
    }
    Some(match conferencia.clone().and_then(|_| hex::ler(&a.caminho, a.tamanho, x.offset, x.tamanho)) {
        Ok(dados) => {
            let exibidos = dados.len() as u64;
            let truncado = x.tamanho > exibidos;
            TrechoVm {
                cabecalho: format!(
                    "Trecho do arquivo original a partir de 0x{:08X}, lido na geração do relatório (somente leitura), depois de conferidos o tamanho ({} bytes) e o SHA-256 do arquivo em disco com os registrados na análise.",
                    x.offset, a.tamanho
                ),
                hex: Some(hex::formatar(&dados, x.offset)),
                rodape: truncado.then(|| format!("… (intervalo de {} bytes, exibidos os primeiros {})", x.tamanho, exibidos)),
            }
        }
        Err(e) => TrechoVm { cabecalho: format!("Trecho hexadecimal indisponível: {e}."), hex: None, rodape: None },
    })
}

fn arquivo(n: usize, a: &Analise, anotacoes: &[Anotacao], figuras: Vec<FiguraVm>, op: Opcoes) -> Arquivo {
    let de_outro_formato = |p: &&Resultado| p.estado == Estado::NaoAplicavel && p.filhos.is_empty();
    let perfis = a
        .perfis
        .iter()
        .filter(|p| !de_outro_formato(p))
        .map(|p| {
            let mut l = Vec::new();
            for f in &p.filhos {
                linhas(f, 0, false, op, &mut l);
            }
            let c = |e| p.contar(e);
            PerfilVm {
                nome: p.nome.clone(),
                estado: rotulo_estado(p.estado),
                classe: classe(p.estado),
                contagens: format!(
                    "Regras: {} falha(s), {} indício(s), {} observação(ões), {} sem achado, {} não avaliada(s).{}",
                    c(Estado::Falha),
                    c(Estado::Aviso),
                    c(Estado::Info),
                    c(Estado::Passa),
                    c(Estado::NaoAplicavel),
                    if op.so_achados { " Regras sem achado omitidas." } else { "" }
                ),
                linhas: l,
            }
        })
        .collect();
    // O arquivo em disco é conferido (tamanho e SHA-256) uma vez, se houver trecho a mostrar.
    let conferencia = (op.trechos_hex && anotacoes.iter().any(|x| x.tamanho > 0)).then(|| hex::conferir(&a.caminho, a.tamanho, &a.sha256));
    let (estado, cls) = match (&a.erro, a.pior_estado()) {
        (Some(_), _) => ("Não lido".to_string(), "falha"),
        (None, Some(e)) => (rotulo_estado(e).to_string(), classe(e)),
        (None, None) => ("Sem perfil aplicável".to_string(), "neutro"),
    };
    Arquivo {
        n,
        nome: a.nome.clone(),
        caminho: a.caminho.clone(),
        tamanho: a.tamanho,
        sha512: a.sha512.clone(),
        sha256: a.sha256.clone(),
        md5: a.md5.clone(),
        formato: a.formato.clone(),
        mediainfo: a.mediainfo.clone(),
        estado,
        classe: cls,
        resumo: COLUNAS_RESUMO.iter().filter_map(|c| a.resumo.get(c.0).map(|v| (c.0.to_string(), v.clone()))).collect(),
        erros: a.erros,
        avisos: a.avisos,
        infos: a.infos,
        grupo: a.grupo.clone(),
        origem: a.origem.iter().map(origem).collect(),
        perfis,
        omitidos: a.perfis.iter().filter(de_outro_formato).count(),
        erro: a.erro.clone(),
        analisado_em: a.analisado_em.clone(),
        anotacoes: anotacoes
            .iter()
            .map(|x| AnotVm {
                offset: format!("0x{:08X}", x.offset),
                tamanho: x.tamanho,
                local: x.local.clone(),
                observacao: x.observacao.clone(),
                trecho: conferencia.as_ref().and_then(|c| trecho(a, x, c)),
            })
            .collect(),
        figuras,
    }
}

fn distintos(it: impl Iterator<Item = String>) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for x in it {
        if !v.contains(&x) {
            v.push(x);
        }
    }
    v
}

/// Gera o relatório. `gerado_em`: data/hora UTC em ISO 8601.
pub fn html(caso: &Meta, analises: &[Analise], auditoria: &[Evento], gerado_em: &str, op: Opcoes) -> Result<String, String> {
    html_com_anotacoes(caso, analises, &HashMap::new(), auditoria, gerado_em, op)
}

/// Como `html`, incluindo em cada arquivo as anotações do perito
/// (`anotacoes`: por SHA-256, como devolve `Caso::todas_anotacoes`).
pub fn html_com_anotacoes(
    caso: &Meta,
    analises: &[Analise],
    anotacoes: &HashMap<String, Vec<Anotacao>>,
    auditoria: &[Evento],
    gerado_em: &str,
    op: Opcoes,
) -> Result<String, String> {
    html_pedido(&Pedido { caso, analises, anotacoes, auditoria, figuras: &[], gerado_em, opcoes: op, itens: None })
}

/// Relatório HTML completo (seleção de itens, trechos hex e figuras).
pub fn html_pedido(p: &Pedido) -> Result<String, String> {
    let vm = montar(p);
    let mut env = minijinja::Environment::new();
    env.set_auto_escape_callback(|_| minijinja::AutoEscape::Html);
    env.add_template("relatorio.html", MODELO).map_err(|e| format!("Modelo de relatório inválido: {e}"))?;
    env.get_template("relatorio.html").and_then(|t| t.render(&vm)).map_err(|e| format!("Falha ao gerar o relatório: {e}"))
}

/// Mesmo conteúdo em DOCX (figuras como tabela-resumo; o gráfico fica na versão HTML/PDF).
pub fn docx_pedido(p: &Pedido) -> Result<Vec<u8>, String> {
    Ok(docx::gerar(&montar(p)))
}

/// Resolve a seleção de itens do caso. `prefixos`: prefixos (mínimo 4 caracteres) de SHA-256;
/// `filtro`: texto contido no caminho (sem diferenciar maiúsculas). Devolve os caminhos das
/// análises escolhidas (união dos dois critérios). Erro se um prefixo não existir ou
/// corresponder a mais de um conteúdo distinto, ou se nada for selecionado.
pub fn selecionar_itens(analises: &[Analise], prefixos: &[String], filtro: Option<&str>) -> Result<Vec<String>, String> {
    let mut escolhidos: Vec<String> = Vec::new();
    for pre in prefixos {
        let p = pre.trim().to_ascii_lowercase();
        if p.len() < 4 || !p.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("Prefixo de SHA-256 inválido: '{pre}' (use ao menos 4 caracteres hexadecimais)."));
        }
        let achados: Vec<&Analise> = analises.iter().filter(|a| a.sha256.to_ascii_lowercase().starts_with(&p)).collect();
        let distintos = distintos(achados.iter().map(|a| a.sha256.clone()));
        match distintos.len() {
            0 => return Err(format!("Nenhum item do caso tem SHA-256 começando por '{pre}'.")),
            1 => escolhidos.extend(achados.iter().map(|a| a.caminho.clone())),
            _ => return Err(format!("O prefixo '{pre}' é ambíguo: corresponde a {} itens distintos; use mais caracteres.", distintos.len())),
        }
    }
    if let Some(f) = filtro.map(str::trim).filter(|f| !f.is_empty()) {
        let f = f.to_lowercase();
        let n = escolhidos.len();
        escolhidos.extend(analises.iter().filter(|a| a.caminho.to_lowercase().contains(&f)).map(|a| a.caminho.clone()));
        if escolhidos.len() == n && prefixos.is_empty() {
            return Err(format!("Nenhum item do caso tem '{f}' no caminho."));
        }
    }
    escolhidos.sort();
    escolhidos.dedup();
    Ok(escolhidos)
}

fn montar<'a>(p: &Pedido<'a>) -> Vm<'a> {
    let todas = p.analises;
    let sel: Vec<&Analise> = match p.itens {
        None => todas.iter().collect(),
        Some(it) => todas.iter().filter(|a| it.contains(&a.caminho)).collect(),
    };
    let parcial = (sel.len() < todas.len()).then(|| Parcial {
        incluidos: sel.len(),
        total: todas.len(),
        texto: format!("Relatório parcial: {} de {} itens do caso ({} não incluídos).", sel.len(), todas.len(), todas.len() - sel.len()),
    });
    let mut contagem = Contagem::default();
    for a in &sel {
        match (&a.erro, a.pior_estado()) {
            (Some(_), _) => contagem.erro += 1,
            (None, Some(Estado::Falha)) => contagem.falha += 1,
            (None, Some(Estado::Aviso)) => contagem.aviso += 1,
            (None, Some(Estado::Info)) => contagem.info += 1,
            (None, Some(Estado::Passa)) => contagem.passa += 1,
            (None, _) => contagem.sem_perfil += 1,
        }
    }
    // Cada figura aparece sob o primeiro arquivo incluído com o mesmo SHA-256; numeração corrida.
    let mut usadas = vec![false; p.figuras.len()];
    let mut proxima = 0usize;
    let mut arquivos = Vec::new();
    for (i, a) in sel.iter().enumerate() {
        let mut figs = Vec::new();
        for (k, f) in p.figuras.iter().enumerate() {
            if !usadas[k] && !a.sha256.is_empty() && f.sha256.eq_ignore_ascii_case(&a.sha256) {
                usadas[k] = true;
                proxima += 1;
                figs.push(FiguraVm { n: proxima, titulo: f.titulo.clone(), nota: f.nota.clone(), svg: figuras::svg(f), resumo: figuras::resumo(f) });
            }
        }
        arquivos.push(arquivo(i + 1, a, p.anotacoes.get(&a.sha256).map_or(&[][..], |v| v), figs, p.opcoes));
    }
    Vm {
        caso: p.caso,
        vfsa: VERSAO,
        gerado_em: p.gerado_em,
        total: sel.len(),
        // Só versões de fato usadas; mensagens de falha ficam na seção de cada arquivo.
        mediainfo: distintos(sel.iter().filter(|a| a.mediainfo.starts_with("MediaInfoLib")).map(|a| a.mediainfo.clone())),
        perfis: vfsa_batch::perfis_aplicados(&sel.iter().map(|a| (*a).clone()).collect::<Vec<_>>()),
        referencias: {
            let mut r = distintos(sel.iter().flat_map(|a| a.origem.iter().map(|o| o.referencia.clone())));
            r.sort();
            r
        },
        contagem,
        parcial,
        arquivos,
        auditoria: p.auditoria.iter().map(|e| Linha3 { quando: e.quando.clone(), evento: e.evento.clone(), detalhe: e.detalhe.to_string() }).collect(),
    }
}

/// Converte o HTML em PDF com o Microsoft Edge em modo sem janela, usando um
/// perfil temporário para não interferir em um Edge que esteja aberto.
pub fn pdf_via_edge(html: &std::path::Path, pdf: &std::path::Path) -> Result<(), String> {
    let edge = ["ProgramFiles(x86)", "ProgramFiles"]
        .iter()
        .filter_map(|v| std::env::var_os(v))
        .map(|d| std::path::PathBuf::from(d).join(r"Microsoft\Edge\Application\msedge.exe"))
        .find(|p| p.is_file())
        .ok_or("Microsoft Edge não encontrado. Abra o HTML em um navegador e use Imprimir > Salvar como PDF.")?;
    let url = format!("file:///{}", html.display().to_string().replace('\\', "/").replace('%', "%25").replace(' ', "%20").replace('#', "%23"));
    let perfil = std::env::temp_dir().join(format!("vfsa-edge-{}", std::process::id()));
    let _ = std::fs::remove_file(pdf);
    let status = std::process::Command::new(&edge)
        .arg("--headless")
        .arg("--disable-gpu")
        .arg("--no-pdf-header-footer")
        .arg(format!("--user-data-dir={}", perfil.display()))
        .arg(format!("--print-to-pdf={}", pdf.display()))
        .arg(&url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("não foi possível executar o Edge: {e}"));
    let _ = std::fs::remove_dir_all(&perfil);
    if !status?.success() || !pdf.is_file() {
        return Err("o Edge não gerou o PDF. Abra o HTML em um navegador e use Imprimir > Salvar como PDF.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vfsa_batch::{Assinatura, Similaridade};
    use vfsa_rules::Evidencia;

    fn res(nome: &str, estado: Estado, filhos: Vec<Resultado>, alternativas: bool) -> Resultado {
        Resultado {
            nome: nome.into(),
            descricao: String::new(),
            estado,
            resultado: format!("resultado de {nome}"),
            detalhe: format!("detalhe de {nome}"),
            evidencias: vec![Evidencia { texto: "moov/udta@value = <script>alert(1)</script>".into(), offset: Some(0x2A), tamanho: Some(4) }],
            filhos,
            alternativas,
        }
    }

    fn analise() -> Analise {
        let ou = res("grupo ou", Estado::Passa, vec![res("alt A", Estado::Passa, vec![], false), res("alt B", Estado::Falha, vec![], false)], true);
        let perfil = res("Perfil <X>", Estado::Aviso, vec![res("regra aviso", Estado::Aviso, vec![], false), res("regra ok", Estado::Passa, vec![], false), ou], false);
        let outro = Resultado { filhos: vec![], estado: Estado::NaoAplicavel, ..res("Perfil Ogg", Estado::NaoAplicavel, vec![], false) };
        Analise {
            caminho: "C:\\ev\\a&b.mp4".into(),
            nome: "a&b.mp4".into(),
            tamanho: 1234,
            sha512: "ef".repeat(64),
            sha256: "ab".repeat(32),
            md5: "cd".repeat(16),
            formato: "ISO-BMFF".into(),
            mediainfo: "MediaInfoLib - v26.10".into(),
            resumo: [("Contêiner".to_string(), "MPEG-4".to_string())].into(),
            erros: 1,
            avisos: 0,
            infos: 2,
            perfis: vec![perfil, outro],
            assinatura: Assinatura::default(),
            grupo: "8ce10943".into(),
            origem: vec![Proximidade { referencia: "Câmera X".into(), exemplar: "ref.mp4".into(), similaridade: Similaridade { total: 0.875, estrutura: 1.0, campos: None } }],
            erro: None,
            analisado_em: "2026-12-07T12:00:00Z".into(),
            chave: "k".into(),
        }
    }

    fn gerar(op: Opcoes) -> String {
        let meta = Meta { nome: "Caso".into(), numero: "1/2026".into(), perito: "P".into(), criado_em: "2026-12-01T00:00:00Z".into(), vfsa_versao: VERSAO.into() };
        let ilegivel = Analise { erro: Some("Não foi possível abrir".into()), sha256: String::new(), perfis: vec![], origem: vec![], nome: "sumiu.mp4".into(), ..analise() };
        let ev = Evento { quando: "2026-12-07T11:00:00Z".into(), evento: "lote_concluido".into(), detalhe: serde_json::json!({"analisados": 2}) };
        let anot = HashMap::from([("ab".repeat(32), vec![Anotacao { offset: 0x40, tamanho: 4, local: "moov/mvhd@timescale".into(), observacao: "valor <atípico>".into() }])]);
        html_com_anotacoes(&meta, &[analise(), ilegivel], &anot, &[ev], "2026-12-07T12:30:00Z", op).unwrap()
    }

    #[test]
    fn conteudo_e_escape() {
        let h = gerar(Opcoes::default());
        for trecho in [
            "1&#x2f;2026",
            "a&amp;b.mp4",
            &"ab".repeat(32),
            &"ef".repeat(64),
            "Valores examinados:",
            "Anotações do perito",
            "0x00000040",
            "valor &lt;atípico&gt;",
            "MediaInfoLib - v26.10",
            "Perfil &lt;X&gt;",
            "0x0000002A",
            "87,5%",
            "Câmera X",
            "regra ok",
            "Alternativa não utilizada.",
            "resultado de regra aviso",
            "Critério: detalhe de regra aviso",
            "Indício",
            "1 perfil(is) não se aplicam",
            "lote_concluido",
            "Não lido",
            "0 com falha, 1 com indício",
            "1 não lido(s)",
        ] {
            assert!(h.contains(trecho), "faltou: {trecho}");
        }
        // Texto vindo do arquivo analisado nunca entra como HTML.
        assert!(!h.contains("<script>"));
        assert!(h.contains("&lt;script&gt;"));
        // A alternativa que não passou não aparece como falha.
        assert!(!h.contains("detalhe de alt B") && !h.contains("resultado de alt B"));
        assert!(!h.contains("Perfil Ogg"));
    }

    #[test]
    fn so_achados_omite_o_que_passou() {
        let h = gerar(Opcoes { so_achados: true, ..Default::default() });
        assert!(h.contains("regra aviso"));
        assert!(!h.contains("regra ok"));
        assert!(!h.contains("grupo ou"));
        assert!(h.contains("Regras sem achado omitidas."));
    }

    fn meta() -> Meta {
        Meta { nome: "Caso".into(), numero: "1/2026".into(), perito: "P".into(), criado_em: "2026-12-01T00:00:00Z".into(), vfsa_versao: VERSAO.into() }
    }

    fn tres() -> Vec<Analise> {
        let mk = |c: &str, sha: &str| Analise { caminho: c.into(), nome: c.into(), sha256: sha.into(), ..analise() };
        vec![mk("C:/ev/um.mp4", &format!("ab12{}", "0".repeat(60))), mk("C:/ev/dois.mp4", &format!("ab34{}", "0".repeat(60))), mk("D:/outro/tres.mp4", &format!("cd56{}", "0".repeat(60)))]
    }

    #[test]
    fn selecao() {
        let a = tres();
        assert_eq!(selecionar_itens(&a, &["cd56".into()], None).unwrap(), vec!["D:/outro/tres.mp4"]);
        assert_eq!(selecionar_itens(&a, &[], Some("EV/")).unwrap().len(), 2);
        assert_eq!(selecionar_itens(&a, &["cd56".into()], Some("um")).unwrap().len(), 2);
        assert!(selecionar_itens(&a, &["ab1".into()], None).unwrap_err().contains("inválido"));
        let e = selecionar_itens(&a, &["AB12".into(), "ab3".into()], None).unwrap_err();
        assert!(e.contains("inválido"), "{e}");
        assert!(selecionar_itens(&a, &["ffff".into()], None).unwrap_err().contains("Nenhum item"));
        assert!(selecionar_itens(&a, &[], Some("zzz")).unwrap_err().contains("Nenhum item"));
        // Prefixo comum a conteúdos distintos: ambíguo.
        let mut c = tres();
        c[1].sha256 = format!("ab12{}", "1".repeat(60));
        assert!(selecionar_itens(&c, &["ab12".into()], None).unwrap_err().contains("ambíguo"));
    }

    #[test]
    fn relatorio_parcial_e_total() {
        let a = tres();
        let anot = HashMap::new();
        let m = meta();
        fn mk<'a>(m: &'a Meta, a: &'a [Analise], anot: &'a HashMap<String, Vec<Anotacao>>, itens: Option<&'a [String]>) -> Pedido<'a> {
            Pedido { caso: m, analises: a, anotacoes: anot, auditoria: &[], figuras: &[], gerado_em: "2026-12-07T12:00:00Z", opcoes: Opcoes::default(), itens }
        }
        let todos = html_pedido(&mk(&m, &a, &anot, None)).unwrap();
        assert!(!todos.contains("Relatório parcial"));
        let sel = vec![a[0].caminho.clone()];
        let h = html_pedido(&mk(&m, &a, &anot, Some(&sel))).unwrap();
        assert!(h.contains("Relatório parcial: 1 de 3 itens"), "parcial");
        assert!(h.contains("um.mp4") && !h.contains("dois.mp4") && !h.contains("tres.mp4"));
        let tudo: Vec<String> = a.iter().map(|x| x.caminho.clone()).collect();
        assert!(!html_pedido(&mk(&m, &a, &anot, Some(&tudo))).unwrap().contains("Relatório parcial"));
    }

    #[test]
    fn trecho_hex_no_relatorio() {
        let arq = std::env::temp_dir().join(format!("vfsa-rel-{}.bin", std::process::id()));
        let dados: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        std::fs::write(&arq, &dados).unwrap();
        let mut a = analise();
        a.caminho = arq.to_string_lossy().into_owned();
        a.tamanho = 1000;
        a.sha256 = vfsa_batch::util::sha256_hex(&dados);
        let anot = HashMap::from([(
            a.sha256.clone(),
            vec![
                Anotacao { offset: 0x10, tamanho: 4, local: String::new(), observacao: "curta".into() },
                Anotacao { offset: 0x20, tamanho: 600, local: String::new(), observacao: "longa".into() },
            ],
        )]);
        let gera = |a: &Analise, op| html_pedido(&Pedido { caso: &meta(), analises: std::slice::from_ref(a), anotacoes: &anot, auditoria: &[], figuras: &[], gerado_em: "x", opcoes: op, itens: None }).unwrap();
        let h = gera(&a, Opcoes { trechos_hex: true, ..Default::default() });
        assert!(h.contains("00000010  10 11 12 13") && h.contains("|....|"));
        assert!(h.contains("intervalo de 600 bytes, exibidos os primeiros 256"));
        assert!(h.contains("conferidos o tamanho (1000 bytes) e o SHA-256") && !h.contains("Conferido apenas o tamanho"));
        assert!(!gera(&a, Opcoes::default()).contains("<pre class=\"hex\">"));
        // Tamanho alterado e arquivo ausente: o relatório avisa e não falha.
        let mut b = a.clone();
        b.tamanho = 999;
        assert!(gera(&b, Opcoes { trechos_hex: true, ..Default::default() }).contains("o arquivo mudou desde a análise"));
        // Mesmo tamanho, outro conteúdo: não mostra bytes.
        let mut outro = dados.clone();
        outro[0x10] ^= 0xFF;
        std::fs::write(&arq, &outro).unwrap();
        let h = gera(&a, Opcoes { trechos_hex: true, ..Default::default() });
        assert!(h.contains("o arquivo em disco não é mais o analisado") && !h.contains("<pre class=\"hex\">"), "{h}");
        std::fs::remove_file(&arq).unwrap();
        assert!(gera(&a, Opcoes { trechos_hex: true, ..Default::default() }).contains("não acessível"));
    }

    #[test]
    fn figura_no_relatorio_e_docx() {
        let a = analise();
        let f = Figura { id: 1, sha256: a.sha256.clone(), titulo: "Séries <A>".into(), nota: "nota".into(), rotulo_x: "x".into(), rotulo_y: "y".into(), pontos: vec![(0.0, 1.0), (1.0, 3.0)], destacados: vec![1] };
        let anot = HashMap::from([(a.sha256.clone(), vec![Anotacao { offset: 0, tamanho: 4, local: String::new(), observacao: "obs".into() }])]);
        let p = Pedido { caso: &meta(), analises: &[a], anotacoes: &anot, auditoria: &[], figuras: &[f], gerado_em: "2026-12-07T12:00:00Z", opcoes: Opcoes::default(), itens: None };
        let h = html_pedido(&p).unwrap();
        assert!(h.contains("<svg") && h.contains("Figura 1 — Séries &lt;A&gt;"));
        let z = docx_pedido(&p).unwrap();
        let partes = docx::tests::ler_zip(&z);
        let nomes: Vec<&str> = partes.iter().map(|p| p.0.as_str()).collect();
        for n in ["[Content_Types].xml", "_rels/.rels", "word/document.xml", "word/styles.xml"] {
            assert!(nomes.contains(&n), "{n}");
        }
        for (n, d) in partes.iter().filter(|p| !p.0.ends_with(".png")) {
            let t = std::str::from_utf8(d).unwrap();
            let mut r = quick_xml::Reader::from_str(t);
            loop {
                match r.read_event() {
                    Ok(quick_xml::events::Event::Eof) => break,
                    Ok(_) => {}
                    Err(e) => panic!("{n}: XML malformado: {e}"),
                }
            }
        }
        let doc = String::from_utf8(partes.iter().find(|p| p.0 == "word/document.xml").unwrap().1.clone()).unwrap();
        docx::tests::conferir_ordem(&doc);
        for t in ["resultado de regra aviso", "w:val=\"Heading1\"", "w:val=\"Heading2\"", "Figura 1 — Séries &lt;A&gt;", "11906", "Consolas", "&lt;script&gt;"] {
            assert!(doc.contains(t), "faltou {t}");
        }
        assert!(!doc.contains("<script>"));
        // Figura como imagem PNG, com relação, tipo de conteúdo e desenho.
        let png = &partes.iter().find(|p| p.0 == "word/media/figura1.png").expect("PNG da figura").1;
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let texto = |n: &str| String::from_utf8(partes.iter().find(|p| p.0 == n).unwrap().1.clone()).unwrap();
        assert!(texto("word/_rels/document.xml.rels").contains("Target=\"media/figura1.png\""));
        assert!(texto("[Content_Types].xml").contains("Extension=\"png\""));
        for t in ["<w:drawing>", "<wp:inline", "r:embed=\"rId11\"", "descr=\"Séries &lt;A&gt;\"", "<wp:docPr id=\"1\""] {
            assert!(doc.contains(t), "faltou {t}");
        }
        assert!(!doc.contains("não pôde ser gerada"));
        let largura = u32::from_be_bytes(png[16..20].try_into().unwrap());
        assert_eq!(largura, 1600);
    }
}
