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
