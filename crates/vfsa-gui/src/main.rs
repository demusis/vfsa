#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! VFSA GUI: analisador forense de estrutura de arquivos de mídia.
//! A evidência é aberta somente para leitura; o aplicativo nunca grava no
//! arquivo analisado nem ao lado dele.

mod ajuda;
mod anotacoes_io;
mod app;
mod avaliacao;
mod buscas;
mod caso_ui;
mod comparacao;
mod document;
mod editor_perfil;
mod extrair_ui;
mod grafico;
mod grupo_ui;
mod panels;
mod perfis_lembrados;
mod reconferir_ui;
mod search;
mod tabela_lote;

use std::path::PathBuf;

fn main() -> eframe::Result {
    // Argumentos de linha de comando: arquivos a abrir.
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let opcoes = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1500.0, 900.0])
            .with_min_inner_size([800.0, 500.0])
            .with_title("VFSA")
            .with_icon(eframe::icon_data::from_png_bytes(ajuda::ICONE_PNG).unwrap_or_default())
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("VFSA", opcoes, Box::new(move |cc| Ok(Box::new(app::VfsaApp::new(cc, args)))))
}
