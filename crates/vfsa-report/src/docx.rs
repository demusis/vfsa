//! Saída em DOCX (OOXML mínimo escrito à mão; zip sem compressão, sem
//! dependências de zip). Mesmo conteúdo do HTML; figuras entram como imagem
//! PNG (SVG rasterizado) seguida da tabela-resumo.

use crate::figuras::{esc, rasterizar, Raster};
use crate::{Arquivo, Vm};

// ---------- zip (método "armazenado") ----------

fn crc32(dados: &[u8]) -> u32 {
    let mut tabela = [0u32; 256];
    for (i, t) in tabela.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *t = c;
    }
    !dados.iter().fold(!0u32, |c, &b| tabela[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8))
}

fn zip(partes: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    let u16le = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
    let u32le = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    for (nome, dados) in partes {
        let crc = crc32(dados);
        let desloc = out.len() as u32;
        // Cabeçalho local.
        u32le(&mut out, 0x0403_4B50);
        u16le(&mut out, 20);
        u16le(&mut out, 0);
        u16le(&mut out, 0);
        u16le(&mut out, 0); // hora
        u16le(&mut out, 0x0021); // data 1980-01-01
        u32le(&mut out, crc);
        u32le(&mut out, dados.len() as u32);
        u32le(&mut out, dados.len() as u32);
        u16le(&mut out, nome.len() as u16);
        u16le(&mut out, 0);
        out.extend_from_slice(nome.as_bytes());
        out.extend_from_slice(dados);
        // Diretório central.
        u32le(&mut central, 0x0201_4B50);
        u16le(&mut central, 20);
        u16le(&mut central, 20);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u16le(&mut central, 0x0021);
        u32le(&mut central, crc);
        u32le(&mut central, dados.len() as u32);
        u32le(&mut central, dados.len() as u32);
        u16le(&mut central, nome.len() as u16);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u32le(&mut central, 0);
        u32le(&mut central, desloc);
        central.extend_from_slice(nome.as_bytes());
    }
    let inicio = out.len() as u32;
    out.extend_from_slice(&central);
    u32le(&mut out, 0x0605_4B50);
    u16le(&mut out, 0);
    u16le(&mut out, 0);
    u16le(&mut out, partes.len() as u16);
    u16le(&mut out, partes.len() as u16);
    u32le(&mut out, central.len() as u32);
    u32le(&mut out, inicio);
    u16le(&mut out, 0);
    out
}

// ---------- construção do document.xml ----------

#[derive(Default)]
struct Doc {
    corpo: String,
    /// PNGs das figuras, em `word/media/figuraN.png` (N = posição + 1).
    imagens: Vec<Vec<u8>>,
}

const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const PIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
/// As relações das imagens são `rId{ID_IMAGEM + N}` (rId1 é o styles.xml).
const ID_IMAGEM: usize = 10;

const LARGURA: u32 = 9638; // A4 (11906) menos margens de 1134 twips

fn limpo(s: &str) -> String {
    esc(s)
}

/// Run de texto; quebras de linha viram `<w:br/>`.
fn run(texto: &str, mono: bool, negrito: bool) -> String {
    let mut pr = String::new();
    if mono {
        pr.push_str("<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/>");
    }
    if negrito {
        pr.push_str("<w:b/>");
    }
    let pr = if pr.is_empty() { String::new() } else { format!("<w:rPr>{pr}</w:rPr>") };
    let partes: Vec<String> = texto.split('\n').map(|l| format!("<w:t xml:space=\"preserve\">{}</w:t>", limpo(l.trim_end_matches('\r')))).collect();
    format!("<w:r>{pr}{}</w:r>", partes.join("<w:br/>"))
}

fn par(estilo: &str, runs: &str) -> String {
    let e = if estilo.is_empty() { String::new() } else { format!("<w:pPr><w:pStyle w:val=\"{estilo}\"/></w:pPr>") };
    format!("<w:p>{e}{runs}</w:p>")
}

impl Doc {
    fn estilo(&mut self, estilo: &str, texto: &str) {
        self.corpo.push_str(&par(estilo, &run(texto, false, false)));
    }
    fn texto(&mut self, texto: &str) {
        self.estilo("", texto);
    }
    /// Parágrafo com a imagem em linha, na largura útil da página; `descr` é o texto alternativo.
    fn imagem(&mut self, r: &Raster, descr: &str) {
        self.imagens.push(r.png.clone());
        let n = self.imagens.len();
        let cx = LARGURA as u64 * 635; // twips -> EMU
        let cy = cx * r.altura as u64 / r.largura.max(1) as u64;
        let descr = limpo(descr);
        self.corpo.push_str(&format!(
            "<w:p><w:pPr><w:keepNext/><w:jc w:val=\"center\"/></w:pPr><w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:docPr id=\"{n}\" name=\"Figura {n}\" descr=\"{descr}\"/><wp:cNvGraphicFramePr><a:graphicFrameLocks xmlns:a=\"{A}\" noChangeAspect=\"1\"/></wp:cNvGraphicFramePr><a:graphic xmlns:a=\"{A}\"><a:graphicData uri=\"{PIC}\"><pic:pic xmlns:pic=\"{PIC}\"><pic:nvPicPr><pic:cNvPr id=\"{n}\" name=\"figura{n}.png\" descr=\"{descr}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"rId{}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>",
            ID_IMAGEM + n
        ));
    }
    /// Bloco monoespaçado: um parágrafo por linha, mantidos juntos na página.
    fn codigo(&mut self, bloco: &str) {
        let linhas: Vec<&str> = bloco.trim_end_matches('\n').split('\n').collect();
        for (i, l) in linhas.iter().enumerate() {
            let manter = if i + 1 < linhas.len() { "<w:keepNext/>" } else { "" };
            self.corpo.push_str(&format!(
                // Ordem do esquema (CT_PPrBase): pStyle, keepNext, keepLines.
                "<w:p><w:pPr><w:pStyle w:val=\"Codigo\"/>{manter}<w:keepLines/></w:pPr>{}</w:p>",
                run(l, true, false)
            ));
        }
    }
    /// `larguras`: proporções relativas das colunas; `cabecalho`: primeira linha em negrito/sombreada.
    fn tabela(&mut self, larguras: &[u32], cabecalho: bool, linhas: &[Vec<String>]) {
        let soma: u32 = larguras.iter().sum::<u32>().max(1);
        let tw: Vec<u32> = larguras.iter().map(|l| LARGURA * l / soma).collect();
        let mut x = String::from(
            "<w:tbl><w:tblPr><w:tblStyle w:val=\"Tabela\"/><w:tblW w:w=\"5000\" w:type=\"pct\"/><w:tblLayout w:type=\"fixed\"/></w:tblPr><w:tblGrid>",
        );
        for w in &tw {
            x.push_str(&format!("<w:gridCol w:w=\"{w}\"/>"));
        }
        x.push_str("</w:tblGrid>");
        for (i, l) in linhas.iter().enumerate() {
            let cab = cabecalho && i == 0;
            x.push_str("<w:tr><w:trPr><w:cantSplit/>");
            if cab {
                x.push_str("<w:tblHeader/>");
            }
            x.push_str("</w:trPr>");
            for (j, c) in l.iter().enumerate() {
                let sombra = if cab { "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F1F3F5\"/>" } else { "" };
                let mono = c.starts_with('\u{1}');
                let t = c.trim_start_matches('\u{1}');
                x.push_str(&format!(
                    "<w:tc><w:tcPr><w:tcW w:w=\"{}\" w:type=\"dxa\"/>{sombra}</w:tcPr><w:p><w:pPr><w:pStyle w:val=\"Celula\"/></w:pPr>{}</w:p></w:tc>",
                    tw.get(j).copied().unwrap_or(1000),
                    run(t, mono, cab)
                ));
            }
            x.push_str("</w:tr>");
        }
        x.push_str("</w:tbl>");
        self.corpo.push_str(&x);
        self.corpo.push_str("<w:p/>");
    }
    /// Tabela de duas colunas rótulo/valor.
    fn rotulos(&mut self, itens: &[(&str, String)]) {
        let l: Vec<Vec<String>> = itens.iter().map(|(k, v)| vec![k.to_string(), v.clone()]).collect();
        self.tabela(&[1, 3], false, &l);
    }
}

/// Marca uma célula para ser escrita em fonte monoespaçada.
fn mono(s: &str) -> String {
    format!("\u{1}{s}")
}

fn ou_traco(s: &str) -> String {
    if s.is_empty() { "—".into() } else { s.to_string() }
}

fn arquivo(d: &mut Doc, a: &Arquivo) {
    d.estilo("Heading2", &format!("4.{}. {}", a.n, a.nome));
    let mut it = vec![("Caminho", mono(&a.caminho))];
    if let Some(e) = &a.erro {
        it.push(("Erro", e.clone()));
    } else {
        it.push(("Tamanho", format!("{} bytes", a.tamanho)));
        if !a.sha512.is_empty() {
            it.push(("SHA-512", mono(&a.sha512)));
        }
        it.push(("SHA-256", mono(&a.sha256)));
        it.push(("MD5", mono(&a.md5)));
        it.push(("Formato estrutural", a.formato.clone()));
        it.push(("MediaInfoLib", a.mediainfo.clone()));
        it.push(("Diagnósticos da estrutura", format!("{} erro(s), {} aviso(s), {} informação(ões)", a.erros, a.avisos, a.infos)));
        it.push(("Grupo de estrutura", mono(&ou_traco(&a.grupo))));
    }
    it.push(("Estado geral", a.estado.clone()));
    it.push(("Analisado em (UTC)", a.analisado_em.clone()));
    d.rotulos(&it);

    if !a.resumo.is_empty() {
        d.estilo("Heading3", "Metadados técnicos (MediaInfoLib)");
        let l: Vec<(&str, String)> = a.resumo.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        d.rotulos(&l);
    }
    if !a.origem.is_empty() {
        d.estilo("Heading3", "Proximidade com referências de origem");
        let mut l = vec![vec!["Referência".to_string(), "Exemplar mais próximo".into(), "Similaridade".into(), "Estrutura".into(), "Campos".into()]];
        for o in &a.origem {
            l.push(vec![o.referencia.clone(), o.exemplar.clone(), o.total.clone(), o.estrutura.clone(), o.campos.clone()]);
        }
        d.tabela(&[3, 3, 2, 2, 2], true, &l);
    }
    if !a.figuras.is_empty() {
        d.estilo("Heading3", "Figuras");
        for f in &a.figuras {
            d.estilo("Legenda", &format!("Figura {} — {}", f.n, f.titulo));
            let mut l: Vec<(&str, String)> = f.resumo.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
            let falha = match rasterizar(&f.svg) {
                Ok(r) => {
                    d.imagem(&r, &f.titulo);
                    if r.sem_fontes {
                        l.push(("Observação", "Nenhuma fonte do sistema foi encontrada; os textos do gráfico não aparecem na imagem.".into()));
                    }
                    None
                }
                Err(e) => Some(e),
            };
            if !f.nota.is_empty() {
                d.texto(&f.nota);
            }
            d.rotulos(&l);
            if let Some(e) = falha {
                d.texto(&format!("Figura não pôde ser gerada: {e}. O gráfico está disponível na versão HTML/PDF do relatório."));
            }
        }
    }
    if !a.anotacoes.is_empty() {
        d.estilo("Heading3", "Anotações do perito");
        let mut l = vec![vec!["Offset".to_string(), "Tamanho (bytes)".into(), "Local".into(), "Observação".into()]];
        for x in &a.anotacoes {
            l.push(vec![mono(&x.offset), x.tamanho.to_string(), mono(&ou_traco(&x.local)), ou_traco(&x.observacao)]);
        }
        d.tabela(&[2, 2, 4, 5], true, &l);
        for x in a.anotacoes.iter().filter(|x| x.trecho.is_some()) {
            let t = x.trecho.as_ref().unwrap();
            d.estilo("Heading4", &format!("Trecho da anotação em {}", x.offset));
            d.texto(&t.cabecalho);
            if let Some(h) = &t.hex {
                d.codigo(h);
            }
            if let Some(r) = &t.rodape {
                d.texto(r);
            }
        }
    }
    for p in &a.perfis {
        d.estilo("Heading3", &format!("{} — {}", p.nome, p.estado));
        d.texto(&p.contagens);
        let mut l = vec![vec!["Estado".to_string(), "O que foi examinado".into(), "Resultado".into()]];
        for r in &p.linhas {
            let mut ex = format!("{}{}", "    ".repeat(r.nivel.min(4)), r.nome);
            if !r.descricao.is_empty() {
                ex.push_str(&format!("\n{}", r.descricao));
            }
            let mut res = r.resultado.clone();
            if !r.detalhe.is_empty() && !r.grupo {
                res.push_str(&format!("\nCritério: {}", r.detalhe));
            }
            if !r.evidencias.is_empty() {
                res.push_str(if r.passou { "\nValores examinados:" } else { "\nEncontrado:" });
                for e in &r.evidencias {
                    res.push_str(&format!("\n{}{}", e.offset.as_ref().map(|o| format!("{o}  ")).unwrap_or_default(), e.texto));
                }
            }
            l.push(vec![r.estado.to_string(), ex, res]);
        }
        d.tabela(&[2, 5, 6], true, &l);
    }
    if a.omitidos > 0 {
        d.texto(&format!("{} perfil(is) não se aplicam ao formato deste arquivo.", a.omitidos));
    }
}

pub(crate) fn gerar(vm: &Vm) -> Vec<u8> {
    let mut d = Doc::default();
    d.estilo("Title", "Relatório de análise estrutural de arquivos de mídia");
    d.estilo("Subtitulo", &format!("Gerado pelo VFSA {} em {} (UTC).", vm.vfsa, vm.gerado_em));

    d.estilo("Heading1", "1. Identificação");
    let mut it = vec![
        ("Caso", ou_traco(&vm.caso.nome)),
        ("Número", ou_traco(&vm.caso.numero)),
        ("Perito", ou_traco(&vm.caso.perito)),
        ("Caso criado em (UTC)", vm.caso.criado_em.clone()),
        ("Arquivos no relatório", vm.total.to_string()),
    ];
    if let Some(p) = &vm.parcial {
        it.push(("Abrangência", p.texto.clone()));
    }
    d.rotulos(&it);

    d.estilo("Heading1", "2. Método e condições da análise");
    d.texto("Cada arquivo foi aberto somente para leitura. Foram calculados os resumos criptográficos SHA-512, SHA-256 e MD5, lida a estrutura do contêiner (nós, campos e respectivas posições em bytes), obtidos os metadados técnicos pela MediaInfoLib e aplicados os perfis de verificação relacionados abaixo.");
    let lista = |v: &[String], vazio: &str| if v.is_empty() { vazio.to_string() } else { v.join("\n") };
    d.rotulos(&[
        ("Programa", format!("VFSA {}", vm.vfsa)),
        ("MediaInfoLib", lista(&vm.mediainfo, "não utilizada")),
        ("Perfis aplicados", lista(&vm.perfis, "nenhum")),
        ("Referências de origem", lista(&vm.referencias, "nenhuma")),
    ]);
    d.texto("Como ler os resultados. Cada regra termina em um destes estados: Sem achado (nada a apontar naquele aspecto); Observação (característica a considerar, de pouco peso isolado); Indício (traço que costuma acompanhar edição ou reprocessamento); Falha (defeito de integridade da estrutura); Não avaliada (a regra não pôde ser aplicada àquele arquivo; não equivale a aprovação nem a reprovação).");
    d.texto("Um indício é um ponto a examinar, não uma conclusão: equipamentos e aplicativos legítimos também podem produzir os mesmos traços, e a ausência de indícios não demonstra que o arquivo é original.");
    d.texto("A similaridade com referências de origem é uma medida de proximidade entre a estrutura do arquivo e a de arquivos de origem conhecida. Não é uma probabilidade e não identifica a origem por si só.");

    d.estilo("Heading1", "3. Quadro geral");
    let c = &vm.contagem;
    d.texto(&format!(
        "Estado geral = pior resultado entre os perfis aplicáveis ao arquivo. {} com falha, {} com indício, {} com observação, {} sem achados, {} sem perfil aplicável, {} não lido(s).",
        c.falha, c.aviso, c.info, c.passa, c.sem_perfil, c.erro
    ));
    let mut l = vec![vec!["Nº".to_string(), "Arquivo".into(), "Formato".into(), "Tamanho (bytes)".into(), "SHA-256".into(), "Estado geral".into(), "Referência mais próxima".into()]];
    for a in &vm.arquivos {
        l.push(vec![
            a.n.to_string(),
            a.nome.clone(),
            ou_traco(&a.formato),
            a.tamanho.to_string(),
            mono(&ou_traco(&a.sha256)),
            a.estado.clone(),
            a.origem.first().map_or("—".into(), |o| format!("{} ({})", o.referencia, o.total)),
        ]);
    }
    d.tabela(&[2, 5, 3, 3, 8, 3, 4], true, &l);

    d.estilo("Heading1", "4. Resultados por arquivo");
    for a in &vm.arquivos {
        arquivo(&mut d, a);
    }

    d.estilo("Heading1", "5. Registro de auditoria do caso");
    let mut l = vec![vec!["Quando (UTC)".to_string(), "Evento".into(), "Detalhe".into()]];
    for e in &vm.auditoria {
        l.push(vec![mono(&e.quando), e.evento.clone(), mono(&e.detalhe)]);
    }
    d.tabela(&[3, 3, 7], true, &l);

    let documento = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:document xmlns:w=\"{W}\" xmlns:r=\"{R}\" xmlns:wp=\"{WP}\"><w:body>{}<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1134\" w:right=\"1134\" w:bottom=\"1134\" w:left=\"1134\" w:header=\"567\" w:footer=\"567\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>",
        d.corpo
    );
    let mut rels = DOC_RELS.trim_end_matches("</Relationships>").to_string();
    for n in 1..=d.imagens.len() {
        rels.push_str(&format!("<Relationship Id=\"rId{}\" Type=\"{R}/image\" Target=\"media/figura{n}.png\"/>", ID_IMAGEM + n));
    }
    rels.push_str("</Relationships>");
    let nomes: Vec<String> = (1..=d.imagens.len()).map(|n| format!("word/media/figura{n}.png")).collect();
    let mut partes: Vec<(&str, Vec<u8>)> = vec![
        ("[Content_Types].xml", CONTENT_TYPES.as_bytes().to_vec()),
        ("_rels/.rels", RELS.as_bytes().to_vec()),
        ("word/document.xml", documento.into_bytes()),
        ("word/styles.xml", estilos().into_bytes()),
        ("word/_rels/document.xml.rels", rels.into_bytes()),
        ("docProps/core.xml", core(vm).into_bytes()),
    ];
    for (nome, png) in nomes.iter().zip(d.imagens) {
        partes.push((nome, png));
    }
    zip(&partes)
}

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";

const CONTENT_TYPES: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Default Extension=\"png\" ContentType=\"image/png\"/><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/><Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/><Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/></Types>";

const RELS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/></Relationships>";

const DOC_RELS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/></Relationships>";

fn core(vm: &Vm) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"><dc:title>Relatório VFSA{}</dc:title><dc:language>pt-BR</dc:language>{}</cp:coreProperties>",
        if vm.caso.numero.is_empty() { String::new() } else { format!(" — {}", limpo(&vm.caso.numero)) },
        // Só entra se for data ISO completa, como exige o esquema.
        if vm.gerado_em.len() == 20 && vm.gerado_em.ends_with('Z') {
            format!("<dcterms:created xsi:type=\"dcterms:W3CDTF\">{}</dcterms:created>", limpo(vm.gerado_em))
        } else {
            String::new()
        }
    )
}

fn estilos() -> String {
    let titulo = |id: &str, nome: &str, tam: u32, antes: u32, depois: u32, extra: &str| {
        format!(
            "<w:style w:type=\"paragraph\" w:styleId=\"{id}\"><w:name w:val=\"{nome}\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before=\"{antes}\" w:after=\"{depois}\"/>{extra}</w:pPr><w:rPr><w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:cs=\"Calibri\"/><w:b/><w:sz w:val=\"{tam}\"/></w:rPr></w:style>"
        )
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:styles xmlns:w=\"{W}\"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:eastAsia=\"Calibri\" w:cs=\"Calibri\"/><w:sz w:val=\"21\"/><w:szCs w:val=\"21\"/><w:lang w:val=\"pt-BR\" w:eastAsia=\"pt-BR\" w:bidi=\"ar-SA\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"100\" w:line=\"264\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults>\
<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style>\
{}{}{}{}{}\
<w:style w:type=\"paragraph\" w:styleId=\"Subtitulo\"><w:name w:val=\"Subtitle\"/><w:basedOn w:val=\"Normal\"/><w:qFormat/><w:rPr><w:color w:val=\"5F6368\"/></w:rPr></w:style>\
<w:style w:type=\"paragraph\" w:styleId=\"Legenda\"><w:name w:val=\"caption\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:keepNext/></w:pPr><w:rPr><w:b/><w:sz w:val=\"19\"/></w:rPr></w:style>\
<w:style w:type=\"paragraph\" w:styleId=\"Codigo\"><w:name w:val=\"Codigo\"/><w:basedOn w:val=\"Normal\"/><w:qFormat/><w:pPr><w:spacing w:before=\"0\" w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:rPr><w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/><w:sz w:val=\"16\"/></w:rPr></w:style>\
<w:style w:type=\"paragraph\" w:styleId=\"Celula\"><w:name w:val=\"Celula\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:spacing w:before=\"20\" w:after=\"20\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:rPr><w:sz w:val=\"18\"/></w:rPr></w:style>\
<w:style w:type=\"table\" w:default=\"1\" w:styleId=\"TabelaNormal\"><w:name w:val=\"Normal Table\"/><w:uiPriority w:val=\"99\"/><w:semiHidden/><w:tblPr><w:tblInd w:w=\"0\" w:type=\"dxa\"/><w:tblCellMar><w:top w:w=\"0\" w:type=\"dxa\"/><w:left w:w=\"108\" w:type=\"dxa\"/><w:bottom w:w=\"0\" w:type=\"dxa\"/><w:right w:w=\"108\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr></w:style>\
<w:style w:type=\"table\" w:styleId=\"Tabela\"><w:name w:val=\"Table Grid\"/><w:basedOn w:val=\"TabelaNormal\"/><w:tblPr><w:tblBorders><w:top w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"A0A4A9\"/><w:left w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"A0A4A9\"/><w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"A0A4A9\"/><w:right w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"A0A4A9\"/><w:insideH w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"A0A4A9\"/><w:insideV w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"A0A4A9\"/></w:tblBorders></w:tblPr></w:style>\
</w:styles>",
        titulo("Title", "Title", 40, 0, 120, ""),
        titulo("Heading1", "heading 1", 30, 280, 100, "<w:outlineLvl w:val=\"0\"/>"),
        titulo("Heading2", "heading 2", 26, 240, 80, "<w:outlineLvl w:val=\"1\"/>"),
        titulo("Heading3", "heading 3", 23, 200, 60, "<w:outlineLvl w:val=\"2\"/>"),
        titulo("Heading4", "heading 4", 21, 160, 40, "<w:outlineLvl w:val=\"3\"/>"),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Lê o zip armazenado (confere CRC) e devolve (nome, dados).
    pub(crate) fn ler_zip(z: &[u8]) -> Vec<(String, Vec<u8>)> {
        let u16 = |o: usize| u16::from_le_bytes([z[o], z[o + 1]]) as usize;
        let u32 = |o: usize| u32::from_le_bytes([z[o], z[o + 1], z[o + 2], z[o + 3]]) as usize;
        let eocd = (0..=z.len() - 22).rev().find(|&i| z[i..i + 4] == [0x50, 0x4B, 5, 6]).expect("EOCD");
        let (n, mut c) = (u16(eocd + 10), u32(eocd + 16));
        let mut v = Vec::new();
        for _ in 0..n {
            assert_eq!(u32(c), 0x0201_4B50);
            let (crc, tam, nl, el, cl, lo) = (u32(c + 16), u32(c + 24), u16(c + 28), u16(c + 30), u16(c + 32), u32(c + 42));
            let nome = String::from_utf8(z[c + 46..c + 46 + nl].to_vec()).unwrap();
            assert_eq!(u32(lo), 0x0403_4B50);
            let ini = lo + 30 + u16(lo + 26) + u16(lo + 28);
            let dados = z[ini..ini + tam].to_vec();
            assert_eq!(crc32(&dados) as usize, crc, "CRC de {nome}");
            v.push((nome, dados));
            c += 46 + nl + el + cl;
        }
        v
    }

    /// Confere a ordem dos filhos de `w:pPr`, `w:rPr`, `w:tblPr`, `w:tcPr`,
    /// `w:sectPr` e `w:style` contra a sequência do esquema OOXML.
    pub(crate) fn conferir_ordem(xml: &str) {
        use quick_xml::events::Event;
        const ORDENS: &[(&str, &[&str])] = &[
            ("pPr", &["pStyle", "keepNext", "keepLines", "pageBreakBefore", "framePr", "widowControl", "numPr", "suppressLineNumbers", "pBdr", "shd", "tabs", "suppressAutoHyphens", "kinsoku", "wordWrap", "overflowPunct", "topLinePunct", "autoSpaceDE", "autoSpaceDN", "bidi", "adjustRightInd", "snapToGrid", "spacing", "ind", "contextualSpacing", "mirrorIndents", "suppressOverlap", "jc", "textDirection", "textAlignment", "textboxTightWrap", "outlineLvl", "divId", "cnfStyle", "rPr", "sectPr", "pPrChange"]),
            ("rPr", &["rStyle", "rFonts", "b", "bCs", "i", "iCs", "caps", "smallCaps", "strike", "dstrike", "outline", "shadow", "emboss", "imprint", "noProof", "snapToGrid", "vanish", "webHidden", "color", "spacing", "w", "kern", "position", "sz", "szCs", "highlight", "u", "effect", "bdr", "shd", "fitText", "vertAlign", "rtl", "cs", "em", "lang", "eastAsianLayout", "specVanish", "oMath"]),
            ("tblPr", &["tblStyle", "tblpPr", "tblOverlap", "bidiVisual", "tblStyleRowBandSize", "tblStyleColBandSize", "tblW", "jc", "tblCellSpacing", "tblInd", "tblBorders", "shd", "tblLayout", "tblCellMar", "tblLook", "tblCaption", "tblDescription"]),
            ("tcPr", &["cnfStyle", "tcW", "gridSpan", "hMerge", "vMerge", "tcBorders", "shd", "noWrap", "tcMar", "textDirection", "tcFitText", "vAlign", "hideMark"]),
            ("sectPr", &["headerReference", "footerReference", "footnotePr", "endnotePr", "type", "pgSz", "pgMar", "paperSrc", "pgBorders", "lnNumType", "pgNumType", "cols", "formProt", "vAlign", "noEndnote", "titlePg", "textDirection", "bidi", "rtlGutter", "docGrid", "printerSettings"]),
            ("style", &["name", "aliases", "basedOn", "next", "link", "autoRedefine", "hidden", "uiPriority", "semiHidden", "unhideWhenUsed", "qFormat", "locked", "personal", "personalCompose", "personalReply", "rsid", "pPr", "rPr", "tblPr", "trPr", "tcPr", "tblStylePr"]),
        ];
        let checar = |pai: &str, filhos: &[String]| {
            let Some((_, ordem)) = ORDENS.iter().find(|(n, _)| *n == pai) else { return };
            let pos: Vec<usize> = filhos.iter().map(|f| ordem.iter().position(|o| o == f).unwrap_or_else(|| panic!("{f} fora do esquema de {pai}"))).collect();
            assert!(pos.windows(2).all(|w| w[0] < w[1]), "ordem inválida em w:{pai}: {filhos:?}");
        };
        let nome = |e: &quick_xml::events::BytesStart| String::from_utf8(e.name().local_name().as_ref().to_vec()).unwrap();
        let mut r = quick_xml::Reader::from_str(xml);
        let mut pilha: Vec<(String, Vec<String>)> = Vec::new();
        loop {
            match r.read_event().unwrap() {
                Event::Start(e) => {
                    let n = nome(&e);
                    if let Some(p) = pilha.last_mut() {
                        p.1.push(n.clone());
                    }
                    pilha.push((n, Vec::new()));
                }
                Event::Empty(e) => {
                    if let Some(p) = pilha.last_mut() {
                        p.1.push(nome(&e));
                    }
                }
                Event::End(_) => {
                    let (n, filhos) = pilha.pop().unwrap();
                    checar(&n, &filhos);
                }
                Event::Eof => break,
                _ => {}
            }
        }
    }

    #[test]
    fn escape_xml_e_ordem_do_esquema() {
        assert_eq!(esc("a\u{1}b\u{FFFE}c\u{FFFF}d\t<\"&"), "abcd\t&lt;&quot;&amp;");
        let mut d = Doc::default();
        d.codigo("linha 1\nlinha 2");
        d.tabela(&[1, 1], true, &[vec!["a".into(), mono("b")], vec!["c".into(), "d".into()]]);
        assert!(d.corpo.contains("<w:pStyle w:val=\"Codigo\"/><w:keepNext/><w:keepLines/>"), "{}", d.corpo);
        conferir_ordem(&format!("<w:document xmlns:w=\"{W}\"><w:body>{}</w:body></w:document>", d.corpo));
        conferir_ordem(&estilos());
    }

    #[test]
    fn crc_conhecido() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn zip_ida_e_volta() {
        let z = zip(&[("a.txt", b"ola".to_vec()), ("d/b.xml", vec![])]);
        let v = ler_zip(&z);
        assert_eq!(v, vec![("a.txt".to_string(), b"ola".to_vec()), ("d/b.xml".to_string(), vec![])]);
    }
}
