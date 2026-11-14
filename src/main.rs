// Nessuna finestra di console nella versione per l'utente.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod catalogo;
mod editor;
mod esercizi;
mod font_metrics;
mod model;
mod pdf;
mod store;

use eframe::egui;

const TITOLO: &str = "Schede allenamento - Relax Fitness";

fn errore_fatale(testo: &str) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(TITOLO)
        .set_description(testo)
        .show();
}

fn main() {
    let store = match store::Store::predefinito() {
        Ok(s) => s,
        Err(e) => {
            return errore_fatale(&format!(
                "Impossibile preparare la cartella dei dati:\n\n{e}"
            ));
        }
    };
    let opzioni = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITOLO)
            // Barra del titolo e delle applicazioni. Pixel RGBA 64x64 ricavati da assets/icona.ico.
            .with_icon(egui::IconData {
                rgba: include_bytes!("../assets/icona_64.rgba").to_vec(),
                width: 64,
                height: 64,
            })
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([760.0, 480.0]),
        ..Default::default()
    };
    if let Err(e) = eframe::run_native(
        TITOLO,
        opzioni,
        Box::new(|cc| Ok(Box::new(app::App::new(&cc.egui_ctx, store)))),
    ) {
        errore_fatale(&format!("Impossibile avviare l'applicazione:\n\n{e}"));
    }
}
