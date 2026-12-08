//! Análise em lote e caso pericial.
//!
//! - `Motor`: analisa um arquivo por inteiro (hashes, estrutura, MediaInfo,
//!   perfis, assinatura estrutural e proximidade com referências).
//! - `Caso`: pasta com `caso.sqlite`, que guarda os itens, as análises e um
//!   log de auditoria. As análises são reaproveitadas enquanto o arquivo (pelo
//!   SHA-256), a versão do programa, os perfis e as referências não mudarem.
//! - `executar`: processa uma lista de arquivos em paralelo.
//!
//! Os arquivos analisados são sempre abertos somente para leitura.

pub mod assinatura;
mod caso;
pub mod comparar;
pub mod datas;
mod figuras;
pub mod grupo;
pub mod reconferir;
pub mod saida;
pub mod util;

pub use assinatura::{Assinatura, Exemplar, Proximidade, Referencia, Similaridade};
pub use caso::{anotacoes_do_json, Anotacao, Caso, Evento, GrupoDuplicado, Meta};
pub use datas::{DataRegistrada, DatasDoSistema, Incoerencia, LinhaDoTempo};
pub use figuras::{Figura, MAX_PONTOS};
pub use grupo::ComparacaoDeGrupo;
pub use reconferir::{reconferir, Reconferencia};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use vfsa_core::{Evidence, Severity};
use vfsa_mediainfo::MediaInfo;
use vfsa_rules::{avaliar, Documento, Estado, Perfil, Resultado};

pub const VERSAO: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, PartialEq)]
pub struct Erro(pub String);

impl fmt::Display for Erro {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Erro {}

/// Tudo o que o VFSA apurou sobre um arquivo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Analise {
    pub caminho: String,
    pub nome: String,
    pub tamanho: u64,
    /// Hash principal do arquivo. Vazio em análises gravadas por versões antigas.
    #[serde(default)]
    pub sha512: String,
    pub sha256: String,
    pub md5: String,
    /// Formato estrutural reconhecido ("ISO-BMFF", "RIFF", "Ogg", "desconhecido").
    pub formato: String,
    /// Versão da MediaInfoLib usada, ou o motivo de não ter sido usada.
    pub mediainfo: String,
    /// Metadados principais, por nome de coluna (ver `COLUNAS_RESUMO`).
    pub resumo: BTreeMap<String, String>,
    /// Diagnósticos do parser estrutural, por severidade.
    pub erros: usize,
    pub avisos: usize,
    pub infos: usize,
    /// Um resultado por perfil aplicado.
    pub perfis: Vec<Resultado>,
    pub assinatura: Assinatura,
    /// Identificador da estrutura: igual para arquivos com a mesma sequência de nós.
    pub grupo: String,
    /// Referências de origem, da mais para a menos parecida.
    pub origem: Vec<Proximidade>,
    /// Preenchido quando o arquivo não pôde ser lido.
    pub erro: Option<String>,
    pub analisado_em: String,
    /// Identifica as condições da análise (programa, perfis, referências).
    pub chave: String,
}

impl Analise {
    /// Pior estado entre os perfis aplicáveis; `None` se nenhum se aplica.
    pub fn pior_estado(&self) -> Option<Estado> {
        let ordem = |e: Estado| match e {
            Estado::NaoAplicavel => 0,
            Estado::Passa => 1,
            Estado::Info => 2,
            Estado::Aviso => 3,
            Estado::Falha => 4,
        };
        self.perfis.iter().map(|p| p.estado).filter(|e| *e != Estado::NaoAplicavel).max_by_key(|e| ordem(*e))
    }
}

/// Colunas do resumo: (nome da coluna, tipo de trilha, campo do MediaInfo).
pub const COLUNAS_RESUMO: &[(&str, &str, &str)] = &[
    ("Contêiner", "General", "Format"),
    ("Duração (s)", "General", "Duration"),
    ("Taxa de bits", "General", "OverallBitRate"),
    ("Aplicativo", "General", "Encoded_Application"),
    ("Biblioteca", "General", "Encoded_Library"),
    ("Data de codificação", "General", "Encoded_Date"),
    ("Data de marcação", "General", "Tagged_Date"),
    ("Vídeo", "Video", "Format"),
    ("Largura", "Video", "Width"),
    ("Altura", "Video", "Height"),
    ("Quadros/s", "Video", "FrameRate"),
    ("Áudio", "Audio", "Format"),
    ("Taxa de amostragem", "Audio", "SamplingRate"),
    ("Canais", "Audio", "Channels"),
];

pub struct Motor {
    pub perfis: Vec<Perfil>,
    pub mediainfo: Option<Arc<MediaInfo>>,
    pub referencias: Vec<Referencia>,
}

impl Motor {
    /// Muda sempre que algo capaz de alterar o resultado de uma análise muda.
    pub fn chave(&self) -> String {
        let mut partes = vec![format!("vfsa {VERSAO}"), "hashes sha512+sha256+md5".to_string()];
        partes.push(self.mediainfo.as_ref().map_or("sem mediainfo".into(), |m| m.version.clone()));
        // O conteúdo entra na chave: o editor de perfis pode mudar regras sem mudar a versão.
        // A forma de depuração é estável e existe também para perfis importados do MediaConch.
        partes.extend(self.perfis.iter().map(|p| format!("perfil {} {} {}", p.nome, p.versao, util::sha256_hex(format!("{p:?}").as_bytes()))));
        for r in &self.referencias {
            let exemplares: Vec<&str> = r.exemplares.iter().map(|e| e.sha256.as_str()).collect();
            partes.push(format!("ref {} {}", r.nome, exemplares.join(",")));
        }
        util::sha256_hex(partes.join("\n").as_bytes())
    }

    /// Analisa um arquivo. Nunca falha: problemas de leitura ficam em `erro`.
    pub fn analisar(&self, caminho: &Path) -> Analise {
        let caminho = &normalizar(caminho);
        match Evidence::open(caminho) {
            Ok(ev) => {
                let h = util::hashes(ev.bytes());
                self.analisar_aberto(&ev, h)
            }
            Err(e) => self.falha(caminho, format!("Não foi possível abrir: {e}")),
        }
    }

    fn falha(&self, caminho: &Path, erro: String) -> Analise {
        Analise {
            caminho: caminho.display().to_string(),
            nome: nome_de(caminho),
            tamanho: 0,
            sha512: String::new(),
            sha256: String::new(),
            md5: String::new(),
            formato: String::new(),
            mediainfo: String::new(),
            resumo: BTreeMap::new(),
            erros: 0,
            avisos: 0,
            infos: 0,
            perfis: Vec::new(),
            assinatura: Assinatura::default(),
            grupo: String::new(),
            origem: Vec::new(),
            erro: Some(erro),
            analisado_em: util::agora_utc(),
            chave: self.chave(),
        }
    }

    fn analisar_aberto(&self, ev: &Evidence, h: util::Hashes) -> Analise {
        self.analisar_com_datas(ev, h).0
    }

    /// A análise e as datas declaradas dentro do arquivo (sem as do sistema de arquivos).
    fn analisar_com_datas(&self, ev: &Evidence, h: util::Hashes) -> (Analise, Vec<DataRegistrada>) {
        let estrutura = vfsa_core::parse(ev.bytes());
        let datas = datas::datas_internas(&estrutura);
        (self.analisar_estrutura(ev, h, &estrutura), datas)
    }

    fn analisar_estrutura(&self, ev: &Evidence, h: util::Hashes, estrutura: &vfsa_core::ParsedFile) -> Analise {
        let (fatos, mediainfo) = match &self.mediainfo {
            Some(m) => match m.analyze(&ev.path) {
                Ok(r) => (Some(r.facts), m.version.clone()),
                Err(e) => (None, e.to_string()),
            },
            None => (None, "não disponível".to_string()),
        };
        let mut resumo = BTreeMap::new();
        if let Some(f) = &fatos {
            for (coluna, trilha, campo) in COLUNAS_RESUMO {
                if let Some(v) = f.tracks_of(trilha, Some(1)).next().and_then(|t| t.get(campo)) {
                    resumo.insert(coluna.to_string(), v.to_string());
                }
            }
        }
        let doc = Documento { arquivo: &estrutura, fatos: fatos.as_ref() };
        let conta = |s: Severity| estrutura.diagnostics.iter().filter(|d| d.severity == s).count();
        let assinatura = assinatura::extrair(&estrutura);
        Analise {
            caminho: ev.path.display().to_string(),
            nome: nome_de(&ev.path),
            tamanho: estrutura.size,
            sha512: h.sha512,
            sha256: h.sha256,
            md5: h.md5,
            formato: estrutura.format.clone(),
            mediainfo,
            resumo,
            erros: conta(Severity::Error),
            avisos: conta(Severity::Warning),
            infos: conta(Severity::Info),
            perfis: self.perfis.iter().map(|p| avaliar(p, &doc)).collect(),
            // Sem estrutura reconhecida não há grupo.
            grupo: if assinatura.estrutura.is_empty() { String::new() } else { assinatura.grupo() },
            origem: assinatura::mais_proximas(&self.referencias, &assinatura),
            assinatura,
            erro: None,
            analisado_em: util::agora_utc(),
            chave: self.chave(),
        }
    }

    /// Cria uma referência a partir de arquivos de origem conhecida.
    pub fn criar_referencia(nome: &str, descricao: &str, arquivos: &[PathBuf]) -> Result<Referencia, Erro> {
        if nome.trim().is_empty() {
            return Err(Erro("A referência precisa de um nome.".into()));
        }
        let mut exemplares = Vec::new();
        for caminho in arquivos {
            let ev = Evidence::open(caminho).map_err(|e| Erro(format!("Não foi possível abrir '{}': {e}", caminho.display())))?;
            let estrutura = vfsa_core::parse(ev.bytes());
            if estrutura.root.is_empty() {
                return Err(Erro(format!("'{}': formato não reconhecido; não é possível extrair a assinatura.", caminho.display())));
            }
            let sha256 = util::hashes(ev.bytes()).sha256;
            exemplares.push(Exemplar { arquivo: nome_de(caminho), sha256, assinatura: assinatura::extrair(&estrutura) });
        }
        if exemplares.is_empty() {
            return Err(Erro("Informe ao menos um arquivo de referência.".into()));
        }
        let formato = &exemplares[0].assinatura.formato;
        if exemplares.iter().any(|e| &e.assinatura.formato != formato) {
            return Err(Erro("Os arquivos de uma referência devem ser todos do mesmo formato.".into()));
        }
        Ok(Referencia { formato_versao: 1, nome: nome.trim().to_string(), descricao: descricao.to_string(), criada_em: util::agora_utc(), exemplares })
    }
}

/// Caminho absoluto e com os separadores do sistema, para que o mesmo arquivo
/// não entre duas vezes no caso por ter sido escrito de formas diferentes.
/// Não acessa o disco nem resolve links.
fn normalizar(p: &Path) -> PathBuf {
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}

fn nome_de(p: &Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Progresso {
    pub concluidos: usize,
    pub total: usize,
    pub arquivo: String,
    /// A análise veio do caso, sem reprocessar.
    pub reaproveitada: bool,
}

/// Analisa `arquivos` em paralelo e grava o resultado no caso. Análises já
/// existentes no caso para o mesmo conteúdo (SHA-256) e as mesmas condições
/// (`Motor::chave`) são reaproveitadas. Devolve as análises na ordem pedida;
/// se `cancelar` for acionado, só as concluídas.
pub fn executar(
    caso: &mut Caso,
    motor: &Motor,
    arquivos: &[PathBuf],
    progresso: &(dyn Fn(Progresso) + Sync),
    cancelar: &AtomicBool,
) -> Result<Vec<Analise>, Erro> {
    let chave = motor.chave();
    let existentes: HashMap<String, Analise> = caso.analises_por_hash()?;
    let datas_existentes = caso.datas_internas_por_hash()?;
    let concluidos = AtomicUsize::new(0);
    let total = arquivos.len();
    caso.registrar("lote_iniciado", serde_json::json!({ "arquivos": total, "chave": chave, "vfsa": VERSAO,
        "mediainfo": motor.mediainfo.as_ref().map(|m| m.version.clone()),
        "perfis": motor.perfis.iter().map(|p| format!("{} {}", p.nome, p.versao)).collect::<Vec<_>>(),
        "referencias": motor.referencias.iter().map(|r| r.nome.clone()).collect::<Vec<_>>() }))?;

    let resultados: Vec<Option<(Analise, bool, Vec<DataRegistrada>)>> = arquivos
        .par_iter()
        .map(|caminho| {
            if cancelar.load(Ordering::Relaxed) {
                return None;
            }
            let caminho = &normalizar(caminho);
            let (analise, reaproveitada, mut datas) = match Evidence::open(caminho) {
                Err(e) => (motor.falha(caminho, format!("Não foi possível abrir: {e}")), false, Vec::new()),
                Ok(ev) => {
                    let h = util::hashes(ev.bytes());
                    match existentes.get(&h.sha256).filter(|a| a.chave == chave && a.erro.is_none()) {
                        Some(a) => {
                            let mut a = a.clone();
                            a.caminho = ev.path.display().to_string();
                            a.nome = nome_de(&ev.path);
                            // Análise de antes das datas: só a árvore é refeita, para obtê-las.
                            let datas = datas_existentes.get(&h.sha256).cloned().unwrap_or_else(|| datas::datas_internas(&vfsa_core::parse(ev.bytes())));
                            (a, true, datas)
                        }
                        None => {
                            let (a, d) = motor.analisar_com_datas(&ev, h);
                            (a, false, d)
                        }
                    }
                }
            };
            if analise.erro.is_none() {
                datas.extend(DatasDoSistema::ler(Path::new(&analise.caminho)).datas());
            }
            let n = concluidos.fetch_add(1, Ordering::Relaxed) + 1;
            progresso(Progresso { concluidos: n, total, arquivo: analise.nome.clone(), reaproveitada });
            Some((analise, reaproveitada, datas))
        })
        .collect();

    let feitos: Vec<(Analise, bool, Vec<DataRegistrada>)> = resultados.into_iter().flatten().collect();
    let reaproveitadas = feitos.iter().filter(|(_, r, _)| *r).count();
    let mut analises = Vec::with_capacity(feitos.len());
    let mut datas = Vec::with_capacity(feitos.len());
    for (a, _, d) in feitos {
        datas.push((a.caminho.clone(), Caso::chave_analise(&a), d));
        analises.push(a);
    }
    caso.gravar(&analises)?;
    caso.gravar_datas(&datas)?;
    caso.registrar("lote_concluido", serde_json::json!({ "analisados": analises.len(), "reaproveitados": reaproveitadas,
        "com_erro": analises.iter().filter(|a| a.erro.is_some()).count(), "cancelado": cancelar.load(Ordering::Relaxed) }))?;
    Ok(analises)
}

/// Lista os arquivos de `caminhos`; pastas são percorridas (em profundidade,
/// se `recursivo`). A ordem é estável (alfabética dentro de cada pasta).
pub fn listar_arquivos(caminhos: &[PathBuf], recursivo: bool) -> Result<Vec<PathBuf>, Erro> {
    fn pasta(dir: &Path, recursivo: bool, out: &mut Vec<PathBuf>) -> Result<(), Erro> {
        let mut entradas: Vec<PathBuf> = std::fs::read_dir(dir)
            .map_err(|e| Erro(format!("Não foi possível listar '{}': {e}", dir.display())))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        entradas.sort();
        for p in entradas {
            if p.is_dir() {
                if recursivo {
                    pasta(&p, recursivo, out)?;
                }
            } else {
                out.push(p);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    for c in caminhos {
        if c.is_dir() {
            pasta(c, recursivo, &mut out)?;
        } else if c.is_file() {
            out.push(c.clone());
        } else {
            return Err(Erro(format!("'{}' não existe.", c.display())));
        }
    }
    Ok(out)
}

/// Nome de cada estado como apresentado ao perito.
pub fn rotulo_estado(e: Estado) -> &'static str {
    match e {
        Estado::Passa => "Sem achado",
        Estado::Info => "Observação",
        Estado::Aviso => "Indício",
        Estado::Falha => "Falha",
        Estado::NaoAplicavel => "Não avaliada",
    }
}

/// Perfis que se aplicaram a pelo menos um arquivo, na ordem em que aparecem.
pub fn perfis_aplicados(analises: &[Analise]) -> Vec<String> {
    let mut nomes: Vec<String> = Vec::new();
    for p in analises.iter().flat_map(|a| &a.perfis) {
        if !(p.estado == Estado::NaoAplicavel && p.filhos.is_empty()) && !nomes.contains(&p.nome) {
            nomes.push(p.nome.clone());
        }
    }
    nomes
}

/// Tabela comparativa em CSV (separador `;`, UTF-8 com BOM, para abrir no Excel).
pub fn csv(analises: &[Analise]) -> String {
    let perfis = perfis_aplicados(analises);
    let mut cab: Vec<String> = ["Arquivo", "Caminho", "Tamanho", "SHA-512", "SHA-256", "MD5", "Formato"].map(String::from).to_vec();
    cab.extend(COLUNAS_RESUMO.iter().map(|c| c.0.to_string()));
    cab.extend(["Erros de estrutura", "Avisos de estrutura"].map(String::from));
    for p in &perfis {
        cab.push(p.clone());
        cab.push(format!("{p}: falhas/indícios/observações"));
    }
    cab.extend(["Grupo de estrutura", "Referência mais próxima", "Similaridade", "MediaInfo", "Analisado em (UTC)", "Erro"].map(String::from));

    let mut out = String::from("\u{FEFF}");
    out.push_str(&util::linha_csv(&cab));
    for a in analises {
        let mut l: Vec<String> = vec![a.nome.clone(), a.caminho.clone(), a.tamanho.to_string(), a.sha512.clone(), a.sha256.clone(), a.md5.clone(), a.formato.clone()];
        l.extend(COLUNAS_RESUMO.iter().map(|c| a.resumo.get(c.0).cloned().unwrap_or_default()));
        l.push(a.erros.to_string());
        l.push(a.avisos.to_string());
        for p in &perfis {
            match a.perfis.iter().find(|r| &r.nome == p) {
                Some(r) => {
                    l.push(rotulo_estado(r.estado).to_string());
                    l.push(format!("{}/{}/{}", r.contar(Estado::Falha), r.contar(Estado::Aviso), r.contar(Estado::Info)));
                }
                None => l.extend([String::new(), String::new()]),
            }
        }
        l.push(a.grupo.clone());
        match a.origem.first() {
            Some(o) => l.extend([o.referencia.clone(), format!("{:.3}", o.similaridade.total).replace('.', ",")]),
            None => l.extend([String::new(), String::new()]),
        }
        l.extend([a.mediainfo.clone(), a.analisado_em.clone(), a.erro.clone().unwrap_or_default()]);
        out.push_str(&util::linha_csv(&l));
    }
    out
}

#[cfg(test)]
mod tests;
