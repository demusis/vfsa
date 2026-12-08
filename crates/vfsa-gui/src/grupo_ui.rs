//! "Comparar com o grupo…" (aba Lote): compara um item do caso com os demais
//! itens do mesmo grupo estrutural (ou, sem grupo, os visíveis do mesmo
//! formato). Reabre os arquivos em segundo plano; a comparação e o registro na
//! auditoria são de `vfsa_batch::grupo`. O resultado mostra em que o item
//! difere do consenso do grupo: um indício a conferir, não uma conclusão sobre
//! a origem do arquivo.

use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui::{self, Align, Id, RichText};
use egui_extras::{Column, TableBuilder};
use vfsa_batch::grupo::{comparar_itens, DiferencaNoGrupo, MAX_MEMBROS};
use vfsa_batch::util::linha_csv;
use vfsa_batch::{Analise, Caso, ComparacaoDeGrupo};

use crate::app::{pasta_documentos, AppState};
use crate::comparacao::{texto_tipo, truncar};
use crate::panels::{cor_severidade, mono, ALTURA_LINHA};

/// De onde vieram os membros do grupo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrigemGrupo {
    /// Itens do caso com a mesma sequência de nós do alvo.
    MesmaEstrutura,
    /// Itens visíveis na tabela com o mesmo formato do alvo.
    MesmoFormato,
}

pub struct FormGrupo {
    pub alvo: String,
    pub membros: Vec<String>,
    pub origem: OrigemGrupo,
    pub formato: String,
}

pub struct ResultadoGrupo {
    pub alvo: String,
    pub comparacao: ComparacaoDeGrupo,
    /// Membros pedidos que não existem mais em disco (não comparados).
    pub ausentes: Vec<String>,
    pub filtro: String,
}

#[derive(Default)]
pub struct EstadoGrupo {
    pub form: Option<FormGrupo>,
    job: Option<Receiver<Result<(ComparacaoDeGrupo, Vec<String>), String>>>,
    alvo_job: String,
    pub resultado: Option<ResultadoGrupo>,
}

impl EstadoGrupo {
    pub fn em_andamento(&self) -> bool {
        self.job.is_some()
    }
}

// ---------------------------------------------------------------------------
// Lógica pura
// ---------------------------------------------------------------------------

fn legivel(a: &Analise) -> bool {
    a.erro.is_none() && !a.sha256.is_empty()
}

/// Membros do grupo de `alvo`. Primeiro, os demais itens do caso do mesmo
/// grupo estrutural; se não houver, os itens visíveis (`visiveis`: índices em
/// `analises`) do mesmo formato. Itens que não puderam ser lidos na análise
/// ficam de fora. `None` se não sobra nenhum membro.
pub fn escolher_membros(analises: &[Analise], visiveis: &[usize], alvo: &str) -> Option<(Vec<String>, OrigemGrupo)> {
    let a = analises.iter().find(|a| a.caminho == alvo)?;
    if !legivel(a) {
        return None;
    }
    if !a.grupo.is_empty() {
        let m: Vec<String> = analises.iter().filter(|b| b.caminho != alvo && b.grupo == a.grupo && legivel(b)).map(|b| b.caminho.clone()).collect();
        if !m.is_empty() {
            return Some((m, OrigemGrupo::MesmaEstrutura));
        }
    }
    let m: Vec<String> = visiveis
        .iter()
        .filter_map(|&i| analises.get(i))
        .filter(|b| b.caminho != alvo && b.formato == a.formato && legivel(b))
        .map(|b| b.caminho.clone())
        .collect();
    (!m.is_empty()).then_some((m, OrigemGrupo::MesmoFormato))
}

/// Texto "difere de N de M": em quantos dos M membros comparáveis neste ponto a
/// diferença aparece; "comparáveis" quando algum dos `comparados` ficou de fora
/// por comparação cortada.
pub fn texto_difere(d: &DiferencaNoGrupo, comparados: usize) -> String {
    if d.comparaveis < comparados {
        format!("difere de {} de {} comparáveis", d.membros.len(), d.comparaveis)
    } else {
        format!("difere de {} de {}", d.membros.len(), d.comparaveis)
    }
}

/// Valor de consenso para exibir; nas diferenças de presença de nó não há.
pub fn texto_consenso(d: &DiferencaNoGrupo) -> String {
    d.consenso.clone().unwrap_or_default()
}

/// Índices das diferenças que contêm `consulta` (sem distinguir maiúsculas) no
/// tipo, caminho, campo ou valores.
pub fn filtrar(difs: &[DiferencaNoGrupo], consulta: &str) -> Vec<usize> {
    let q = consulta.trim().to_lowercase();
    difs.iter()
        .enumerate()
        .filter(|(_, d)| {
            q.is_empty()
                || [texto_tipo(d.tipo), d.caminho.as_str(), d.campo.as_str(), d.valor_alvo.as_str(), d.consenso.as_deref().unwrap_or("")]
                    .iter()
                    .any(|t| t.to_lowercase().contains(&q))
        })
        .map(|(i, _)| i)
        .collect()
}

/// Valores encontrados no grupo, do mais ao menos frequente, para a dica da célula.
pub fn texto_valores(d: &DiferencaNoGrupo) -> String {
    if d.valores.is_empty() {
        return String::new();
    }
    d.valores.iter().map(|(v, n)| format!("{n} membro(s): {}", if v.is_empty() { "(vazio)" } else { v.as_str() })).collect::<Vec<_>>().join("\n")
}

/// CSV (separador `;`, UTF-8 com BOM) das diferenças escolhidas.
pub fn csv(alvo: &str, c: &ComparacaoDeGrupo, indices: &[usize]) -> String {
    let cab = ["Alvo", "Tipo", "Caminho", "Campo", "Valor no alvo", "Valor de consenso", "Membros em que difere", "Membros comparáveis", "Homogêneo", "Valores no grupo"];
    let mut out = String::from("\u{FEFF}");
    out.push_str(&linha_csv(&cab.map(String::from)));
    for &i in indices {
        let Some(d) = c.diferencas.get(i) else { continue };
        out.push_str(&linha_csv(&[
            alvo.to_string(),
            texto_tipo(d.tipo).to_string(),
            d.caminho.clone(),
            d.campo.clone(),
            d.valor_alvo.clone(),
            texto_consenso(d),
            d.membros.len().to_string(),
            d.comparaveis.to_string(),
            if d.homogeneo { "sim" } else { "não" }.to_string(),
            texto_valores(d).replace('\n', " | "),
        ]));
    }
    out
}

fn nome_de(caminho: &str) -> String {
    Path::new(caminho).file_name().map_or_else(|| caminho.to_string(), |n| n.to_string_lossy().into_owned())
}

// ---------------------------------------------------------------------------
// Operações
// ---------------------------------------------------------------------------

impl AppState {
    /// Prepara a comparação do item selecionado com o grupo (abre a janela de confirmação).
    pub fn comparar_com_grupo_dialogo(&mut self) {
        let Some(alvo) = self.lote.selecionado.clone() else { return };
        if self.lote.em_andamento() {
            return;
        }
        let visiveis: Vec<usize> = self.lote.cache.as_ref().map(|c| c.2.linhas.clone()).unwrap_or_default();
        match escolher_membros(&self.lote.analises, &visiveis, &alvo) {
            Some((membros, origem)) => {
                let formato = self.lote.analises.iter().find(|a| a.caminho == alvo).map(|a| a.formato.clone()).unwrap_or_default();
                self.lote.grupo.form = Some(FormGrupo { alvo, membros, origem, formato });
            }
            None => self.erro(
                "Comparar com o grupo",
                "Não há outros itens para formar o grupo: nenhum outro item do caso tem a mesma estrutura, nem há outro item legível do mesmo formato entre os visíveis na tabela (veja o filtro). \
                 Itens que não puderam ser lidos na análise não entram."
                    .to_string(),
            ),
        }
    }

    fn iniciar_comparacao_de_grupo(&mut self, ctx: &egui::Context, alvo: String, membros: Vec<String>) {
        let Some(c) = &self.lote.caso else { return };
        let dir = c.caso.dir.clone();
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let a = alvo.clone();
        std::thread::spawn(move || {
            let r = (|| -> Result<(ComparacaoDeGrupo, Vec<String>), String> {
                // Itens movidos ou apagados são informados, não derrubam a comparação.
                let existe = |p: &String| std::fs::metadata(p).is_ok();
                if !existe(&a) {
                    return Err(format!("O arquivo do item comparado ('{a}') não foi encontrado; pode ter sido movido, renomeado ou removido."));
                }
                let (presentes, ausentes): (Vec<String>, Vec<String>) = membros.into_iter().partition(existe);
                if presentes.is_empty() {
                    return Err("Nenhum membro do grupo foi encontrado em disco.".into());
                }
                let caso = Caso::abrir(&dir).map_err(|e| e.to_string())?;
                let r = comparar_itens(&caso, &a, &presentes).map_err(|e| e.to_string())?;
                Ok((r, ausentes))
            })();
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        self.lote.grupo.alvo_job = alvo;
        self.lote.grupo.resultado = None;
        self.lote.grupo.job = Some(rx);
    }

    fn sondar_comparacao_de_grupo(&mut self) {
        let Some(rx) = &self.lote.grupo.job else { return };
        let r = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Falha interna na comparação com o grupo.".to_string()),
        };
        self.lote.grupo.job = None;
        match r {
            Ok((comparacao, ausentes)) => {
                let alvo = std::mem::take(&mut self.lote.grupo.alvo_job);
                self.lote.grupo.resultado = Some(ResultadoGrupo { alvo, comparacao, ausentes, filtro: String::new() });
            }
            Err(e) => self.erro("Erro ao comparar com o grupo", e),
        }
    }

    fn exportar_grupo(&mut self) {
        let Some(r) = &self.lote.grupo.resultado else { return };
        let indices = filtrar(&r.comparacao.diferencas, &r.filtro);
        let texto = csv(&r.alvo, &r.comparacao, &indices);
        let base: String = nome_de(&r.alvo).chars().map(|ch| if ch.is_alphanumeric() || matches!(ch, '-' | '_') { ch } else { '_' }).collect();
        let mut dlg = rfd::FileDialog::new().set_title("Exportar comparação com o grupo").add_filter("CSV (.csv)", &["csv"]).set_file_name(format!("grupo_{base}.csv"));
        if let Some(d) = self.lote.dir_export.clone().or_else(pasta_documentos) {
            dlg = dlg.set_directory(d);
        }
        let (alvo, linhas) = (r.alvo.clone(), indices.len());
        let Some(escolhido) = dlg.save_file() else { return };
        let Some(destino) = self.destino_aceito(&escolhido, &[]) else { return };
        self.lote.dir_export = destino.parent().map(|p| p.to_path_buf());
        if let Err(e) = vfsa_batch::saida::gravar_bytes(&destino, texto.as_bytes(), true) {
            self.erro("Erro ao exportar CSV", e);
            return;
        }
        let Some(c) = &self.lote.caso else { return };
        let reg = c.caso.registrar(
            "csv_exportado",
            serde_json::json!({ "destino": destino.display().to_string(), "linhas": linhas, "conteudo": "comparacao_de_grupo", "alvo": alvo }),
        );
        if let Err(e) = reg {
            self.erro("Erro ao registrar a exportação", format!("O CSV foi gravado em '{}', mas o registro de auditoria falhou:\n{e}", destino.display()));
        }
    }
}

// ---------------------------------------------------------------------------
// Janelas
// ---------------------------------------------------------------------------

pub fn janelas(ctx: &egui::Context, st: &mut AppState) {
    st.sondar_comparacao_de_grupo();
    janela_confirmacao(ctx, st);
    if st.lote.grupo.em_andamento() {
        egui::Window::new("Comparando com o grupo").id(Id::unique("janela_grupo_andando")).collapsible(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Reabrindo os arquivos e comparando as estruturas…");
            });
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    janela_resultado(ctx, st);
}

fn janela_confirmacao(ctx: &egui::Context, st: &mut AppState) {
    let Some(f) = st.lote.grupo.form.as_ref() else { return };
    let mut decisao = None;
    egui::Window::new("Comparar com o grupo").id(Id::unique("janela_grupo_form")).collapsible(false).default_width(520.0).show(ctx, |ui| {
        ui.label("Item comparado:");
        ui.add(egui::Label::new(RichText::new(f.alvo.as_str()).font(mono())).selectable(true));
        ui.add_space(4.0);
        match f.origem {
            OrigemGrupo::MesmaEstrutura => ui.label(format!("Grupo: {} outro(s) item(ns) do caso com a mesma estrutura (mesmo grupo estrutural).", f.membros.len())),
            OrigemGrupo::MesmoFormato => ui.label(format!(
                "Nenhum outro item tem a mesma estrutura. Grupo: {} item(ns) visíveis na tabela com o mesmo formato ({}).",
                f.membros.len(),
                f.formato
            )),
        };
        if f.membros.len() > MAX_MEMBROS {
            ui.colored_label(
                cor_severidade(vfsa_core::Severity::Warning),
                format!("Só os primeiros {MAX_MEMBROS} membros (na ordem do caso) serão comparados; os {} restantes ficam de fora.", f.membros.len() - MAX_MEMBROS),
            );
        }
        ui.collapsing("Membros do grupo", |ui| {
            egui::ScrollArea::vertical().id_salt("grupo_membros").max_height(140.0).show(ui, |ui| {
                for m in &f.membros {
                    ui.add(egui::Label::new(RichText::new(m.as_str()).font(mono())).truncate());
                }
            });
        });
        ui.weak("Os arquivos são reabertos somente para leitura. A comparação fica registrada na auditoria do caso. Uma diferença que aparece frente a todos os membros, homogêneos entre si, mostra em que o item destoa do grupo; é um indício a conferir, não uma conclusão sobre a origem.");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Comparar").clicked() {
                decisao = Some(true);
            }
            if ui.button("Cancelar").clicked() {
                decisao = Some(false);
            }
        });
    });
    match decisao {
        Some(true) => {
            if let Some(f) = st.lote.grupo.form.take() {
                st.iniciar_comparacao_de_grupo(ctx, f.alvo, f.membros);
            }
        }
        Some(false) => st.lote.grupo.form = None,
        None => {}
    }
}

fn janela_resultado(ctx: &egui::Context, st: &mut AppState) {
    let Some(mut r) = st.lote.grupo.resultado.take() else { return };
    let mut aberta = true;
    let mut exportar = false;
    let c = &r.comparacao;
    let titulo = format!("Comparação com o grupo — {}", nome_de(&r.alvo));
    egui::Window::new(titulo).id(Id::unique("janela_grupo_resultado")).open(&mut aberta).default_size([940.0, 460.0]).show(ctx, |ui| {
        ui.add(egui::Label::new(RichText::new(r.alvo.as_str()).font(mono())).truncate());
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Formato: {}", c.formato_alvo));
            ui.separator();
            ui.label(format!("Comparado com {} membro(s)", c.membros.len())).on_hover_text(c.membros.join("\n"));
            ui.separator();
            ui.label(format!("{} diferença(s), {} frente a todos os membros", c.diferencas.len(), c.contra_todos));
        });
        if c.membros_ignorados > 0 {
            ui.colored_label(cor_severidade(vfsa_core::Severity::Warning), format!("{} membro(s) além do limite de {MAX_MEMBROS} não foram comparados.", c.membros_ignorados));
        }
        if c.membros_duplicados > 0 {
            ui.label(format!(
                "{} membro(s) descartado(s) por duplicidade (caminho repetido ou mesmo SHA-256 de outro membro ou do alvo): cada conteúdo conta uma vez.",
                c.membros_duplicados
            ));
        }
        if c.limitada {
            ui.colored_label(
                cor_severidade(vfsa_core::Severity::Warning),
                "A lista de diferenças foi cortada (limite da comparação). Membros com comparação cortada só contam nos pontos em que a diferença foi listada; \"N de M comparáveis\" indica quantos puderam ser conferidos.",
            );
        }
        if !r.ausentes.is_empty() {
            ui.colored_label(cor_severidade(vfsa_core::Severity::Warning), format!("{} membro(s) do grupo não foram encontrados em disco e ficaram de fora:", r.ausentes.len()));
            egui::ScrollArea::vertical().id_salt("grupo_ausentes").max_height(60.0).show(ui, |ui| {
                for a in &r.ausentes {
                    ui.add(egui::Label::new(RichText::new(a.as_str()).font(mono())).truncate());
                }
            });
        }
        ui.weak("Primeiro as diferenças que aparecem frente a todos os membros, depois as parciais. \"Membros homogêneos\": os membros concordam entre si nesse ponto.");
        let visiveis = filtrar(&c.diferencas, &r.filtro);
        ui.horizontal(|ui| {
            ui.label("Filtro:");
            ui.add(egui::TextEdit::singleline(&mut r.filtro).desired_width(220.0).hint_text("tipo, caminho, campo ou valor"));
            if ui.small_button("Limpar").clicked() {
                r.filtro.clear();
            }
            ui.weak(format!("{} de {} diferença(s) exibidas", visiveis.len(), c.diferencas.len()));
            exportar = ui.add_enabled(!visiveis.is_empty(), egui::Button::new("Exportar CSV…")).on_hover_text("Grava as linhas exibidas (com o filtro atual) em CSV.").clicked();
        });
        ui.separator();
        if c.diferencas.is_empty() {
            ui.label("Nenhuma diferença de estrutura ou de campos frente aos membros comparados.");
            return;
        }
        if visiveis.is_empty() {
            ui.weak("Nenhuma diferença corresponde ao filtro.");
            return;
        }
        let total = c.membros.len();
        TableBuilder::new(ui)
            .id_salt("tabela_grupo")
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(Align::Center))
            .column(Column::initial(120.0).at_least(60.0).clip(true))
            .column(Column::initial(220.0).at_least(80.0).clip(true))
            .column(Column::initial(110.0).at_least(50.0).clip(true))
            .column(Column::initial(150.0).at_least(60.0).clip(true))
            .column(Column::initial(150.0).at_least(60.0).clip(true))
            .column(Column::initial(110.0).at_least(60.0).clip(true))
            .column(Column::remainder().at_least(70.0).clip(true))
            .min_scrolled_height(0.0)
            .header(ALTURA_LINHA + 2.0, |mut h| {
                for (t, ajuda) in [
                    ("Tipo", ""),
                    ("Caminho", ""),
                    ("Campo", ""),
                    ("Valor no alvo", ""),
                    ("Valor de consenso", "O valor mais frequente no grupo."),
                    ("Difere de N de M", "Em quantos dos M membros comparáveis neste ponto a diferença aparece."),
                    ("Membros homogêneos", "Sim: os membros concordam entre si neste ponto."),
                ] {
                    h.col(|ui| {
                        let l = ui.label(RichText::new(t).strong());
                        if !ajuda.is_empty() {
                            l.on_hover_text(ajuda);
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(ALTURA_LINHA, visiveis.len(), |mut row| {
                    let d = &c.diferencas[visiveis[row.index()]];
                    row.col(|ui| {
                        ui.add(egui::Label::new(texto_tipo(d.tipo)).truncate());
                    });
                    row.col(|ui| celula(ui, &d.caminho));
                    row.col(|ui| celula(ui, &d.campo));
                    row.col(|ui| celula(ui, &d.valor_alvo));
                    row.col(|ui| {
                        let t = texto_consenso(d);
                        if t.is_empty() {
                            return;
                        }
                        let r = ui.add(egui::Label::new(RichText::new(truncar(&t, 300)).font(mono())).truncate().show_tooltip_when_elided(false));
                        let dica = texto_valores(d);
                        if !dica.is_empty() {
                            r.on_hover_text(RichText::new(truncar(&dica, 2000)).font(mono()));
                        }
                    });
                    row.col(|ui| {
                        ui.label(texto_difere(d, total)).on_hover_text(c.membros.iter().enumerate().filter(|(k, _)| d.membros.contains(k)).map(|(_, m)| m.as_str()).collect::<Vec<_>>().join("\n"));
                    });
                    row.col(|ui| {
                        ui.label(if d.homogeneo { "sim" } else { "não" });
                    });
                });
            });
    });
    if exportar {
        st.lote.grupo.resultado = Some(r);
        st.exportar_grupo();
        return;
    }
    if aberta {
        st.lote.grupo.resultado = Some(r);
    }
}

fn celula(ui: &mut egui::Ui, texto: &str) {
    if texto.is_empty() {
        return;
    }
    let r = ui.add(egui::Label::new(RichText::new(truncar(texto, 300)).font(mono())).truncate().show_tooltip_when_elided(false));
    if texto.chars().count() > 12 {
        r.on_hover_text(RichText::new(truncar(texto, 4000)).font(mono()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use vfsa_batch::assinatura::Assinatura;
    use vfsa_batch::comparar::Tipo;

    fn analise(nome: &str, grupo: &str, formato: &str) -> Analise {
        Analise {
            caminho: format!("/prova/{nome}"),
            nome: nome.into(),
            tamanho: 1,
            sha256: format!("sha-{nome}"),
            sha512: String::new(),
            md5: String::new(),
            formato: formato.into(),
            mediainfo: String::new(),
            resumo: BTreeMap::new(),
            erros: 0,
            avisos: 0,
            infos: 0,
            perfis: Vec::new(),
            assinatura: Assinatura::default(),
            grupo: grupo.into(),
            origem: Vec::new(),
            erro: None,
            analisado_em: String::new(),
            chave: String::new(),
        }
    }

    #[test]
    fn grupo_pela_estrutura() {
        let mut a = vec![analise("a", "g1", "ISO-BMFF"), analise("b", "g1", "ISO-BMFF"), analise("c", "g2", "ISO-BMFF"), analise("d", "g1", "ISO-BMFF")];
        a[3].erro = Some("ilegível".into());
        let (m, o) = escolher_membros(&a, &[0, 1, 2, 3], "/prova/a").unwrap();
        assert_eq!(o, OrigemGrupo::MesmaEstrutura);
        // Sem o próprio alvo, sem outro grupo e sem item ilegível.
        assert_eq!(m, ["/prova/b"]);
    }

    #[test]
    fn grupo_pelos_visiveis_do_mesmo_formato() {
        let mut a = vec![analise("a", "g1", "RIFF"), analise("b", "g2", "RIFF"), analise("c", "", "RIFF"), analise("d", "g4", "ISO-BMFF"), analise("e", "g5", "RIFF")];
        a[0].grupo = "unico".into();
        // Só b, d e e visíveis (c filtrado): d tem outro formato.
        let (m, o) = escolher_membros(&a, &[0, 1, 3, 4], "/prova/a").unwrap();
        assert_eq!(o, OrigemGrupo::MesmoFormato);
        assert_eq!(m, ["/prova/b", "/prova/e"]);
        // Alvo sem grupo estrutural também cai no formato.
        let (m, _) = escolher_membros(&a, &[1, 2], "/prova/c").unwrap();
        assert_eq!(m, ["/prova/b"]);
        // Sem membros: nada a comparar.
        assert!(escolher_membros(&a, &[0], "/prova/a").is_none());
        assert!(escolher_membros(&a, &[0, 3], "/prova/a").is_none());
        assert!(escolher_membros(&a, &[0, 1], "/inexistente").is_none());
    }

    fn dif(tipo: Tipo, campo: &str, alvo: &str, consenso: Option<&str>, membros: Vec<usize>, homogeneo: bool) -> DiferencaNoGrupo {
        DiferencaNoGrupo {
            comparaveis: 3,
            tipo,
            caminho: "moov/trak".into(),
            campo: campo.into(),
            valor_alvo: alvo.into(),
            intervalo_alvo: Some((10, 4)),
            membros,
            valores: consenso.map(|c| vec![(c.to_string(), 2), (alvo.to_string(), 1)]).unwrap_or_default(),
            consenso: consenso.map(String::from),
            homogeneo,
        }
    }

    fn comparacao() -> ComparacaoDeGrupo {
        ComparacaoDeGrupo {
            formato_alvo: "ISO-BMFF".into(),
            membros: vec!["m1".into(), "m2".into(), "m3".into()],
            membros_ignorados: 0,
            membros_duplicados: 0,
            diferencas: vec![
                dif(Tipo::CampoDiferente, "timescale", "600", Some("1000"), vec![0, 1, 2], true),
                dif(Tipo::SoEmA, "", "", None, vec![0, 1], false),
            ],
            contra_todos: 1,
            limitada: false,
        }
    }

    #[test]
    fn textos_e_filtro_da_tabela() {
        let c = comparacao();
        assert_eq!(texto_difere(&c.diferencas[0], c.membros.len()), "difere de 3 de 3");
        assert_eq!(texto_difere(&c.diferencas[1], c.membros.len()), "difere de 2 de 3");
        // Comparação cortada com um membro: sai do denominador.
        let cortada = DiferencaNoGrupo { comparaveis: 2, ..c.diferencas[1].clone() };
        assert_eq!(texto_difere(&cortada, c.membros.len()), "difere de 2 de 2 comparáveis");
        assert_eq!(texto_consenso(&c.diferencas[0]), "1000");
        assert_eq!(texto_consenso(&c.diferencas[1]), "");
        assert_eq!(filtrar(&c.diferencas, ""), [0, 1]);
        assert_eq!(filtrar(&c.diferencas, "TIMESCALE"), [0]);
        assert_eq!(filtrar(&c.diferencas, "1000"), [0]);
        assert_eq!(filtrar(&c.diferencas, "só em a"), [1]);
        assert!(filtrar(&c.diferencas, "xyz").is_empty());
        assert_eq!(texto_valores(&c.diferencas[0]), "2 membro(s): 1000\n1 membro(s): 600");
    }

    #[test]
    fn csv_das_diferencas() {
        let c = comparacao();
        let t = csv("/prova/a", &c, &[0, 1]);
        assert!(t.starts_with('\u{FEFF}'));
        let linhas: Vec<&str> = t.lines().collect();
        assert_eq!(linhas.len(), 3);
        assert!(linhas[1].contains("Campo diferente;moov/trak;timescale;600;1000;3;3;sim;2 membro(s): 1000 | 1 membro(s): 600"), "{}", linhas[1]);
        assert!(linhas[2].contains(";não;"));
        let mut c2 = comparacao();
        c2.diferencas[1].comparaveis = 2;
        assert!(csv("x", &c2, &[1]).lines().nth(1).unwrap().contains(";2;2;não;"));
        // Só as linhas pedidas; índice inválido é ignorado.
        assert_eq!(csv("x", &c, &[1, 9]).lines().count(), 2);
    }
}
