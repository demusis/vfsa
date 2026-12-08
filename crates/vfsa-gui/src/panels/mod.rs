//! Painéis acoplíveis. Cada módulo expõe `ui(ui, estado)`.

pub mod anotacoes;
pub mod comparar;
pub mod explorador;
pub mod grafico;
pub mod estrutura;
pub mod hex;
pub mod linha_tempo;
pub mod lote;
pub mod mediainfo;
pub mod mensagens;
pub mod perfis;
pub mod propriedades;
pub mod quadros;

use eframe::egui::{self, Color32, FontId, Painter, Pos2, Ui};
use vfsa_core::Severity;

use crate::document::Category;

/// Altura padrão de linha (listas densas).
pub const ALTURA_LINHA: f32 = 18.0;

pub fn mono() -> FontId {
    FontId::monospace(12.5)
}

/// Largura de um caractere da fonte monoespaçada.
pub fn largura_char(ui: &Ui) -> f32 {
    ui.painter().layout_no_wrap("0".into(), mono(), Color32::WHITE).size().x
}

pub fn cor_categoria(cat: Category) -> Color32 {
    match cat {
        Category::Identificacao => Color32::from_rgb(150, 110, 200),
        Category::Conteiner => Color32::from_rgb(70, 130, 210),
        Category::Cabecalho => Color32::from_rgb(60, 170, 120),
        Category::Codec => Color32::from_rgb(220, 90, 150),
        Category::TabelaAmostras => Color32::from_rgb(40, 170, 180),
        Category::Dados => Color32::from_rgb(230, 140, 40),
        Category::Preenchimento => Color32::from_rgb(130, 130, 130),
        Category::Outro => Color32::from_rgb(170, 170, 100),
    }
}

pub fn cor_severidade(sev: Severity) -> Color32 {
    match sev {
        Severity::Error => Color32::from_rgb(225, 60, 60),
        Severity::Warning => Color32::from_rgb(225, 180, 30),
        Severity::Info => Color32::from_rgb(70, 140, 235),
    }
}

pub fn cor_estado(e: vfsa_rules::Estado) -> Color32 {
    use vfsa_rules::Estado::*;
    match e {
        Falha => Color32::from_rgb(225, 60, 60),
        Aviso => Color32::from_rgb(225, 180, 30),
        Info => Color32::from_rgb(70, 140, 235),
        Passa => Color32::from_rgb(60, 180, 90),
        NaoAplicavel => Color32::from_rgb(140, 140, 140),
    }
}

pub fn rotulo_severidade(sev: Severity) -> &'static str {
    match sev {
        Severity::Error => "Erro",
        Severity::Warning => "Aviso",
        Severity::Info => "Info",
    }
}

pub fn ponto_severidade(painter: &Painter, centro: Pos2, sev: Severity) {
    painter.circle_filled(centro, 4.0, cor_severidade(sev));
}

/// Cor de realce de seleção coerente com o tema.
pub fn cor_selecao(ui: &Ui) -> Color32 {
    ui.visuals().selection.bg_fill.gamma_multiply(0.75)
}

/// Nenhum analisador estrutural reconheceu o arquivo (`vfsa_core::parse`).
pub fn formato_desconhecido(l: &crate::document::Loaded) -> bool {
    l.parsed.format == "desconhecido"
}

pub fn aviso_formato_desconhecido(ui: &mut Ui) {
    ui.add_space(12.0);
    ui.vertical_centered(|ui| {
        ui.weak("Formato não reconhecido pelo analisador estrutural. As abas Hex e MediaInfo continuam disponíveis.");
    });
}

pub fn sem_documento(ui: &mut Ui) {
    ui.add_space(12.0);
    ui.vertical_centered(|ui| {
        ui.weak("Nenhum arquivo aberto.\nUse Arquivo > Abrir… (Ctrl+O) ou arraste arquivos para a janela.");
    });
}

/// Texto "n de m" etc. não pertence aqui; este módulo só tem utilidades de desenho.
pub fn cor_fraca(ui: &Ui) -> Color32 {
    ui.visuals().weak_text_color()
}

pub fn cor_texto(ui: &Ui) -> Color32 {
    ui.visuals().text_color()
}

/// Triângulo de expansão: `aberto` aponta para baixo, senão para a direita.
pub fn seta(painter: &Painter, centro: Pos2, aberto: bool, cor: Color32) {
    let r = 4.0;
    let pts = if aberto {
        vec![
            Pos2::new(centro.x - r, centro.y - r * 0.5),
            Pos2::new(centro.x + r, centro.y - r * 0.5),
            Pos2::new(centro.x, centro.y + r * 0.7),
        ]
    } else {
        vec![
            Pos2::new(centro.x - r * 0.5, centro.y - r),
            Pos2::new(centro.x - r * 0.5, centro.y + r),
            Pos2::new(centro.x + r * 0.7, centro.y),
        ]
    };
    painter.add(egui::Shape::convex_polygon(pts, cor, egui::Stroke::NONE));
}

const ID_PEDIR_ABRIR: &str = "vfsa_pedir_abrir";

/// Pede ao aplicativo que mostre o diálogo de abrir arquivo no próximo quadro.
pub fn pedir_abrir(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(ID_PEDIR_ABRIR), true));
    ctx.request_repaint();
}

pub fn tomar_pedido_abrir(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(egui::Id::unique(ID_PEDIR_ABRIR))).unwrap_or(false)
}

/// Estado vazio do painel central, com o botão de abrir em destaque.
pub fn sem_documento_com_botao(ui: &mut Ui) {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.heading("Nenhum arquivo aberto");
        ui.add_space(8.0);
        if ui.add(egui::Button::new(egui::RichText::new("Abrir arquivo…").size(16.0)).min_size(egui::vec2(200.0, 36.0))).clicked() {
            pedir_abrir(ui.ctx());
        }
        ui.add_space(8.0);
        ui.weak("Ou arraste arquivos para esta janela (Ctrl+O também abre).");
    });
}
