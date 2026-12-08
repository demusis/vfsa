use super::*;

/// Monta uma caixa: tamanho de 32 bits + tipo + conteúdo.
fn bx(typ: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut v = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
    v.extend_from_slice(typ);
    v.extend_from_slice(payload);
    v
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

const CREATED: u32 = 3_786_912_000; // 2024-01-01T00:00:00Z na época de 1904

fn mvhd() -> Vec<u8> {
    let mut p = vec![0u8; 100];
    p[4..8].copy_from_slice(&CREATED.to_be_bytes());
    p[8..12].copy_from_slice(&(CREATED + 60).to_be_bytes());
    p[12..16].copy_from_slice(&1000u32.to_be_bytes());
    p[16..20].copy_from_slice(&5000u32.to_be_bytes());
    p[20..24].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    p[96..100].copy_from_slice(&2u32.to_be_bytes());
    bx(b"mvhd", &p)
}

fn trak(id: u32) -> Vec<u8> {
    let mut tk = vec![0u8; 84];
    tk[12..16].copy_from_slice(&id.to_be_bytes());
    tk[76..80].copy_from_slice(&(1920u32 << 16).to_be_bytes());
    tk[80..84].copy_from_slice(&(1080u32 << 16).to_be_bytes());

    let mut md = vec![0u8; 24];
    md[12..16].copy_from_slice(&30_000u32.to_be_bytes());
    md[20..22].copy_from_slice(&0x55C4u16.to_be_bytes()); // "und"

    let hdlr = cat(&[&[0; 8], b"vide", &[0; 12], b"VideoHandler\0"]);

    let mut ve = vec![0u8; 78];
    ve[7] = 1; // data_reference_index
    ve[24..26].copy_from_slice(&1920u16.to_be_bytes());
    ve[26..28].copy_from_slice(&1080u16.to_be_bytes());
    ve[42] = 4;
    ve[43..47].copy_from_slice(b"Lavc");
    let avc1 = bx(b"avc1", &cat(&[&ve, &bx(b"avcC", &[1, 100, 0, 40, 0xFF])]));
    let stsd = bx(b"stsd", &cat(&[&[0, 0, 0, 0, 0, 0, 0, 1], &avc1]));

    let stbl = bx(b"stbl", &stsd);
    let minf = bx(b"minf", &stbl);
    let mdia = bx(b"mdia", &cat(&[&bx(b"mdhd", &md), &bx(b"hdlr", &hdlr), &minf]));
    bx(b"trak", &cat(&[&bx(b"tkhd", &tk), &mdia]))
}

fn sample(traks: u32) -> Vec<u8> {
    let ftyp = bx(b"ftyp", &cat(&[b"isom", &0x200u32.to_be_bytes(), b"isom", b"mp42"]));
    let mut moov = mvhd();
    for i in 1..=traks {
        moov.extend(trak(i));
    }
    cat(&[&ftyp, &bx(b"moov", &moov), &bx(b"mdat", &[0xAB; 32])])
}

fn text(n: &Node, name: &str) -> String {
    n.field(name).unwrap_or_else(|| panic!("campo {name} ausente em {}", n.path)).value.to_string()
}

#[test]
fn arvore_e_campos() {
    let data = sample(1);
    let f = parse(&data);
    assert_eq!(f.diagnostics, vec![]);
    let names: Vec<_> = f.root.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, ["ftyp", "moov", "mdat"]);

    let ftyp = f.find("ftyp").unwrap();
    assert_eq!((ftyp.offset, ftyp.size, ftyp.header_size), (0, 24, 8));
    assert_eq!(text(ftyp, "major_brand"), "isom");
    assert_eq!(text(ftyp, "compatible_brands"), "isom mp42");
    let brands = ftyp.field("compatible_brands").unwrap();
    assert_eq!((brands.offset, brands.size), (16, 8));

    let mvhd = f.find("moov/mvhd").unwrap();
    let ct = mvhd.field("creation_time").unwrap();
    assert_eq!(ct.note.as_deref(), Some("2024-01-01T00:00:00Z"));
    assert_eq!(ct.offset, mvhd.offset + 12);
    assert_eq!(mvhd.field("modification_time").unwrap().note.as_deref(), Some("2024-01-01T00:01:00Z"));
    assert_eq!(text(mvhd, "timescale"), "1000");
    assert_eq!(text(mvhd, "rate"), "1");
    assert_eq!(text(mvhd, "next_track_ID"), "2");

    let tkhd = f.find("moov/trak/tkhd").unwrap();
    assert_eq!(text(tkhd, "width"), "1920");
    assert_eq!(text(f.find("moov/trak/mdia/mdhd").unwrap(), "language"), "und");
    let hdlr = f.find("moov/trak/mdia/hdlr").unwrap();
    assert_eq!(text(hdlr, "handler_type"), "vide");
    assert_eq!(text(hdlr, "name"), "VideoHandler");

    let avc1 = f.find("moov/trak/mdia/minf/stbl/stsd/avc1").unwrap();
    assert_eq!(text(avc1, "width"), "1920");
    assert_eq!(text(avc1, "compressorname"), "Lavc");
    let avcc = f.find("moov/trak/mdia/minf/stbl/stsd/avc1/avcC").unwrap();
    assert_eq!(text(avcc, "AVCProfileIndication"), "100");
    assert_eq!(text(avcc, "AVCLevelIndication"), "40");

    let mdat = f.find("mdat").unwrap();
    assert_eq!(mdat.offset + mdat.size, data.len() as u64);
}

#[test]
fn irmaos_repetidos_recebem_indice() {
    let f = parse(&sample(2));
    assert_eq!(text(f.find("moov/trak[1]/tkhd").unwrap(), "track_ID"), "1");
    assert_eq!(text(f.find("moov/trak[2]/tkhd").unwrap(), "track_ID"), "2");
    assert!(f.find("moov/trak").is_none());
    // ids em ordem de arquivo, sem repetição
    let mut ids = Vec::new();
    for n in &f.root {
        n.walk(&mut |n, _| ids.push(n.id));
    }
    assert_eq!(ids, (0..ids.len() as u32).collect::<Vec<_>>());
}

#[test]
fn arquivo_truncado_gera_diagnostico() {
    let data = sample(1);
    let cut = &data[..data.len() - 20];
    let f = parse(cut);
    let d = f.diagnostics.iter().find(|d| d.code == "ISO-CAIXA-TRUNCADA").expect("diagnóstico");
    assert_eq!(d.severity, Severity::Error);
    let mdat = f.find("mdat").unwrap();
    assert_eq!(d.offset, mdat.offset);
    assert_eq!(mdat.size, 20); // tamanho efetivamente presente
}

#[test]
fn tamanho_menor_que_cabecalho() {
    let mut data = bx(b"ftyp", b"isom\0\0\0\0");
    data.extend_from_slice(&[0, 0, 0, 4, b'm', b'o', b'o', b'v']);
    let f = parse(&data);
    assert_eq!(f.root.len(), 1);
    assert_eq!(f.diagnostics[0].code, "ISO-TAMANHO-INVALIDO");
    assert_eq!(f.diagnostics[0].offset, 16);
}

#[test]
fn dados_apos_a_ultima_caixa() {
    let mut data = sample(1);
    let end = data.len() as u64;
    data.extend_from_slice(&[0xFF; 13]);
    let f = parse(&data);
    assert_eq!(f.root.len(), 3);
    let d = &f.diagnostics[0];
    assert_eq!((d.code.as_str(), d.severity, d.offset), ("ISO-DADOS-NAO-RECONHECIDOS", Severity::Error, end));

    let mut zeros = sample(1);
    zeros.extend_from_slice(&[0; 16]);
    let f = parse(&zeros);
    assert_eq!((f.diagnostics[0].code.as_str(), f.diagnostics[0].severity), ("ISO-PREENCHIMENTO-ZEROS", Severity::Info));
}

#[test]
fn tamanho_de_64_bits_e_tamanho_zero() {
    let mut data = bx(b"ftyp", b"isom\0\0\0\0");
    data.extend_from_slice(&[0, 0, 0, 1]);
    data.extend_from_slice(b"free");
    data.extend_from_slice(&20u64.to_be_bytes());
    data.extend_from_slice(b"abcd");
    data.extend_from_slice(&[0, 0, 0, 0]);
    data.extend_from_slice(b"mdat");
    data.extend_from_slice(&[1, 2, 3]);
    let f = parse(&data);
    assert_eq!(f.diagnostics, vec![]);
    let free = f.find("free").unwrap();
    assert_eq!((free.size, free.header_size), (20, 16));
    assert_eq!(text(free, "content"), "abcd");
    assert_eq!(f.find("mdat").unwrap().size, 11);
}

#[test]
fn metadados_itunes_e_texto_quicktime() {
    let data_box = bx(b"data", &cat(&[&[0, 0, 0, 1, 0, 0, 0, 0], b"Lavf60.16.100"]));
    let ilst = bx(b"ilst", &bx(&[0xA9, b't', b'o', b'o'], &data_box));
    let hdlr = bx(b"hdlr", &cat(&[&[0; 8], b"mdir", b"appl", &[0; 9]]));
    let meta = bx(b"meta", &cat(&[&[0; 4], &hdlr, &ilst]));
    let qt = bx(&[0xA9, b's', b'w', b'r'], &cat(&[&[0, 5, 0x55, 0xC4], b"Adobe"]));
    let udta = bx(b"udta", &cat(&[&meta, &qt]));
    let file = cat(&[&bx(b"ftyp", b"qt  \0\0\0\0"), &bx(b"moov", &udta)]);
    let f = parse(&file);
    assert_eq!(f.diagnostics, vec![]);
    assert_eq!(text(f.find("moov/udta/meta/ilst/©too/data").unwrap(), "value"), "Lavf60.16.100");
    assert_eq!(text(f.find("moov/udta/©swr").unwrap(), "value"), "Adobe");
}

#[test]
fn nenhum_prefixo_causa_panico() {
    let data = sample(2);
    for n in 0..=data.len() {
        let _ = crate::parse(&data[..n]);
    }
    // Bytes corrompidos em cada posição também não podem derrubar o parser.
    for i in 0..data.len() {
        let mut d = data.clone();
        d[i] ^= 0xFF;
        let _ = crate::parse(&d);
    }
}

#[test]
fn datas() {
    assert_eq!(mac_time(2_082_844_800), "1970-01-01T00:00:00Z");
    assert_eq!(mac_time(3_786_912_000 + 59 * 86_400 + 3661), "2024-02-29T01:01:01Z");
    assert_eq!(mac_time(0), "não definido (0)");
}

/// MP4 com índice completo: duas amostras de vídeo H.264 e, depois delas,
/// `sobra` bytes no mdat que o índice não referencia.
fn com_amostras(sobra: usize) -> Vec<u8> {
    let u = |v: u32| v.to_be_bytes().to_vec();
    let ftyp = bx(b"ftyp", &cat(&[b"isom", &0x200u32.to_be_bytes(), b"isom", b"mp42"]));
    let a1 = cat(&[&u(5), &[0x67, 100, 0, 40, 0xAC], &u(2), &[0x65, 0x88]]);
    let a2 = cat(&[&u(2), &[0x41, 0x98]]);
    let mdat = bx(b"mdat", &cat(&[&a1, &a2, &vec![0xEE; sobra]]));
    let base = (ftyp.len() + 8) as u32;

    let mut tk = vec![0u8; 84];
    tk[12..16].copy_from_slice(&u(1));
    let mut md = vec![0u8; 24];
    md[12..16].copy_from_slice(&u(1000));
    let hdlr = cat(&[&[0; 8], b"vide", &[0; 12], b"V "]);
    let mut ve = vec![0u8; 78];
    ve[7] = 1;
    let avc1 = bx(b"avc1", &cat(&[&ve, &bx(b"avcC", &[1, 100, 0, 40, 0xFF])]));
    let stbl = bx(
        b"stbl",
        &cat(&[
            &bx(b"stsd", &cat(&[&[0, 0, 0, 0, 0, 0, 0, 1], &avc1])),
            &bx(b"stts", &cat(&[&u(0), &u(1), &u(2), &u(40)])),
            &bx(b"stsc", &cat(&[&u(0), &u(1), &u(1), &u(2), &u(1)])),
            &bx(b"stsz", &cat(&[&u(0), &u(0), &u(2), &u(a1.len() as u32), &u(a2.len() as u32)])),
            &bx(b"stco", &cat(&[&u(0), &u(1), &u(base)])),
            &bx(b"stss", &cat(&[&u(0), &u(1), &u(1)])),
        ]),
    );
    let mdia = bx(b"mdia", &cat(&[&bx(b"mdhd", &md), &bx(b"hdlr", &hdlr), &bx(b"minf", &stbl)]));
    let moov = bx(b"moov", &cat(&[&mvhd(), &bx(b"trak", &cat(&[&bx(b"tkhd", &tk), &mdia]))]));
    cat(&[&ftyp, &mdat, &moov])
}

#[test]
fn amostras_e_unidades_nal() {
    let data = com_amostras(0);
    let f = parse(&data);
    assert_eq!(f.diagnostics, vec![]);
    let mdat = f.find("mdat").unwrap();
    assert_eq!(mdat.children.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["quadro", "quadro"]);
    let q1 = f.find("mdat/quadro[1]").unwrap();
    assert_eq!((q1.offset, q1.size), (32, 15));
    assert_eq!(q1.children.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["SPS", "IDR"]);
    assert_eq!(text(q1, "track"), "1");
    assert!(q1.field("sync").is_some());
    assert_eq!(text(f.find("mdat/quadro[1]/SPS").unwrap(), "profile_idc"), "100");
    let q2 = f.find("mdat/quadro[2]").unwrap();
    assert_eq!(q2.children[0].name, "slice_P");
    assert_eq!(q2.field("dts").unwrap().note.as_deref(), Some("0.040 s"));
    assert!(q2.field("sync").is_none());
    assert_eq!(q2.offset + q2.size, mdat.offset + mdat.size);
}

#[test]
fn dados_do_mdat_sem_referencia_no_indice() {
    let f = parse(&com_amostras(40));
    let codigos: Vec<_> = f.diagnostics.iter().map(|d| (d.code.as_str(), d.severity, d.offset)).collect();
    assert_eq!(codigos, [("ISO-MDAT-NAO-REFERENCIADO", Severity::Warning, 53), ("ISO-MDAT-LACUNA", Severity::Info, 53)]);
    assert!(f.diagnostics[0].message.starts_with("40 bytes do mdat"));
    // Poucos bytes de alinhamento não são achado.
    assert_eq!(parse(&com_amostras(8)).diagnostics, vec![]);
}

#[test]
fn indice_que_nao_corresponde_aos_dados() {
    // O stco aponta para depois do fim do mdat: nenhuma amostra cabe.
    let mut data = com_amostras(0);
    let i = data.windows(4).position(|w| w == b"stco").unwrap() + 12;
    data[i..i + 4].copy_from_slice(&50u32.to_be_bytes());
    let f = parse(&data);
    let codigos: Vec<_> = f.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(codigos.contains(&"ISO-AMOSTRA-FORA-DO-MDAT"), "{codigos:?}");
    // O stsz promete mais amostras do que traz.
    let mut data = com_amostras(0);
    let i = data.windows(4).position(|w| w == b"stsz").unwrap() + 12;
    data[i..i + 4].copy_from_slice(&9u32.to_be_bytes());
    assert_eq!(parse(&data).diagnostics[0].code, "ISO-TABELAS-INCOERENTES");
    // Corrupção de qualquer byte não derruba o parser.
    let data = com_amostras(40);
    for i in 0..data.len() {
        let mut d = data.clone();
        d[i] ^= 0xFF;
        let _ = parse(&d);
    }
    for n in 0..=data.len() {
        let _ = parse(&data[..n]);
    }
}

#[test]
fn metadados_quicktime_por_chave() {
    // Como nos arquivos do iPhone: meta sem versão, keys e ilst com itens numerados.
    let chave = |k: &[u8]| cat(&[&((k.len() + 8) as u32).to_be_bytes(), b"mdta", k]);
    let keys = bx(b"keys", &cat(&[&[0; 4], &2u32.to_be_bytes(), &chave(b"com.apple.quicktime.make"), &chave(b"com.apple.quicktime.model")]));
    let item = |i: u32, v: &[u8]| bx(&i.to_be_bytes(), &bx(b"data", &cat(&[&[0, 0, 0, 1, 0, 0, 0, 0], v])));
    let ilst = bx(b"ilst", &cat(&[&item(1, b"Apple"), &item(2, b"iPhone 6")]));
    let hdlr = bx(b"hdlr", &cat(&[&[0; 8], b"mdta", &[0; 13]]));
    let file = cat(&[&bx(b"ftyp", b"qt  \0\0\0\0"), &bx(b"moov", &bx(b"meta", &cat(&[&hdlr, &keys, &ilst])))]);
    let f = parse(&file);
    assert_eq!(f.diagnostics, vec![]);
    assert_eq!(text(f.find("moov/meta/keys").unwrap(), "key[2]"), "com.apple.quicktime.model");
    assert_eq!(text(f.find("moov/meta/ilst/com.apple.quicktime.make/data").unwrap(), "value"), "Apple");
    assert_eq!(text(f.find("moov/meta/ilst/com.apple.quicktime.model/data").unwrap(), "value"), "iPhone 6");
}

#[test]
fn audio_pcm_vira_um_no_por_bloco() {
    // Como nos .MOV de câmeras: stsz com tamanho 1 por amostra; o tamanho real
    // (2 canais x 16 bits = 4 bytes) vem da descrição da amostra.
    let u = |v: u32| v.to_be_bytes().to_vec();
    let ftyp = bx(b"ftyp", b"qt  \0\0\0\0");
    let mdat = bx(b"mdat", &vec![7u8; 4000]);
    let base = (ftyp.len() + 8) as u32;
    let mut md = vec![0u8; 24];
    md[12..16].copy_from_slice(&u(48000));
    let hdlr = cat(&[&[0; 8], b"soun", &[0; 12], b"S\0"]);
    let mut ae = vec![0u8; 28];
    ae[7] = 1;
    ae[17] = 2; // channelcount
    ae[19] = 16; // samplesize
    let stbl = bx(
        b"stbl",
        &cat(&[
            &bx(b"stsd", &cat(&[&[0, 0, 0, 0, 0, 0, 0, 1], &bx(b"sowt", &ae)])),
            &bx(b"stts", &cat(&[&u(0), &u(1), &u(1000), &u(1)])),
            &bx(b"stsc", &cat(&[&u(0), &u(1), &u(1), &u(500), &u(1)])),
            &bx(b"stsz", &cat(&[&u(0), &u(1), &u(1000)])),
            &bx(b"stco", &cat(&[&u(0), &u(2), &u(base), &u(base + 2000)])),
        ]),
    );
    let mdia = bx(b"mdia", &cat(&[&bx(b"mdhd", &md), &bx(b"hdlr", &hdlr), &bx(b"minf", &stbl)]));
    let moov = bx(b"moov", &cat(&[&mvhd(), &bx(b"trak", &cat(&[&bx(b"tkhd", &[0; 84]), &mdia]))]));
    let f = parse(&cat(&[&ftyp, &mdat, &moov]));
    assert_eq!(f.diagnostics, vec![]);
    let blocos = &f.find("mdat").unwrap().children;
    assert_eq!(blocos.iter().map(|n| (n.name.as_str(), n.offset, n.size)).collect::<Vec<_>>(), [("audio", base as u64, 2000), ("audio", base as u64 + 2000, 2000)]);
    assert_eq!(text(&blocos[1], "dts"), "500");
}

/// Arquivo com uma trilha só: `entrada` é a caixa da descrição da amostra,
/// `stsz` o corpo da tabela de tamanhos, e cada chunk começa no deslocamento
/// dado, relativo ao início dos dados do mdat. Devolve o arquivo e esse início.
fn uma_trilha(handler: &[u8; 4], entrada: &[u8], stsz: &[u8], por_chunk: u32, chunks: &[u32], mdat_len: usize, extra: &[u8]) -> (Vec<u8>, u64) {
    let u = |v: u32| v.to_be_bytes().to_vec();
    let ftyp = bx(b"ftyp", b"qt  \0\0\0\0");
    let mdat = bx(b"mdat", &vec![7u8; mdat_len]);
    let base = (ftyp.len() + 8) as u32;
    let mut md = vec![0u8; 24];
    md[12..16].copy_from_slice(&u(48000));
    let hdlr = cat(&[&[0; 8], handler, &[0; 12], b"S\0"]);
    let stco = cat(&[&u(0), &u(chunks.len() as u32), &chunks.iter().flat_map(|c| u(base + c)).collect::<Vec<u8>>()]);
    let stbl = bx(
        b"stbl",
        &cat(&[
            &bx(b"stsd", &cat(&[&[0, 0, 0, 0, 0, 0, 0, 1], entrada])),
            &bx(b"stts", &cat(&[&u(0), &u(1), &u(1_000_000), &u(1)])),
            &bx(b"stsc", &cat(&[&u(0), &u(1), &u(1), &u(por_chunk), &u(1)])),
            &bx(b"stsz", stsz),
            &bx(b"stco", &stco),
            extra,
        ]),
    );
    let mdia = bx(b"mdia", &cat(&[&bx(b"mdhd", &md), &bx(b"hdlr", &hdlr), &bx(b"minf", &stbl)]));
    let moov = bx(b"moov", &cat(&[&mvhd(), &bx(b"trak", &cat(&[&bx(b"tkhd", &[0; 84]), &mdia]))]));
    (cat(&[&ftyp, &mdat, &moov]), base as u64)
}

/// Descrição de som: os 28 bytes comuns e a extensão da versão 1 ou 2.
fn som(tipo: &[u8; 4], versao: u8, canais: u8, bits: u8, extensao: &[u8]) -> Vec<u8> {
    let mut ae = vec![0u8; 28];
    ae[7] = 1;
    ae[9] = versao;
    ae[17] = canais;
    ae[19] = bits;
    bx(tipo, &cat(&[&ae, extensao]))
}

fn blocos(f: &ParsedFile) -> Vec<(String, u64, u64)> {
    f.find("mdat").unwrap().children.iter().map(|n| (n.name.clone(), n.offset, n.size)).collect()
}

#[test]
fn audio_comprimido_de_taxa_fixa_usa_a_razao_da_descricao() {
    let u = |v: u32| v.to_be_bytes().to_vec();
    let stsz = cat(&[&u(0), &u(1), &u(1280)]);
    // ima4, versão 1: 64 amostras por pacote, 68 bytes por quadro (2 canais x 34).
    let v1 = cat(&[&u(64), &u(34), &u(68), &u(2)]);
    let (file, base) = uma_trilha(b"soun", &som(b"ima4", 1, 2, 16, &v1), &stsz, 640, &[0, 680], 1360, &[]);
    let f = parse(&file);
    assert_eq!(f.diagnostics, vec![]);
    assert_eq!(blocos(&f), [("audio".to_string(), base, 680), ("audio".to_string(), base + 680, 680)]);
    // ulaw, versão 0: 1 byte por amostra e por canal, embora samplesize diga 16.
    let (file, base) = uma_trilha(b"soun", &som(b"ulaw", 0, 1, 16, &[]), &stsz, 640, &[0, 640], 1280, &[]);
    let f = parse(&file);
    assert_eq!(f.diagnostics, vec![]);
    assert_eq!(blocos(&f), [("audio".to_string(), base, 640), ("audio".to_string(), base + 640, 640)]);
}

#[test]
fn audio_lpcm_versao_2_usa_os_bytes_por_pacote() {
    let u = |v: u32| v.to_be_bytes().to_vec();
    // Versão 2: 8 canais x 24 bits = 24 bytes por quadro; os campos comuns valem 3 e 16.
    let v2 = cat(&[&u(72), &48000f64.to_be_bytes(), &u(8), &u(0x7F00_0000), &u(24), &u(0), &u(24), &u(1)]);
    let stsz = cat(&[&u(0), &u(1), &u(100)]);
    let (file, base) = uma_trilha(b"soun", &som(b"lpcm", 2, 3, 16, &v2), &stsz, 50, &[0, 1200], 2400, &[]);
    let f = parse(&file);
    assert_eq!(f.diagnostics, vec![]);
    assert_eq!(blocos(&f), [("audio".to_string(), base, 1200), ("audio".to_string(), base + 1200, 1200)]);
}

#[test]
fn video_de_tamanho_fixo_mantem_um_quadro_por_amostra() {
    let u = |v: u32| v.to_be_bytes().to_vec();
    let stsz = cat(&[&u(0), &u(100), &u(4)]);
    let stss = bx(b"stss", &cat(&[&u(0), &u(1), &u(3)]));
    let mut ve = vec![0u8; 78];
    ve[7] = 1;
    let (file, base) = uma_trilha(b"vide", &bx(b"dvc ", &ve), &stsz, 2, &[0, 200], 400, &stss);
    let f = parse(&file);
    assert_eq!(f.diagnostics, vec![]);
    assert_eq!(blocos(&f), (0..4).map(|k| ("quadro".to_string(), base + k * 100, 100)).collect::<Vec<_>>());
    let chave: Vec<bool> = f.find("mdat").unwrap().children.iter().map(|n| n.field("sync").is_some()).collect();
    assert_eq!(chave, [false, false, true, false]);
}

#[test]
fn tabelas_vazias_ou_enormes_nao_derrubam_o_leitor() {
    let u = |v: u32| v.to_be_bytes().to_vec();
    // stsz sem amostras, stsc sem entradas e stco com uma entrada.
    let (mut file, _) = uma_trilha(b"soun", &som(b"sowt", 0, 2, 16, &[]), &cat(&[&u(0), &u(1), &u(0)]), 1, &[0], 64, &[]);
    let i = file.windows(4).position(|w| w == b"stsc").unwrap() + 8;
    file[i..i + 4].copy_from_slice(&u(0));
    let _ = parse(&file);
    // Razão e amostras por chunk no máximo: o tamanho do bloco satura sem estourar.
    let v1 = cat(&[&u(1), &u(1), &u(u32::MAX), &u(1)]);
    let (file, _) = uma_trilha(b"soun", &som(b"sowt", 1, 2, 16, &v1), &cat(&[&u(0), &u(1), &u(u32::MAX)]), u32::MAX, &[0], 64, &[]);
    let f = parse(&file);
    assert!(f.diagnostics.iter().any(|d| d.code == "ISO-AMOSTRA-FORA-DO-MDAT"), "{:?}", f.diagnostics);
    assert!(f.find("mdat").unwrap().children.is_empty());
}

#[test]
fn muitos_trechos_medios_sem_referencia_sao_achado() {
    let u = |v: u32| v.to_be_bytes().to_vec();
    // 20 amostras de 10 bytes a cada 6000: 19 lacunas de 5990 bytes, menos de 1% do mdat.
    let chunks: Vec<u32> = (0..20).map(|k| k * 6000).collect();
    let mut ve = vec![0u8; 78];
    ve[7] = 1;
    let (file, _) = uma_trilha(b"vide", &bx(b"dvc ", &ve), &cat(&[&u(0), &u(10), &u(20)]), 1, &chunks, 12_000_000, &[]);
    let f = parse(&file);
    assert!(f.diagnostics.iter().any(|d| d.code == "ISO-MDAT-NAO-REFERENCIADO"), "{:?}", f.diagnostics);
    // Folgas de 500 bytes entre amostras grandes (alinhamento) não são achado.
    let chunks: Vec<u32> = (0..20).map(|k| k * 100_500).collect();
    let (file, _) = uma_trilha(b"vide", &bx(b"dvc ", &ve), &cat(&[&u(0), &u(100_000), &u(20)]), 1, &chunks, 19 * 100_500 + 100_000, &[]);
    assert_eq!(parse(&file).diagnostics.iter().filter(|d| d.code == "ISO-MDAT-NAO-REFERENCIADO").count(), 0);
}

#[test]
fn chaves_valem_so_no_proprio_meta_e_residuo_nao_vira_item() {
    let chave = |k: &[u8]| cat(&[&((k.len() + 8) as u32).to_be_bytes(), b"mdta", k]);
    let keys = bx(b"keys", &cat(&[&[0; 4], &2u32.to_be_bytes(), &chave(b"com.android.model"), &chave(b"a/b[3]@c")]));
    let item = |i: u32, v: &[u8]| bx(&i.to_be_bytes(), &bx(b"data", &cat(&[&[0, 0, 0, 1, 0, 0, 0, 0], v])));
    let hdlr = bx(b"hdlr", &cat(&[&[0; 8], b"mdta", &[0; 13]]));
    // ilst com dois itens e o terminador QuickTime no fim.
    let ilst = bx(b"ilst", &cat(&[&item(1, b"Pixel"), &item(2, b"x"), &[0, 0, 0, 8, 0, 0, 0, 0]]));
    // Depois, um ilst no estilo iTunes com 16 bytes que não formam item.
    let lixo = [0, 0, 0, 16, 0, 0, 0, 1, 9, 9, 9, 9, 9, 9, 9, 9];
    let itunes = bx(b"meta", &cat(&[&[0; 4], &bx(b"hdlr", &cat(&[&[0; 8], b"mdir", &[0; 13]])), &bx(b"ilst", &lixo)]));
    let moov = bx(b"moov", &cat(&[&bx(b"meta", &cat(&[&hdlr, &keys, &ilst])), &bx(b"udta", &itunes)]));
    let f = parse(&cat(&[&bx(b"ftyp", b"qt  \0\0\0\0"), &moov]));
    assert_eq!(text(f.find("moov/meta/ilst/com.android.model/data").unwrap(), "value"), "Pixel");
    // O nome do nó não pode conter os separadores de caminho; a chave original fica em keys.
    assert_eq!(text(f.find("moov/meta/ilst/a_b_3__c/data").unwrap(), "value"), "x");
    assert_eq!(text(f.find("moov/meta/keys").unwrap(), "key[2]"), "a/b[3]@c");
    assert_eq!(f.find("moov/meta/ilst").unwrap().children.len(), 2);
    assert!(f.find("moov/udta/meta/ilst").unwrap().children.is_empty());
    let codigos: Vec<_> = f.diagnostics.iter().map(|d| (d.code.as_str(), d.severity)).collect();
    assert_eq!(codigos, [("ISO-DADOS-NAO-RECONHECIDOS", Severity::Warning)]);
}

/// HEIC mínimo: item 1 (hvc1, 10 bytes) e item 2 (Exif), ambos no mdat;
/// `extra` é somado ao offset do item Exif no iloc.
fn heic(extra: u32) -> Vec<u8> {
    let u16b = |v: u16| v.to_be_bytes().to_vec();
    let u = |v: u32| v.to_be_bytes().to_vec();
    let ftyp = bx(b"ftyp", &cat(&[b"heic", &u(0), b"mif1", b"heic"]));
    let hdlr = bx(b"hdlr", &cat(&[&[0; 8], b"pict", &[0; 13]]));
    let pitm = bx(b"pitm", &cat(&[&[0; 4], &u16b(1)]));
    let infe = |id: u16, t: &[u8; 4]| bx(b"infe", &cat(&[&[2, 0, 0, 0], &u16b(id), &u16b(0), t, b"\0"]));
    let iinf = bx(b"iinf", &cat(&[&[0; 4], &u16b(2), &infe(1, b"hvc1"), &infe(2, b"Exif")]));
    let iref = bx(b"iref", &cat(&[&[0; 4], &bx(b"cdsc", &cat(&[&u16b(2), &u16b(1), &u16b(1)]))]));
    let ispe = bx(b"ispe", &cat(&[&[0; 4], &u(4032), &u(3024)]));
    let hvcc = bx(b"hvcC", &cat(&[&[1, 1], &u(0x6000_0000), &[0x90, 0, 0, 0, 0, 0], &[90]]));
    let colr = bx(b"colr", &cat(&[b"nclx", &u16b(1), &u16b(13), &u16b(6), &[0x80]]));
    let ipco = bx(b"ipco", &cat(&[&hvcc, &ispe, &colr, &bx(b"irot", &[1]), &bx(b"pixi", &[0, 0, 0, 0, 3, 8, 8, 8])]));
    let ipma = bx(b"ipma", &cat(&[&[0; 4], &u(1), &u16b(1), &[3, 0x81, 0x02, 0x05]]));
    let iprp = bx(b"iprp", &cat(&[&ipco, &ipma]));
    // TIFF big-endian com IFD0 = { Make: "Apple" }.
    let tiff = cat(&[b"MM\0\x2A", &u(8), &u16b(1), &u16b(0x010F), &u16b(2), &u(6), &u(26), &u(0), b"Apple\0"]);
    let exif = cat(&[&u(6), b"Exif\0\0", &tiff]);
    let iloc = |base: u32| {
        let item = |id: u16, off: u32, len: usize| cat(&[&u16b(id), &u16b(0), &u16b(0), &u16b(1), &u(off), &u(len as u32)]);
        bx(b"iloc", &cat(&[&[1, 0, 0, 0, 0x44, 0x00], &u16b(2), &item(1, base, 10), &item(2, base + 10 + extra, exif.len())]))
    };
    let meta_len = 8 + 4 + hdlr.len() + pitm.len() + iinf.len() + iloc(0).len() + iref.len() + iprp.len();
    let base = (ftyp.len() + meta_len + 8) as u32;
    let meta = bx(b"meta", &cat(&[&[0; 4], &hdlr, &pitm, &iinf, &iloc(base), &iref, &iprp]));
    cat(&[&ftyp, &meta, &bx(b"mdat", &cat(&[&[0x26; 10], &exif]))])
}

#[test]
fn imagem_heic_com_itens() {
    let data = heic(0);
    let f = parse(&data);
    assert_eq!(f.diagnostics, vec![]);
    assert_eq!(f.find("ftyp").unwrap().field("major_brand").unwrap().note.as_deref(), Some("HEIF com HEVC (imagem HEIC)"));
    assert_eq!(text(f.find("meta/pitm").unwrap(), "item_ID"), "1");
    assert_eq!(text(f.find("meta/iinf/infe[2]").unwrap(), "item_type"), "Exif");
    assert_eq!(text(f.find("meta/iinf").unwrap(), "entry_count"), "2");
    let iloc = f.find("meta/iloc").unwrap();
    assert_eq!(text(iloc, "item[1].item_ID"), "2");
    assert_eq!(text(iloc, "item[0].construction_method"), "0");
    let off = iloc.field("item[0].extent[0].offset").unwrap();
    assert_eq!(off.size, 4);
    assert_eq!(&data[off.offset as usize..off.offset as usize + 4], &off.value.to_string().parse::<u32>().unwrap().to_be_bytes());
    let cdsc = f.find("meta/iref/cdsc").unwrap();
    assert_eq!((text(cdsc, "from_item_ID"), text(cdsc, "to_item_ID")), ("2".into(), "1".into()));
    assert_eq!(text(f.find("meta/iprp/ipco/ispe").unwrap(), "image_width"), "4032");
    assert_eq!(text(f.find("meta/iprp/ipco/hvcC").unwrap(), "general_level_idc"), "90");
    assert_eq!(text(f.find("meta/iprp/ipco/colr").unwrap(), "colour_type"), "nclx");
    assert_eq!(text(f.find("meta/iprp/ipco/irot").unwrap(), "angle"), "90");
    assert_eq!(text(f.find("meta/iprp/ipco/pixi").unwrap(), "bits_per_channel"), "8 8 8");
    assert_eq!(text(f.find("meta/iprp/ipma").unwrap(), "item[0]"), "item 1: 1* 2 5");
    // Itens viram nós dentro do mdat; o Exif é detalhado.
    let mdat = f.find("mdat").unwrap();
    assert_eq!(mdat.children.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["item", "Exif"]);
    assert_eq!(mdat.children[0].offset, mdat.offset + 8);
    let make = f.find("mdat/Exif/IFD0").unwrap().field("Make").unwrap();
    assert_eq!(make.value.to_string(), "Apple");
    assert_eq!(&data[make.offset as usize..make.offset as usize + 5], b"Apple");
}

#[test]
fn itens_heic_com_varios_trechos_e_tamanho_zero() {
    let u16b = |v: u16| v.to_be_bytes().to_vec();
    let u = |v: u32| v.to_be_bytes().to_vec();
    let ftyp = bx(b"ftyp", &cat(&[b"heic", &u(0), b"mif1", b"heic"]));
    let hdlr = bx(b"hdlr", &cat(&[&[0; 8], b"pict", &[0; 13]]));
    let infe = |id: u16| bx(b"infe", &cat(&[&[2, 0, 0, 0], &u16b(id), &u16b(0), b"hvc1", b"\0"]));
    let iinf = bx(b"iinf", &cat(&[&[0; 4], &u16b(3), &infe(1), &infe(2), &infe(3)]));
    // Item 1 em dois trechos, item 2 entre eles e item 3 com tamanho 0 (até o fim do mdat).
    let iloc = |b: u32| {
        let item = |id: u16, ext: &[(u32, u32)]| cat(&[&u16b(id), &u16b(0), &u16b(0), &u16b(ext.len() as u16), &ext.iter().flat_map(|(o, n)| cat(&[&u(b + o), &u(*n)])).collect::<Vec<_>>()]);
        bx(b"iloc", &cat(&[&[1, 0, 0, 0, 0x44, 0x00], &u16b(3), &item(1, &[(0, 20), (40, 20)]), &item(2, &[(20, 20)]), &item(3, &[(60, 0)])]))
    };
    let meta = |b: u32| bx(b"meta", &cat(&[&[0; 4], &hdlr, &iinf, &iloc(b)]));
    let base = (ftyp.len() + meta(0).len() + 8) as u64;
    let data = cat(&[&ftyp, &meta(base as u32), &bx(b"mdat", &[0x26; 80])]);
    let f = parse(&data);
    assert_eq!(f.diagnostics, vec![]);
    let mdat = f.find("mdat").unwrap();
    let trechos: Vec<_> = mdat.children.iter().map(|n| (n.offset - base, n.size, text(n, "item_ID"))).collect();
    assert_eq!(trechos, [(0, 20, "1".to_string()), (20, 20, "2".into()), (40, 20, "1".into()), (60, 20, "3".into())]);
    assert_eq!(mdat.children[2].field("extent").unwrap().note.as_deref(), Some("trecho 2 de 2"));
    // Nada do mdat fica como "não referenciado".
    assert_eq!(crate::extracao::intervalos_nao_referenciados(&f).unwrap(), vec![]);
}

#[test]
fn item_heic_fora_do_arquivo() {
    let f = parse(&heic(1000));
    let codigos: Vec<_> = f.diagnostics.iter().map(|d| (d.code.as_str(), d.severity)).collect();
    assert_eq!(codigos, [("ISO-ITEM-FORA-DO-ARQUIVO", Severity::Error)]);
    assert_eq!(f.find("mdat").unwrap().children.len(), 1);
    let data = heic(0);
    for n in 0..=data.len() {
        let _ = parse(&data[..n]);
    }
    for i in 0..data.len() {
        for x in [0xFF, 0x80, 0x01] {
            let mut d = data.clone();
            d[i] ^= x;
            let _ = parse(&d);
        }
    }
}

#[test]
fn credenciais_c2pa_em_mp4() {
    let armazem = crate::c2pa::tests::armazem();
    let uuid = bx(b"uuid", &cat(&[&crate::c2pa::UUID_ISOBMFF, &[0; 4], b"manifest\0", &[0; 8], &armazem]));
    let data = cat(&[&sample(1), &uuid]);
    let f = parse(&data);
    assert_eq!(f.diagnostics, vec![]);
    let u = f.find("uuid").unwrap();
    assert_eq!(text(u, "purpose"), "manifest");
    let c = f.find("uuid/C2PA").unwrap();
    assert_eq!(c.offset, u.offset + 8 + 16 + 4 + 9 + 8);
    assert_eq!(text(c, "claim_generator"), "Adobe Photoshop 26.0");
    assert!(text(c, "credenciais").contains("c2pa.edited"));
}

/// Como `com_amostras`, com SPS e PPS no avcC e `orfao` no fim do mdat, fora do índice.
fn com_trecho_orfao(orfao: &[u8]) -> Vec<u8> {
    let mut data = com_amostras(orfao.len());
    let i = data.windows(4).position(|w| w == [0xEE; 4]).unwrap();
    data[i..i + orfao.len()].copy_from_slice(orfao);
    // avcC completo no lugar do de 5 bytes: as caixas que o contêm crescem 13 bytes.
    let avcc = bx(b"avcC", &[1, 100, 0, 40, 0xFF, 0xE1, 0, 5, 0x67, 100, 0, 40, 0xAC, 1, 0, 2, 0x68, 0xEE]);
    let p = data.windows(4).position(|w| w == b"avcC").unwrap() - 4;
    data.splice(p..p + 13, avcc);
    for caixa in [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd", b"avc1"] {
        let k = data.windows(4).rposition(|w| w == caixa).unwrap() - 4;
        let n = u32::from_be_bytes(data[k..k + 4].try_into().unwrap()) + 13;
        data[k..k + 4].copy_from_slice(&n.to_be_bytes());
    }
    data
}

#[test]
fn recuperacao_de_trecho_nao_referenciado() {
    use crate::extracao::*;
    let u = |v: u32| v.to_be_bytes().to_vec();
    let nals = cat(&[&u(3), &[0x65, 0x88, 0x84], &u(2), &[0x41, 0x9A], &u(2), &[0x41, 0x9A]]);
    let sps_pps = [0, 0, 0, 1, 0x67, 100, 0, 40, 0xAC, 0, 0, 0, 1, 0x68, 0xEE];
    let esperado = cat(&[&sps_pps, &[0, 0, 0, 1, 0x65, 0x88, 0x84], &[0, 0, 0, 1, 0x41, 0x9A], &[0, 0, 0, 1, 0x41, 0x9A]]);
    // Trecho alinhado com o início de uma unidade e trecho que começa no meio de uma.
    for (lixo, orfao) in [(0u64, nals.clone()), (3, cat(&[&[0x12, 0x34, 0x56], &nals]))] {
        let data = com_trecho_orfao(&orfao);
        let f = parse(&data);
        assert!(f.find("moov/trak/mdia/minf/stbl/stsd/avc1/avcC").is_some());
        let iv = intervalos_nao_referenciados(&f).unwrap();
        assert_eq!(iv, [Intervalo { offset: 53, tamanho: orfao.len() as u64 }]);
        let mut saida = Vec::new();
        let r = recuperar_nao_referenciados(&data, &f, &mut saida).unwrap();
        assert_eq!(saida, esperado);
        assert_eq!((r.trilha, r.codec, r.conjuntos_de_parametros), (1, "H.264", 2));
        let i = &r.intervalos[0];
        assert_eq!((i.unidades, i.aproveitados, i.descartados, i.quadro_chave), (3, nals.len() as u64, lixo, true));
        assert_eq!(i.tipos, [("IDR".to_string(), 1), ("slice_P".to_string(), 2)]);
        // Cópia crua do trecho.
        let mut crua = Vec::new();
        extrair_intervalo(&data, iv[0].offset, iv[0].tamanho, &mut crua).unwrap();
        assert_eq!(crua, orfao);
    }
    let data = com_trecho_orfao(&nals);
    let f = parse(&data);
    assert!(matches!(extrair_intervalo(&data, data.len() as u64 - 2, 3, &mut Vec::new()), Err(ErroExtracao::ForaDoArquivo { .. })));
    assert!(matches!(extrair_intervalo(&data, u64::MAX, 2, &mut Vec::new()), Err(ErroExtracao::ForaDoArquivo { .. })));
    // Trilha inteira e faixa de amostras: SPS/PPS do avcC e as unidades de cada amostra.
    let mut saida = Vec::new();
    let r = exportar_trilha(&data, &f, None, None, &mut saida).unwrap();
    assert_eq!((r.amostras, r.unidades, r.amostras_incoerentes, r.limitado), (2, 3, 0, false));
    assert_eq!(saida, cat(&[&sps_pps, &[0, 0, 0, 1, 0x67, 100, 0, 40, 0xAC, 0, 0, 0, 1, 0x65, 0x88, 0, 0, 0, 1, 0x41, 0x98]]));
    let mut saida = Vec::new();
    let r = exportar_trilha(&data, &f, Some(1), Some(1..2), &mut saida).unwrap();
    assert_eq!((r.amostras, saida.len()), (1, sps_pps.len() + 6));
    assert!(matches!(exportar_trilha(&data, &f, Some(9), None, &mut Vec::new()), Err(ErroExtracao::SemVideo(_))));
    // Sem trilha de vídeo H.264/H.265: erro explicativo.
    let heif = heic(0);
    assert!(matches!(recuperar_nao_referenciados(&heif, &parse(&heif), &mut Vec::new()), Err(ErroExtracao::SemVideo(_))));
    // avcC e dados corrompidos não derrubam.
    for i in 0..data.len() {
        let mut d = data.clone();
        d[i] ^= 0xFF;
        let f = parse(&d);
        let _ = recuperar_nao_referenciados(&d, &f, &mut Vec::new());
        let _ = exportar_trilha(&d, &f, None, Some(0..1), &mut Vec::new());
    }
}
