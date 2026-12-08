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

fn eventos(caso: &Caso, nome: &str) -> Vec<serde_json::Value> {
    caso.auditoria().unwrap().into_iter().filter(|e| e.evento == nome).map(|e| e.detalhe).collect()
}

#[test]
fn caso_de_esquema_antigo_abre_e_ganha_datas_ao_reanalisar() {
    let t = Tmp::nova("migra");
    let arq = t.arquivo("ev/a.mp4", &mp4(b"isom", "VideoHandler", true, 1));
    let m = motor(vec![]);
    let analise = m.analisar(&arq);
    // Caso como o criavam as versões anteriores: só as quatro tabelas do esquema 1.
    let dir = t.0.join("caso");
    std::fs::create_dir_all(&dir).unwrap();
    {
        let c = rusqlite::Connection::open(dir.join("caso.sqlite")).unwrap();
        c.execute_batch(
            "CREATE TABLE meta (chave TEXT PRIMARY KEY, valor TEXT NOT NULL);
             CREATE TABLE itens (ordem INTEGER PRIMARY KEY AUTOINCREMENT, caminho TEXT NOT NULL UNIQUE, chave_analise TEXT NOT NULL, adicionado_em TEXT NOT NULL);
             CREATE TABLE analises (chave_analise TEXT PRIMARY KEY, json TEXT NOT NULL);
             CREATE TABLE auditoria (id INTEGER PRIMARY KEY AUTOINCREMENT, quando TEXT NOT NULL, evento TEXT NOT NULL, detalhe TEXT NOT NULL);",
        )
        .unwrap();
        let meta = serde_json::to_string(&Meta { nome: "Antigo".into(), ..Default::default() }).unwrap();
        c.execute("INSERT INTO meta VALUES ('caso', ?1), ('esquema', '1')", [meta]).unwrap();
        c.execute("INSERT INTO analises VALUES (?1, ?2)", [&analise.sha256, &serde_json::to_string(&analise).unwrap()]).unwrap();
        c.execute("INSERT INTO itens (caminho, chave_analise, adicionado_em) VALUES (?1, ?2, 'x')", [&analise.caminho, &analise.sha256]).unwrap();
    }
    let caso = Caso::abrir(&dir).unwrap();
    assert_eq!(caso.meta().unwrap().nome, "Antigo");
    assert_eq!(caso.analises().unwrap().len(), 1);
    // Item sem datas guardadas: aparece como "reanalisar", não como vazio.
    let l = caso.linha_do_tempo().unwrap();
    assert!(l.entradas.is_empty());
    assert_eq!(l.sem_datas, vec![analise.caminho.clone()]);
    assert_eq!(caso.datas_do_item(&analise.caminho).unwrap(), None);
    assert!(caso.figuras().unwrap().is_empty());
    assert!(caso.duplicados().unwrap().is_empty());
    drop(caso);
    // Abrir de novo não falha (as tabelas novas já existem).
    let mut caso = Caso::abrir(&dir).unwrap();

    // Reexecutar o lote reaproveita a análise e obtém as datas.
    let vistos = Mutex::new(Vec::new());
    executar(&mut caso, &m, &[arq.clone()], &|p| vistos.lock().unwrap().push(p), &AtomicBool::new(false)).unwrap();
    assert!(vistos.lock().unwrap()[0].reaproveitada);
    let l = caso.linha_do_tempo().unwrap();
    assert!(l.sem_datas.is_empty());
    let rotulos: Vec<&str> = l.entradas.iter().map(|e| e.data.rotulo.as_str()).collect();
    assert!(rotulos.contains(&"Criação do filme (mvhd)") && rotulos.contains(&"Modificação no sistema de arquivos"), "{rotulos:?}");
    // Ordenada por instante; as sem instante (mvhd zerado) no fim.
    let instantes: Vec<Option<i64>> = l.entradas.iter().map(|e| e.data.instante).collect();
    let primeiro_none = instantes.iter().position(Option::is_none).unwrap();
    assert!(instantes[..primeiro_none].windows(2).all(|w| w[0] <= w[1]) && instantes[primeiro_none..].iter().all(Option::is_none));
    let csv = datas::csv(&l);
    assert_eq!(csv.trim_start_matches('\u{FEFF}').lines().count(), l.entradas.len() + 1);
}

#[test]
fn reconferencia_de_hashes_e_duplicados() {
    let t = Tmp::nova("reconf");
    let conteudo = mp4(b"isom", "VideoHandler", true, 1);
    let integro = t.arquivo("ev/integro.mp4", &conteudo);
    let copia = t.arquivo("ev/copia.mp4", &conteudo);
    let alterado = t.arquivo("ev/alterado.mp4", &mp4(b"isom", "VideoHandler", true, 2));
    let sumira = t.arquivo("ev/sumira.mp4", &mp4(b"isom", "VideoHandler", true, 3));
    let nunca = t.0.join("ev/nunca.mp4");
    let dir = t.0.join("caso");
    let mut caso = Caso::criar(&dir, "T", "1", "P").unwrap();
    let nao = AtomicBool::new(false);
    executar(&mut caso, &motor(vec![]), &[integro.clone(), copia.clone(), alterado.clone(), sumira.clone(), nunca], &|_| {}, &nao).unwrap();

    let dup = caso.duplicados().unwrap();
    assert_eq!(dup.len(), 1);
    assert_eq!(dup[0].sha256, util::sha256_hex(&conteudo));
    let normal = |p: &PathBuf| std::path::absolute(p).unwrap().display().to_string();
    assert_eq!(dup[0].caminhos, vec![normal(&integro), normal(&copia)]);

    let novo = mp4(b"isom", "VideoHandler", true, 9);
    std::fs::write(&alterado, [&novo[..], b"x"].concat()).unwrap();
    std::fs::remove_file(&sumira).unwrap();
    // Uma pasta no lugar do arquivo: erro de leitura.
    let pasta = t.0.join("ev/pasta.mp4");
    std::fs::create_dir_all(&pasta).unwrap();
    let mut falsa = caso.analises().unwrap()[0].clone();
    falsa.caminho = pasta.display().to_string();
    falsa.sha256 = "0".repeat(64);
    caso.gravar(&[falsa]).unwrap();
    let antes = caso.analises().unwrap();

    let vistos = Mutex::new(0);
    let r = reconferir(&caso, &|_| *vistos.lock().unwrap() += 1, &nao).unwrap();
    assert_eq!(*vistos.lock().unwrap(), 6);
    assert!(!r.cancelada);
    use crate::reconferir::Situacao;
    let de = |p: &Path| &r.itens.iter().find(|i| Path::new(&i.caminho) == p).unwrap().situacao;
    assert_eq!(de(&integro), &Situacao::Integro);
    assert_eq!(de(&copia), &Situacao::Integro);
    assert_eq!(de(&sumira), &Situacao::Ausente);
    assert_eq!(de(&t.0.join("ev/nunca.mp4")), &Situacao::SemReferencia);
    assert!(matches!(de(&pasta), Situacao::ErroDeLeitura { .. }));
    match de(&alterado) {
        Situacao::Alterado { sha256_antigo, sha256_novo, tamanho_antigo, tamanho_novo, modificado_em, hashes_divergentes } => {
            assert_eq!(sha256_novo, &util::sha256_hex(&[&novo[..], b"x"].concat()));
            assert_ne!(sha256_antigo, sha256_novo);
            assert_eq!((*tamanho_antigo, *tamanho_novo), (novo.len() as u64, novo.len() as u64 + 1));
            assert!(modificado_em.is_some());
            assert_eq!(hashes_divergentes, &["SHA-512", "SHA-256", "MD5"]);
        }
        s => panic!("{s:?}"),
    }
    let s = r.resumo();
    assert_eq!((s.integros, s.alterados, s.ausentes, s.erros_de_leitura, s.sem_referencia), (2, 1, 1, 1, 1));
    // Os resultados guardados não mudam.
    assert_eq!(caso.analises().unwrap(), antes);
    let ev = eventos(&caso, "hashes_reconferidos");
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0]["alterados"], 1);
    assert_eq!(ev[0]["nao_integros"].as_array().unwrap().len(), 4);

    // Cancelada antes de começar: nada conferido, e o registro diz isso.
    let r = reconferir(&caso, &|_| {}, &AtomicBool::new(true)).unwrap();
    assert!(r.cancelada && r.itens.is_empty());
}

/// Caixa com versão/flags zerados, duas datas de 32 bits e `resto` bytes zerados.
fn cabecalho(tipo: &[u8; 4], criacao: u32, modificacao: u32, resto: usize) -> Vec<u8> {
    bx(tipo, &[&[0u8; 4][..], &criacao.to_be_bytes(), &modificacao.to_be_bytes(), &vec![0; resto]].concat())
}

#[test]
fn datas_de_mp4_e_incoerencias() {
    use crate::datas::{datas_do_arquivo, incoerencias, DatasDoSistema, Fonte, Fuso, Papel, TipoIncoerencia};
    const T: i64 = 1_767_268_800; // 2026-01-01T12:00:00Z
    let mac = |u: i64| (u + 2_082_844_800) as u32;
    let mvhd = cabecalho(b"mvhd", mac(T), 0, 88);
    let tkhd = cabecalho(b"tkhd", mac(T + 100), mac(T - 50), 72);
    let chave = b"com.apple.quicktime.creationdate";
    let keys = bx(b"keys", &[&[0u8, 0, 0, 0, 0, 0, 0, 1][..], &((chave.len() + 8) as u32).to_be_bytes(), b"mdta", chave].concat());
    let item = bx(b"data", &[&[0u8, 0, 0, 1, 0, 0, 0, 0][..], b"2026-01-01T09:00:00"].concat());
    let ilst = bx(b"ilst", &[&((item.len() + 8) as u32).to_be_bytes()[..], &[0, 0, 0, 1], &item].concat());
    let meta = bx(b"meta", &[hdlr(b"mdta", ""), keys, ilst].concat());
    let day = bx(b"\xA9day", &[&[0u8, 24, 0x55, 0xC4][..], b"2026-01-01T09:00:00-0300"].concat());
    let moov = bx(b"moov", &[mvhd, bx(b"trak", &tkhd), bx(b"udta", &day), meta].concat());
    let arquivo = vfsa_core::parse(&[bx(b"ftyp", b"isom\0\0\0\0isom"), moov, bx(b"mdat", &[0; 8])].concat());

    let sistema = DatasDoSistema { criacao: Some(T + 10_000), modificacao: Some(T - 1000) };
    let d = datas_do_arquivo(&arquivo, &sistema);
    let por = |r: &str| d.iter().position(|x| x.rotulo == r).unwrap_or_else(|| panic!("{r} ausente em {:?}", d.iter().map(|x| &x.rotulo).collect::<Vec<_>>()));
    let mc = &d[por("Criação do filme (mvhd)")];
    assert_eq!((mc.instante, mc.fuso, mc.offset, mc.caminho.as_str(), mc.campo.as_str()), (Some(T), Fuso::Utc, Some(40), "moov/mvhd", "creation_time"));
    assert_eq!(mc.texto, (mac(T)).to_string());
    let mm = &d[por("Modificação do filme (mvhd)")];
    assert!(mm.nao_preenchida && mm.instante.is_none());
    let cd = &d[por("Metadado de data (com.apple.quicktime.creationdate)")];
    assert_eq!((cd.papel, cd.fuso, cd.instante, cd.texto.as_str()), (Papel::Criacao, Fuso::Local, Some(T - 3 * 3600), "2026-01-01T09:00:00"));
    let dia = &d[por("Metadado de data (©day)")];
    assert_eq!((dia.fuso, dia.instante), (Fuso::Deslocamento(-180), Some(T)));
    assert_eq!(d.iter().filter(|x| x.fonte == Fonte::SistemaDeArquivos).count(), 2);

    let inc = incoerencias(&d, T + 1_000_000);
    let tipos = |t: TipoIncoerencia| inc.iter().filter(|i| i.tipo == t).collect::<Vec<_>>();
    let np = tipos(TipoIncoerencia::NaoPreenchida);
    assert_eq!(np.len(), 1);
    assert!(np[0].informativa && np[0].datas == [por("Modificação do filme (mvhd)")]);
    let div = tipos(TipoIncoerencia::Divergencia);
    assert_eq!(div.len(), 1, "{inc:#?}");
    assert_eq!(div[0].datas, [por("Criação do filme (mvhd)"), por("Criação da trilha (tkhd)")]);
    assert!(div[0].texto.contains("100 s"));
    let fuso = tipos(TipoIncoerencia::ProvavelFuso);
    assert_eq!(fuso.len(), 1);
    assert!(fuso[0].informativa && fuso[0].texto.contains("3 h"));
    let cm = tipos(TipoIncoerencia::CriacaoAposModificacao);
    assert_eq!(cm.len(), 2);
    assert!(cm.iter().any(|i| !i.informativa && i.datas == [por("Criação da trilha (tkhd)"), por("Modificação da trilha (tkhd)")]));
    assert!(cm.iter().any(|i| i.informativa && i.texto.contains("copiado")));
    // Posteriores à modificação no sistema de arquivos: as datas internas em UTC
    // e a ©day com fuso; a creationdate em hora local fica dentro da margem de fuso.
    let pos: Vec<usize> = tipos(TipoIncoerencia::PosteriorAoSistema).iter().map(|i| i.datas[0]).collect();
    assert_eq!(pos, [por("Criação do filme (mvhd)"), por("Criação da trilha (tkhd)"), por("Modificação da trilha (tkhd)"), por("Metadado de data (©day)")]);
    assert!(tipos(TipoIncoerencia::NoFuturo).is_empty());
    // No futuro em relação ao momento da análise.
    let fut = incoerencias(&d, T - 3600);
    let futuras: Vec<usize> = fut.iter().filter(|i| i.tipo == TipoIncoerencia::NoFuturo).map(|i| i.datas[0]).collect();
    assert!(futuras.contains(&por("Criação da trilha (tkhd)")) && !futuras.contains(&por("Metadado de data (com.apple.quicktime.creationdate)")));
}

#[test]
fn datas_de_jpeg_com_exif_e_fuso() {
    use crate::datas::{datas_internas, incoerencias, Fuso, Papel, TipoIncoerencia};
    let ent = |tag: u16, tipo: u16, count: u32, valor: u32| [&tag.to_le_bytes()[..], &tipo.to_le_bytes(), &count.to_le_bytes(), &valor.to_le_bytes()].concat();
    let mut tiff = [&b"II\x2A\x00"[..], &8u32.to_le_bytes()].concat();
    // IFD0 em 8: DateTime e ponteiro do ExifIFD; dados em 38.
    tiff.extend(2u16.to_le_bytes());
    tiff.extend(ent(0x0132, 2, 20, 38));
    tiff.extend(ent(0x8769, 4, 1, 58));
    tiff.extend(0u32.to_le_bytes());
    tiff.extend(b"2026:12:07 15:00:00\0");
    // ExifIFD em 58: DateTimeOriginal, OffsetTimeOriginal e SubSecTimeOriginal; dados em 100.
    tiff.extend(3u16.to_le_bytes());
    tiff.extend(ent(0x9003, 2, 20, 100));
    tiff.extend(ent(0x9011, 2, 7, 120));
    tiff.extend(ent(0x9291, 2, 4, u32::from_le_bytes(*b"123\0")));
    tiff.extend(0u32.to_le_bytes());
    tiff.extend(b"2026:12:07 14:17:05\0");
    tiff.extend(b"-03:00\0");
    let corpo = [&b"Exif\0\0"[..], &tiff].concat();
    let jpeg = [&[0xFF, 0xD8, 0xFF, 0xE1][..], &((corpo.len() + 2) as u16).to_be_bytes(), &corpo, &[0xFF, 0xD9]].concat();
    let d = datas_internas(&vfsa_core::parse(&jpeg));
    assert_eq!(d.len(), 2, "{d:#?}");
    let original = d.iter().find(|x| x.campo == "DateTimeOriginal").unwrap();
    assert_eq!((original.papel, original.fuso, original.offset), (Papel::Captura, Fuso::Deslocamento(-180), Some(12 + 100)));
    assert_eq!(original.instante_texto(), "2026-12-07T17:17:05Z");
    assert_eq!(original.texto, "2026:12:07 14:17:05");
    assert!(original.nota.contains("OffsetTimeOriginal (-03:00)") && original.nota.contains("SubSecTimeOriginal: 123"), "{}", original.nota);
    let dt = d.iter().find(|x| x.campo == "DateTime").unwrap();
    assert_eq!((dt.papel, dt.fuso, dt.caminho.as_str()), (Papel::Modificacao, Fuso::Local, "APP1/IFD0"));
    assert_eq!(dt.instante_texto(), "2026-12-07 15:00:00 (local)");
    assert_eq!(dt.conjunto, original.conjunto);
    // Captura às 17:17 UTC e alteração às 15:00 sem fuso: dentro da margem de fuso, sem incoerência.
    let inc = incoerencias(&d, 1_900_000_000);
    assert!(inc.iter().all(|i| i.tipo != TipoIncoerencia::CriacaoAposModificacao), "{inc:#?}");
}

#[test]
fn comparacao_com_grupo() {
    use crate::comparar::Tipo;
    use crate::grupo::{comparar_com_grupo, comparar_itens};
    let p = |b: &[u8]| vfsa_core::parse(b);
    let alvo = p(&mp4(b"isom", "VideoHandler", false, 1));
    let (m1, m2, m3) = (p(&mp4(b"mp42", "Core Media Video", false, 2)), p(&mp4(b"mp42", "Core Media Video", false, 3)), p(&mp4(b"isom", "Core Media Video", false, 4)));
    let g = comparar_com_grupo(&alvo, &[("m1", &m1), ("m2", &m2), ("m3", &m3)]);
    assert_eq!((g.membros.len(), g.membros_ignorados, g.contra_todos, g.limitada), (3, 0, 1, false));
    let resumo: Vec<_> = g.diferencas.iter().map(|d| (d.tipo, d.caminho.as_str(), d.campo.as_str(), d.membros.len(), d.homogeneo, d.consenso.as_deref())).collect();
    assert_eq!(
        resumo,
        [
            // O alvo destoa do grupo inteiro, e o grupo é homogêneo nesse ponto.
            (Tipo::CampoDiferente, "moov/trak/mdia/hdlr", "name", 3, true, Some("Core Media Video")),
            // Diferença parcial: um membro tem a mesma marca do alvo.
            (Tipo::CampoDiferente, "ftyp", "major_brand", 2, false, Some("mp42")),
        ]
    );
    assert_eq!(g.diferencas[1].valores, [("mp42".to_string(), 2), ("isom".to_string(), 1)]);
    assert_eq!(g.diferencas[1].membros, [0, 1]);
    assert!(g.diferencas[0].intervalo_alvo.is_some());

    // Limite de membros.
    let muitos: Vec<(&str, &vfsa_core::ParsedFile)> = (0..grupo::MAX_MEMBROS + 2).map(|_| ("m", &m1)).collect();
    let g = comparar_com_grupo(&alvo, &muitos);
    assert_eq!((g.membros.len(), g.membros_ignorados), (grupo::MAX_MEMBROS, 2));

    // A partir do caso: reabre os itens; arquivo ausente e caminho estranho dão erro claro.
    let t = Tmp::nova("grupo");
    let arqs: Vec<PathBuf> = [mp4(b"isom", "VideoHandler", false, 1), mp4(b"mp42", "Core Media Video", false, 2), mp4(b"mp42", "Core Media Video", false, 3)]
        .iter()
        .enumerate()
        .map(|(i, c)| t.arquivo(&format!("ev/{i}.mp4"), c))
        .collect();
    let mut caso = Caso::criar(&t.0.join("caso"), "T", "1", "P").unwrap();
    executar(&mut caso, &motor(vec![]), &arqs, &|_| {}, &AtomicBool::new(false)).unwrap();
    let c = |p: &PathBuf| std::path::absolute(p).unwrap().display().to_string();
    let g = comparar_itens(&caso, &c(&arqs[0]), &[c(&arqs[1]), c(&arqs[2])]).unwrap();
    assert_eq!((g.contra_todos, g.diferencas.len()), (2, 2));
    assert_eq!(eventos(&caso, "comparacao_de_grupo").len(), 1);
    assert!(comparar_itens(&caso, &c(&arqs[0]), &["C:/outro.mp4".into()]).unwrap_err().0.contains("não é item do caso"));
    assert!(comparar_itens(&caso, &c(&arqs[0]), &[c(&arqs[0])]).unwrap_err().0.contains("ao menos um membro"));
    std::fs::remove_file(&arqs[2]).unwrap();
    assert!(comparar_itens(&caso, &c(&arqs[0]), &[c(&arqs[1]), c(&arqs[2])]).unwrap_err().0.contains("não foi encontrado"));
}

#[test]
fn figuras_no_caso() {
    let t = Tmp::nova("figuras");
    let dir = t.0.join("caso");
    let caso = Caso::criar(&dir, "T", "1", "P").unwrap();
    let f = Figura { id: 0, sha256: "abc".into(), titulo: "Tamanho dos quadros".into(), nota: "GOP 30".into(), rotulo_x: "quadro".into(), rotulo_y: "bytes".into(), pontos: vec![(0.0, 10.5), (1.0, -2.0), (2.0, 3.25)], destacados: vec![2] };
    let id = caso.adicionar_figura(&f).unwrap();
    let id2 = caso.adicionar_figura(&Figura { titulo: "Outra".into(), ..f.clone() }).unwrap();
    assert_ne!(id, id2);
    drop(caso);
    let caso = Caso::abrir(&dir).unwrap();
    let todas = caso.figuras().unwrap();
    assert_eq!(todas[0], Figura { id, ..f.clone() });
    assert_eq!(todas[1].titulo, "Outra");

    assert!(caso.adicionar_figura(&Figura { pontos: vec![(0.0, 0.0); MAX_PONTOS + 1], ..f.clone() }).unwrap_err().0.contains("5000"));
    assert!(caso.adicionar_figura(&Figura { pontos: vec![(0.0, 0.0); MAX_PONTOS], destacados: vec![], ..f.clone() }).is_ok());
    assert!(caso.adicionar_figura(&Figura { destacados: vec![3], ..f.clone() }).is_err());
    assert!(caso.adicionar_figura(&Figura { pontos: vec![(f64::NAN, 1.0)], destacados: vec![], ..f.clone() }).is_err());

    assert!(caso.remover_figura(id).unwrap());
    assert!(!caso.remover_figura(id).unwrap());
    assert_eq!(caso.figuras().unwrap().len(), 2);
    assert_eq!(eventos(&caso, "figura_adicionada").len(), 3);
    assert_eq!(eventos(&caso, "figura_removida").len(), 1);
}

#[test]
fn offset_time_valido_com_data_vazia_nao_e_ilegivel() {
    let ent = |tag: u16, tipo: u16, count: u32, valor: u32| [&tag.to_le_bytes()[..], &tipo.to_le_bytes(), &count.to_le_bytes(), &valor.to_le_bytes()].concat();
    let mut tiff = [&b"II\x2A\x00"[..], &8u32.to_le_bytes()].concat();
    // IFD0 em 8: DateTime vazio (dados em 38) e ponteiro do ExifIFD (58).
    tiff.extend(2u16.to_le_bytes());
    tiff.extend(ent(0x0132, 2, 20, 38));
    tiff.extend(ent(0x8769, 4, 1, 58));
    tiff.extend(0u32.to_le_bytes());
    tiff.extend(b"    :  :     :  :  \0");
    // ExifIFD em 58: OffsetTime (dados em 76).
    tiff.extend(1u16.to_le_bytes());
    tiff.extend(ent(0x9010, 2, 7, 76));
    tiff.extend(0u32.to_le_bytes());
    tiff.extend(b"+09:00\0");
    let corpo = [&b"Exif\0\0"[..], &tiff].concat();
    let jpeg = [&[0xFF, 0xD8, 0xFF, 0xE1][..], &((corpo.len() + 2) as u16).to_be_bytes(), &corpo, &[0xFF, 0xD9]].concat();
    let d = crate::datas::datas_internas(&vfsa_core::parse(&jpeg));
    let dt = d.iter().find(|x| x.campo == "DateTime").unwrap_or_else(|| panic!("{d:#?}"));
    assert!(dt.nao_preenchida && dt.instante.is_none());
    assert!(!dt.nota.contains("ilegível") && dt.nota.contains("fuso declarado em OffsetTime (+09:00)"), "{}", dt.nota);
}

#[test]
fn perfil_alterado_sem_mudar_a_versao_invalida_o_reaproveitamento() {
    let t = Tmp::nova("chave-perfil");
    let arq = t.arquivo("ev/a.mp4", &mp4(b"mp42", "Core Media Video", false, 1));
    let mut caso = Caso::criar(&t.0.join("caso"), "T", "1", "P").unwrap();
    let original = motor(vec![]);
    let mut editado = motor(vec![]);
    // O editor de perfis salva as regras alteradas mantendo nome e versão.
    let p = editado.perfis.iter_mut().find(|p| p.itens.len() > 1).unwrap();
    p.itens.pop();
    assert_eq!(original.chave(), motor(vec![]).chave(), "a chave precisa ser determinística");
    assert_ne!(original.chave(), editado.chave());
    executar(&mut caso, &original, std::slice::from_ref(&arq), &|_| {}, &AtomicBool::new(false)).unwrap();
    let vistos = Mutex::new(Vec::new());
    executar(&mut caso, &editado, std::slice::from_ref(&arq), &|p| vistos.lock().unwrap().push(p), &AtomicBool::new(false)).unwrap();
    assert!(!vistos.lock().unwrap()[0].reaproveitada);
}

#[test]
fn grupo_com_comparacao_cortada_e_membros_duplicados() {
    use crate::comparar::{Comparacao, Diferenca, Tipo};
    use crate::grupo::{comparar_itens, consolidar};
    let dif = |campo: &str, b: &str| Diferenca { tipo: Tipo::CampoDiferente, caminho: "ftyp".into(), campo: campo.into(), valor_a: "isom".into(), valor_b: b.into(), a: Some((0, 4)), b: Some((0, 4)) };
    let comp = |d: Vec<Diferenca>, limitada: bool| Comparacao { formato_a: "ISO-BMFF".into(), formato_b: "ISO-BMFF".into(), diferencas: d, nos_pareados: 1, nos_iguais: 0, limitada };
    // m1 e m2 diferem do alvo em major_brand; m3 teve a comparação cortada antes de chegar lá.
    let comps = [comp(vec![dif("major_brand", "mp42")], false), comp(vec![dif("major_brand", "mp42")], false), comp(vec![], true)];
    let g = consolidar("ISO-BMFF", vec!["m1".into(), "m2".into(), "m3".into()], 0, &comps);
    let d = &g.diferencas[0];
    assert_eq!((d.membros.len(), d.comparaveis, d.homogeneo, g.contra_todos), (2, 2, true, 1));
    assert_eq!(d.valores, [("mp42".to_string(), 2)]);
    assert!(d.em_todos() && g.limitada);
    // Com m3 completo e sem a diferença, ele conta com o valor do alvo.
    let comps = [comps[0].clone(), comps[1].clone(), comp(vec![], false)];
    let g = consolidar("ISO-BMFF", vec!["m1".into(), "m2".into(), "m3".into()], 0, &comps);
    assert_eq!((g.diferencas[0].comparaveis, g.diferencas[0].homogeneo, g.contra_todos), (3, false, 0));

    // A partir do caso: membro repetido e membro de mesmo conteúdo contam uma vez.
    let t = Tmp::nova("grupo-dup");
    let arqs: Vec<PathBuf> = [mp4(b"isom", "VideoHandler", false, 1), mp4(b"mp42", "Core Media Video", false, 2), mp4(b"mp42", "Core Media Video", false, 2), mp4(b"isom", "VideoHandler", false, 1)]
        .iter()
        .enumerate()
        .map(|(i, c)| t.arquivo(&format!("ev/{i}.mp4"), c))
        .collect();
    let mut caso = Caso::criar(&t.0.join("caso"), "T", "1", "P").unwrap();
    executar(&mut caso, &motor(vec![]), &arqs, &|_| {}, &AtomicBool::new(false)).unwrap();
    let c = |p: &PathBuf| std::path::absolute(p).unwrap().display().to_string();
    let g = comparar_itens(&caso, &c(&arqs[0]), &[c(&arqs[1]), c(&arqs[1]), c(&arqs[2]), c(&arqs[3])]).unwrap();
    assert_eq!((g.membros.len(), g.membros_duplicados), (1, 3));
    assert_eq!(g.diferencas.iter().map(|d| d.comparaveis).max(), Some(1));
    assert_eq!(eventos(&caso, "comparacao_de_grupo")[0]["membros_duplicados"], 3);
    assert!(comparar_itens(&caso, &c(&arqs[0]), &[c(&arqs[3])]).unwrap_err().0.contains("mesmo conteúdo"));
}
