//! Validação de credenciais C2PA com o SDK `c2pa` (c2pa-rs): assinatura da
//! declaração (claim), cadeia do certificado, vínculo de hash com o conteúdo
//! (c2pa.hash.data, c2pa.hash.bmff…) e códigos de validação padronizados.
//!
//! O SDK recebe os bytes do arquivo já carregados, nunca o caminho, e é
//! compilado sem HTTP: não há busca de manifesto remoto nem consulta OCSP.
//! Também não há lista de confiança configurada, de modo que o assinante
//! nunca é dado como confiável; só a integridade criptográfica é conferida.

use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};

use c2pa::{Context, Reader, Settings, ValidationState};

use crate::model::{Diagnostic, Field, Node, ParsedFile, Severity, Value};

const MAX_CODIGOS: usize = 64;
const MAX_ACOES: usize = 64;

/// Prefixos dos códigos de vínculo rígido (hard binding) e a asserção de cada um.
const VINCULOS: [(&str, &str); 4] = [
    ("assertion.dataHash.", "c2pa.hash.data"),
    ("assertion.bmffHash.", "c2pa.hash.bmff"),
    ("assertion.boxesHash.", "c2pa.hash.boxes"),
    ("assertion.collectionHash.", "c2pa.hash.collection"),
];

fn vinculo(codigo: &str) -> Option<&'static str> {
    VINCULOS.iter().find(|(p, _)| codigo.starts_with(p)).map(|(_, a)| *a)
}

/// Códigos de falha que não tratam de integridade: confiança no assinante
/// (sem lista configurada) e OCSP (sem rede). Certificado revogado (resposta
/// OCSP anexada ao manifesto, lida sem rede) não é neutro.
fn falha_neutra(codigo: &str) -> bool {
    codigo == "signingCredential.untrusted" || (codigo.starts_with("signingCredential.ocsp.") && !codigo.contains("revoked"))
}

fn primeiro_c2pa(nos: &mut [Node]) -> Option<&mut Node> {
    for n in nos {
        if n.name == "C2PA" {
            return Some(n);
        }
        if let Some(a) = primeiro_c2pa(&mut n.children) {
            return Some(a);
        }
    }
    None
}

fn ler(data: &[u8], formato: &str) -> Result<Reader, String> {
    let mut s = Settings::default();
    s.verify.ocsp_fetch = false;
    s.verify.ocsp_fetch_should_override = false;
    s.verify.remote_manifest_fetch = false;
    let ctx = Context::new().with_settings(s).map_err(|e| e.to_string())?;
    let mime = if formato == "JPEG" { "image/jpeg" } else { "video/mp4" };
    catch_unwind(AssertUnwindSafe(|| Reader::from_context(ctx).with_stream(mime, Cursor::new(data))))
        .map_err(|_| "erro interno do leitor C2PA".to_string())?
        .map_err(|e| e.to_string())
}

/// Valida a credencial do primeiro nó "C2PA" da árvore e acrescenta a ele um
/// filho "Validação C2PA", com os diagnósticos correspondentes. Sem nó C2PA,
/// nada muda.
pub fn anotar(f: &mut ParsedFile, data: &[u8]) {
    let formato = f.format.clone();
    let Some(no) = primeiro_c2pa(&mut f.root) else { return };
    let (offset, size) = (no.offset, no.size);
    let mut diags = Vec::new();
    let mut v = Node { id: 0, name: "Validação C2PA".into(), path: String::new(), offset, size, header_size: 0, fields: Vec::new(), children: Vec::new() };
    let campo = |nome: &str, valor: String, nota: Option<String>| Field { name: nome.into(), value: Value::Text(valor), offset, size, note: nota };
    let diag = |severity, code: &str, message: String| Diagnostic { severity, code: code.into(), message, offset };

    let r = match ler(data, &formato) {
        Ok(r) => r,
        Err(e) => {
            v.fields.push(campo("estado", "não validada".into(), None));
            v.fields.push(campo("erro", e.clone(), None));
            diags.push(diag(Severity::Info, "C2PA-NAO-VALIDADO", format!("Não foi possível validar a credencial C2PA: {e}.")));
            no.children.push(v);
            fechar(f, diags);
            return;
        }
    };

    let (mut sucesso, mut info, mut falha) = (Vec::new(), Vec::new(), Vec::new());
    if let Some(c) = r.validation_results().and_then(|x| x.active_manifest()) {
        let par = |s: &c2pa::validation_status::ValidationStatus| (s.code().to_string(), s.explanation().unwrap_or("").to_string());
        sucesso = c.success().iter().map(par).collect();
        info = c.informational().iter().map(par).collect();
        falha = c.failure().iter().map(par).collect();
    }
    let tem = |l: &[(String, String)], p: &dyn Fn(&str) -> bool| l.iter().any(|(c, _)| p(c));

    let estado = r.validation_state();
    v.fields.push(campo(
        "estado",
        match estado {
            ValidationState::Invalid => "inválida",
            ValidationState::Valid => "válida",
            ValidationState::Trusted => "válida; assinante em lista de confiança",
        }
        .into(),
        Some("calculado pelo SDK c2pa (c2pa-rs), sem rede".into()),
    ));

    let assinatura_falha = tem(&falha, &|c| c == "claimSignature.mismatch" || c == "claimSignature.missing");
    let assinatura = if assinatura_falha {
        "não confere"
    } else if tem(&sucesso, &|c| c == "claimSignature.validated") {
        "confere"
    } else {
        "não verificada"
    };
    v.fields.push(campo("assinatura", assinatura.into(), None));

    let falhas_vinculo: Vec<&str> = falha.iter().filter_map(|(c, _)| vinculo(c)).collect();
    let conferidos: Vec<&str> = sucesso.iter().filter(|(c, _)| c.ends_with(".match")).filter_map(|(c, _)| vinculo(c)).collect();
    let (vinc, mut asserc) = if !falhas_vinculo.is_empty() {
        ("não confere", falhas_vinculo.clone())
    } else if !conferidos.is_empty() {
        ("confere", conferidos)
    } else {
        ("não verificado", Vec::new())
    };
    asserc.sort_unstable();
    asserc.dedup();
    v.fields.push(campo("vinculo_conteudo", vinc.into(), (!asserc.is_empty()).then(|| asserc.join(", "))));

    let confiavel = tem(&sucesso, &|c| c == "signingCredential.trusted");
    let manifesto = r.active_manifest();
    let si = manifesto.and_then(|m| m.signature_info());
    let n_certs = si.map_or(0, |s| s.cert_chain().matches("-----BEGIN CERTIFICATE-----").count());
    let confianca = if confiavel { "raiz em lista de confiança" } else { "assinante não verificado contra lista de confiança" };
    v.fields.push(campo("cadeia", format!("{n_certs} certificado(s); {confianca}"), None));

    let assinante = si.and_then(|s| s.common_name.clone());
    let emissor = si.and_then(|s| s.issuer.clone());
    if let Some(s) = si {
        if let Some(a) = &assinante {
            v.fields.push(campo("assinante", a.clone(), Some("nome comum (CN) do certificado".into())));
        }
        if let Some(e) = &emissor {
            v.fields.push(campo("emissor_certificado", e.clone(), None));
        }
        if let Some(n) = &s.cert_serial_number {
            v.fields.push(campo("numero_serie", n.clone(), None));
        }
        if let Some(a) = &s.alg {
            v.fields.push(campo("algoritmo", a.to_string(), None));
        }
        let data = match &s.time {
            Some(t) => campo("data_assinatura", t.clone(), Some("do carimbo de tempo (TSA)".into())),
            None => campo("data_assinatura", "sem carimbo de tempo".into(), None),
        };
        v.fields.push(data);
    }

    if let Some(m) = manifesto {
        if let Some(l) = m.label() {
            v.fields.push(campo("manifesto_ativo", l.to_string(), None));
        }
        let mut geradores: Vec<String> = m.claim_generator().map(str::to_string).into_iter().collect();
        for g in m.claim_generator_info.iter().flatten() {
            let t = match &g.version {
                Some(ver) => format!("{} {ver}", g.name),
                None => g.name.clone(),
            };
            if !geradores.contains(&t) {
                geradores.push(t);
            }
        }
        if !geradores.is_empty() {
            v.fields.push(campo("gerador", geradores.join(" | "), Some("claim_generator declarado".into())));
        }
        let mut acoes: Vec<String> = Vec::new();
        for a in m.assertions().iter().filter(|a| a.label().starts_with("c2pa.actions")) {
            let Ok(val) = a.value() else { continue };
            for x in val.get("actions").and_then(|x| x.as_array()).into_iter().flatten() {
                if let Some(nome) = x.get("action").and_then(|n| n.as_str()) {
                    if acoes.len() < MAX_ACOES && !acoes.iter().any(|y| y == nome) {
                        acoes.push(nome.to_string());
                    }
                }
            }
        }
        if !acoes.is_empty() {
            v.fields.push(campo("acoes", acoes.join(", "), Some("ações declaradas no manifesto ativo".into())));
        }
    }

    for (tipo, lista) in [("sucesso", &sucesso), ("informativo", &info), ("falha", &falha)] {
        for (c, e) in lista.iter().take(MAX_CODIGOS) {
            v.fields.push(campo("codigo", c.clone(), Some(if e.is_empty() { tipo.to_string() } else { format!("{tipo}: {e}") })));
        }
    }

    // Diagnósticos.
    let lista = |p: &dyn Fn(&str) -> bool| falha.iter().filter(|(c, _)| p(c)).map(|(c, _)| c.as_str()).collect::<Vec<_>>().join(", ");
    if assinatura_falha {
        diags.push(diag(
            Severity::Warning,
            "C2PA-ASSINATURA-NAO-CONFERE",
            format!("A assinatura da credencial C2PA não confere com a declaração ({}): indício de que o manifesto foi modificado depois de assinado.", lista(&|c| c.starts_with("claimSignature."))),
        ));
    }
    if !falhas_vinculo.is_empty() {
        diags.push(diag(
            Severity::Warning,
            "C2PA-HASH-NAO-CONFERE",
            format!("O hash registrado na credencial C2PA ({}) não confere com o conteúdo atual: indício de que o arquivo mudou depois da assinatura.", asserc.join(", ")),
        ));
    }
    let outras = lista(&|c| !falha_neutra(c) && vinculo(c).is_none() && !(c == "claimSignature.mismatch" || c == "claimSignature.missing"));
    if !outras.is_empty() {
        diags.push(diag(Severity::Warning, "C2PA-VALIDACAO-FALHA", format!("A validação da credencial C2PA apontou falha(s): {outras}.")));
    }
    let quem = match (&assinante, &emissor) {
        (Some(a), Some(e)) => format!(" (assinante declarado: {a}; emissor: {e})"),
        (Some(a), None) => format!(" (assinante declarado: {a})"),
        _ => String::new(),
    };
    let integra = estado != ValidationState::Invalid && !assinatura_falha && falhas_vinculo.is_empty() && outras.is_empty();
    if integra {
        diags.push(diag(
            Severity::Info,
            "C2PA-CREDENCIAL-VALIDA",
            format!("O manifesto ativo da credencial C2PA é criptograficamente íntegro: a assinatura e o vínculo com o conteúdo conferem{quem}. Os manifestos dos ingredientes (arquivos de origem) não foram validados. A credencial atesta o que o gerador declarou, não a veracidade do conteúdo."),
        ));
    } else if diags.is_empty() {
        diags.push(diag(Severity::Warning, "C2PA-VALIDACAO-FALHA", "A credencial C2PA não foi considerada válida pelo SDK; veja os códigos de validação.".into()));
    }
    if !confiavel {
        diags.push(diag(
            Severity::Info,
            "C2PA-ASSINANTE-NAO-VERIFICADO",
            format!("Assinante da credencial C2PA não verificado contra lista de confiança{quem}: a identidade declarada no certificado não foi confirmada."),
        ));
    }
    no.children.push(v);
    fechar(f, diags);
}

fn fechar(f: &mut ParsedFile, diags: Vec<Diagnostic>) {
    f.diagnostics.extend(diags);
    f.diagnostics.sort_by_key(|d| d.offset);
    f.finalize();
}

#[cfg(test)]
mod tests {
    use super::*;
    use c2pa::{Builder, EphemeralSigner};

    /// JPEG mínimo (SOI, APP0, SOS com poucos bytes de dados, EOI).
    fn jpeg() -> Vec<u8> {
        [
            &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0][..],
            &[0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0x12, 0x34, 0x56, 0xFF, 0xD9],
        ]
        .concat()
    }

    /// Assina `midia` com certificado efêmero (gerado na hora, fora de qualquer lista de confiança).
    fn assinar(midia: &[u8], mime: &str) -> Vec<u8> {
        let signer = EphemeralSigner::new("vfsa.teste").unwrap();
        let def = r#"{"claim_generator_info":[{"name":"VFSA teste","version":"1"}],
            "assertions":[{"label":"c2pa.actions","data":{"actions":[{"action":"c2pa.created",
            "digitalSourceType":"http://cv.iptc.org/newscodes/digitalsourcetype/digitalCapture"},{"action":"c2pa.cropped"}]}}]}"#;
        let mut b = Builder::from_context(Context::new()).with_definition(def).unwrap();
        let mut out = Cursor::new(Vec::new());
        b.sign(&signer, mime, &mut Cursor::new(midia), &mut out).unwrap();
        out.into_inner()
    }

    fn validacao(f: &ParsedFile) -> Option<&Node> {
        fn busca(nos: &[Node]) -> Option<&Node> {
            nos.iter().find_map(|n| if n.name == "Validação C2PA" { Some(n) } else { busca(&n.children) })
        }
        busca(&f.root)
    }

    fn txt(n: &Node, c: &str) -> String {
        n.field(c).unwrap().value.to_string()
    }

    fn codigos(f: &ParsedFile) -> Vec<&str> {
        f.diagnostics.iter().filter(|d| d.code.starts_with("C2PA-")).map(|d| d.code.as_str()).collect()
    }

    #[test]
    fn credencial_valida() {
        let a = assinar(&jpeg(), "image/jpeg");
        let f = crate::parse(&a);
        let v = validacao(&f).expect("nó de validação");
        assert!(v.path.ends_with("C2PA/Validação C2PA"), "{}", v.path);
        assert_eq!(txt(v, "estado"), "válida");
        assert_eq!(txt(v, "assinatura"), "confere");
        assert_eq!(txt(v, "vinculo_conteudo"), "confere");
        assert_eq!(v.field("vinculo_conteudo").unwrap().note.as_deref(), Some("c2pa.hash.data"));
        assert!(txt(v, "cadeia").starts_with("2 certificado(s); assinante não verificado"));
        assert_eq!(txt(v, "assinante"), "vfsa.teste");
        assert_eq!(txt(v, "gerador"), "VFSA teste 1");
        assert_eq!(txt(v, "acoes"), "c2pa.created, c2pa.cropped");
        assert_eq!(txt(v, "data_assinatura"), "sem carimbo de tempo");
        assert!(v.fields.iter().any(|c| c.name == "codigo" && c.value.to_string() == "claimSignature.validated"));
        assert_eq!(codigos(&f), ["C2PA-CREDENCIAL-VALIDA", "C2PA-ASSINANTE-NAO-VERIFICADO"]);
        assert!(f.diagnostics.iter().all(|d| d.severity != Severity::Warning || !d.code.starts_with("C2PA")));
    }

    #[test]
    fn conteudo_alterado_depois_da_assinatura() {
        let mut a = assinar(&jpeg(), "image/jpeg");
        let n = a.len();
        a[n - 4] ^= 0xFF; // dado da imagem, fora do manifesto
        let f = crate::parse(&a);
        let v = validacao(&f).unwrap();
        assert_eq!(txt(v, "estado"), "inválida");
        assert_eq!(txt(v, "assinatura"), "confere");
        assert_eq!(txt(v, "vinculo_conteudo"), "não confere");
        assert!(v.fields.iter().any(|c| c.name == "codigo" && c.value.to_string() == "assertion.dataHash.mismatch"));
        assert_eq!(codigos(&f), ["C2PA-HASH-NAO-CONFERE", "C2PA-ASSINANTE-NAO-VERIFICADO"]);
        assert_eq!(f.diagnostics.iter().find(|d| d.code == "C2PA-HASH-NAO-CONFERE").unwrap().severity, Severity::Warning);
    }

    #[test]
    fn declaracao_alterada_depois_da_assinatura() {
        let mut a = assinar(&jpeg(), "image/jpeg");
        let i = a.windows(10).position(|w| w == b"VFSA teste").unwrap();
        a[i] = b'X';
        let f = crate::parse(&a);
        let v = validacao(&f).unwrap();
        assert_eq!(txt(v, "assinatura"), "não confere");
        assert!(codigos(&f).contains(&"C2PA-ASSINATURA-NAO-CONFERE"));
        assert!(!codigos(&f).contains(&"C2PA-CREDENCIAL-VALIDA"));
    }

    #[test]
    fn isobmff_valido_e_alterado() {
        let caixa = |t: &[u8; 4], c: &[u8]| [&((c.len() + 8) as u32).to_be_bytes()[..], t, c].concat();
        let mut mvhd = vec![0u8; 100];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd[20..24].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        mvhd[24..26].copy_from_slice(&0x0100u16.to_be_bytes());
        let mp4 = [caixa(b"ftyp", b"isom\0\0\x02\0isommp41"), caixa(b"moov", &caixa(b"mvhd", &mvhd)), caixa(b"mdat", &[1, 2, 3, 4, 5, 6, 7, 8])].concat();
        let mut a = assinar(&mp4, "video/mp4");
        let f = crate::parse(&a);
        let v = validacao(&f).expect("nó de validação");
        assert_eq!(txt(v, "estado"), "válida");
        assert_eq!(v.field("vinculo_conteudo").unwrap().note.as_deref(), Some("c2pa.hash.bmff"));
        assert_eq!(codigos(&f), ["C2PA-CREDENCIAL-VALIDA", "C2PA-ASSINANTE-NAO-VERIFICADO"]);
        let n = a.len();
        a[n - 2] ^= 0xFF; // dentro do mdat
        let f = crate::parse(&a);
        assert_eq!(txt(validacao(&f).unwrap(), "vinculo_conteudo"), "não confere");
        assert!(codigos(&f).contains(&"C2PA-HASH-NAO-CONFERE"));
    }

    #[test]
    fn sem_credencial_sem_no() {
        let f = crate::parse(&jpeg());
        assert!(validacao(&f).is_none());
        assert!(codigos(&f).is_empty());
    }

    #[test]
    fn tolerante_a_corrupcao() {
        let a = assinar(&jpeg(), "image/jpeg");
        let inicio = std::time::Instant::now();
        for k in (0..a.len()).step_by(7) {
            let mut b = a.clone();
            b[k] ^= 0xFF;
            let _ = crate::parse(&b);
        }
        for k in (0..a.len()).step_by(97) {
            let _ = crate::parse(&a[..k]);
        }
        assert!(inicio.elapsed() < std::time::Duration::from_secs(60), "{:?}", inicio.elapsed());
    }
}
