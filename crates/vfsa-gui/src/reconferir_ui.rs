//! "Caso > Reconferir hashes…": recalcula os hashes dos itens do caso em
//! segundo plano (mesmo padrão da análise em lote: progresso e cancelamento),
//! e mostra o resumo e a tabela dos itens que não estão íntegros. A conferência
//! em si, o registro na auditoria e a leitura somente leitura são de
//! `vfsa_batch::reconferir`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Align, Id, RichText};
use egui_extras::{Column, TableBuilder};
use vfsa_batch::reconferir::{ItemReconferido, Reconferencia, Situacao};
use vfsa_batch::util::linha_csv;
use vfsa_batch::{reconferir, Caso, Progresso};

use crate::app::{pasta_documentos, AppState};
use crate::panels::{cor_severidade, mono, ALTURA_LINHA};

enum Msg {
    Prog(Progresso),
    Fim(Result<Reconferencia, String>),
}

struct Job {
    rx: Receiver<Msg>,
    cancelar: Arc<AtomicBool>,
    prog: Option<Progresso>,
}

#[derive(Default)]
pub struct EstadoReconferir {
    job: Option<Job>,
    pub resultado: Option<Reconferencia>,
}

impl EstadoReconferir {
    pub fn em_andamento(&self) -> bool {
        self.job.is_some()
    }
}

// ---------------------------------------------------------------------------
// Lógica pura
// ---------------------------------------------------------------------------

/// Primeiros `n` caracteres do hash, com reticências se foi cortado.
pub fn abreviar(hash: &str, n: usize) -> String {
    if hash.chars().count() > n {
        format!("{}…", hash.chars().take(n).collect::<String>())
    } else {
        hash.to_string()
    }
}

pub fn texto_situacao(s: &Situacao) -> &'static str {
    match s {
        Situacao::Integro => "íntegro",
        Situacao::Alterado { .. } => "hash diferente",
        Situacao::Ausente => "ausente",
        Situacao::ErroDeLeitura { .. } => "erro de leitura",
        Situacao::SemReferencia => "sem hash guardado",
    }
}

/// "123.456 bytes" com ponto como separador de milhar.
pub fn bytes_texto(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    format!("{out} bytes")
}

/// Resumo em uma frase, com a ressalva de reconferência cancelada.
pub fn texto_resumo(r: &Reconferencia) -> String {
    let s = r.resumo();
    let mut t = format!(
        "{} item(ns) conferido(s): {} íntegro(s), {} com hash diferente, {} ausente(s), {} com erro de leitura, {} sem hash guardado.",
        r.itens.len(),
        s.integros,
        s.alterados,
        s.ausentes,
        s.erros_de_leitura,
        s.sem_referencia
    );
    if r.cancelada {
        t.push_str(" A conferência foi cancelada: só os itens acima foram conferidos.");
    }
    t
}

/// CSV (separador `;`, UTF-8 com BOM) dos itens não íntegros.
pub fn csv(r: &Reconferencia) -> String {
    let cab = ["Caminho", "Situação", "SHA-256 guardado", "SHA-256 atual", "Tamanho guardado (bytes)", "Tamanho atual (bytes)", "Modificado em (UTC)", "Hashes divergentes", "Mensagem"];
    let mut out = String::from("\u{FEFF}");
    out.push_str(&linha_csv(&cab.map(String::from)));
    for i in r.nao_integros() {
        let mut l = vec![i.caminho.clone(), texto_situacao(&i.situacao).to_string()];
        match &i.situacao {
            Situacao::Alterado { sha256_antigo, sha256_novo, tamanho_antigo, tamanho_novo, modificado_em, hashes_divergentes } => l.extend([
                sha256_antigo.clone(),
                sha256_novo.clone(),
                tamanho_antigo.to_string(),
                tamanho_novo.to_string(),
                modificado_em.clone().unwrap_or_default(),
                hashes_divergentes.join(", "),
                String::new(),
            ]),
            Situacao::ErroDeLeitura { mensagem } => {
                l.resize(8, String::new());
                l.push(mensagem.clone());
            }
            _ => l.resize(9, String::new()),
        }
        out.push_str(&linha_csv(&l));
    }
    out
}

// ---------------------------------------------------------------------------
// Operações
// ---------------------------------------------------------------------------

impl AppState {
    pub fn reconferir_hashes(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.lote.caso else { return };
        if self.lote.em_andamento() {
            return;
        }
        let dir = c.caso.dir.clone();
        let cancelar = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let (cancelar_t, ctx_t) = (cancelar.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = (|| -> Result<Reconferencia, String> {
                let caso = Caso::abrir(&dir).map_err(|e| e.to_string())?;
                let progresso = |p: Progresso| {
                    if let Ok(t) = tx.lock() {
                        let _ = t.send(Msg::Prog(p));
                    }
                    ctx_t.request_repaint();
                };
                reconferir(&caso, &progresso, &cancelar_t).map_err(|e| e.to_string())
            })();
            if let Ok(t) = tx.lock() {
                let _ = t.send(Msg::Fim(r));
            }
            ctx_t.request_repaint();
        });
        self.lote.reconf.resultado = None;
        self.lote.reconf.job = Some(Job { rx, cancelar, prog: None });
    }

    /// Recolhe o progresso e o fim da reconferência.
    fn sondar_reconferencia(&mut self) {
        let Some(job) = self.lote.reconf.job.as_mut() else { return };
        let mut fim = None;
        loop {
            match job.rx.try_recv() {
                Ok(Msg::Prog(p)) => job.prog = Some(p),
                Ok(Msg::Fim(r)) => {
                    fim = Some(r);
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    fim = Some(Err("Falha interna na reconferência dos hashes.".to_string()));
                    break;
                }
            }
        }
        if let Some(r) = fim {
            self.lote.reconf.job = None;
            match r {
                Ok(v) => self.lote.reconf.resultado = Some(v),
                Err(e) => self.erro("Erro ao reconferir os hashes", e),
            }
        }
    }

    fn exportar_reconferencia(&mut self) {
        let Some(r) = &self.lote.reconf.resultado else { return };
        let (texto, linhas) = (csv(r), r.nao_integros().count());
        let mut dlg = rfd::FileDialog::new().set_title("Exportar reconferência de hashes").add_filter("CSV (.csv)", &["csv"]).set_file_name("reconferencia_hashes.csv");
        if let Some(d) = self.lote.dir_export.clone().or_else(pasta_documentos) {
            dlg = dlg.set_directory(d);
        }
        let Some(escolhido) = dlg.save_file() else { return };
        let Some(destino) = self.destino_aceito(&escolhido, &[]) else { return };
        self.lote.dir_export = destino.parent().map(|p| p.to_path_buf());
        if let Err(e) = vfsa_batch::saida::gravar_bytes(&destino, texto.as_bytes(), true) {
            self.erro("Erro ao exportar CSV", e);
            return;
        }
        let Some(c) = &self.lote.caso else { return };
        let reg = c.caso.registrar("csv_exportado", serde_json::json!({ "destino": destino.display().to_string(), "linhas": linhas, "conteudo": "reconferencia_de_hashes" }));
        if let Err(e) = reg {
            self.erro("Erro ao registrar a exportação", format!("O CSV foi gravado em '{}', mas o registro de auditoria falhou:\n{e}", destino.display()));
        }
    }
}

// ---------------------------------------------------------------------------
// Janelas
// ---------------------------------------------------------------------------

pub fn janelas(ctx: &egui::Context, st: &mut AppState) {
    st.sondar_reconferencia();
    if let Some(j) = &st.lote.reconf.job {
        let mut cancelar = false;
        egui::Window::new("Reconferindo hashes").id(Id::unique("janela_reconferindo")).collapsible(false).show(ctx, |ui| {
            match &j.prog {
                Some(p) => {
                    let frac = if p.total == 0 { 0.0 } else { p.concluidos as f32 / p.total as f32 };
                    ui.add(egui::ProgressBar::new(frac).desired_width(380.0).text(format!("{} de {} — {}", p.concluidos, p.total, p.arquivo)));
                }
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Preparando…");
                    });
                }
            }
            ui.weak("Os arquivos são lidos somente para leitura; as análises guardadas não são alteradas.");
            let cancelando = j.cancelar.load(Ordering::Relaxed);
            cancelar = ui.add_enabled(!cancelando, egui::Button::new(if cancelando { "Cancelando…" } else { "Cancelar" })).clicked();
        });
        if cancelar {
            j.cancelar.store(true, Ordering::Relaxed);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    janela_resultado(ctx, st);
}

fn janela_resultado(ctx: &egui::Context, st: &mut AppState) {
    let Some(r) = st.lote.reconf.resultado.as_ref() else { return };
    let mut aberta = true;
    let mut exportar = false;
    let nao_integros: Vec<&ItemReconferido> = r.nao_integros().collect();
    let alterados = r.resumo().alterados;
    egui::Window::new("Reconferência de hashes").id(Id::unique("janela_reconferencia")).open(&mut aberta).default_size([860.0, 420.0]).show(ctx, |ui| {
        ui.label(texto_resumo(r));
        ui.weak(format!("Iniciada em {} e concluída em {} (UTC). O resultado ficou registrado na auditoria do caso.", r.iniciada_em, r.concluida_em));
        if alterados > 0 {
            ui.add_space(2.0);
            ui.colored_label(
                cor_severidade(vfsa_core::Severity::Warning),
                "Hash diferente significa que o arquivo em disco não é mais o mesmo conteúdo que foi analisado: os resultados guardados no caso (estrutura, perfis, anotações) referem-se ao conteúdo anterior. \
                 A causa pode ser edição, substituição, cópia com alteração ou corrupção; esta conferência não a indica. Reanalise o arquivo antes de usar os resultados.",
            );
        }
        ui.horizontal(|ui| {
            exportar = ui.add_enabled(!nao_integros.is_empty(), egui::Button::new("Exportar CSV…")).on_hover_text("Grava a tabela abaixo (itens não íntegros) em CSV e registra a exportação na auditoria.").clicked();
        });
        ui.separator();
        if nao_integros.is_empty() {
            ui.label("Todos os itens conferidos estão íntegros: os hashes de agora são iguais aos guardados.");
            return;
        }
        TableBuilder::new(ui)
            .id_salt("tabela_reconferencia")
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(Align::Center))
            .column(Column::initial(300.0).at_least(80.0).clip(true))
            .column(Column::initial(120.0).at_least(60.0).clip(true))
            .column(Column::initial(250.0).at_least(80.0).clip(true))
            .column(Column::initial(210.0).at_least(80.0).clip(true))
            .column(Column::remainder().at_least(80.0).clip(true))
            .min_scrolled_height(0.0)
            .header(ALTURA_LINHA + 2.0, |mut h| {
                for t in ["Caminho", "Situação", "SHA-256 guardado → atual", "Tamanho guardado → atual", "Modificado em (UTC)"] {
                    h.col(|ui| {
                        ui.strong(t);
                    });
                }
            })
            .body(|body| {
                body.rows(ALTURA_LINHA, nao_integros.len(), |mut row| {
                    let i = nao_integros[row.index()];
                    row.col(|ui| {
                        ui.add(egui::Label::new(i.caminho.as_str()).truncate()).on_hover_text(i.caminho.as_str());
                    });
                    row.col(|ui| {
                        let cor = match i.situacao {
                            Situacao::Alterado { .. } | Situacao::ErroDeLeitura { .. } => cor_severidade(vfsa_core::Severity::Error),
                            _ => cor_severidade(vfsa_core::Severity::Warning),
                        };
                        let r = ui.label(RichText::new(texto_situacao(&i.situacao)).color(cor));
                        match &i.situacao {
                            Situacao::ErroDeLeitura { mensagem } => {
                                r.on_hover_text(mensagem.as_str());
                            }
                            Situacao::Ausente => {
                                r.on_hover_text("O caminho não foi encontrado; o arquivo pode ter sido movido, renomeado ou removido.");
                            }
                            Situacao::SemReferencia => {
                                r.on_hover_text("O arquivo não pôde ser lido na análise; não há hash guardado para conferir.");
                            }
                            _ => {}
                        }
                    });
                    match &i.situacao {
                        Situacao::Alterado { sha256_antigo, sha256_novo, tamanho_antigo, tamanho_novo, modificado_em, hashes_divergentes } => {
                            row.col(|ui| {
                                let t = format!("{} → {}", abreviar(sha256_antigo, 12), abreviar(sha256_novo, 12));
                                ui.add(egui::Label::new(RichText::new(t).font(mono())).truncate())
                                    .on_hover_text(format!("Guardado: {sha256_antigo}\nAtual:    {sha256_novo}\nHashes que diferem: {}", hashes_divergentes.join(", ")));
                            });
                            row.col(|ui| {
                                ui.add(egui::Label::new(format!("{} → {}", bytes_texto(*tamanho_antigo), bytes_texto(*tamanho_novo))).truncate());
                            });
                            row.col(|ui| {
                                ui.label(modificado_em.as_deref().unwrap_or("–"));
                            });
                        }
                        _ => {
                            for _ in 0..3 {
                                row.col(|_| {});
                            }
                        }
                    }
                });
            });
    });
    if exportar {
        st.exportar_reconferencia();
    }
    if !aberta {
        st.lote.reconf.resultado = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alterado() -> ItemReconferido {
        ItemReconferido {
            caminho: "C:\\p\\a.mp4".into(),
            situacao: Situacao::Alterado {
                sha256_antigo: "aa".repeat(32),
                sha256_novo: "bb".repeat(32),
                tamanho_antigo: 1_234_567,
                tamanho_novo: 999,
                modificado_em: Some("2026-12-07T10:00:00Z".into()),
                hashes_divergentes: vec!["SHA-512".into(), "SHA-256".into()],
            },
        }
    }

    fn reconferencia() -> Reconferencia {
        Reconferencia {
            itens: vec![
                ItemReconferido { caminho: "ok".into(), situacao: Situacao::Integro },
                alterado(),
                ItemReconferido { caminho: "sumiu".into(), situacao: Situacao::Ausente },
                ItemReconferido { caminho: "erro".into(), situacao: Situacao::ErroDeLeitura { mensagem: "acesso negado; com ponto e vírgula".into() } },
                ItemReconferido { caminho: "sem".into(), situacao: Situacao::SemReferencia },
            ],
            cancelada: false,
            iniciada_em: "2026-12-07T10:00:00Z".into(),
            concluida_em: "2026-12-07T10:00:05Z".into(),
        }
    }

    #[test]
    fn abreviacao_e_tamanhos() {
        assert_eq!(abreviar(&"ab".repeat(32), 12), "abababababab…");
        assert_eq!(abreviar("abc", 12), "abc");
        assert_eq!(bytes_texto(0), "0 bytes");
        assert_eq!(bytes_texto(999), "999 bytes");
        assert_eq!(bytes_texto(1_234_567), "1.234.567 bytes");
    }

    #[test]
    fn resumo_em_texto() {
        let mut r = reconferencia();
        let t = texto_resumo(&r);
        assert!(t.starts_with("5 item(ns) conferido(s): 1 íntegro(s), 1 com hash diferente, 1 ausente(s), 1 com erro de leitura, 1 sem hash guardado."), "{t}");
        assert!(!t.contains("cancelada"));
        r.cancelada = true;
        assert!(texto_resumo(&r).contains("cancelada"));
    }

    #[test]
    fn csv_so_dos_nao_integros() {
        let c = csv(&reconferencia());
        assert!(c.starts_with('\u{FEFF}'));
        let linhas: Vec<&str> = c.lines().collect();
        // Cabeçalho + 4 não íntegros; o íntegro não aparece.
        assert_eq!(linhas.len(), 5, "{c}");
        assert!(!c.contains("\nok;") && !c.contains(";ok;"));
        assert!(c.contains("1234567") && c.contains("SHA-512, SHA-256"));
        // Todas as linhas têm o mesmo número de colunas (a mensagem com ';' vem entre aspas).
        let colunas = |l: &str| l.matches(';').count();
        assert_eq!(colunas(linhas[1]), 8);
        assert_eq!(colunas(linhas[2]), 8);
        assert!(c.contains("\"acesso negado; com ponto e vírgula\""));
    }
}
