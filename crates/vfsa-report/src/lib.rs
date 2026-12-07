//! Relatório do caso em HTML autocontido, pronto para impressão em A4.
//!
//! O modelo (`relatorio.html`) recebe dados já preparados aqui; todo texto
//! vindo dos arquivos analisados é escapado pelo mecanismo de modelos.

use serde::Serialize;
use std::collections::HashMap;
use vfsa_batch::{rotulo_estado, Analise, Anotacao, Evento, Meta, Proximidade, COLUNAS_RESUMO, VERSAO};
use vfsa_rules::{Estado, Resultado};

const MODELO: &str = include_str!("relatorio.html");

#[derive(Debug, Clone, Copy, Default)]
pub struct Opcoes {
    /// Omite as regras que passaram.
    pub so_achados: bool,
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
    arquivos: Vec<Arquivo>,
    auditoria: Vec<Linha3>,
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
}

#[derive(Serialize)]
struct AnotVm {
    offset: String,
    tamanho: u64,
    local: String,
    observacao: String,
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

fn arquivo(n: usize, a: &Analise, anotacoes: &[Anotacao], op: Opcoes) -> Arquivo {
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
            .map(|x| AnotVm { offset: format!("0x{:08X}", x.offset), tamanho: x.tamanho, local: x.local.clone(), observacao: x.observacao.clone() })
            .collect(),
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
    let mut contagem = Contagem::default();
    for a in analises {
        match (&a.erro, a.pior_estado()) {
            (Some(_), _) => contagem.erro += 1,
            (None, Some(Estado::Falha)) => contagem.falha += 1,
            (None, Some(Estado::Aviso)) => contagem.aviso += 1,
            (None, Some(Estado::Info)) => contagem.info += 1,
            (None, Some(Estado::Passa)) => contagem.passa += 1,
            (None, _) => contagem.sem_perfil += 1,
        }
    }
    let vm = Vm {
        caso,
        vfsa: VERSAO,
        gerado_em,
        total: analises.len(),
        // Só versões de fato usadas; mensagens de falha ficam na seção de cada arquivo.
        mediainfo: distintos(analises.iter().filter(|a| a.mediainfo.starts_with("MediaInfoLib")).map(|a| a.mediainfo.clone())),
        perfis: vfsa_batch::perfis_aplicados(analises),
        referencias: {
            let mut r = distintos(analises.iter().flat_map(|a| a.origem.iter().map(|o| o.referencia.clone())));
            r.sort();
            r
        },
        contagem,
        arquivos: analises.iter().enumerate().map(|(i, a)| arquivo(i + 1, a, anotacoes.get(&a.sha256).map_or(&[][..], |v| v), op)).collect(),
        auditoria: auditoria.iter().map(|e| Linha3 { quando: e.quando.clone(), evento: e.evento.clone(), detalhe: e.detalhe.to_string() }).collect(),
    };
    let mut env = minijinja::Environment::new();
    env.set_auto_escape_callback(|_| minijinja::AutoEscape::Html);
    env.add_template("relatorio.html", MODELO).map_err(|e| format!("Modelo de relatório inválido: {e}"))?;
    env.get_template("relatorio.html").and_then(|t| t.render(&vm)).map_err(|e| format!("Falha ao gerar o relatório: {e}"))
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
        let h = gerar(Opcoes { so_achados: true });
        assert!(h.contains("regra aviso"));
        assert!(!h.contains("regra ok"));
        assert!(!h.contains("grupo ou"));
        assert!(h.contains("Regras sem achado omitidas."));
    }
}
