//! Lógica pura (sem egui) do painel "Perfis" e do painel "MediaInfo":
//! achatamento e filtro da árvore de resultados, estado pior, contagens,
//! filtro de fatos e carga de perfis. Testável isoladamente.

use std::collections::HashSet;
use std::path::Path;

use vfsa_core::MediaFacts;
use vfsa_rules::{Estado, Perfil, Resultado};

/// Ordem dos estados no filtro e nos contadores (do mais grave ao neutro).
pub const ESTADOS: [Estado; 5] = [Estado::Falha, Estado::Aviso, Estado::Info, Estado::Passa, Estado::NaoAplicavel];

pub fn indice_estado(e: Estado) -> usize {
    ESTADOS.iter().position(|x| *x == e).unwrap_or(4)
}

/// Nome do estado na interface: fonte única, a mesma do módulo de lote.
pub use vfsa_batch::rotulo_estado;

/// Valor de uma evidência para exibição curta: o trecho entre o primeiro par
/// de aspas duplas; sem aspas, o texto inteiro.
pub fn valor_da_evidencia(texto: &str) -> &str {
    if let Some(ini) = texto.find('"') {
        if let Some(len) = texto[ini + 1..].find('"') {
            return &texto[ini + 1..ini + 1 + len];
        }
    }
    texto
}

/// Primeiro valor encontrado por uma regra com observação, indício ou falha,
/// cortado em `max` caracteres, para mostrar ao lado do nome da regra.
pub fn resumo_do_achado(r: &Resultado, max: usize) -> Option<String> {
    if !matches!(r.estado, Estado::Info | Estado::Aviso | Estado::Falha) || !r.filhos.is_empty() {
        return None;
    }
    let v = valor_da_evidencia(r.evidencias.first()?.texto.as_str()).trim();
    if v.is_empty() {
        return None;
    }
    if v.chars().count() > max {
        Some(format!("{}…", v.chars().take(max).collect::<String>()))
    } else {
        Some(v.to_string())
    }
}

// ---------------------------------------------------------------------------
// Resultados por documento
// ---------------------------------------------------------------------------

/// Identifica um nó da árvore de resultados: id do perfil + índices de filhos.
pub type ChaveNo = (u64, Vec<u32>);

/// Como uma linha é exibida: com o seu estado ou como alternativa neutra de
/// um grupo "ou" já satisfeito por outra regra.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exibicao {
    Estado(Estado),
    Alternativa,
}

impl Exibicao {
    /// Estado usado pelo filtro (alternativas contam como "não aplicável").
    pub fn para_filtro(self) -> Estado {
        match self {
            Exibicao::Estado(e) => e,
            Exibicao::Alternativa => Estado::NaoAplicavel,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Linha {
    pub chave: ChaveNo,
    pub profundidade: u16,
    pub tem_filhos: bool,
    pub aberta: bool,
    pub exibicao: Exibicao,
}

/// Exibição de um resultado; `alternativa` indica que ele pertence a um grupo
/// "ou" satisfeito (como na CLI: o que não passou ali não é achado).
fn exibicao(r: &Resultado, alternativa: bool) -> Exibicao {
    if alternativa && r.estado != Estado::Passa {
        Exibicao::Alternativa
    } else {
        Exibicao::Estado(r.estado)
    }
}

fn filho_em_alternativa(r: &Resultado, alternativa: bool) -> bool {
    alternativa || (r.alternativas && r.estado == Estado::Passa)
}

fn aparece(r: &Resultado, alternativa: bool, filtro: &[bool; 5]) -> bool {
    if filtro[indice_estado(exibicao(r, alternativa).para_filtro())] {
        return true;
    }
    let alt = filho_em_alternativa(r, alternativa);
    r.filhos.iter().any(|f| aparece(f, alt, filtro))
}

/// Linhas visíveis (perfil → grupos → regras), respeitando expansão e filtro.
/// Um nó que não passa no filtro permanece se algum descendente passar.
pub fn achatar(perfis: &[(u64, &Resultado)], expandidos: &HashSet<ChaveNo>, filtro: &[bool; 5]) -> Vec<Linha> {
    fn rec(
        r: &Resultado,
        alternativa: bool,
        chave: &mut ChaveNo,
        prof: u16,
        expandidos: &HashSet<ChaveNo>,
        filtro: &[bool; 5],
        out: &mut Vec<Linha>,
    ) {
        if !aparece(r, alternativa, filtro) {
            return;
        }
        let aberta = expandidos.contains(chave);
        out.push(Linha {
            chave: chave.clone(),
            profundidade: prof,
            tem_filhos: !r.filhos.is_empty(),
            aberta,
            exibicao: exibicao(r, alternativa),
        });
        if aberta {
            let alt = filho_em_alternativa(r, alternativa);
            for (i, f) in r.filhos.iter().enumerate() {
                chave.1.push(i as u32);
                rec(f, alt, chave, prof.saturating_add(1), expandidos, filtro, out);
                chave.1.pop();
            }
        }
    }
    let mut out = Vec::new();
    for (id, r) in perfis {
        rec(r, false, &mut (*id, Vec::new()), 0, expandidos, filtro, &mut out);
    }
    out
}

/// Resolve a chave nos resultados do documento.
pub fn resolver<'a>(resultados: &'a [(u64, Resultado)], chave: &ChaveNo) -> Option<&'a Resultado> {
    let mut r = &resultados.iter().find(|(id, _)| *id == chave.0)?.1;
    for &i in &chave.1 {
        r = r.filhos.get(i as usize)?;
    }
    Some(r)
}

/// Se o nó está dentro de um grupo "ou" satisfeito (para exibir o detalhe como alternativa).
pub fn e_alternativa(resultados: &[(u64, Resultado)], chave: &ChaveNo) -> bool {
    let Some((_, raiz)) = resultados.iter().find(|(id, _)| *id == chave.0) else { return false };
    let mut r = raiz;
    let mut alt = false;
    for &i in &chave.1 {
        alt = filho_em_alternativa(r, alt);
        match r.filhos.get(i as usize) {
            Some(f) => r = f,
            None => return false,
        }
    }
    alt
}

/// Marca como expandidos todos os nós com filhos de um resultado.
pub fn expandir_todos(id: u64, r: &Resultado, out: &mut HashSet<ChaveNo>) {
    fn rec(r: &Resultado, chave: &mut ChaveNo, out: &mut HashSet<ChaveNo>) {
        if r.filhos.is_empty() {
            return;
        }
        out.insert(chave.clone());
        for (i, f) in r.filhos.iter().enumerate() {
            chave.1.push(i as u32);
            rec(f, chave, out);
            chave.1.pop();
        }
    }
    rec(r, &mut (id, Vec::new()), out);
}

/// Contagem de regras por estado (ordem de `ESTADOS`) somada sobre os perfis.
pub fn contagens<'a>(perfis: impl IntoIterator<Item = &'a Resultado>) -> [usize; 5] {
    let mut c = [0; 5];
    for r in perfis {
        for (i, e) in ESTADOS.iter().enumerate() {
            c[i] += r.contar(*e);
        }
    }
    c
}

/// Contagens somadas só sobre os perfis cujo id está em `ativos`.
pub fn contagens_ativas(resultados: &[(u64, Resultado)], ativos: &[u64]) -> [usize; 5] {
    contagens(resultados.iter().filter(|(id, _)| ativos.contains(id)).map(|(_, r)| r))
}

/// Pior estado entre as contagens: Falha > Aviso > Info > Passa; `None` se
/// nada foi aplicável (só "não aplicável" ou nada).
pub fn pior_estado(c: &[usize; 5]) -> Option<Estado> {
    [Estado::Falha, Estado::Aviso, Estado::Info, Estado::Passa].into_iter().find(|e| c[indice_estado(*e)] > 0)
}

/// Resumo para dica de ferramenta, ex.: "1 falha(s), 4 indício(s), 10 sem achado".
pub fn resumo_contagens(c: &[usize; 5]) -> String {
    let partes: Vec<String> = [
        (0, "falha(s)"),
        (1, "indício(s)"),
        (2, "observação(ões)"),
        (3, "sem achado"),
        (4, "não avaliada(s)"),
    ]
    .iter()
    .filter(|(i, _)| c[*i] > 0)
    .map(|(i, t)| format!("{} {t}", c[*i]))
    .collect();
    if partes.is_empty() {
        "Nenhuma regra avaliada.".to_string()
    } else {
        partes.join(", ")
    }
}

// ---------------------------------------------------------------------------
// MediaInfo
// ---------------------------------------------------------------------------

/// "MediaInfoLib - v26.10" -> "26.10".
pub fn versao_curta(v: &str) -> String {
    let ultimo = v.split_whitespace().last().unwrap_or("");
    ultimo.strip_prefix('v').unwrap_or(ultimo).to_string()
}

/// Rótulo da trilha, ex.: `Video[1]`.
pub fn rotulo_trilha(kind: &str, index: u32) -> String {
    format!("{kind}[{index}]")
}

/// Pares (trilha, campo) cujo nome ou valor contém a consulta (sem distinguir maiúsculas).
/// Consulta vazia: todos.
pub fn filtrar_fatos(fatos: &MediaFacts, consulta: &str) -> Vec<(u32, u32)> {
    let q = consulta.trim().to_lowercase();
    let mut out = Vec::new();
    for (t, trilha) in fatos.tracks.iter().enumerate() {
        for (f, (nome, valor)) in trilha.fields.iter().enumerate() {
            if q.is_empty() || nome.to_lowercase().contains(&q) || valor.to_lowercase().contains(&q) {
                out.push((t as u32, f as u32));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Perfis
// ---------------------------------------------------------------------------

/// Lê um perfil do disco; o formato vem da extensão (.xml = política MediaConch).
/// O erro já traz o caminho e o motivo completos.
pub fn carregar_perfil(caminho: &Path) -> Result<Perfil, String> {
    let texto = std::fs::read_to_string(caminho)
        .map_err(|e| format!("Não foi possível ler o perfil '{}': {e}", caminho.display()))?;
    let xml = caminho.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml"));
    let r = if xml { vfsa_rules::mediaconch::importar(&texto) } else { Perfil::de_yaml(&texto) };
    r.map_err(|e| format!("Perfil '{}': {e}", caminho.display()))
}

#[cfg(test)]
mod testes {
    use super::*;
    use vfsa_core::Track;

    fn folha(nome: &str, estado: Estado) -> Resultado {
        Resultado {
            nome: nome.into(),
            descricao: String::new(),
            estado,
            resultado: String::new(),
            detalhe: String::new(),
            evidencias: vec![],
            filhos: vec![],
            alternativas: false,
        }
    }

    #[test]
    fn valor_da_evidencia_entre_aspas() {
        assert_eq!(valor_da_evidencia(r#""Bandicut 2024 v3.8.6" em moov/udta/©too/data@value"#), "Bandicut 2024 v3.8.6");
        assert_eq!(valor_da_evidencia("sem aspas aqui"), "sem aspas aqui");
        assert_eq!(valor_da_evidencia("aspa \"solta"), "aspa \"solta");
        assert_eq!(valor_da_evidencia("\"\" vazio"), "");
    }

    #[test]
    fn resumo_do_achado_so_para_achados() {
        let mut r = folha("Editor", Estado::Aviso);
        r.evidencias = vec![vfsa_rules::Evidencia { texto: r#""Bandicut 2024 v3.8.6 muito longo" em x"#.into(), offset: None, tamanho: None }];
        assert_eq!(resumo_do_achado(&r, 12).as_deref(), Some("Bandicut 202…"));
        assert_eq!(resumo_do_achado(&r, 80).as_deref(), Some("Bandicut 2024 v3.8.6 muito longo"));
        r.estado = Estado::Passa;
        assert_eq!(resumo_do_achado(&r, 80), None);
        r.estado = Estado::Falha;
        r.evidencias.clear();
        assert_eq!(resumo_do_achado(&r, 80), None);
    }

    fn grupo(nome: &str, estado: Estado, ou: bool, filhos: Vec<Resultado>) -> Resultado {
        Resultado { filhos, alternativas: ou, ..folha(nome, estado) }
    }

    /// perfil{ g{ a(Falha), b(Passa) }, ou(Passa){ x(Passa), y(Falha) }, c(NaoAplicavel) }
    fn exemplo() -> Resultado {
        grupo(
            "perfil",
            Estado::Falha,
            false,
            vec![
                grupo("g", Estado::Falha, false, vec![folha("a", Estado::Falha), folha("b", Estado::Passa)]),
                grupo("ou", Estado::Passa, true, vec![folha("x", Estado::Passa), folha("y", Estado::Falha)]),
                folha("c", Estado::NaoAplicavel),
            ],
        )
    }

    fn todos() -> [bool; 5] {
        [true; 5]
    }

    fn expandido(r: &Resultado) -> HashSet<ChaveNo> {
        let mut s = HashSet::new();
        expandir_todos(1, r, &mut s);
        s
    }

    #[test]
    fn achatamento_respeita_expansao() {
        let r = exemplo();
        let fechado = achatar(&[(1, &r)], &HashSet::new(), &todos());
        assert_eq!(fechado.len(), 1);
        assert!(fechado[0].tem_filhos && !fechado[0].aberta);
        let aberto = achatar(&[(1, &r)], &expandido(&r), &todos());
        // perfil, g, a, b, ou, x, y, c
        assert_eq!(aberto.len(), 8);
        assert_eq!(aberto[2].chave, (1, vec![0, 0]));
        assert_eq!(aberto[2].profundidade, 2);
    }

    #[test]
    fn alternativas_nao_satisfeitas_sao_neutras() {
        let r = exemplo();
        let l = achatar(&[(1, &r)], &expandido(&r), &todos());
        assert_eq!(l[5].exibicao, Exibicao::Estado(Estado::Passa)); // x
        assert_eq!(l[6].exibicao, Exibicao::Alternativa); // y falhou, mas é alternativa
        assert_eq!(l[2].exibicao, Exibicao::Estado(Estado::Falha)); // a, fora de grupo "ou"
        assert!(e_alternativa(&[(1, r.clone())], &(1, vec![1, 1])));
        assert!(!e_alternativa(&[(1, r)], &(1, vec![0, 0])));
    }

    #[test]
    fn grupo_ou_nao_satisfeito_mostra_falhas() {
        let r = grupo("p", Estado::Falha, false, vec![grupo("ou", Estado::Falha, true, vec![folha("x", Estado::Falha)])]);
        let l = achatar(&[(1, &r)], &expandido(&r), &todos());
        assert_eq!(l[2].exibicao, Exibicao::Estado(Estado::Falha));
    }

    #[test]
    fn filtro_mantem_ancestrais_de_achados() {
        let r = exemplo();
        let mut f = [false; 5];
        f[indice_estado(Estado::Falha)] = true;
        let l = achatar(&[(1, &r)], &expandido(&r), &f);
        let chaves: Vec<_> = l.iter().map(|x| x.chave.1.clone()).collect();
        // perfil, g, a (falha); "ou" e "y" não: y é alternativa (neutra), x passa.
        assert_eq!(chaves, vec![vec![], vec![0], vec![0, 0]]);
        // Só "não aplicável": perfil (ancestral), alternativa y e c.
        let mut f = [false; 5];
        f[indice_estado(Estado::NaoAplicavel)] = true;
        let l = achatar(&[(1, &r)], &expandido(&r), &f);
        let chaves: Vec<_> = l.iter().map(|x| x.chave.1.clone()).collect();
        assert_eq!(chaves, vec![vec![], vec![1], vec![1, 1], vec![2]]);
        // Nada marcado: nada aparece.
        assert!(achatar(&[(1, &r)], &expandido(&r), &[false; 5]).is_empty());
    }

    #[test]
    fn perfil_nao_aplicavel_sem_filhos() {
        let r = folha("p", Estado::NaoAplicavel);
        let l = achatar(&[(7, &r)], &HashSet::new(), &todos());
        assert_eq!(l.len(), 1);
        assert!(!l[0].tem_filhos);
        assert_eq!(l[0].exibicao, Exibicao::Estado(Estado::NaoAplicavel));
    }

    #[test]
    fn resolve_chaves() {
        let rs = vec![(1, exemplo()), (2, folha("outro", Estado::Passa))];
        assert_eq!(resolver(&rs, &(1, vec![1, 0])).unwrap().nome, "x");
        assert_eq!(resolver(&rs, &(2, vec![])).unwrap().nome, "outro");
        assert!(resolver(&rs, &(1, vec![9])).is_none());
        assert!(resolver(&rs, &(3, vec![])).is_none());
    }

    #[test]
    fn contagens_e_pior_estado() {
        let r = exemplo();
        let c = contagens([&r]);
        // folhas: a falha, b passa, ou(1 regra, passa), c n/a
        assert_eq!(c, [1, 0, 0, 2, 1]);
        assert_eq!(pior_estado(&c), Some(Estado::Falha));
        assert_eq!(pior_estado(&[0, 1, 3, 0, 0]), Some(Estado::Aviso));
        assert_eq!(pior_estado(&[0, 0, 2, 5, 0]), Some(Estado::Info));
        assert_eq!(pior_estado(&[0, 0, 0, 5, 0]), Some(Estado::Passa));
        assert_eq!(pior_estado(&[0, 0, 0, 0, 4]), None);
        assert_eq!(pior_estado(&[0; 5]), None);
        assert_eq!(resumo_contagens(&[0; 5]), "Nenhuma regra avaliada.");
        assert_eq!(resumo_contagens(&[1, 0, 2, 0, 0]), "1 falha(s), 2 observação(ões)");
    }

    #[test]
    fn versao_do_mediainfo() {
        assert_eq!(versao_curta("MediaInfoLib - v26.10"), "26.10");
        assert_eq!(versao_curta("26.10"), "26.10");
        assert_eq!(versao_curta(""), "");
    }

    #[test]
    fn filtro_de_fatos() {
        let f = MediaFacts {
            library_version: String::new(),
            tracks: vec![
                Track { kind: "General".into(), index: 1, fields: vec![("Format".into(), "MPEG-4".into())] },
                Track {
                    kind: "Video".into(),
                    index: 1,
                    fields: vec![("Format".into(), "AVC".into()), ("Height".into(), "720".into())],
                },
            ],
        };
        assert_eq!(filtrar_fatos(&f, "").len(), 3);
        assert_eq!(filtrar_fatos(&f, "  "), filtrar_fatos(&f, ""));
        assert_eq!(filtrar_fatos(&f, "FORMAT"), vec![(0, 0), (1, 0)]);
        assert_eq!(filtrar_fatos(&f, "avc"), vec![(1, 0)]);
        assert_eq!(filtrar_fatos(&f, "720"), vec![(1, 1)]);
        assert!(filtrar_fatos(&f, "zzz").is_empty());
        assert_eq!(rotulo_trilha("Video", 1), "Video[1]");
    }

    #[test]
    fn carga_de_perfil_com_erro_traz_caminho() {
        let e = carregar_perfil(Path::new("inexistente-vfsa.yaml")).unwrap_err();
        assert!(e.contains("inexistente-vfsa.yaml"));
    }
}
