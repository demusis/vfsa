use crate::assinatura::{extrair, mais_proximas};
use crate::*;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

fn bx(typ: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut v = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
    v.extend_from_slice(typ);
    v.extend_from_slice(payload);
    v
}

fn hdlr(tipo: &[u8; 4], nome: &str) -> Vec<u8> {
    bx(b"hdlr", &[&[0u8; 8][..], tipo, &[0; 12], nome.as_bytes(), &[0]].concat())
}

/// MP4 mínimo. `moov_primeiro` e `nome` permitem variar ordem e campos.
fn mp4(marca: &[u8; 4], nome: &str, moov_primeiro: bool, dados: u8) -> Vec<u8> {
    let ftyp = bx(b"ftyp", &[&marca[..], &[0, 0, 2, 0], b"isom"].concat());
    let trak = bx(b"trak", &bx(b"mdia", &hdlr(b"vide", nome)));
    let moov = bx(b"moov", &[bx(b"mvhd", &[0; 100]), trak].concat());
    let mdat = bx(b"mdat", &[dados; 40]);
    if moov_primeiro {
        [ftyp, moov, mdat].concat()
    } else {
        [ftyp, mdat, moov].concat()
    }
}

/// Pasta temporária própria do teste, removida ao sair de escopo.
struct Tmp(PathBuf);

impl Tmp {
    fn nova(nome: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("vfsa-teste-{nome}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }

    fn arquivo(&self, nome: &str, conteudo: &[u8]) -> PathBuf {
        let p = self.0.join(nome);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, conteudo).unwrap();
        p
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn motor(referencias: Vec<Referencia>) -> Motor {
    Motor { perfis: vfsa_rules::embutidos(), mediainfo: None, referencias }
}

#[test]
fn assinatura_e_similaridade() {
    let a = extrair(&vfsa_core::parse(&mp4(b"mp42", "Core Media Video", false, 1)));
    assert_eq!(a.formato, "ISO-BMFF");
    assert_eq!(a.estrutura, ["ftyp", "mdat", "moov", "moov/mvhd", "moov/trak", "moov/trak/mdia", "moov/trak/mdia/hdlr"]);
    assert!(a.campos.contains(&("ftyp@major_brand".into(), "mp42".into())));
    assert!(a.campos.contains(&("moov/trak/mdia/hdlr@name".into(), "Core Media Video".into())));

    // Mesmo gravador, conteúdo diferente: assinatura idêntica.
    let b = extrair(&vfsa_core::parse(&mp4(b"mp42", "Core Media Video", false, 9)));
    assert_eq!(a, b);
    assert_eq!(a.grupo(), b.grupo());
    let s = a.similaridade(&b);
    assert_eq!((s.total, s.estrutura, s.campos), (1.0, 1.0, Some(1.0)));

    // Ordem diferente (moov antes de mdat): estrutura cai, campos não.
    let c = extrair(&vfsa_core::parse(&mp4(b"mp42", "Core Media Video", true, 1)));
    let s = a.similaridade(&c);
    assert!(s.estrutura < 1.0 && s.estrutura > 0.8, "{s:?}");
    assert_eq!(s.campos, Some(1.0));
    assert_ne!(a.grupo(), c.grupo());

    // Outro gravador: mesma estrutura, campos diferentes.
    let d = extrair(&vfsa_core::parse(&mp4(b"isom", "VideoHandler", false, 1)));
    let s = a.similaridade(&d);
    assert_eq!(s.estrutura, 1.0);
    assert!(s.campos.unwrap() < 1.0);
    assert!(s.total < 1.0 && s.total > PESO_E);
    assert_eq!(a.grupo(), d.grupo());

    // Formatos diferentes não se comparam.
    let wav = extrair(&vfsa_core::parse(b"RIFF\x04\0\0\0WAVE"));
    assert_eq!(a.similaridade(&wav).total, 0.0);
}

const PESO_E: f64 = assinatura::PESO_ESTRUTURA;

#[test]
fn niveis_muito_grandes_sao_resumidos() {
    let mut data = bx(b"ftyp", b"isom\0\0\0\0");
    for _ in 0..200 {
        data.extend(bx(b"moof", &[]));
        data.extend(bx(b"mdat", &[0; 4]));
    }
    let a = extrair(&vfsa_core::parse(&data));
    assert_eq!(a.estrutura, ["ftyp", "moof", "mdat", "moof", "/{mdat,moof}*"]);
}

#[test]
fn referencias_e_proximidade() {
    let t = Tmp::nova("refs");
    let cam1 = t.arquivo("cam1.mp4", &mp4(b"mp42", "Core Media Video", false, 1));
    let cam2 = t.arquivo("cam2.mp4", &mp4(b"mp42", "Core Media Video", false, 2));
    let ff = t.arquivo("ff.mp4", &mp4(b"isom", "VideoHandler", true, 3));
    let camera = Motor::criar_referencia("Câmera X", "", &[cam1, cam2]).unwrap();
    assert_eq!(camera.consistencia(), Some(1.0));
    let ffmpeg = Motor::criar_referencia("FFmpeg", "", &[ff.clone()]).unwrap();
    assert_eq!(ffmpeg.consistencia(), None);

    let questionado = extrair(&vfsa_core::parse(&mp4(b"isom", "VideoHandler", true, 7)));
    let p = mais_proximas(&[camera.clone(), ffmpeg.clone()], &questionado);
    assert_eq!(p[0].referencia, "FFmpeg");
    assert_eq!(p[0].similaridade.total, 1.0);
    assert_eq!(p[1].referencia, "Câmera X");
    assert!(p[1].similaridade.total < 1.0);

    // Biblioteca em disco: ida e volta, e arquivo inválido relatado.
    let lib = t.0.join("biblioteca");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(lib.join("camera.json"), serde_json::to_string_pretty(&camera).unwrap()).unwrap();
    std::fs::write(lib.join("quebrada.json"), "{").unwrap();
    let (refs, erros) = assinatura::carregar_biblioteca(&lib);
    assert_eq!(refs, vec![camera]);
    assert_eq!(erros.len(), 1);
    assert!(erros[0].contains("quebrada.json"));
    assert_eq!(assinatura::carregar_biblioteca(&t.0.join("nao-existe")), (vec![], vec![]));

    // Erros de criação.
    let txt = t.arquivo("nota.txt", b"texto qualquer");
    let wav = t.arquivo("a.wav", b"RIFF\x04\0\0\0WAVE");
    assert!(Motor::criar_referencia("x", "", &[txt]).unwrap_err().0.contains("formato não reconhecido"));
    assert!(Motor::criar_referencia("x", "", &[ff.clone(), wav]).unwrap_err().0.contains("mesmo formato"));
    assert!(Motor::criar_referencia(" ", "", &[ff]).unwrap_err().0.contains("nome"));
    assert!(Motor::criar_referencia("x", "", &[]).unwrap_err().0.contains("ao menos um"));
}

#[test]
fn lote_caso_cache_e_auditoria() {
    let t = Tmp::nova("lote");
    let conteudo = mp4(b"isom", "VideoHandler", true, 1);
    let a = t.arquivo("ev/a.mp4", &conteudo);
    let copia = t.arquivo("ev/sub/copia.mp4", &conteudo);
    let truncado = t.arquivo("ev/truncado.mp4", &conteudo[..conteudo.len() - 10]);
    let txt = t.arquivo("ev/nota.txt", b"nada");
    let antes: Vec<Vec<u8>> = [&a, &copia, &truncado, &txt].iter().map(|p| std::fs::read(p).unwrap()).collect();

    assert_eq!(listar_arquivos(&[t.0.join("ev")], false).unwrap(), vec![a.clone(), txt.clone(), truncado.clone()]);
    let todos = listar_arquivos(&[t.0.join("ev")], true).unwrap();
    assert_eq!(todos.len(), 4);
    assert!(listar_arquivos(&[t.0.join("nao-existe")], false).is_err());
    let ausente = t.0.join("ev/sumiu.mp4");
    let pedidos = [todos.clone(), vec![ausente.clone()]].concat();

    let dir = t.0.join("caso");
    let mut caso = Caso::criar(&dir, "Teste", "123/2026", "Perito").unwrap();
    assert!(Caso::criar(&dir, "x", "", "").is_err());
    let m = motor(vec![]);
    let vistos = Mutex::new(Vec::new());
    let nao_cancelar = AtomicBool::new(false);
    let r = executar(&mut caso, &m, &pedidos, &|p| vistos.lock().unwrap().push(p), &nao_cancelar).unwrap();
    assert_eq!(r.len(), 5);
    assert_eq!(vistos.lock().unwrap().len(), 5);
    assert!(vistos.lock().unwrap().iter().all(|p| p.total == 5 && !p.reaproveitada));

    let por_nome = |n: &str| r.iter().find(|x| x.nome == n).unwrap();
    let (ra, rc, rt, rx, rs) = (por_nome("a.mp4"), por_nome("copia.mp4"), por_nome("truncado.mp4"), por_nome("nota.txt"), por_nome("sumiu.mp4"));
    assert_eq!(ra.sha256, util::sha256_hex(&conteudo));
    assert_eq!(ra.sha256.len(), 64);
    assert_eq!(ra.sha512, util::sha512_hex(&conteudo));
    assert_eq!(ra.sha512.len(), 128);
    assert_eq!(ra.md5.len(), 32);
    assert_eq!((ra.sha256.as_str(), ra.grupo.as_str()), (rc.sha256.as_str(), rc.grupo.as_str()));
    assert_eq!(ra.formato, "ISO-BMFF");
    assert_eq!(ra.mediainfo, "não disponível");
    assert_eq!(ra.perfis.len(), vfsa_rules::embutidos().len());
    assert_eq!(ra.pior_estado(), Some(Estado::Aviso)); // "VideoHandler" é o nome padrão do FFmpeg
    assert_eq!(rt.pior_estado(), Some(Estado::Falha)); // caixa truncada
    assert_eq!(rt.erros, 1);
    assert_eq!((rx.formato.as_str(), rx.pior_estado()), ("desconhecido", None));
    assert!(rs.erro.as_deref().unwrap().contains("Não foi possível abrir"));
    assert!(rs.sha256.is_empty());

    // A evidência não foi tocada.
    let depois: Vec<Vec<u8>> = [&a, &copia, &truncado, &txt].iter().map(|p| std::fs::read(p).unwrap()).collect();
    assert_eq!(antes, depois);

    // Reabrir o caso: mesmos itens, na ordem de inclusão.
    drop(caso);
    let mut caso = Caso::abrir(&dir).unwrap();
    assert_eq!(caso.meta().unwrap().numero, "123/2026");
    let gravadas = caso.analises().unwrap();
    assert_eq!(gravadas.len(), 5);
    assert_eq!(PathBuf::from(&gravadas.iter().find(|x| x.nome == "copia.mp4").unwrap().caminho), copia);
    let caminho_txt = gravadas.iter().find(|x| x.nome == "nota.txt").unwrap().caminho.clone();

    // Segunda execução: tudo reaproveitado, exceto o arquivo que não abre.
    let vistos = Mutex::new(Vec::new());
    let r2 = executar(&mut caso, &m, &pedidos, &|p| vistos.lock().unwrap().push(p), &nao_cancelar).unwrap();
    assert_eq!(vistos.lock().unwrap().iter().filter(|p| p.reaproveitada).count(), 4);
    let sem_data = |v: &[Analise]| v.iter().filter(|a| a.erro.is_none()).cloned().collect::<Vec<_>>();
    assert_eq!(sem_data(&r), sem_data(&r2));
    assert_eq!(caso.analises().unwrap().len(), 5);

    // Mudar as condições (uma referência nova) invalida o reaproveitamento.
    let refs = vec![Motor::criar_referencia("FFmpeg", "", &[a.clone()]).unwrap()];
    let m2 = motor(refs);
    assert_ne!(m.chave(), m2.chave());
    let vistos = Mutex::new(Vec::new());
    let r3 = executar(&mut caso, &m2, &[a.clone()], &|p| vistos.lock().unwrap().push(p), &nao_cancelar).unwrap();
    assert!(!vistos.lock().unwrap()[0].reaproveitada);
    assert_eq!(r3[0].origem[0].referencia, "FFmpeg");
    assert_eq!(r3[0].origem[0].similaridade.total, 1.0);

    // Cancelamento antes de começar: nada é analisado.
    let cancelar = AtomicBool::new(true);
    assert!(executar(&mut caso, &m, &pedidos, &|_| {}, &cancelar).unwrap().is_empty());

    assert!(caso.remover_item(&caminho_txt).unwrap());
    assert!(!caso.remover_item("inexistente").unwrap());
    assert_eq!(caso.analises().unwrap().len(), 4);

    let eventos: Vec<String> = caso.auditoria().unwrap().into_iter().map(|e| e.evento).collect();
    assert_eq!(eventos[0], "caso_criado");
    assert_eq!(eventos.iter().filter(|e| *e == "lote_iniciado").count(), 4);
    assert_eq!(eventos.iter().filter(|e| *e == "lote_concluido").count(), 4);
    assert_eq!(eventos.last().unwrap(), "item_removido");

    // CSV: cabeçalho + uma linha por arquivo, só com os perfis que se aplicaram.
    let tabela = csv(&r);
    assert!(tabela.starts_with('\u{FEFF}'));
    let linhas: Vec<&str> = tabela.trim_start_matches('\u{FEFF}').lines().collect();
    assert_eq!(linhas.len(), 6);
    assert!(linhas[0].contains("SHA-512;SHA-256") && linhas[0].contains("Integridade estrutural (MP4/MOV/3GP)"));
    assert!(!linhas[0].contains("(Ogg)"));
    let colunas = linhas[0].split(';').count();
    assert!(linhas.iter().all(|l| l.split(';').count() == colunas), "{tabela}");
    assert_eq!(perfis_aplicados(&r).len(), 2);
}

#[test]
fn utilitarios() {
    assert_eq!(util::iso_utc(0), "1970-01-01T00:00:00Z");
    assert_eq!(util::iso_utc(1_709_168_461), "2024-02-29T01:01:01Z");
    assert_eq!(util::sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    let h = util::hashes(b"abc");
    assert_eq!(h.md5, "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(h.sha256, util::sha256_hex(b"abc"));
    assert_eq!(h.sha512, "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f");
    let l = |v: &[&str]| util::linha_csv(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(l(&["a", "b;c", "d\"e", ""]), "a;\"b;c\";\"d\"\"e\";\r\n");
    assert_eq!(l(&["=CMD()", "-1", "@x", "ok"]), "'=CMD();'-1;'@x;ok\r\n");
}

#[test]
fn anotacoes_no_caso() {
    let t = Tmp::nova("anot");
    let dir = t.0.join("caso");
    let caso = Caso::criar(&dir, "T", "1", "P").unwrap();
    assert_eq!(caso.anotacoes("abc").unwrap(), None);
    let json = r#"{"versao_formato":2,"arquivo":"a.mp4","anotacoes":[{"offset":16,"tamanho":4,"local":"moov/mvhd@timescale","observacao":"escala"},{"offset":0,"tamanho":8}]}"#;
    caso.gravar_anotacoes("abc", json).unwrap();
    assert_eq!(caso.anotacoes("abc").unwrap().as_deref(), Some(json));
    assert!(caso.gravar_anotacoes("abc", "{").unwrap_err().0.contains("inválidas"));
    // Regravar substitui; reabrir preserva.
    caso.gravar_anotacoes("abc", r#"{"anotacoes":[{"offset":1,"tamanho":2,"observacao":"x"}]}"#).unwrap();
    drop(caso);
    let caso = Caso::abrir(&dir).unwrap();
    let todas = caso.todas_anotacoes().unwrap();
    assert_eq!(todas["abc"], vec![Anotacao { offset: 1, tamanho: 2, local: String::new(), observacao: "x".into() }]);
    assert_eq!(caso.auditoria().unwrap().iter().filter(|e| e.evento == "anotacoes_gravadas").count(), 2);
}

#[test]
fn comparacao_estrutural() {
    use crate::comparar::{comparar, Tipo};
    let p = |b: &[u8]| vfsa_core::parse(b);
    let a = p(&mp4(b"mp42", "Core Media Video", false, 1));
    // Mesmo gravador, outro conteúdo: nenhuma diferença.
    let c = comparar(&a, &p(&mp4(b"mp42", "Core Media Video", false, 9)));
    assert_eq!(c.diferencas, vec![]);
    assert_eq!((c.nos_pareados, c.nos_iguais), (7, 7));

    // Outro gravador: marca e nome do manipulador diferem; a estrutura é a mesma.
    let c = comparar(&a, &p(&mp4(b"isom", "VideoHandler", false, 1)));
    let d: Vec<_> = c.diferencas.iter().map(|d| (d.tipo, d.caminho.as_str(), d.campo.as_str(), d.valor_a.as_str(), d.valor_b.as_str())).collect();
    assert_eq!(d, [(Tipo::CampoDiferente, "ftyp", "major_brand", "mp42", "isom"), (Tipo::CampoDiferente, "moov/trak/mdia/hdlr", "name", "Core Media Video", "VideoHandler")]);
    assert_eq!(c.diferencas[0].a, Some((8, 4)));
    assert_eq!((c.nos_pareados, c.nos_iguais), (7, 5));

    // Ordem trocada (moov antes de mdat): um nó "sai" de um lugar e "entra" em outro.
    let c = comparar(&a, &p(&mp4(b"mp42", "Core Media Video", true, 1)));
    assert_eq!(c.diferencas.iter().map(|d| d.tipo).collect::<Vec<_>>(), [Tipo::PosicaoDiferente]);
    assert_eq!((c.nos_pareados, c.nos_iguais), (7, 6)); // o conteúdo do nó movido é comparado
    assert!(c.diferencas[0].a.is_some() && c.diferencas[0].b.is_some());

    // Nó a mais no meio não desalinha os seguintes.
    let mut com_free = mp4(b"mp42", "Core Media Video", false, 1);
    com_free.splice(20..20, bx(b"free", &[0; 4]));
    let c = comparar(&a, &p(&com_free));
    assert_eq!(c.diferencas.iter().map(|d| (d.tipo, d.caminho.as_str())).collect::<Vec<_>>(), [(Tipo::SoEmB, "free")]);
    assert_eq!(c.nos_iguais, 7);

    // Níveis muito grandes são comparados por contagem.
    let muitos = |n: usize| {
        let mut d = bx(b"ftyp", b"isom    ");
        for _ in 0..n {
            d.extend(bx(b"moof", &[]));
        }
        p(&d)
    };
    assert_eq!(comparar(&muitos(500), &muitos(500)).diferencas, vec![]);
    assert_eq!(comparar(&muitos(20), &muitos(20)).nos_pareados, 4); // repetitivo: só os iniciais
    assert_eq!(comparar(&muitos(20), &muitos(19)).contar(Tipo::ContagemDiferente), 1);
    let c = comparar(&muitos(500), &muitos(498));
    assert_eq!(c.diferencas.len(), 1);
    assert_eq!((c.diferencas[0].tipo, c.diferencas[0].valor_a.as_str(), c.diferencas[0].valor_b.as_str()), (Tipo::ContagemDiferente, "1 ftyp, 500 moof", "1 ftyp, 498 moof"));

    // Formatos diferentes: tudo de um lado e tudo do outro.
    let c = comparar(&a, &p(b"RIFF   WAVE"));
    assert_eq!((c.formato_a.as_str(), c.formato_b.as_str(), c.nos_pareados), ("ISO-BMFF", "RIFF", 0));
    assert_eq!((c.contar(Tipo::SoEmA), c.contar(Tipo::SoEmB)), (3, 1));
}
