//! Creazione del PDF della scheda (con i dati incorporati) e lettura dei dati da un PDF.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::OnceLock;

use chrono::{DateTime, Local, Utc};
use lopdf::{
    Dictionary, Document, LoadOptions, Object, ObjectId, Stream, StringFormat, dictionary,
};
use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;

use crate::font_metrics::GLIFI;
use crate::model::{GYM_LINE, Riga, Scheda, now_iso, parse_iso, valida_scheda};

pub const FORMAT: &str = "relax-fitness-scheda";
pub const FORMAT_VERSION: u64 = 1;
pub const EMBED_NAME: &str = "scheda.json";
const MAX_EMBED_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_PDF_BYTES: u64 = 30 * 1024 * 1024;
/// Limite alla decompressione dei flussi di un PDF non attendibile (difesa dalle "bombe" zip).
const MAX_DECOMPRESSED: usize = 64 * 1024 * 1024;

// ---- Caratteri e larghezze ----

#[derive(Clone, Copy)]
enum Font {
    Regolare,
    Grassetto,
}

impl Font {
    fn nome(self) -> &'static str {
        match self {
            Font::Regolare => "F1",
            Font::Grassetto => "F2",
        }
    }
}

struct Glifi {
    codice: HashMap<char, u8>,
    larghezza: [[u16; 256]; 2],
}

fn glifi() -> &'static Glifi {
    static G: OnceLock<Glifi> = OnceLock::new();
    G.get_or_init(|| {
        let mut g = Glifi {
            codice: HashMap::new(),
            larghezza: [[0; 256]; 2],
        };
        for &(ch, code, reg, bold) in GLIFI {
            g.codice.entry(ch).or_insert(code);
            g.larghezza[0][code as usize] = reg;
            g.larghezza[1][code as usize] = bold;
        }
        g
    })
}

/// Il PDF mostra solo i caratteri della codifica WinAnsi; il testo originale resta intero nei dati incorporati.
fn visibile(s: &str) -> String {
    let g = glifi();
    s.to_uppercase()
        .chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .map(|c| {
            if c == '\n' || g.codice.contains_key(&c) {
                c
            } else {
                '?'
            }
        })
        .collect()
}

/// Larghezza in punti di un testo già reso visibile (senza kerning: il testo è scritto con Tj, che non lo applica).
fn larghezza(s: &str, f: Font, size: f32) -> f32 {
    let g = glifi();
    let unita: u32 = s
        .chars()
        .map(|c| {
            g.codice
                .get(&c)
                .map_or(0, |&k| g.larghezza[f as usize][k as usize] as u32)
        })
        .sum();
    unita as f32 * size / 1000.0
}

const SIZE: f32 = 10.0;

fn a_capo(s: &str, f: Font, size: f32, max_w: f32) -> Vec<String> {
    let mut righe = Vec::new();
    for para in visibile(s).split('\n') {
        let mut cur = String::new();
        for parola in para.split(' ') {
            let mut parola: Vec<char> = parola.chars().collect();
            let w = |cs: &[char]| larghezza(&cs.iter().collect::<String>(), f, size);
            while parola.len() > 1 && w(&parola) > max_w {
                let mut cut = parola.len() - 1;
                while cut > 1 && w(&parola[..cut]) > max_w {
                    cut -= 1;
                }
                if !cur.is_empty() {
                    righe.push(std::mem::take(&mut cur));
                }
                righe.push(parola[..cut].iter().collect());
                parola.drain(..cut);
            }
            let parola: String = parola.into_iter().collect();
            let prova = if cur.is_empty() {
                parola.clone()
            } else {
                format!("{cur} {parola}")
            };
            if !cur.is_empty() && larghezza(&prova, f, size) > max_w {
                righe.push(std::mem::replace(&mut cur, parola));
            } else {
                cur = prova;
            }
        }
        righe.push(cur);
    }
    righe
}

// ---- Impaginazione: stile sobrio, solo linee sottili e testo allineato a sinistra ----

const PAGE_W: f32 = 595.28;
const PAGE_H: f32 = 841.89;
const MARGIN: f32 = 36.0;
const TOP: f32 = 36.0;
/// Il contenuto si ferma qui: sotto c'è il piè di pagina.
const LIMIT: f32 = PAGE_H - 46.0;
const CONTENT_W: f32 = PAGE_W - 2.0 * MARGIN;
const LH: f32 = 12.0;
const PADX: f32 = 4.0;
const PADY: f32 = 4.0;
const MIN_ROW: f32 = 20.0;
const TITOLO_H: f32 = 18.0;
const TESTATA_H: f32 = 14.0;
const VUOTO_H: f32 = 16.0;
const GAP: f32 = 18.0;
const NOTE_LH: f32 = 13.0;

type Rgb = (f32, f32, f32);
const NAVY: Rgb = (0.07, 0.23, 0.44);
const INK: Rgb = (0.13, 0.13, 0.15);
const GRIGIO: Rgb = (0.42, 0.45, 0.5);
const LINEA: Rgb = (0.82, 0.84, 0.87);

struct Col {
    label: &'static str,
    w: f32,
}

/// Colonne: numero, esercizio, serie, peso, note (quest'ultima prende il resto).
const COLS: [Col; 5] = [
    Col {
        label: "#",
        w: 22.0,
    },
    Col {
        label: "ESERCIZIO",
        w: 190.0,
    },
    Col {
        label: "SERIE",
        w: 62.0,
    },
    Col {
        label: "PESO",
        w: 66.0,
    },
    Col {
        label: "NOTE",
        w: CONTENT_W - 22.0 - 190.0 - 62.0 - 66.0,
    },
];

/// Nel PDF si stampano solo le righe con del testo: quelle vuote restano solo nei dati incorporati.
fn righe_stampate(righe: &[Riga]) -> Vec<&Riga> {
    righe.iter().filter(|r| r.ha_testo()).collect()
}

fn celle(r: &Riga) -> [&str; 4] {
    [&r.esercizio, &r.serie, &r.peso, &r.note]
}

struct Layout {
    celle: Vec<Vec<String>>,
    h: f32,
}

fn layout_riga(r: &Riga) -> Layout {
    let celle: Vec<Vec<String>> = celle(r)
        .iter()
        .zip(&COLS[1..])
        .map(|(t, c)| a_capo(t, Font::Regolare, SIZE, c.w - 2.0 * PADX))
        .collect();
    let n = celle.iter().map(Vec::len).max().unwrap_or(1) as f32;
    Layout {
        celle,
        h: MIN_ROW.max(n * LH + 2.0 * PADY),
    }
}

/// Testo per una stringa del contenuto: codici WinAnsi in esadecimale (nessun problema di caratteri speciali).
fn hex_winansi(s: &str) -> String {
    let g = glifi();
    let mut out = String::with_capacity(s.len() * 2 + 2);
    out.push('<');
    for c in s.chars() {
        let code = g.codice.get(&c).copied().unwrap_or(b'?');
        let _ = write!(out, "{code:02X}");
    }
    out.push('>');
    out
}

/// Ascissa per centrare il testo in una colonna larga `w` che inizia in `x0`.
fn centrato(s: &str, x0: f32, w: f32, f: Font, size: f32) -> f32 {
    x0 + (w - larghezza(s, f, size)) / 2.0
}

/// Ascissa per allineare a destra il testo che finisce in `x1`.
fn a_destra(s: &str, x1: f32, f: Font, size: f32) -> f32 {
    x1 - larghezza(s, f, size)
}

struct Pagine {
    pagine: Vec<String>,
    y: f32,
}

impl Pagine {
    fn nuova(&mut self) {
        self.pagine.push(String::new());
        self.y = TOP;
    }
    fn ops(&mut self) -> &mut String {
        self.pagine.last_mut().expect("almeno una pagina")
    }
    fn hline(&mut self, top: f32, spessore: f32, (r, g, b): Rgb) {
        let y = PAGE_H - top;
        let _ = writeln!(
            self.ops(),
            "{r} {g} {b} RG {spessore} w {MARGIN:.2} {y:.2} m {:.2} {y:.2} l S",
            MARGIN + CONTENT_W
        );
    }
    fn text(&mut self, s: &str, x: f32, base_top: f32, f: Font, size: f32, (r, g, b): Rgb) {
        let _ = writeln!(
            self.ops(),
            "BT /{} {size} Tf {r} {g} {b} rg {x:.2} {:.2} Td {} Tj ET",
            f.nome(),
            PAGE_H - base_top,
            hex_winansi(s)
        );
    }

    /// Va a pagina nuova se `h` non ci sta più in questa.
    fn spazio(&mut self, h: f32) {
        if self.y + h > LIMIT {
            self.nuova();
        }
    }

    fn intestazione(&mut self, s: &Scheda) {
        let destra = MARGIN + CONTENT_W;
        self.text(
            "RELAX FITNESS",
            MARGIN,
            self.y + 16.0,
            Font::Grassetto,
            16.0,
            NAVY,
        );
        self.text(
            "ASD Relax Fitness 2.0",
            MARGIN,
            self.y + 30.0,
            Font::Regolare,
            9.0,
            GRIGIO,
        );
        let titolo = "SCHEDA DI ALLENAMENTO";
        self.text(
            titolo,
            a_destra(titolo, destra, Font::Grassetto, 10.0),
            self.y + 15.0,
            Font::Grassetto,
            10.0,
            INK,
        );
        if let Some(d) = parse_iso(&s.modificata) {
            let data = format!("Data: {}", data_locale(d));
            self.text(
                &data,
                a_destra(&data, destra, Font::Regolare, 9.0),
                self.y + 30.0,
                Font::Regolare,
                9.0,
                GRIGIO,
            );
        }
        self.y += 40.0;
        self.hline(self.y, 1.2, NAVY);
        self.y += 8.0;

        let cliente = if s.cliente.is_empty() {
            "-"
        } else {
            &s.cliente
        };
        let etichetta = "CLIENTE";
        let x = MARGIN + larghezza(etichetta, Font::Regolare, 9.0) + 8.0;
        let righe = a_capo(cliente, Font::Grassetto, 13.0, MARGIN + CONTENT_W - x);
        self.text(
            etichetta,
            MARGIN,
            self.y + 13.0,
            Font::Regolare,
            9.0,
            GRIGIO,
        );
        for (i, r) in righe.iter().enumerate() {
            self.text(
                r,
                x,
                self.y + 13.0 + i as f32 * 16.0,
                Font::Grassetto,
                13.0,
                INK,
            );
        }
        self.y += 16.0 * righe.len() as f32 + 14.0;
    }

    fn titolo_giorno(&mut self, titolo: &str) {
        self.text(
            &visibile(titolo),
            MARGIN,
            self.y + 12.0,
            Font::Grassetto,
            12.0,
            NAVY,
        );
        self.y += TITOLO_H;
    }
    fn testata(&mut self) {
        let mut x = MARGIN;
        for c in &COLS {
            self.text(
                c.label,
                x + PADX,
                self.y + 9.0,
                Font::Grassetto,
                8.0,
                GRIGIO,
            );
            x += c.w;
        }
        self.y += TESTATA_H;
        self.hline(self.y, 0.8, GRIGIO);
    }
    fn riga(&mut self, n: usize, lay: &Layout, ultima: bool) {
        let base = self.y + PADY + 9.0;
        let numero = n.to_string();
        self.text(&numero, MARGIN + PADX, base, Font::Regolare, SIZE, GRIGIO);
        let mut x = MARGIN + COLS[0].w;
        for (c, righe) in COLS[1..].iter().zip(&lay.celle) {
            for (li, ln) in righe.iter().enumerate() {
                self.text(
                    ln,
                    x + PADX,
                    base + li as f32 * LH,
                    Font::Regolare,
                    SIZE,
                    INK,
                );
            }
            x += c.w;
        }
        self.y += lay.h;
        if ultima {
            self.hline(self.y, 0.8, GRIGIO);
        } else {
            self.hline(self.y, 0.4, LINEA);
        }
    }

    fn giorno(&mut self, indice: usize, nome: &str, righe: &[Riga]) {
        let titolo = if nome.trim().is_empty() {
            format!("ALLENAMENTO {}", indice + 1)
        } else {
            nome.to_string()
        };
        let layouts: Vec<Layout> = righe_stampate(righe).into_iter().map(layout_riga).collect();
        let corpo: f32 = if layouts.is_empty() {
            VUOTO_H
        } else {
            layouts.iter().map(|l| l.h).sum()
        };
        let intero = TITOLO_H + TESTATA_H + corpo;
        // Un allenamento che sta in una pagina non si spezza; uno più lungo comincia dove c'è posto
        if intero <= LIMIT - TOP {
            self.spazio(intero);
        } else {
            self.spazio(TITOLO_H + TESTATA_H + layouts.first().map_or(VUOTO_H, |l| l.h));
        }
        self.titolo_giorno(&titolo);
        if layouts.is_empty() {
            self.text(
                "Nessun esercizio",
                MARGIN + PADX,
                self.y + 11.0,
                Font::Regolare,
                9.0,
                GRIGIO,
            );
            self.y += VUOTO_H;
            return;
        }
        self.testata();
        let n = layouts.len();
        for (i, lay) in layouts.iter().enumerate() {
            if self.y + lay.h > LIMIT {
                self.nuova();
                self.titolo_giorno(&format!("{titolo} (segue)"));
                self.testata();
            }
            self.riga(i + 1, lay, i + 1 == n);
        }
    }

    fn note(&mut self, testo: &str) {
        let righe = a_capo(testo, Font::Regolare, SIZE, CONTENT_W);
        let intero = TITOLO_H + righe.len() as f32 * NOTE_LH;
        self.spazio(if intero <= LIMIT - TOP {
            intero
        } else {
            TITOLO_H + NOTE_LH
        });
        self.titolo_giorno("NOTE");
        for r in righe {
            if self.y + NOTE_LH > LIMIT {
                self.nuova();
                self.titolo_giorno("NOTE (segue)");
            }
            self.text(&r, MARGIN, self.y + 10.0, Font::Regolare, SIZE, INK);
            self.y += NOTE_LH;
        }
    }

    fn pie_di_pagina(&mut self, numero: usize, totale: usize) {
        let top = PAGE_H - 30.0;
        self.hline(top, 0.4, LINEA);
        self.text(
            GYM_LINE,
            centrato(GYM_LINE, 0.0, PAGE_W, Font::Regolare, 8.0),
            top + 14.0,
            Font::Regolare,
            8.0,
            GRIGIO,
        );
        let pn = format!("{numero}/{totale}");
        self.text(
            &pn,
            a_destra(&pn, MARGIN + CONTENT_W, Font::Regolare, 8.0),
            top + 14.0,
            Font::Regolare,
            8.0,
            GRIGIO,
        );
    }
}

fn impagina(s: &Scheda) -> Vec<String> {
    let mut p = Pagine {
        pagine: Vec::new(),
        y: 0.0,
    };
    p.nuova();
    p.intestazione(s);
    for (i, g) in s.giorni.iter().enumerate() {
        if i > 0 {
            p.y += GAP;
        }
        p.giorno(i, &g.nome, &g.righe);
    }
    if !s.osservazioni.trim().is_empty() {
        p.y += GAP;
        p.note(&s.osservazioni);
    }

    let totale = p.pagine.len();
    for i in 0..totale {
        p.pagine.swap(i, totale - 1); // le funzioni di disegno scrivono sull'ultima pagina
        p.pie_di_pagina(i + 1, totale);
        p.pagine.swap(i, totale - 1);
    }
    p.pagine
}

/// Data come la scrive l'italiano (`05/03/2025`), nell'ora locale.
pub fn data_locale(d: DateTime<Utc>) -> String {
    d.with_timezone(&Local).format("%d/%m/%Y").to_string()
}

/// Testo per i dizionari del PDF (titolo, descrizioni): UTF-16BE con BOM, valido per qualsiasi carattere.
fn testo_pdf(s: &str) -> Object {
    let mut b = vec![0xFE, 0xFF];
    for u in s.encode_utf16() {
        b.extend_from_slice(&u.to_be_bytes());
    }
    Object::String(b, StringFormat::Hexadecimal)
}

pub fn crea_pdf(s: &Scheda) -> Result<Vec<u8>, String> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = |base: &str| {
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => Object::Name(base.as_bytes().to_vec()), "Encoding" => "WinAnsiEncoding" }
    };
    let f1 = doc.add_object(font("Helvetica"));
    let f2 = doc.add_object(font("Helvetica-Bold"));
    let risorse = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => f1, "F2" => f2 } });

    let kids: Vec<Object> = impagina(s)
        .into_iter()
        .map(|ops| {
            let contenuto = doc.add_object(Stream::new(Dictionary::new(), ops.into_bytes()));
            doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), PAGE_W.into(), PAGE_H.into()],
                "Contents" => contenuto,
                "Resources" => risorse,
            })
            .into()
        })
        .collect();
    let n_pagine = kids.len() as i64;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => n_pagine }),
    );

    let payload = json!({
        "formato": FORMAT,
        "versione": FORMAT_VERSION,
        "scheda": { "cliente": s.cliente, "giorni": s.giorni, "osservazioni": s.osservazioni, "creata": s.creata, "modificata": s.modificata }
    });
    let dati = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    let file_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "EmbeddedFile",
            "Subtype" => "application/json",
            "Params" => dictionary! { "Size" => dati.len() as i64 },
        },
        dati,
    ));
    let filespec = doc.add_object(dictionary! {
        "Type" => "Filespec",
        "F" => Object::string_literal(EMBED_NAME),
        "UF" => testo_pdf(EMBED_NAME),
        "EF" => dictionary! { "F" => file_id, "UF" => file_id },
        "Desc" => testo_pdf("Dati della scheda (modificabili con Schede Relax Fitness)"),
        "AFRelationship" => "Data",
    });
    let catalogo = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "Names" => dictionary! { "EmbeddedFiles" => dictionary! { "Names" => vec![testo_pdf(EMBED_NAME), filespec.into()] } },
        "AF" => vec![filespec.into()],
    });
    let cliente = if s.cliente.is_empty() {
        "senza nome"
    } else {
        &s.cliente
    };
    let info = doc.add_object(dictionary! {
        "Title" => testo_pdf(&format!("Scheda allenamento - {}", visibile(cliente))),
        "Creator" => testo_pdf("Schede Relax Fitness"),
        "Producer" => testo_pdf("Schede Relax Fitness"),
    });
    doc.trailer.set("Root", catalogo);
    doc.trailer.set("Info", info);
    doc.compress();

    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|e| format!("scrittura del PDF: {e}"))?;
    Ok(out)
}

pub fn nome_file_pdf(s: &Scheda) -> String {
    let mut sicuro = String::new();
    for c in s.cliente.nfc() {
        let ok = c.is_ascii_alphanumeric()
            || c == '_'
            || c == '-'
            || matches!(c, 'À'..='Ö' | 'Ø'..='ö' | 'ø'..='ÿ');
        if ok {
            sicuro.push(c);
        } else if !sicuro.ends_with('_') {
            sicuro.push('_');
        }
    }
    let sicuro: String = sicuro.trim_matches('_').chars().take(40).collect();
    let nome = if sicuro.is_empty() {
        "senza_nome"
    } else {
        &sicuro
    };
    let giorno = parse_iso(&s.modificata)
        .map(|d| format!("_{}", d.format("%Y-%m-%d")))
        .unwrap_or_default();
    format!("Scheda_{nome}{giorno}.pdf")
}

// ---- Lettura ----

/// Testo di un dizionario PDF: UTF-16BE con BOM, UTF-8 con BOM, altrimenti un byte per carattere.
fn decodifica_testo(b: &[u8]) -> String {
    if let Some(rest) = b.strip_prefix(&[0xFE, 0xFF]) {
        let unita: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        String::from_utf16_lossy(&unita)
    } else if let Some(rest) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(rest).into_owned()
    } else {
        b.iter().map(|&x| x as char).collect()
    }
}

/// Cerca `scheda.json` nell'albero dei nomi /EmbeddedFiles. Ogni nodo si visita una volta sola:
/// un PDF malevolo può far puntare i nodi a sé stessi o agli antenati.
fn cerca_nell_albero(
    doc: &Document,
    nodo: &Dictionary,
    visti: &mut HashSet<ObjectId>,
) -> Option<ObjectId> {
    if let Ok(nomi) = nodo.get_deref(b"Names", doc).and_then(Object::as_array) {
        for [chiave, valore] in nomi.as_chunks::<2>().0 {
            let chiave = doc
                .dereference(chiave)
                .ok()
                .and_then(|(_, o)| o.as_str().ok());
            if chiave.is_some_and(|k| decodifica_testo(k) == EMBED_NAME)
                && let Some(id) = flusso_del_filespec(doc, valore)
            {
                return Some(id);
            }
        }
    }
    if let Ok(figli) = nodo.get_deref(b"Kids", doc).and_then(Object::as_array) {
        for figlio in figli {
            if let Ok((Some(id_figlio), Object::Dictionary(d))) = doc.dereference(figlio)
                && visti.insert(id_figlio)
                && let Some(id) = cerca_nell_albero(doc, d, visti)
            {
                return Some(id);
            }
        }
    }
    None
}

fn flusso_del_filespec(doc: &Document, filespec: &Object) -> Option<ObjectId> {
    let (_, fs) = doc.dereference(filespec).ok()?;
    let ef = fs
        .as_dict()
        .ok()?
        .get_deref(b"EF", doc)
        .ok()?
        .as_dict()
        .ok()?;
    let rif = ef.get(b"UF").or_else(|_| ef.get(b"F")).ok()?;
    rif.as_reference().ok()
}

fn dati_incorporati(bytes: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let doc = Document::load_mem_with_options(
        bytes,
        LoadOptions::with_max_decompressed_size(MAX_DECOMPRESSED),
    )
    .map_err(|_| "il file non è un PDF leggibile.".to_string())?;
    let albero = doc
        .catalog()
        .ok()
        .and_then(|c| c.get_deref(b"Names", &doc).ok())
        .and_then(|n| n.as_dict().ok())
        .and_then(|n| n.get_deref(b"EmbeddedFiles", &doc).ok())
        .and_then(|e| e.as_dict().ok());
    let Some(id) = albero.and_then(|a| cerca_nell_albero(&doc, a, &mut HashSet::new())) else {
        return Ok(None);
    };
    let flusso = doc
        .get_object(id)
        .and_then(Object::as_stream)
        .map_err(|_| "i dati incorporati nel PDF sono danneggiati.".to_string())?;
    match flusso.get_plain_content_with_limit(MAX_EMBED_BYTES) {
        Ok(d) => Ok(Some(d)),
        Err(lopdf::Error::Decompress(lopdf::DecompressError::MemoryLimitExceeded { .. })) => {
            Err("i dati incorporati nel PDF sono troppo grandi.".into())
        }
        Err(_) => Err("i dati incorporati nel PDF sono danneggiati.".into()),
    }
}

/// Legge la scheda incorporata in un PDF creato da questa applicazione (anche dalla versione web).
/// La scheda ha sempre un id nuovo: aprire un PDF non sovrascrive niente.
pub fn leggi_pdf(bytes: &[u8]) -> Result<Scheda, String> {
    // Un PDF malformato non deve far chiudere l'applicazione, nemmeno se la libreria va in panico.
    let dati = std::panic::catch_unwind(|| dati_incorporati(bytes))
        .map_err(|_| "il file non è un PDF leggibile.".to_string())??;
    let Some(dati) = dati else {
        return Err("il PDF non contiene i dati della scheda. È stato creato con una versione vecchia o con un altro \
                    programma: aprilo con la versione precedente dell'app ed esporta l'archivio."
            .into());
    };
    let testo = std::str::from_utf8(&dati)
        .map_err(|_| "i dati incorporati nel PDF sono danneggiati.".to_string())?;
    let payload: Value = serde_json::from_str(testo)
        .map_err(|_| "i dati incorporati nel PDF sono danneggiati.".to_string())?;
    if payload.get("formato").and_then(Value::as_str) != Some(FORMAT) {
        return Err("i dati incorporati non sono di questa applicazione.".into());
    }
    if payload
        .get("versione")
        .and_then(Value::as_f64)
        .is_some_and(|v| v > FORMAT_VERSION as f64)
    {
        return Err("PDF creato da una versione più recente dell'applicazione.".into());
    }
    let mut s = valida_scheda(payload.get("scheda").unwrap_or(&Value::Null), false)?;
    if s.modificata.is_empty() {
        s.modificata = now_iso();
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Giorno;

    const LUNGO: &str = "RECUPERO LUNGO TRA LE SERIE E CONTROLLO DELLA TECNICA IN OGNI RIPETIZIONE, CON ATTENZIONE ALLA RESPIRAZIONE";

    fn esempio() -> Scheda {
        let mut s = Scheda::nuova();
        s.cliente = "MARIO ROSSI".into();
        s.osservazioni = "PRIMA RIGA\nSECONDA RIGA\nPERCHÉ È COSÌ".into();
        let r = |e: &str, se: &str, p: &str, n: &str| Riga {
            esercizio: e.into(),
            serie: se.into(),
            peso: p.into(),
            note: n.into(),
        };
        s.giorni = vec![
            Giorno {
                nome: "PETTO E TRICIPITI".into(),
                righe: vec![
                    r(
                        "PESO MORTO ROMENO CON BILANCIERE E PRESA LARGA",
                        "4X10",
                        "AUMENTA PESO 60 KG",
                        LUNGO,
                    ),
                    r("", "", "", ""),
                    r("PRESSA À ÈÌÒÙ", "3X15", "10 KG", "RIGA 1\nRIGA 2"),
                    r(&"PAROLALUNGHISSIMA".repeat(8), "1", "2", "X"),
                ],
            },
            Giorno {
                nome: "GAMBE".into(),
                righe: (0..40)
                    .map(|i| {
                        r(
                            &format!("ESERCIZIO GAMBE {}", i + 1),
                            "3X10",
                            &format!("{} KG", i + 10),
                            if i % 5 == 0 { LUNGO } else { "OK" },
                        )
                    })
                    .collect(),
            },
            Giorno {
                nome: "VUOTO".into(),
                righe: vec![],
            },
        ];
        s
    }

    fn pagine(bytes: &[u8]) -> usize {
        Document::load_mem(bytes).unwrap().get_pages().len()
    }

    #[test]
    fn andata_e_ritorno() {
        let s = esempio();
        let bytes = crea_pdf(&s).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        let letta = leggi_pdf(&bytes).unwrap();
        assert_ne!(letta.id, s.id, "id nuovo: aprire un PDF non sovrascrive");
        assert_eq!(letta.cliente, s.cliente);
        assert_eq!(letta.osservazioni, s.osservazioni);
        assert_eq!(letta.giorni, s.giorni);
        assert_eq!(letta.modificata, s.modificata);
        // 40 righe con note lunghe non stanno in una pagina
        assert!(pagine(&bytes) >= 2, "pagine: {}", pagine(&bytes));
    }

    #[test]
    fn caratteri_fuori_codifica_restano_nei_dati() {
        let mut s = Scheda::nuova();
        s.cliente = "ŁUKASZ 😀".into();
        s.giorni[0].righe[0].esercizio = "SQUAT ★ 100%".into();
        let letta = leggi_pdf(&crea_pdf(&s).unwrap()).unwrap();
        assert_eq!(letta.cliente, s.cliente);
        assert_eq!(letta.giorni[0].righe[0].esercizio, "SQUAT ★ 100%");
        assert_eq!(visibile("ŁUKASZ 😀"), "?UKASZ ?");
    }

    #[test]
    fn legge_il_pdf_della_versione_web() {
        let bytes = include_bytes!("../tests/fixtures/scheda_v2.pdf");
        let attesa: Value =
            serde_json::from_str(include_str!("../tests/fixtures/scheda_v2.json")).unwrap();
        let attesa = valida_scheda(&attesa, true).unwrap();
        let letta = leggi_pdf(bytes).unwrap();
        assert_eq!(letta.cliente, attesa.cliente);
        assert_eq!(letta.giorni, attesa.giorni);
        assert_eq!(letta.osservazioni, attesa.osservazioni);
        assert_eq!(letta.creata, attesa.creata);
        assert_eq!(letta.modificata, attesa.modificata);
    }

    fn pdf_con_allegato(contenuto: &[u8]) -> Vec<u8> {
        let s = Scheda::nuova();
        let mut bytes = crea_pdf(&s).unwrap();
        // Sostituisce l'allegato ricostruendo il documento con lo stesso schema ma dati diversi
        let mut doc = Document::load_mem(&bytes).unwrap();
        let id = dati_id(&doc);
        doc.objects.insert(
            id,
            Object::Stream(Stream::new(
                dictionary! { "Type" => "EmbeddedFile" },
                contenuto.to_vec(),
            )),
        );
        bytes.clear();
        doc.save_to(&mut bytes).unwrap();
        bytes
    }

    fn dati_id(doc: &Document) -> ObjectId {
        let albero = doc
            .catalog()
            .unwrap()
            .get_deref(b"Names", doc)
            .unwrap()
            .as_dict()
            .unwrap()
            .get_deref(b"EmbeddedFiles", doc)
            .unwrap()
            .as_dict()
            .unwrap();
        cerca_nell_albero(doc, albero, &mut HashSet::new()).unwrap()
    }

    #[test]
    fn rifiuta_allegati_non_validi() {
        let casi: [(&[u8], &str); 5] = [
            (b"{non json", "danneggiati"),
            (b"{\"formato\":\"altro\"}", "non sono di questa applicazione"),
            (b"{\"formato\":\"relax-fitness-scheda\",\"versione\":99,\"scheda\":{}}", "versione pi\u{f9} recente"),
            (b"{\"formato\":\"relax-fitness-scheda\",\"versione\":1,\"scheda\":{\"cliente\":5,\"giorni\":[],\"osservazioni\":\"\"}}", "atteso un testo"),
            (b"\xff\xfe", "danneggiati"),
        ];
        for (contenuto, atteso) in casi {
            let err = leggi_pdf(&pdf_con_allegato(contenuto)).unwrap_err();
            assert!(err.contains(atteso), "{err} non contiene {atteso}");
        }
    }

    #[test]
    fn rifiuta_allegato_troppo_grande() {
        let grande = vec![b' '; MAX_EMBED_BYTES + 1];
        let err = leggi_pdf(&pdf_con_allegato(&grande)).unwrap_err();
        assert!(err.contains("troppo grandi"), "{err}");
    }

    #[test]
    fn rifiuta_pdf_senza_dati_e_file_non_pdf() {
        let mut doc = Document::with_version("1.7");
        let pages = doc.add_object(
            dictionary! { "Type" => "Pages", "Kids" => Vec::<Object>::new(), "Count" => 0 },
        );
        let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", cat);
        let mut b = Vec::new();
        doc.save_to(&mut b).unwrap();
        assert!(leggi_pdf(&b).unwrap_err().contains("non contiene i dati"));
        assert!(
            leggi_pdf(b"non sono un pdf")
                .unwrap_err()
                .contains("non è un PDF")
        );
    }

    #[test]
    fn albero_dei_nomi_ciclico_non_blocca() {
        // Un nodo che elenca sé stesso più volte tra i figli: senza tenere traccia dei nodi visitati
        // la ricerca farebbe 2^profondità visite e l'app resterebbe bloccata.
        let mut doc = Document::with_version("1.7");
        let nodo = doc.new_object_id();
        doc.objects.insert(
            nodo,
            Object::Dictionary(
                dictionary! { "Kids" => vec![nodo.into(), nodo.into(), nodo.into()] },
            ),
        );
        let pages = doc.add_object(
            dictionary! { "Type" => "Pages", "Kids" => Vec::<Object>::new(), "Count" => 0 },
        );
        let cat = doc.add_object(dictionary! {
            "Type" => "Catalog", "Pages" => pages, "Names" => dictionary! { "EmbeddedFiles" => nodo },
        });
        doc.trailer.set("Root", cat);
        let mut b = Vec::new();
        doc.save_to(&mut b).unwrap();
        let inizio = std::time::Instant::now();
        assert!(leggi_pdf(&b).unwrap_err().contains("non contiene i dati"));
        assert!(
            inizio.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            inizio.elapsed()
        );
    }

    #[test]
    fn data_come_la_versione_web() {
        assert_eq!(
            data_locale(parse_iso("2025-03-02T12:00:00.000Z").unwrap()),
            "02/03/2025"
        );
    }

    #[test]
    fn nome_file() {
        let mut s = Scheda::nuova();
        s.cliente = "  Mario/Rossi: è ok?  ".into();
        s.modificata = "2025-03-02T11:30:00.000Z".into();
        assert_eq!(nome_file_pdf(&s), "Scheda_Mario_Rossi_è_ok_2025-03-02.pdf");
        s.cliente = "***".into();
        assert_eq!(nome_file_pdf(&s), "Scheda_senza_nome_2025-03-02.pdf");
    }

    #[test]
    fn righe_vuote_non_stampate_ma_conservate() {
        let mut s = Scheda::nuova(); // 6 righe vuote
        s.giorni[0].righe[2].esercizio = "SQUAT".into();
        assert_eq!(righe_stampate(&s.giorni[0].righe).len(), 1);
        let letta = leggi_pdf(&crea_pdf(&s).unwrap()).unwrap();
        assert_eq!(
            letta.giorni[0].righe.len(),
            6,
            "le righe vuote restano nei dati"
        );
    }

    #[test]
    fn allenamento_corto_non_si_spezza_tra_due_pagine() {
        let r = |e: &str| Riga {
            esercizio: e.into(),
            serie: "3X10".into(),
            peso: String::new(),
            note: String::new(),
        };
        let mut s = Scheda::nuova();
        // Il primo allenamento riempie quasi tutta la prima pagina
        s.giorni = vec![
            Giorno {
                nome: "PRIMO".into(),
                righe: (0..24).map(|i| r(&format!("ESERCIZIO {i}"))).collect(),
            },
            Giorno {
                nome: "SECONDO".into(),
                righe: (0..10).map(|i| r(&format!("ALTRO {i}"))).collect(),
            },
        ];
        let pagine = impagina(&s);
        assert_eq!(pagine.len(), 2);
        let titolo = hex_winansi("SECONDO");
        let ultima = hex_winansi("ALTRO 9");
        assert!(
            !pagine[0].contains(&titolo) && !pagine[0].contains(&ultima),
            "il secondo allenamento comincia in prima pagina"
        );
        assert!(pagine[1].contains(&titolo) && pagine[1].contains(&ultima));
    }

    #[test]
    fn a_capo_parole_lunghe_e_testo_vuoto() {
        assert_eq!(a_capo("", Font::Regolare, SIZE, 100.0), vec![String::new()]);
        let righe = a_capo(&"W".repeat(50), Font::Regolare, SIZE, 100.0);
        assert!(righe.len() > 1);
        assert!(
            righe
                .iter()
                .all(|r| larghezza(r, Font::Regolare, SIZE) <= 100.0)
        );
        assert_eq!(righe.concat(), "W".repeat(50));
    }
}
