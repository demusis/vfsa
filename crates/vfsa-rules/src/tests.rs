use crate::*;
use vfsa_core::{Diagnostic, Field, MediaFacts, Node, ParsedFile, Severity, Track, Value};

fn no(name: &str, offset: u64, fields: Vec<(&str, Value)>, children: Vec<Node>) -> Node {
    Node {
        id: 0,
        name: name.into(),
        path: String::new(),
        offset,
        size: 8,
        header_size: 8,
        fields: fields
            .into_iter()
            .enumerate()
            .map(|(i, (n, v))| Field { name: n.into(), value: v, offset: offset + 8 + i as u64 * 4, size: 4, note: None })
            .collect(),
        children,
    }
}

fn tkhd(off: u64, criada: u64) -> Node {
    no("trak", off, vec![], vec![no("tkhd", off + 8, vec![("creation_time", Value::UInt(criada))], vec![])])
}

fn arquivo() -> ParsedFile {
    let moov = no(
        "moov",
        100,
        vec![],
        vec![
            no("mvhd", 108, vec![("creation_time", Value::UInt(500)), ("timescale", Value::UInt(1000)), ("rate", Value::Float(1.0))], vec![]),
            tkhd(200, 500),
            tkhd(300, 777),
            no("udta", 400, vec![], vec![no("©swr", 408, vec![("value", Value::Text("Adobe Premiere".into()))], vec![])]),
        ],
    );
    let mut f = ParsedFile {
        format: "ISO-BMFF".into(),
        size: 1000,
        root: vec![no("ftyp", 0, vec![("major_brand", Value::Text("isom".into()))], vec![]), no("mdat", 20, vec![], vec![]), moov],
        diagnostics: vec![Diagnostic { severity: Severity::Error, code: "ISO-CAIXA-TRUNCADA".into(), message: "x".into(), offset: 20 }],
    };
    f.finalize();
    f
}

fn fatos() -> MediaFacts {
    MediaFacts {
        library_version: "teste".into(),
        tracks: vec![
            Track { kind: "General".into(), index: 1, fields: vec![("Format".into(), "MPEG-4".into())] },
            Track { kind: "Video".into(), index: 1, fields: vec![("Height".into(), "576".into()), ("FrameRate".into(), "25.000".into()), ("ScanType".into(), "Interlaced".into())] },
        ],
    }
}

/// Avalia uma única regra escrita em YAML e devolve (estado, detalhe, nº de evidências).
fn uma(regra: &str, com_fatos: bool) -> (Estado, String, usize) {
    let yaml = format!("nome: t\nregras:\n  - nome: r\n{}", regra.lines().map(|l| format!("    {l}\n")).collect::<String>());
    let p = Perfil::de_yaml(&yaml).unwrap_or_else(|e| panic!("{e}\n{yaml}"));
    let (a, f) = (arquivo(), fatos());
    let r = avaliar(&p, &Documento { arquivo: &a, fatos: com_fatos.then_some(&f) });
    let folha = &r.filhos[0];
    (folha.estado, folha.resultado.clone(), folha.evidencias.len())
}

fn estado(regra: &str) -> Estado {
    uma(regra, true).0
}

#[test]
fn padroes_de_caminho() {
    let casa = |p: &str, c: &str| Padrao::novo(p).unwrap().casa(c);
    assert!(casa("moov/trak/tkhd", "moov/trak[2]/tkhd"));
    assert!(casa("moov/trak/tkhd", "moov/trak/tkhd"));
    assert!(casa("moov/trak[*]/tkhd", "moov/trak[3]/tkhd"));
    assert!(casa("moov/trak[2]/tkhd", "moov/trak[2]/tkhd"));
    assert!(!casa("moov/trak[2]/tkhd", "moov/trak[1]/tkhd"));
    assert!(casa("moov/trak[1]/tkhd", "moov/trak/tkhd"));
    assert!(!casa("moov/trak", "moov/trak/tkhd"));
    assert!(casa("moov/*/tkhd", "moov/trak[1]/tkhd"));
    assert!(casa("**/hdlr", "moov/trak/mdia/hdlr"));
    assert!(casa("SOF*", "SOF2") && casa("APP1/IFD*", "APP1/IFD0") && !casa("SOF*", "SOS"));
    assert!(casa("**/hdlr", "hdlr"));
    assert!(casa("moov/udta/**", "moov/udta"));
    assert!(casa("moov/udta/**", "moov/udta/meta/ilst/©too/data"));
    assert!(!casa("moov/udta/**", "moov/trak"));
    for ruim in ["", "a//b", "a[0]", "a[x]", "a[1", "a]"] {
        assert!(Padrao::novo(ruim).is_err(), "{ruim}");
    }
}

#[test]
fn existencia() {
    assert_eq!(estado("no: moov/udta\noperador: existe"), Estado::Passa);
    assert_eq!(estado("no: moov/meta\noperador: existe"), Estado::Falha);
    assert_eq!(estado("no: moov/meta\noperador: nao_existe"), Estado::Passa);
    assert_eq!(estado("no: moov/udta\noperador: nao_existe\nnivel: aviso"), Estado::Aviso);
    assert_eq!(estado("campo: moov/mvhd@timescale\noperador: existe"), Estado::Passa);
    assert_eq!(estado("campo: moov/mvhd@nada\noperador: existe\nnivel: info"), Estado::Info);
}

#[test]
fn comparacoes_tipadas() {
    assert_eq!(estado("campo: moov/mvhd@timescale\noperador: igual\nvalor: 1000"), Estado::Passa);
    assert_eq!(estado("campo: moov/mvhd@timescale\noperador: igual\nvalor: \"1000\""), Estado::Passa);
    assert_eq!(estado("campo: moov/mvhd@timescale\noperador: maior\nvalor: 999"), Estado::Passa);
    assert_eq!(estado("campo: moov/mvhd@timescale\noperador: menor\nvalor: 999"), Estado::Falha);
    assert_eq!(estado("campo: moov/mvhd@rate\noperador: igual\nvalor: 1"), Estado::Passa);
    // inteiro contra decimal e texto numérico do MediaInfo
    assert_eq!(estado("mediainfo: Video[1].FrameRate\noperador: igual\nvalor: 25"), Estado::Passa);
    assert_eq!(estado("mediainfo: Video.Height\noperador: maior_igual\nvalor: 576"), Estado::Passa);
    // inteiros grandes não podem ser confundidos por arredondamento
    let (a, b) = (Dado::de_int(9_007_199_254_740_993), Dado::de_int(9_007_199_254_740_992));
    assert!(!a.igual(&b));
    assert_eq!(a.ordem(&b), Some(std::cmp::Ordering::Greater));
    assert_eq!(Dado::de_texto("inf").num, None);
    assert_eq!(Dado::de_texto("isom").num, None);
}

#[test]
fn nao_aplicavel_nunca_vira_passa_nem_falha() {
    // alvo ausente
    let (e, d, _) = uma("campo: moov/mvhd@nada\noperador: igual\nvalor: 1", true);
    assert_eq!(e, Estado::NaoAplicavel);
    assert!(d.contains("alvo ausente"), "{d}");
    assert_eq!(estado("campo: moov/mvhd@nada\noperador: nao_contem\nvalor: x"), Estado::NaoAplicavel);
    // ordenação de valor não numérico
    let (e, d, _) = uma("campo: ftyp@major_brand\noperador: maior\nvalor: 3", true);
    assert_eq!(e, Estado::NaoAplicavel);
    assert!(d.contains("não é numérico"), "{d}");
    // MediaInfo indisponível
    let (e, d, _) = uma("mediainfo: Video.Height\noperador: igual\nvalor: 576", false);
    assert_eq!(e, Estado::NaoAplicavel);
    assert!(d.contains("MediaInfo"), "{d}");
    assert_eq!(uma("mediainfo: Video.Height\noperador: existe", false).0, Estado::NaoAplicavel);
    // trilha inexistente
    assert_eq!(estado("mediainfo: Audio.Format\noperador: igual\nvalor: AAC"), Estado::NaoAplicavel);
    assert_eq!(estado("ordem: [mdat, nada]"), Estado::NaoAplicavel);
}

#[test]
fn texto_regex_e_listas() {
    assert_eq!(estado("campo: moov/udta/**@value\noperador: contem\nvalor: premiere"), Estado::Passa);
    assert_eq!(estado("campo: moov/udta/**@value\noperador: comeca_com\nvalor: ADOBE"), Estado::Passa);
    assert_eq!(estado("campo: moov/udta/**@value\noperador: nao_regex\nvalor: \"(?i)adobe|lavf\"\nnivel: aviso"), Estado::Aviso);
    assert_eq!(estado("campo: moov/udta/**@value\noperador: regex\nvalor: \"^adobe\""), Estado::Falha);
    assert_eq!(estado("campo: ftyp@major_brand\noperador: em\nvalor: [mp42, isom]"), Estado::Passa);
    assert_eq!(estado("campo: ftyp@major_brand\noperador: nao_em\nvalor: [mp42, isom]"), Estado::Falha);
    assert_eq!(estado("campo: moov/mvhd@timescale\noperador: em\nvalor: [600, 1000]"), Estado::Passa);
}

#[test]
fn quantificador_e_valor_de() {
    // duas trilhas: 500 (igual ao mvhd) e 777
    let (e, _, n) = uma("campo: moov/trak/tkhd@creation_time\noperador: igual\nvalor_de: moov/mvhd@creation_time", true);
    assert_eq!((e, n), (Estado::Falha, 1)); // a evidência é só a trilha divergente
    assert_eq!(estado("campo: moov/trak/tkhd@creation_time\noperador: igual\nvalor_de: moov/mvhd@creation_time\nquantificador: algum"), Estado::Passa);
    assert_eq!(estado("campo: moov/trak[1]/tkhd@creation_time\noperador: igual\nvalor_de: moov/mvhd@creation_time"), Estado::Passa);
    // referência ausente ou ambígua
    assert_eq!(estado("campo: moov/mvhd@timescale\noperador: igual\nvalor_de: moov/mvhd@nada"), Estado::NaoAplicavel);
    let (e, d, _) = uma("campo: moov/mvhd@timescale\noperador: igual\nvalor_de: moov/trak/tkhd@creation_time", true);
    assert_eq!(e, Estado::NaoAplicavel);
    assert!(d.contains("ambíguo"), "{d}");
}

#[test]
fn ordem_e_diagnosticos() {
    assert_eq!(estado("ordem: [mdat, moov]"), Estado::Passa);
    assert_eq!(estado("ordem: [moov, mdat]\nnivel: info"), Estado::Info);
    let (e, _, n) = uma("sem_diagnostico: [ISO-CAIXA-TRUNCADA]", true);
    assert_eq!((e, n), (Estado::Falha, 1));
    assert_eq!(estado("sem_diagnostico: ISO-OUTRO"), Estado::Passa);
}

#[test]
fn evidencias_trazem_offsets() {
    let p = Perfil::de_yaml("nome: t\nregras:\n  - nome: r\n    campo: moov/mvhd@timescale\n    operador: igual\n    valor: 1").unwrap();
    let a = arquivo();
    let r = avaliar(&p, &Documento { arquivo: &a, fatos: None });
    let ev = &r.filhos[0].evidencias[0];
    assert_eq!(ev.texto, "\"1000\" em moov/mvhd@timescale");
    assert_eq!(r.filhos[0].resultado, "O valor deve ser igual a 1");
    assert_eq!((ev.offset, ev.tamanho), (Some(120), Some(4)));
    assert_eq!(r.estado, Estado::Falha);
    assert_eq!(r.contar(Estado::Falha), 1);
}

#[test]
fn grupos() {
    let yaml = "
nome: t
regras:
  - nome: ou com um passando
    grupo: ou
    itens:
      - {nome: a, no: nada, operador: existe}
      - {nome: b, no: moov, operador: existe}
  - nome: ou sem nenhum passando
    grupo: ou
    itens:
      - {nome: a, no: nada, operador: existe, nivel: aviso}
      - {nome: b, no: nada2, operador: existe}
  - nome: e só com não aplicáveis
    grupo: e
    itens:
      - {nome: a, campo: moov/mvhd@nada, operador: igual, valor: 1}
  - nome: e com aviso e passa
    itens:
      - {nome: a, no: moov, operador: existe}
      - {nome: b, no: nada, operador: existe, nivel: aviso}
";
    let p = Perfil::de_yaml(yaml).unwrap();
    let a = arquivo();
    let r = avaliar(&p, &Documento { arquivo: &a, fatos: None });
    let estados: Vec<Estado> = r.filhos.iter().map(|f| f.estado).collect();
    assert_eq!(estados, [Estado::Passa, Estado::Aviso, Estado::NaoAplicavel, Estado::Aviso]);
    assert_eq!(r.estado, Estado::Aviso);
    // Um grupo "ou" conta como uma regra só: a alternativa que não passou
    // dentro de um grupo satisfeito não é contada como falha.
    assert_eq!(r.contar(Estado::Falha), 0);
    assert_eq!((r.contar(Estado::Passa), r.contar(Estado::Aviso), r.contar(Estado::NaoAplicavel)), (2, 2, 1));
}

#[test]
fn perfil_de_outro_formato_nao_se_aplica() {
    let p = Perfil::de_yaml("nome: t\naplica_a: [Matroska]\nregras:\n  - {nome: r, no: moov, operador: existe}").unwrap();
    let a = arquivo();
    let r = avaliar(&p, &Documento { arquivo: &a, fatos: None });
    assert_eq!(r.estado, Estado::NaoAplicavel);
    assert!(r.filhos.is_empty());
    assert!(r.resultado.contains("Matroska"));
}

#[test]
fn perfil_invalido_e_erro_explicito() {
    let erro = |regra: &str| {
        let yaml = format!("nome: t\nregras:\n  - nome: minha regra\n{}", regra.lines().map(|l| format!("    {l}\n")).collect::<String>());
        Perfil::de_yaml(&yaml).expect_err(regra).0
    };
    for (regra, trecho) in [
        ("campo: moov/mvhd@x\noperador: parecido\nvalor: 1", "operador 'parecido' desconhecido"),
        ("campo: moov/mvhd@x\noperador: igual", "exige 'valor'"),
        ("campo: moov/mvhd@x\noperador: igual\nvalor: 1\nvalor_de: a@b", "não os dois"),
        ("campo: moov/mvhd\noperador: existe", "caminho@campo"),
        ("campo: moov/mvhd@x\noperador: regex\nvalor: \"(\"", "expressão regular inválida"),
        ("campo: moov/mvhd@x\noperador: em\nvalor: 3", "lista"),
        ("campo: moov/mvhd@x\noperador: existe\nvalor: 3", "não usa 'valor'"),
        ("no: moov\noperador: igual\nvalor: 1", "só aceita"),
        ("no: moov\ncampo: a@b\noperador: existe", "apenas um"),
        ("ordem: [moov]", "exatamente dois"),
        ("ordem: [a, b]\noperador: existe", "só valem com"),
        ("descricao: nada", "falta o teste"),
        ("no: moov\noperador: existe\nnivel: grave", "nivel 'grave'"),
        ("mediainfo: Video\noperador: existe", "Trilha.Campo"),
        ("grupo: xor\nitens:\n  - {nome: a, no: m, operador: existe}", "grupo 'xor'"),
        ("grupo: e", "sem 'itens'"),
    ] {
        let e = erro(regra);
        assert!(e.contains("minha regra") && e.contains(trecho), "esperava '{trecho}' em: {e}");
    }
    // chave desconhecida e YAML malformado: erro com posição
    let e = Perfil::de_yaml("nome: t\nregras:\n  - nome: r\n    operadr: existe\n    no: moov").unwrap_err().0;
    assert!(e.contains("operadr") && e.contains("line"), "{e}");
    assert!(Perfil::de_yaml("nome: [").is_err());
    assert!(Perfil::de_yaml("nome: t\nregras: []").unwrap_err().0.contains("vazia"));
}

#[test]
fn perfis_embutidos_carregam_e_avaliam() {
    let perfis = embutidos();
    assert_eq!(perfis.len(), 21);
    // Perfis de outros formatos não se aplicam a um arquivo ISO-BMFF.
    for p in &perfis[2..] {
        let r = avaliar(p, &Documento { arquivo: &arquivo(), fatos: None });
        assert_eq!((r.estado, r.filhos.len()), (Estado::NaoAplicavel, 0), "{}", p.nome);
    }
    let (a, f) = (arquivo(), fatos());
    let r = avaliar(&perfis[0], &Documento { arquivo: &a, fatos: Some(&f) });
    assert_eq!(r.filhos.len(), 20);
    // "Adobe Premiere" em udta e a trilha com data divergente são apontados
    assert_eq!(r.filhos[0].estado, Estado::Aviso);
    assert!(r.filhos[0].evidencias[0].texto.contains("Adobe Premiere"));
    assert_eq!(r.filhos[1].estado, Estado::Info); // software declarado é sempre mostrado
    assert_eq!(r.filhos[8].estado, Estado::Info);
    // Nomes fora de qualquer lista também aparecem, pela regra de software declarado.
    let mut b = arquivo();
    b.root[2].children[3].children[0].fields[0].value = Value::Text("Programa Desconhecido 1.0".into());
    let r = avaliar(&perfis[0], &Documento { arquivo: &b, fatos: None });
    assert_eq!((r.filhos[0].estado, r.filhos[1].estado), (Estado::Passa, Estado::Info));
    assert!(r.filhos[1].evidencias[0].texto.contains("Programa Desconhecido"));
    // Nomes curtos da lista não casam no meio de outras palavras.
    b.root[2].children[3].children[0].fields[0].value = Value::Text("Gravado por David Xavier".into());
    assert_eq!(avaliar(&perfis[0], &Documento { arquivo: &b, fatos: None }).filhos[0].estado, Estado::Passa);
    b.root[2].children[3].children[0].fields[0].value = Value::Text("Bandicut 2024 v3.8.6.2447 / Cutter".into());
    assert_eq!(avaliar(&perfis[0], &Documento { arquivo: &b, fatos: None }).filhos[0].estado, Estado::Aviso);
    let integridade = avaliar(&perfis[1], &Documento { arquivo: &a, fatos: None });
    assert_eq!(integridade.filhos[0].estado, Estado::Falha); // diagnóstico de caixa truncada
    assert_eq!(integridade.estado, Estado::Falha);
}

#[test]
fn importa_politica_do_mediaconch() {
    // PolicySample1 do MediaConch (BSD-2-Clause, MediaArea.net).
    let xml = r#"<?xml version="1.0"?>
<policy type="and" name="Is this NTSC or PAL SD?">
  <description>A test to see if the files use NTSC or PAL frame rates and sizes and has interlacement.</description>
  <policy type="or" name="Is this NTSC SD or PAL SD?">
    <policy type="and" name="Is this PAL?">
      <rule name="PAL height" value="Height" tracktype="Video" occurrence="1" operator="=">576</rule>
      <rule name="PAL FrameRate" value="FrameRate" tracktype="Video" occurrence="1" operator="=">25.000</rule>
    </policy>
    <policy type="and" name="Is this NTSC?">
      <policy type="or" name="NTSC Height">
        <rule name="NTSC height" value="Height" tracktype="Video" occurrence="1" operator="=">486</rule>
        <rule name="NTSC-ish height" value="Height" tracktype="Video" occurrence="1" operator="=">480</rule>
      </policy>
      <rule name="NTSC FrameRate" value="FrameRate" tracktype="Video" occurrence="1" operator="=">29.970</rule>
    </policy>
  </policy>
  <rule name="Is Width at 720?" value="Width" tracktype="Video" occurrence="1" operator="=">720</rule>
  <rule name="Is Interlaced?" value="ScanType" tracktype="Video" occurrence="1" operator="=">Interlaced</rule>
  <rule name="Trace" scope="mmt" value="x" operator="exists"/>
</policy>"#;
    let p = mediaconch::importar(xml).unwrap();
    assert_eq!(p.nome, "Is this NTSC or PAL SD?");
    assert!(p.descricao.starts_with("A test"));
    let (a, f) = (arquivo(), fatos());
    let r = avaliar(&p, &Documento { arquivo: &a, fatos: Some(&f) });
    let estados: Vec<Estado> = r.filhos.iter().map(|f| f.estado).collect();
    // PAL passa pelo grupo "ou"; Width não existe nos fatos; ScanType passa; mmt não é avaliado.
    assert_eq!(estados, [Estado::Passa, Estado::NaoAplicavel, Estado::Passa, Estado::NaoAplicavel]);
    assert_eq!(r.estado, Estado::Passa);
    assert!(r.filhos[3].resultado.contains("MediaTrace"));

    assert!(mediaconch::importar("<outra/>").unwrap_err().0.contains("<policy>"));
    assert!(mediaconch::importar("<policy><rule name='r' tracktype='Video' value='X' operator='~'>1</rule></policy>").unwrap_err().0.contains("operador '~'"));
    assert!(mediaconch::importar("<policy").is_err());
}

fn perfil_embutido(nome: &str) -> Perfil {
    embutidos().into_iter().find(|p| p.nome == nome).unwrap_or_else(|| panic!("perfil '{nome}' não encontrado"))
}

fn estados(nome: &str, dados: &[u8]) -> Vec<Estado> {
    let arquivo = vfsa_core::parse(dados);
    avaliar(&perfil_embutido(nome), &Documento { arquivo: &arquivo, fatos: None }).filhos.iter().map(|f| f.estado).collect()
}

#[test]
fn perfis_de_png_flac_amr_e_adts() {
    // PNG com CRC zerado (inválido), texto Software de editor, tIME e dados após o IEND.
    let chunk = |t: &[u8; 4], d: &[u8]| [(d.len() as u32).to_be_bytes().to_vec(), t.to_vec(), d.to_vec(), vec![0; 4]].concat();
    let png = [
        vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10],
        chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0]),
        chunk(b"tEXt", b"Software\0Adobe Photoshop 25.0"),
        chunk(b"tIME", &[0x07, 0xE8, 1, 2, 3, 4, 5]),
        chunk(b"IDAT", &[1, 2, 3]),
        chunk(b"IEND", &[]),
        vec![9; 5],
    ]
    .concat();
    let e = estados("Integridade estrutural (PNG)", &png);
    assert_eq!(e[0], Estado::Falha); // CRC
    assert_eq!(e[4], Estado::Aviso); // dados após IEND
    assert_eq!(e[8], Estado::Passa); // há IDAT
    let e = estados("Indícios de edição ou reprocessamento (PNG)", &png);
    assert_eq!((e[0], e[2], e[4], e[5]), (Estado::Aviso, Estado::Info, Estado::Info, Estado::Aviso));
    assert_eq!(e[1], Estado::NaoAplicavel); // sem campo Comment
    let r = avaliar(&perfil_embutido("Indícios de edição ou reprocessamento (PNG)"), &Documento { arquivo: &vfsa_core::parse(&png), fatos: None });
    assert!(r.filhos[0].evidencias[0].texto.contains("Adobe Photoshop"));

    // FLAC mínimo: marca, STREAMINFO e bloco de comentários com fornecedor de editor conhecido.
    let corpo = |tipo: u8, ultimo: bool, c: &[u8]| [vec![tipo | if ultimo { 0x80 } else { 0 }, 0, 0, c.len() as u8], c.to_vec()].concat();
    let vendor = b"Lavf62.12.101";
    let comentarios = [(vendor.len() as u32).to_le_bytes().to_vec(), vendor.to_vec(), 0u32.to_le_bytes().to_vec()].concat();
    let flac = [b"fLaC".to_vec(), corpo(0, false, &[0; 34]), corpo(4, true, &comentarios)].concat();
    let e = estados("Integridade estrutural (FLAC)", &flac);
    assert_eq!((e[0], e[1]), (Estado::Passa, Estado::Passa));
    assert_eq!(e[6], Estado::Aviso); // nenhum quadro
    let e = estados("Indícios de edição ou reprocessamento (FLAC)", &flac);
    assert_eq!((e[0], e[2]), (Estado::Aviso, Estado::Info));

    // AMR e ADTS: perfis se aplicam e passam em arquivos íntegros.
    let mut amr = b"#!AMR\n".to_vec();
    for _ in 0..3 {
        amr.push(0x3C);
        amr.extend([0x20; 31]);
    }
    assert!(estados("Integridade estrutural (AMR)", &amr).iter().all(|s| *s == Estado::Passa));
    assert!(estados("Integridade estrutural (AMR)", &amr[..amr.len() - 3]).contains(&Estado::Falha));
    let quadro = || {
        let mut v = vec![0xFF, 0xF1, 0x50, 0x80, 0x19, 0x1F, 0xFC];
        v.resize(200, 0x21);
        v
    };
    let adts = [quadro(), quadro(), quadro()].concat();
    assert!(estados("Integridade e continuidade (AAC bruto, ADTS)", &adts).iter().all(|s| *s == Estado::Passa));
    // Perfil de outro formato não se aplica.
    assert!(estados("Integridade estrutural (PNG)", &adts).is_empty());
}
