//! Interfaccia: elenco clienti, editor della scheda, salvataggio automatico, annulla/ripeti.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::Local;
use eframe::egui::{self, Color32, Id, Key, KeyboardShortcut, Modifiers, RichText};

use crate::catalogo::{Catalogo, Personali};
use crate::editor::{Editor, normalizza_campo};
use crate::model::{
    GYM_LINE, MAX_NOME, MAX_OSSERVAZIONI, MAX_TESTO, Riga, Scheda, now_iso, parse_iso,
    valida_scheda,
};
use crate::pdf;
use crate::store::{self, Store};

const SALVA_DOPO: Duration = Duration::from_millis(400);
const DURATA_MESSAGGIO: Duration = Duration::from_secs(6);
const MAX_IMPORT_PDF: usize = 500;

const NAVY: Color32 = Color32::from_rgb(18, 59, 112);
const ROSSO: Color32 = Color32::from_rgb(237, 28, 36);
const INTESTAZIONE: Color32 = Color32::from_rgb(245, 92, 92);

/// Colonne della tabella: chiave (per la cronologia), titolo, quota della larghezza disponibile.
const COLONNE: [(&str, &str, f32); 4] = [
    ("esercizio", "Esercizio", 0.38),
    ("serie", "Serie x Rep", 0.16),
    ("peso", "Peso", 0.16),
    ("note", "Note", 0.30),
];

fn cella(r: &mut Riga, c: usize) -> &mut String {
    match c {
        0 => &mut r.esercizio,
        1 => &mut r.serie,
        2 => &mut r.peso,
        _ => &mut r.note,
    }
}

fn id_cella(scheda: &str, g: usize, r: usize, c: usize) -> Id {
    Id::unique(("cella", scheda, g, r, c))
}

struct Messaggio {
    testo: String,
    errore: bool,
    scade: Option<Instant>,
}

enum Azione {
    EliminaRiga(usize, usize),
    EliminaGiorno(usize),
    EliminaScheda,
    EliminaEsercizio(String, String),
    ImportaArchivio(Vec<Scheda>, Personali),
    ImportaPdf(Vec<PathBuf>),
}

struct Conferma {
    testo: String,
    azione: Azione,
}

/// Elenco dei suggerimenti aperto sotto la cella Esercizio della riga `r` del giorno `g`.
struct Suggerimenti {
    g: usize,
    r: usize,
    tutti: bool,
    scelto: Option<usize>,
}

#[derive(Default)]
struct DialogoEsercizi {
    elimina: bool,
    gruppo: String,
    nome: String,
    errore: Option<String>,
}

/// Dato del trascinamento di una riga: giorno e posizione di partenza.
struct RigaTrascinata {
    g: usize,
    r: usize,
}

/// Quello che l'utente ha fatto mentre si disegnava l'editor: si applica dopo, a disegno finito.
enum Evento {
    Cambiato(String),
    Annulla,
    Ripeti,
    AggiungiGiorno,
    AggiungiRigaATutti,
    AggiungiRiga(usize),
    EliminaRiga(usize, usize),
    /// Giorno, riga trascinata, punto di inserimento.
    SpostaRiga(usize, usize, usize),
    SpostaGiorno(usize, bool),
    EliminaGiorno(usize),
    Duplica,
    EliminaScheda,
    ScaricaPdf,
    Invio(usize, usize, usize),
    ApriSuggerimenti(usize, usize, bool),
    ChiudiSuggerimenti,
}

pub struct App {
    store: Store,
    schede: Vec<Scheda>,
    editor: Option<Editor>,
    filtro: String,
    catalogo: Catalogo,
    msg: Option<Messaggio>,
    stato_salvataggio: Option<(String, bool)>,
    salva_entro: Option<Instant>,
    conferma: Option<Conferma>,
    sug: Option<Suggerimenti>,
    sug_rect: Option<egui::Rect>,
    dialogo: Option<DialogoEsercizi>,
}

impl App {
    pub fn new(ctx: &egui::Context, store: Store) -> Self {
        ctx.set_theme(egui::Theme::Light);
        ctx.global_style_mut(|s| {
            s.spacing.item_spacing = egui::vec2(8.0, 6.0);
            s.spacing.button_padding = egui::vec2(10.0, 5.0);
        });
        let mut errori = Vec::new();
        let schede = match store.tutte() {
            Ok(c) => {
                if !c.illeggibili.is_empty() {
                    errori.push(format!(
                        "Schede non leggibili (i file non sono stati toccati): {}",
                        c.illeggibili.join("; ")
                    ));
                }
                c.schede
            }
            Err(e) => {
                errori.push(format!("Archivio locale non disponibile: {e}"));
                Vec::new()
            }
        };
        let personali = store.personali().unwrap_or_else(|e| {
            errori.push(format!("Esercizi aggiunti da te non leggibili: {e}"));
            Personali::new()
        });
        let mut app = App {
            store,
            schede,
            editor: None,
            filtro: String::new(),
            catalogo: Catalogo::new(personali),
            msg: None,
            stato_salvataggio: None,
            salva_entro: None,
            conferma: None,
            sug: None,
            sug_rect: None,
            dialogo: None,
        };
        let prima = app.ordinate().first().map(|s| s.id.clone());
        app.seleziona(prima.as_deref());
        if !errori.is_empty() {
            app.errore(errori.join("\n"));
        }
        app
    }

    // ---- Messaggi ----

    fn info(&mut self, testo: impl Into<String>) {
        self.msg = Some(Messaggio {
            testo: testo.into(),
            errore: false,
            scade: Some(Instant::now() + DURATA_MESSAGGIO),
        });
    }

    fn errore(&mut self, testo: impl Into<String>) {
        self.msg = Some(Messaggio {
            testo: testo.into(),
            errore: true,
            scade: None,
        });
    }

    fn avviso(&mut self, testo: String, errore: bool) {
        if errore {
            self.errore(testo)
        } else {
            self.info(testo)
        }
    }

    // ---- Elenco e salvataggio ----

    fn ordinate(&self) -> Vec<&Scheda> {
        let mut v: Vec<&Scheda> = self.schede.iter().collect();
        v.sort_by(|a, b| b.modificata.cmp(&a.modificata));
        v
    }

    fn aggiorna_elenco(&mut self, s: &Scheda) {
        match self.schede.iter_mut().find(|x| x.id == s.id) {
            Some(x) => *x = s.clone(),
            None => self.schede.push(s.clone()),
        }
    }

    /// Scrive subito le modifiche in sospeso. Falso se il salvataggio non è riuscito.
    fn salva_ora(&mut self) -> bool {
        self.salva_entro = None;
        let Some(ed) = &mut self.editor else {
            return true;
        };
        if !ed.da_salvare {
            return true;
        }
        ed.scheda.modificata = now_iso();
        match self.store.salva(&ed.scheda) {
            Ok(()) => {
                ed.da_salvare = false;
                let copia = ed.scheda.clone();
                self.aggiorna_elenco(&copia);
                self.stato_salvataggio = Some((
                    format!("Salvato alle {}", Local::now().format("%H:%M")),
                    false,
                ));
                true
            }
            Err(e) => {
                self.stato_salvataggio = Some((format!("Salvataggio NON riuscito: {e}"), true));
                false
            }
        }
    }

    fn programma_salvataggio(&mut self) {
        self.stato_salvataggio = Some(("Modifiche non ancora salvate...".into(), false));
        self.salva_entro = Some(Instant::now() + SALVA_DOPO);
    }

    /// Prima di cambiare scheda si salva: se il salvataggio fallisce si resta dove si è, per non perdere niente.
    fn seleziona(&mut self, id: Option<&str>) -> bool {
        if !self.salva_ora() {
            self.errore("La scheda aperta non si è potuta salvare: risolvi il problema prima di cambiare scheda.");
            return false;
        }
        self.editor = id
            .and_then(|id| self.schede.iter().find(|s| s.id == id))
            .cloned()
            .map(Editor::new);
        self.stato_salvataggio = None;
        self.sug = None;
        true
    }

    fn crea_scheda(&mut self, s: Scheda) -> Result<(), String> {
        if !self.salva_ora() {
            return Err("la scheda aperta non si è potuta salvare.".into());
        }
        self.store.salva(&s)?;
        self.aggiorna_elenco(&s);
        self.seleziona(Some(&s.id));
        Ok(())
    }

    fn ricarica_elenco(&mut self) -> Result<(), String> {
        let c = self.store.tutte()?;
        self.schede = c.schede;
        Ok(())
    }

    // ---- Azioni sulle schede ----

    fn nuova(&mut self, ctx: &egui::Context) {
        self.msg = None;
        let s = Scheda::nuova();
        let id = s.id.clone();
        match self.crea_scheda(s) {
            Ok(()) => ctx.memory_mut(|m| m.request_focus(Id::unique(("cliente", id.as_str())))),
            Err(e) => self.errore(format!("Creazione non riuscita: {e}")),
        }
    }

    fn duplica(&mut self) {
        let Some(ed) = &self.editor else { return };
        let copia = serde_json::to_value(&ed.scheda)
            .map_err(|e| e.to_string())
            .and_then(|v| valida_scheda(&v, false));
        let esito = copia.and_then(|mut c| {
            c.cliente = format!("{} (COPIA)", c.cliente)
                .chars()
                .take(MAX_NOME)
                .collect();
            c.creata = now_iso();
            c.modificata = c.creata.clone();
            self.crea_scheda(c)
        });
        match esito {
            Ok(()) => self.info("Scheda duplicata."),
            Err(e) => self.errore(format!("Duplicazione non riuscita: {e}")),
        }
    }

    fn elimina_scheda(&mut self) {
        let Some(ed) = self.editor.take() else { return };
        self.salva_entro = None;
        if let Err(e) = self.store.elimina(&ed.scheda.id) {
            self.editor = Some(ed);
            self.errore(format!("Eliminazione non riuscita: {e}"));
            return;
        }
        self.schede.retain(|s| s.id != ed.scheda.id);
        let prossima = self.ordinate().first().map(|s| s.id.clone());
        self.seleziona(prossima.as_deref());
        self.info("Scheda eliminata.");
    }

    fn scarica_pdf(&mut self) {
        self.salva_ora();
        let Some(ed) = &self.editor else { return };
        let nome = pdf::nome_file_pdf(&ed.scheda);
        let byte = match pdf::crea_pdf(&ed.scheda) {
            Ok(b) => b,
            Err(e) => return self.errore(format!("Creazione del PDF non riuscita: {e}")),
        };
        let Some(path) = rfd::FileDialog::new()
            .set_title("Salva il PDF della scheda")
            .set_file_name(&nome)
            .add_filter("PDF", &["pdf"])
            .save_file()
        else {
            return;
        };
        match std::fs::write(&path, byte) {
            Ok(()) => self.info(format!("PDF salvato: {}", path.display())),
            Err(e) => self.errore(format!("Salvataggio del PDF non riuscito: {e}")),
        }
    }

    fn scheda_da_pdf(path: &Path) -> Result<Scheda, String> {
        let dim = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
        if dim > pdf::MAX_PDF_BYTES {
            return Err("il file è troppo grande.".into());
        }
        let byte = std::fs::read(path).map_err(|e| e.to_string())?;
        let mut s = pdf::leggi_pdf(&byte)?;
        if s.cliente.is_empty() {
            let nome = path
                .file_stem()
                .map(|n| n.to_string_lossy().to_uppercase())
                .unwrap_or_default();
            s.cliente = nome.chars().take(MAX_NOME).collect();
        }
        Ok(s)
    }

    fn apri_pdf(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Apri il PDF di una scheda")
            .add_filter("PDF", &["pdf"])
            .pick_file()
        else {
            return;
        };
        self.msg = None;
        match Self::scheda_da_pdf(&path).and_then(|s| self.crea_scheda(s)) {
            Ok(()) => self.info("Scheda aperta dal PDF: dati completi e identici all'originale."),
            Err(e) => self.errore(format!("Impossibile aprire il PDF: {e}")),
        }
    }

    fn importa(&mut self) {
        let Some(mut file) = rfd::FileDialog::new()
            .set_title("Importa un archivio (.json) o dei PDF")
            .add_filter("Archivio o PDF", &["json", "pdf"])
            .pick_files()
        else {
            return;
        };
        self.msg = None;
        file.sort();
        if let Err(e) = self.prepara_importazione(file) {
            self.errore(format!("Impossibile importare: {e}"));
        }
    }

    fn prepara_importazione(&mut self, file: Vec<PathBuf>) -> Result<(), String> {
        let estensione = |p: &PathBuf| {
            p.extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        };
        let (json, pdf): (Vec<PathBuf>, Vec<PathBuf>) =
            file.into_iter().partition(|p| estensione(p) == "json");
        if pdf.iter().any(|p| estensione(p) != "pdf") {
            return Err("sono accettati solo file .json e .pdf.".into());
        }
        if !json.is_empty() && !pdf.is_empty() {
            return Err("scegli o un archivio .json o dei PDF, non entrambi.".into());
        }
        if json.len() > 1 {
            return Err("scegli un solo archivio .json.".into());
        }
        if pdf.len() > MAX_IMPORT_PDF {
            return Err(format!(
                "troppi PDF in una volta (massimo {MAX_IMPORT_PDF})."
            ));
        }
        if let Some(path) = json.first() {
            if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > store::MAX_ARCHIVE_BYTES
            {
                return Err("il file è troppo grande.".into());
            }
            let testo = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            let (schede, personali) = store::leggi_archivio(&testo)?;
            let n_pers: usize = personali.values().map(Vec::len).sum();
            let extra = if n_pers > 0 {
                format!(" e {n_pers} esercizi aggiunti a mano")
            } else {
                String::new()
            };
            self.conferma = Some(Conferma {
                testo: format!(
                    "Importare {} schede{extra}?\nQuelle già presenti con lo stesso identificativo verranno sostituite.",
                    schede.len()
                ),
                azione: Azione::ImportaArchivio(schede, personali),
            });
        } else {
            self.conferma = Some(Conferma {
                testo: format!(
                    "Importare {} PDF?\nOgni PDF diventa una scheda nuova: importando due volte gli stessi PDF le schede risulteranno doppie.",
                    pdf.len()
                ),
                azione: Azione::ImportaPdf(pdf),
            });
        }
        Ok(())
    }

    fn importa_archivio(
        &mut self,
        schede: Vec<Scheda>,
        personali: Personali,
    ) -> Result<String, String> {
        if !self.salva_ora() {
            return Err("la scheda aperta non si è potuta salvare.".into());
        }
        self.store.salva_tante(&schede)?;
        let (uniti, n_pers) = self.catalogo.con_uniti(&personali);
        if n_pers > 0 {
            self.store.salva_personali(&uniti)?;
            self.catalogo.imposta(uniti);
        }
        let aperta = self.editor.as_ref().map(|e| e.scheda.id.clone());
        self.ricarica_elenco()?;
        // Riapre la scheda corrente dall'archivio: l'importazione potrebbe averla sostituita
        self.editor = None;
        self.seleziona(aperta.as_deref());
        let mut msg = format!("Importate {} schede.", schede.len());
        if n_pers > 0 {
            msg += &format!(" Aggiunti {n_pers} esercizi all'elenco.");
        }
        Ok(msg)
    }

    fn importa_pdf(&mut self, file: Vec<PathBuf>) -> Result<(String, bool), String> {
        let mut schede = Vec::new();
        let mut falliti = Vec::new();
        for path in &file {
            match Self::scheda_da_pdf(path) {
                Ok(s) => schede.push(s),
                Err(e) => falliti.push(format!(
                    "{} ({e})",
                    path.file_name()
                        .map(|n| n.to_string_lossy())
                        .unwrap_or_default()
                )),
            }
        }
        if !schede.is_empty() {
            if !self.salva_ora() {
                return Err("la scheda aperta non si è potuta salvare.".into());
            }
            self.store.salva_tante(&schede)?;
            self.ricarica_elenco()?;
            self.editor = None;
            self.seleziona(schede.last().map(|s| s.id.as_str()));
        }
        let mut msg = format!("Importate {} schede su {} PDF.", schede.len(), file.len());
        if !falliti.is_empty() {
            msg += &format!(" Non importati: {}.", falliti.join("; "));
        }
        Ok((msg, !falliti.is_empty()))
    }

    fn esporta(&mut self) {
        self.salva_ora();
        let nome = format!("Archivio_schede_{}.json", Local::now().format("%Y-%m-%d"));
        let Some(path) = rfd::FileDialog::new()
            .set_title("Esporta l'archivio delle schede")
            .set_file_name(&nome)
            .add_filter("Archivio", &["json"])
            .save_file()
        else {
            return;
        };
        match std::fs::write(
            &path,
            store::esporta_archivio(&self.schede, self.catalogo.personali()),
        ) {
            Ok(()) => self.info(format!(
                "Archivio esportato ({} schede) in {}. Conservalo come copia di sicurezza.",
                self.schede.len(),
                path.display()
            )),
            Err(e) => self.errore(format!("Esportazione non riuscita: {e}")),
        }
    }

    fn esegui(&mut self, azione: Azione) {
        match azione {
            Azione::EliminaRiga(g, r) => {
                if let Some(ed) = &mut self.editor {
                    ed.elimina_riga(g, r);
                    self.programma_salvataggio();
                }
            }
            Azione::EliminaGiorno(g) => {
                if let Some(ed) = &mut self.editor {
                    match ed.elimina_giorno(g) {
                        Ok(()) => self.programma_salvataggio(),
                        Err(e) => self.errore(e),
                    }
                }
            }
            Azione::EliminaScheda => self.elimina_scheda(),
            Azione::EliminaEsercizio(gruppo, nome) => {
                let nuovi = self.catalogo.senza(&gruppo, &nome);
                match self.store.salva_personali(&nuovi) {
                    Ok(()) => {
                        self.catalogo.imposta(nuovi);
                        self.info("Esercizio eliminato dall'elenco.");
                    }
                    Err(e) => self.errore(e),
                }
            }
            Azione::ImportaArchivio(schede, personali) => {
                match self.importa_archivio(schede, personali) {
                    Ok(m) => self.info(m),
                    Err(e) => self.errore(format!("Impossibile importare: {e}")),
                }
            }
            Azione::ImportaPdf(file) => match self.importa_pdf(file) {
                Ok((m, errore)) => self.avviso(m, errore),
                Err(e) => self.errore(format!("Impossibile importare: {e}")),
            },
        }
    }

    // ---- Eventi dell'editor ----

    fn applica(&mut self, ctx: &egui::Context, ev: Evento) {
        let Some(ed) = &mut self.editor else { return };
        let sid = ed.scheda.id.clone();
        let mut fuoco = None;
        let mut errore = None;
        match ev {
            Evento::Cambiato(campo) => {
                if ed.registra(&campo, Instant::now()) {
                    self.programma_salvataggio();
                }
                return;
            }
            Evento::Annulla => ed.annulla(),
            Evento::Ripeti => ed.ripeti(),
            Evento::AggiungiGiorno => errore = ed.aggiungi_giorno().err(),
            Evento::AggiungiRigaATutti => match ed.aggiungi_riga_a_tutti() {
                Ok(0) => {}
                Ok(pieni) => {
                    errore = Some(format!(
                        "Riga aggiunta; {pieni} allenamenti erano già pieni e non sono stati modificati."
                    ))
                }
                Err(e) => errore = Some(e),
            },
            Evento::AggiungiRiga(g) => errore = ed.aggiungi_riga(g).err(),
            Evento::EliminaRiga(g, r) => {
                if ed.scheda.giorni[g].righe[r].ha_testo() {
                    self.conferma = Some(Conferma {
                        testo: "Eliminare questa riga? Puoi recuperarla con \"Annulla\".".into(),
                        azione: Azione::EliminaRiga(g, r),
                    });
                    return;
                }
                ed.elimina_riga(g, r);
            }
            Evento::SpostaRiga(g, da, verso) => ed.sposta_riga(g, da, verso),
            Evento::SpostaGiorno(g, su) => ed.sposta_giorno(g, su),
            Evento::EliminaGiorno(g) => {
                let giorno = &ed.scheda.giorni[g];
                if ed.scheda.giorni.len() > 1
                    && (!giorno.nome.is_empty() || giorno.righe.iter().any(Riga::ha_testo))
                {
                    self.conferma = Some(Conferma {
                        testo: format!(
                            "Eliminare l'allenamento \"{}\"? Puoi recuperarlo con \"Annulla\".",
                            giorno.nome
                        ),
                        azione: Azione::EliminaGiorno(g),
                    });
                    return;
                }
                errore = ed.elimina_giorno(g).err();
            }
            Evento::Invio(g, r, c) => {
                if r + 1 < ed.scheda.giorni[g].righe.len() {
                    fuoco = Some(id_cella(&sid, g, r + 1, c));
                } else {
                    match ed.aggiungi_riga(g) {
                        Ok(nuova) => fuoco = Some(id_cella(&sid, g, nuova, c)),
                        Err(e) => errore = Some(e),
                    }
                }
            }
            Evento::ApriSuggerimenti(g, r, tutti) => {
                self.sug = Some(Suggerimenti {
                    g,
                    r,
                    tutti,
                    scelto: None,
                });
                return;
            }
            Evento::ChiudiSuggerimenti => {
                self.sug = None;
                return;
            }
            Evento::Duplica => return self.duplica(),
            Evento::ScaricaPdf => return self.scarica_pdf(),
            Evento::EliminaScheda => {
                let nome = if ed.scheda.cliente.is_empty() {
                    "senza nome".to_string()
                } else {
                    ed.scheda.cliente.clone()
                };
                self.conferma = Some(Conferma {
                    testo: format!(
                        "Eliminare definitivamente la scheda di \"{nome}\"?\nNon si può annullare. Se ti serve, scarica prima il PDF."
                    ),
                    azione: Azione::EliminaScheda,
                });
                return;
            }
        }
        if ed.da_salvare {
            self.programma_salvataggio();
        }
        self.sug = None;
        if let Some(id) = fuoco {
            ctx.memory_mut(|m| m.request_focus(id));
        }
        if let Some(e) = errore {
            self.errore(e);
        }
    }

    // ---- Disegno ----

    fn barra_laterale(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            egui::Frame::new()
                .fill(ROSSO)
                .corner_radius(6)
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("RF")
                            .strong()
                            .color(Color32::WHITE)
                            .size(18.0),
                    );
                });
            ui.vertical(|ui| {
                ui.label(RichText::new("Schede allenamento").strong().color(NAVY));
                ui.small("Relax Fitness");
            });
        });
        ui.add_space(6.0);
        let w = ui.available_width();
        if ui
            .add_sized(
                [w, 32.0],
                egui::Button::new(
                    RichText::new("+ Nuova scheda")
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(NAVY),
            )
            .clicked()
        {
            let ctx = ui.ctx().clone();
            self.nuova(&ctx);
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.filtro)
                .hint_text("Cerca cliente")
                .desired_width(f32::INFINITY),
        );

        egui::Panel::bottom("azioni")
            .show_separator_line(true)
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.small("ESERCIZI");
                if ui
                    .add_sized([w, 26.0], egui::Button::new("Gestisci esercizi"))
                    .clicked()
                {
                    self.dialogo = Some(DialogoEsercizi::default());
                }
                ui.small("PDF E ARCHIVIO");
                if ui
                    .add_sized([w, 26.0], egui::Button::new("Apri PDF"))
                    .clicked()
                {
                    self.apri_pdf();
                }
                ui.horizontal(|ui| {
                    let mezza = (w - ui.spacing().item_spacing.x) / 2.0;
                    if ui
                        .add_sized([mezza, 26.0], egui::Button::new("Importa"))
                        .on_hover_text("Importa un archivio di schede (.json) o più PDF insieme")
                        .clicked()
                    {
                        self.importa();
                    }
                    if ui
                        .add_sized([mezza, 26.0], egui::Button::new("Esporta"))
                        .on_hover_text("Esporta l'archivio di tutte le schede")
                        .clicked()
                    {
                        self.esporta();
                    }
                });
                ui.add_space(4.0);
            });

        let q = self.filtro.trim().to_uppercase();
        let aperta = self.editor.as_ref().map(|e| e.scheda.id.clone());
        let voci: Vec<(String, String, String)> = self
            .ordinate()
            .into_iter()
            .filter(|s| q.is_empty() || s.cliente.to_uppercase().contains(&q))
            .map(|s| {
                let n = s.giorni.len();
                let data = parse_iso(&s.modificata)
                    .map(pdf::data_locale)
                    .unwrap_or_default();
                let nome = if s.cliente.is_empty() {
                    "Senza nome".to_string()
                } else {
                    s.cliente.clone()
                };
                (
                    s.id.clone(),
                    nome,
                    format!(
                        "{n} {} - {data}",
                        if n == 1 { "allenamento" } else { "allenamenti" }
                    ),
                )
            })
            .collect();
        let mut scelta = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                if voci.is_empty() {
                    ui.label(if self.schede.is_empty() {
                        "Nessuna scheda salvata."
                    } else {
                        "Nessun risultato."
                    });
                }
                for (id, nome, sotto) in voci {
                    let sel = aperta.as_deref() == Some(id.as_str());
                    let r = ui.add_sized(
                        [ui.available_width(), 0.0],
                        egui::Button::selectable(sel, RichText::new(format!("{nome}\n{sotto}"))),
                    );
                    if r.clicked() && !sel {
                        scelta = Some(id);
                    }
                }
            });
        if let Some(id) = scelta {
            self.seleziona(Some(&id));
        }
    }

    fn messaggio(&mut self, ui: &mut egui::Ui) {
        if let Some(m) = &self.msg {
            if m.scade.is_some_and(|t| Instant::now() >= t) {
                self.msg = None;
                return;
            }
            if let Some(t) = m.scade {
                ui.ctx()
                    .request_repaint_after(t.saturating_duration_since(Instant::now()));
            }
            let (fondo, testo) = if m.errore {
                (
                    Color32::from_rgb(255, 236, 200),
                    Color32::from_rgb(120, 60, 0),
                )
            } else {
                (
                    Color32::from_rgb(222, 240, 226),
                    Color32::from_rgb(20, 80, 40),
                )
            };
            let mut chiudi = false;
            egui::Frame::new()
                .fill(fondo)
                .corner_radius(6)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui.small_button("✖").on_hover_text("Chiudi").clicked() {
                            chiudi = true;
                        }
                        ui.add(egui::Label::new(RichText::new(&m.testo).color(testo)).wrap());
                    });
                });
            if chiudi {
                self.msg = None;
            }
            ui.add_space(6.0);
        }
    }

    fn area_editor(&mut self, ui: &mut egui::Ui) {
        let Some(ed) = &mut self.editor else {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label("Seleziona una scheda a sinistra oppure creane una nuova.")
            });
            return;
        };
        let mut eventi = Vec::new();
        tasti_suggerimenti(ui.ctx(), ed, self.sug.as_mut(), &self.catalogo, &mut eventi);

        let alto = egui::vec2(0.0, 30.0);
        // Le due metà sono closure separate: la destra raccoglie i suoi eventi a parte
        let mut eventi_destra = Vec::new();
        egui::Sides::new().height(34.0).show(
            ui,
            |ui| {
                if ui
                    .add(egui::Button::new("+ Allenamento").min_size(alto))
                    .clicked()
                {
                    eventi.push(Evento::AggiungiGiorno);
                }
                if ui
                    .add(egui::Button::new("+ Riga a tutti").min_size(alto))
                    .on_hover_text("Aggiunge una riga in fondo a ogni allenamento")
                    .clicked()
                {
                    eventi.push(Evento::AggiungiRigaATutti);
                }
                ui.separator();
                if ui
                    .add_enabled(
                        ed.puo_annullare(),
                        egui::Button::new("Annulla modifica").min_size(alto),
                    )
                    .on_hover_text("Torna indietro di un passo (Ctrl+Z fuori dai campi di testo)")
                    .clicked()
                {
                    eventi.push(Evento::Annulla);
                }
            },
            |ui| {
                // Da destra: l'azione principale per prima, quelle secondarie e distruttive nel menu
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Scarica PDF").strong().color(Color32::WHITE),
                        )
                        .fill(NAVY)
                        .min_size(alto),
                    )
                    .clicked()
                {
                    eventi_destra.push(Evento::ScaricaPdf);
                }
                ui.menu_button("Altro", |ui| {
                    if ui.button("Duplica scheda").clicked() {
                        eventi_destra.push(Evento::Duplica);
                    }
                    ui.separator();
                    if ui
                        .button(RichText::new("Elimina scheda...").color(ROSSO))
                        .clicked()
                    {
                        eventi_destra.push(Evento::EliminaScheda);
                    }
                });
            },
        );
        eventi.append(&mut eventi_destra);
        ui.separator();

        let mut ancora = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ancora = disegna_scheda(
                    ui,
                    ed,
                    self.sug.as_ref(),
                    self.stato_salvataggio.as_ref(),
                    &mut eventi,
                );
                scorri_durante_trascinamento(ui);
            });

        let ctx = ui.ctx().clone();
        self.disegna_suggerimenti(&ctx, ancora, &mut eventi);
        for ev in eventi {
            self.applica(&ctx, ev);
        }
    }

    fn disegna_suggerimenti(
        &mut self,
        ctx: &egui::Context,
        ancora: Option<egui::Rect>,
        eventi: &mut Vec<Evento>,
    ) {
        let (Some(sug), Some(ed), Some(ancora)) = (&self.sug, &mut self.editor, ancora) else {
            self.sug = None;
            return;
        };
        let (g, r) = (sug.g, sug.r);
        if g >= ed.scheda.giorni.len() || r >= ed.scheda.giorni[g].righe.len() {
            self.sug = None;
            return;
        }
        let id = id_cella(&ed.scheda.id, g, r, 0);
        let sopra = self
            .sug_rect
            .zip(ctx.pointer_hover_pos())
            .is_some_and(|(rect, p)| rect.contains(p));
        if !ctx.memory(|m| m.has_focus(id)) && !sopra {
            self.sug = None;
            return;
        }
        let voci = self
            .catalogo
            .suggerimenti(&ed.scheda.giorni[g].righe[r].esercizio, sug.tutti);
        if voci.is_empty() {
            self.sug = None;
            return;
        }
        let mut scelto = None;
        let altezza = (ctx.content_rect().bottom() - ancora.bottom() - 12.0).clamp(120.0, 320.0);
        let risposta = egui::Area::new(Id::unique("suggerimenti"))
            .order(egui::Order::Foreground)
            .fixed_pos(ancora.left_bottom() + egui::vec2(0.0, 2.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(ancora.width().max(220.0));
                    egui::ScrollArea::vertical()
                        .max_height(altezza)
                        .show(ui, |ui| {
                            let mut gruppo = "";
                            for (i, v) in voci.iter().enumerate() {
                                if v.gruppo != gruppo {
                                    gruppo = v.gruppo;
                                    ui.label(RichText::new(gruppo).small().strong().color(NAVY));
                                }
                                let r = ui.selectable_label(sug.scelto == Some(i), &v.nome);
                                if sug.scelto == Some(i) {
                                    r.scroll_to_me(None);
                                }
                                if r.clicked() {
                                    scelto = Some(v.nome.clone());
                                }
                            }
                        });
                });
            });
        self.sug_rect = Some(risposta.response.rect);
        if let Some(nome) = scelto {
            *cella(&mut ed.scheda.giorni[g].righe[r], 0) = nome;
            eventi.push(Evento::Cambiato(format!("esercizio:{g}:{r}")));
            ctx.memory_mut(|m| m.request_focus(id));
            self.sug = None;
        }
    }

    fn finestra_conferma(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.conferma else { return };
        let mut esito = None;
        let r = egui::Modal::new(Id::unique("conferma")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.label(&c.testo);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("Annulla").clicked() {
                    esito = Some(false);
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("Conferma").strong().color(Color32::WHITE))
                            .fill(NAVY),
                    )
                    .clicked()
                {
                    esito = Some(true);
                }
            });
        });
        if r.should_close() && esito.is_none() {
            esito = Some(false);
        }
        if let Some(si) = esito {
            let c = self.conferma.take().expect("conferma presente");
            if si {
                self.esegui(c.azione);
            }
        }
    }

    fn finestra_esercizi(&mut self, ctx: &egui::Context) {
        let Some(d) = &mut self.dialogo else { return };
        let mut chiudi = false;
        let mut aggiungi = false;
        let mut elimina = None;
        let personali = self.catalogo.personali().clone();
        let r = egui::Modal::new(Id::unique("esercizi")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading("Gestisci esercizi");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut d.elimina, false, "Aggiungi");
                ui.selectable_value(&mut d.elimina, true, "Elimina");
            });
            ui.separator();
            if d.elimina {
                ui.label("Qui compaiono solo gli esercizi aggiunti da te. Le schede già compilate non cambiano.");
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    if personali.is_empty() {
                        ui.label("Non hai ancora aggiunto esercizi. Quelli del catalogo non si possono eliminare.");
                    }
                    for (gruppo, nomi) in &personali {
                        for nome in nomi {
                            ui.horizontal(|ui| {
                                if ui.button("Elimina").clicked() {
                                    elimina = Some((gruppo.clone(), nome.clone()));
                                }
                                ui.label(RichText::new(gruppo).small().color(Color32::GRAY));
                                ui.label(nome);
                            });
                        }
                    }
                });
                ui.add_space(8.0);
                if ui.button("Chiudi").clicked() {
                    chiudi = true;
                }
            } else {
                ui.label("Gruppo muscolare");
                egui::ComboBox::from_id_salt("gruppo")
                    .width(300.0)
                    .selected_text(if d.gruppo.is_empty() { "Scegli il gruppo" } else { d.gruppo.as_str() })
                    .show_ui(ui, |ui| {
                        for g in Catalogo::gruppi() {
                            ui.selectable_value(&mut d.gruppo, g.to_string(), g);
                        }
                    });
                ui.label("Nome dell'esercizio");
                let r = ui.add_enabled(!d.gruppo.is_empty(), egui::TextEdit::singleline(&mut d.nome).char_limit(crate::catalogo::NOME_MAX).desired_width(300.0));
                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    aggiungi = true;
                }
                if let Some(e) = &d.errore {
                    ui.label(RichText::new(e).color(ROSSO));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Annulla").clicked() {
                        chiudi = true;
                    }
                    if ui.add(egui::Button::new(RichText::new("Aggiungi").strong().color(Color32::WHITE)).fill(NAVY)).clicked() {
                        aggiungi = true;
                    }
                });
            }
        });
        // Con una conferma aperta sopra, Esc e il clic fuori riguardano quella, non questa finestra
        if r.should_close() && self.conferma.is_none() {
            chiudi = true;
        }
        if aggiungi {
            let esito = self
                .catalogo
                .con_aggiunto(&d.gruppo, &d.nome)
                .and_then(|p| self.store.salva_personali(&p).map(|()| p));
            match esito {
                Ok(p) => {
                    let gruppo = std::mem::take(&mut d.gruppo);
                    self.catalogo.imposta(p);
                    chiudi = true;
                    self.info(format!("Esercizio aggiunto a {gruppo}."));
                }
                Err(e) => d.errore = Some(e),
            }
        }
        if let Some((gruppo, nome)) = elimina {
            self.conferma = Some(Conferma {
                testo: format!(
                    "Eliminare \"{nome}\" dall'elenco degli esercizi?\nLe schede che lo contengono non cambiano."
                ),
                azione: Azione::EliminaEsercizio(gruppo, nome),
            });
        }
        if chiudi {
            self.dialogo = None;
        }
    }

    fn scorciatoie(&mut self, ctx: &egui::Context) {
        // Come nella versione precedente: Ctrl+Z/Ctrl+Y agiscono sulla scheda solo fuori dai campi di testo
        // (dentro un campo annullano la digitazione di quel campo).
        if self.editor.is_none()
            || ctx.memory(|m| m.focused().is_some())
            || self.conferma.is_some()
            || self.dialogo.is_some()
        {
            return;
        }
        let (annulla, ripeti) = ctx.input_mut(|i| {
            let ripeti = i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                || i.consume_key(Modifiers::COMMAND, Key::Y);
            (i.consume_key(Modifiers::COMMAND, Key::Z), ripeti)
        });
        if annulla {
            self.applica(ctx, Evento::Annulla);
        } else if ripeti {
            self.applica(ctx, Evento::Ripeti);
        }
    }
}

/// Frecce, Invio ed Esc con l'elenco dei suggerimenti aperto: vanno intercettati prima che li riceva la cella.
fn tasti_suggerimenti(
    ctx: &egui::Context,
    ed: &mut Editor,
    sug: Option<&mut Suggerimenti>,
    catalogo: &Catalogo,
    eventi: &mut Vec<Evento>,
) {
    let Some(sug) = sug else { return };
    let id = id_cella(&ed.scheda.id, sug.g, sug.r, 0);
    let Some(riga) = ed
        .scheda
        .giorni
        .get_mut(sug.g)
        .and_then(|g| g.righe.get_mut(sug.r))
    else {
        return;
    };
    if !ctx.memory(|m| m.has_focus(id)) {
        return;
    }
    let voci = catalogo.suggerimenti(&riga.esercizio, sug.tutti);
    let n = voci.len();
    if n == 0 {
        return;
    }
    let (giu, su, invio, esc) = ctx.input_mut(|i| {
        (
            i.consume_key(Modifiers::NONE, Key::ArrowDown),
            i.consume_key(Modifiers::NONE, Key::ArrowUp),
            sug.scelto.is_some() && i.consume_key(Modifiers::NONE, Key::Enter),
            i.consume_key(Modifiers::NONE, Key::Escape),
        )
    });
    if giu {
        sug.scelto = Some(sug.scelto.map_or(0, |i| (i + 1) % n));
    } else if su {
        sug.scelto = Some(sug.scelto.map_or(n - 1, |i| (i + n - 1) % n));
    } else if invio {
        riga.esercizio = voci[sug.scelto.unwrap_or(0).min(n - 1)].nome.clone();
        eventi.push(Evento::Cambiato(format!("esercizio:{}:{}", sug.g, sug.r)));
        eventi.push(Evento::ChiudiSuggerimenti);
    } else if esc {
        eventi.push(Evento::ChiudiSuggerimenti);
    }
}

/// Numero della riga con una maniglia (sei puntini) da afferrare per trascinarla.
fn maniglia_riga(ui: &mut egui::Ui, numero: usize) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(40.0, 24.0), egui::Sense::drag());
    let colore = if r.hovered() || r.dragged() {
        NAVY
    } else {
        Color32::from_gray(160)
    };
    let p = ui.painter();
    for riga in 0..3 {
        for col in 0..2 {
            let c = egui::pos2(
                rect.left() + 5.0 + col as f32 * 5.0,
                rect.center().y - 5.0 + riga as f32 * 5.0,
            );
            p.circle_filled(c, 1.5, colore);
        }
    }
    p.text(
        egui::pos2(rect.left() + 17.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        format!("{numero}."),
        egui::FontId::proportional(14.0),
        ui.visuals().strong_text_color(),
    );
    r.on_hover_text("Trascina per spostare la riga")
}

/// Durante il trascinamento di una riga di questo giorno: evidenzia la riga di partenza, mostra dove
/// verrà inserita e, al rilascio, restituisce lo spostamento.
fn rilascio_riga(ui: &egui::Ui, gi: usize, rettangoli: &[egui::Rect]) -> Option<Evento> {
    let dato = egui::DragAndDrop::payload::<RigaTrascinata>(ui.ctx())?;
    if dato.g != gi || rettangoli.is_empty() {
        return None;
    }
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    if let Some(origine) = rettangoli.get(dato.r) {
        ui.painter()
            .rect_filled(*origine, 4.0, NAVY.gamma_multiply(0.12));
    }
    let tutta = rettangoli.iter().fold(rettangoli[0], |a, b| a.union(*b));
    let zona = tutta.expand2(egui::vec2(0.0, 14.0));
    let pos = ui
        .ctx()
        .pointer_interact_pos()
        .filter(|p| zona.contains(*p))?;
    let n = rettangoli.len();
    let verso = rettangoli.iter().filter(|r| r.center().y < pos.y).count();
    let y = match verso {
        0 => rettangoli[0].top(),
        v if v == n => rettangoli[n - 1].bottom(),
        v => (rettangoli[v - 1].bottom() + rettangoli[v].top()) / 2.0,
    };
    ui.painter()
        .hline(tutta.x_range(), y, egui::Stroke::new(2.5, NAVY));
    if ui.input(|i| i.pointer.any_released()) {
        egui::DragAndDrop::clear_payload(ui.ctx());
        return Some(Evento::SpostaRiga(gi, dato.r, verso));
    }
    None
}

/// Trascinando una riga vicino al bordo alto o basso dell'area visibile, la scheda scorre.
fn scorri_durante_trascinamento(ui: &egui::Ui) {
    if !egui::DragAndDrop::has_payload_of_type::<RigaTrascinata>(ui.ctx()) {
        return;
    }
    let Some(pos) = ui.ctx().pointer_interact_pos() else {
        return;
    };
    let visibile = ui.clip_rect();
    const BORDO: f32 = 40.0;
    let delta = if pos.y < visibile.top() + BORDO {
        10.0
    } else if pos.y > visibile.bottom() - BORDO {
        -10.0
    } else {
        return;
    };
    ui.scroll_with_delta_animation(egui::vec2(0.0, delta), egui::style::ScrollAnimation::none());
    ui.ctx().request_repaint();
}

/// Disegna il foglio della scheda. Restituisce la posizione della cella a cui sono agganciati i suggerimenti.
fn disegna_scheda(
    ui: &mut egui::Ui,
    ed: &mut Editor,
    sug: Option<&Suggerimenti>,
    stato_salvataggio: Option<&(String, bool)>,
    eventi: &mut Vec<Evento>,
) -> Option<egui::Rect> {
    let sid = ed.scheda.id.clone();
    let mut ancora = None;
    let n_giorni = ed.scheda.giorni.len();

    ui.add_space(4.0);
    ui.label(
        RichText::new("SCHEDA DI ALLENAMENTO")
            .size(20.0)
            .strong()
            .color(NAVY),
    );
    ui.horizontal(|ui| {
        ui.label(RichText::new("Cliente").strong());
        let r = ui.add(
            egui::TextEdit::singleline(&mut ed.scheda.cliente)
                .id(Id::unique(("cliente", sid.as_str())))
                .hint_text("Nome cliente")
                .char_limit(MAX_NOME)
                .desired_width(360.0),
        );
        if r.changed() {
            normalizza_campo(&mut ed.scheda.cliente, false);
            eventi.push(Evento::Cambiato("cliente".into()));
        }
        if let Some((testo, errore)) = stato_salvataggio {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let colore = if *errore { ROSSO } else { Color32::GRAY };
                ui.add(egui::Label::new(RichText::new(testo).small().color(colore)).truncate());
            });
        }
    });
    ui.add_space(8.0);

    for (gi, giorno) in ed.scheda.giorni.iter_mut().enumerate() {
        egui::Frame::new()
            .fill(NAVY)
            .corner_radius(egui::CornerRadius {
                nw: 6,
                ne: 6,
                sw: 0,
                se: 0,
            })
            .inner_margin(8)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("ALLENAMENTO").strong().color(Color32::WHITE));
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut giorno.nome)
                            .hint_text("Nome allenamento")
                            .char_limit(MAX_NOME)
                            .desired_width(260.0),
                    );
                    if r.changed() {
                        normalizza_campo(&mut giorno.nome, false);
                        eventi.push(Evento::Cambiato(format!("nome:{gi}")));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Elimina allenamento").clicked() {
                            eventi.push(Evento::EliminaGiorno(gi));
                        }
                        if ui
                            .add_enabled(gi + 1 < n_giorni, egui::Button::new("⬇"))
                            .on_hover_text("Sposta giù")
                            .clicked()
                        {
                            eventi.push(Evento::SpostaGiorno(gi, false));
                        }
                        if ui
                            .add_enabled(gi > 0, egui::Button::new("⬆"))
                            .on_hover_text("Sposta su")
                            .clicked()
                        {
                            eventi.push(Evento::SpostaGiorno(gi, true));
                        }
                    });
                });
            });

        let larghezza = ui.available_width() - 40.0 - 30.0 - 5.0 * ui.spacing().item_spacing.x;
        let larghezze: Vec<f32> = COLONNE
            .iter()
            .map(|c| (larghezza * c.2).max(60.0))
            .collect();
        let mut rettangoli: Vec<egui::Rect> = Vec::with_capacity(giorno.righe.len());
        egui::Grid::new(("giorno", sid.as_str(), gi))
            .striped(true)
            .num_columns(6)
            .min_row_height(28.0)
            .show(ui, |ui| {
                ui.label("");
                for (c, w) in COLONNE.iter().zip(&larghezze) {
                    ui.add_sized(
                        [*w, 20.0],
                        egui::Label::new(RichText::new(c.1).strong().color(INTESTAZIONE)),
                    );
                }
                ui.label("");
                ui.end_row();

                for (ri, riga) in giorno.righe.iter_mut().enumerate() {
                    let maniglia = maniglia_riga(ui, ri + 1);
                    maniglia.dnd_set_drag_payload(RigaTrascinata { g: gi, r: ri });
                    let mut rect_riga = maniglia.rect;
                    for (ci, w) in larghezze.iter().enumerate() {
                        let id = id_cella(&sid, gi, ri, ci);
                        let testo = cella(riga, ci);
                        let r = ui.add(
                            egui::TextEdit::multiline(testo)
                                .id(id)
                                .desired_rows(1)
                                .desired_width(*w)
                                .char_limit(MAX_TESTO)
                                .return_key(None::<KeyboardShortcut>),
                        );
                        rect_riga = rect_riga.union(r.rect);
                        if r.changed() {
                            normalizza_campo(testo, false);
                            eventi.push(Evento::Cambiato(format!("{}:{gi}:{ri}", COLONNE[ci].0)));
                            if ci == 0 {
                                eventi.push(Evento::ApriSuggerimenti(gi, ri, false));
                            }
                        }
                        if ci == 0 {
                            if r.clicked() {
                                eventi.push(Evento::ApriSuggerimenti(gi, ri, true));
                            }
                            if sug.is_some_and(|s| s.g == gi && s.r == ri) {
                                ancora = Some(r.rect);
                            }
                        }
                        // Con un suggerimento evidenziato Invio è già stato consumato da `tasti_suggerimenti`
                        if r.has_focus()
                            && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift)
                        {
                            eventi.push(Evento::Invio(gi, ri, ci));
                        }
                    }
                    let elimina = ui
                        .add(egui::Button::new(RichText::new("✖").color(ROSSO)).small())
                        .on_hover_text("Elimina riga");
                    if elimina.clicked() {
                        eventi.push(Evento::EliminaRiga(gi, ri));
                    }
                    rettangoli.push(rect_riga.union(elimina.rect));
                    ui.end_row();
                }
            });
        if let Some(spostamento) = rilascio_riga(ui, gi, &rettangoli) {
            eventi.push(spostamento);
        }
        if ui.button("+ Aggiungi riga").clicked() {
            eventi.push(Evento::AggiungiRiga(gi));
        }
        ui.add_space(14.0);
    }

    ui.label(
        RichText::new("NOTE E OSSERVAZIONI")
            .size(16.0)
            .strong()
            .color(NAVY),
    );
    let r = ui.add(
        egui::TextEdit::multiline(&mut ed.scheda.osservazioni)
            .char_limit(MAX_OSSERVAZIONI)
            .desired_rows(5)
            .desired_width(f32::INFINITY),
    );
    if r.changed() {
        normalizza_campo(&mut ed.scheda.osservazioni, true);
        eventi.push(Evento::Cambiato("osservazioni".into()));
    }
    ui.add_space(10.0);
    egui::Frame::new()
        .fill(ROSSO)
        .inner_margin(6)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(GYM_LINE)
                        .small()
                        .strong()
                        .color(Color32::WHITE),
                )
            });
        });
    ui.add_space(10.0);
    ancora
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        if ctx.input(|i| i.viewport().close_requested()) && !self.salva_ora() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.errore("Le ultime modifiche non si sono potute salvare: la finestra resta aperta per non perderle.");
        }
        if let Some(t) = self.salva_entro {
            let ora = Instant::now();
            if ora >= t {
                self.salva_ora();
            } else {
                ctx.request_repaint_after(t - ora);
            }
        }
        self.scorciatoie(&ctx);

        egui::Panel::left("elenco")
            .resizable(true)
            .default_size(270.0)
            .size_range(200.0..=420.0)
            .show(ui, |ui| self.barra_laterale(ui));
        egui::CentralPanel::default_margins().show(ui, |ui| {
            self.messaggio(ui);
            self.area_editor(ui);
        });
        self.finestra_esercizi(&ctx);
        self.finestra_conferma(&ctx);
    }
}
