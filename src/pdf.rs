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

fn a_capo(s: &str, f: Font, max_w: f32) -> Vec<String> {
    let mut righe = Vec::new();
    for para in visibile(s).split('\n') {
        let mut cur = String::new();
        for parola in para.split(' ') {
            let mut parola: Vec<char> = parola.chars().collect();
            let w = |cs: &[char]| larghezza(&cs.iter().collect::<String>(), f, SIZE);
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
            if !cur.is_empty() && larghezza(&prova, f, SIZE) > max_w {
                righe.push(std::mem::replace(&mut cur, parola));
            } else {
                cur = prova;
            }
        }
        righe.push(cur);
    }
    righe
}

// ---- Impaginazione ----

const PAGE_W: f32 = 595.28;
const PAGE_H: f32 = 841.89;
const MARGIN: f32 = 28.0;
const TOP: f32 = 34.0;
const FOOTER_H: f32 = 24.0;
const LH: f32 = 12.5;
const PADX: f32 = 5.0;
const PADY: f32 = 6.0;
const MIN_ROW: f32 = 26.0;
const BAR_H: f32 = 26.0;
const HEAD_H: f32 = 20.0;
const GAP: f32 = 14.0;
const OBS_LH: f32 = 24.0;
const LIMIT: f32 = PAGE_H - FOOTER_H - 14.0;
const CONTENT_W: f32 = PAGE_W - 2.0 * MARGIN;

type Rgb = (f32, f32, f32);
const NAVY: Rgb = (0.07, 0.23, 0.44);
const RED: Rgb = (0.93, 0.11, 0.14);
const GRID: Rgb = (0.6, 0.65, 0.71);
const HEAD: Rgb = (0.96, 0.36, 0.36);
const BAND: Rgb = (0.96, 0.97, 0.98);
const WHITE: Rgb = (1.0, 1.0, 1.0);
const INK: Rgb = (0.06, 0.17, 0.31);

struct Col {
    label: &'static str,
    w: f32,
}

/// Larghezze delle colonne: numero, esercizio, serie, peso, note (quest'ultima prende il resto).
const COLS: [Col; 5] = [
    Col { label: "", w: 24.0 },
    Col {
        label: "ESERCIZIO",
        w: 188.0,
    },
    Col {
        label: "SERIE",
        w: 70.0,
    },
    Col {
        label: "PESO",
        w: 76.0,
    },
    Col {
        label: "NOTE",
        w: CONTENT_W - 24.0 - 188.0 - 70.0 - 76.0,
    },
];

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
        .map(|(t, c)| a_capo(t, Font::Regolare, c.w - 2.0 * PADX))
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
    fn rect(&mut self, x: f32, top: f32, w: f32, h: f32, (r, g, b): Rgb) {
        let _ = writeln!(
            self.ops(),
            "{r} {g} {b} rg {x:.2} {:.2} {w:.2} {h:.2} re f",
            PAGE_H - top - h
        );
    }
    fn hline(&mut self, x1: f32, x2: f32, top: f32, (r, g, b): Rgb) {
        let y = PAGE_H - top;
        let _ = writeln!(
            self.ops(),
            "{r} {g} {b} RG 0.6 w {x1:.2} {y:.2} m {x2:.2} {y:.2} l S"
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
    fn barra_giorno(&mut self, titolo: &str) {
        self.rect(MARGIN, self.y, CONTENT_W, BAR_H, NAVY);
        self.text(
            &format!("ALLENAMENTO: {}", visibile(titolo)),
            MARGIN + 10.0,
            self.y + 17.0,
            Font::Grassetto,
            13.0,
            WHITE,
        );
        self.y += BAR_H;
    }
    fn intestazione(&mut self) {
        self.rect(MARGIN, self.y, CONTENT_W, HEAD_H, HEAD);
        let mut x = MARGIN;
        for c in &COLS {
            if !c.label.is_empty() {
                self.text(
                    c.label,
                    centrato(c.label, x, c.w, Font::Grassetto, 10.0),
                    self.y + 14.0,
                    Font::Grassetto,
                    10.0,
                    INK,
                );
            }
            x += c.w;
        }
        self.y += HEAD_H;
    }
    fn riga(&mut self, i: usize, lay: &Layout) {
        if i % 2 == 1 {
            self.rect(MARGIN, self.y, CONTENT_W, lay.h, BAND);
        }
        let numero = vec![format!("{}.", i + 1)];
        let mut x = MARGIN;
        for (ci, c) in COLS.iter().enumerate() {
            let (righe, f) = if ci == 0 {
                (&numero, Font::Grassetto)
            } else {
                (&lay.celle[ci - 1], Font::Regolare)
            };
            let top = self.y + (lay.h - righe.len() as f32 * LH) / 2.0 + LH - 3.0;
            for (li, ln) in righe.iter().enumerate() {
                self.text(
                    ln,
                    centrato(ln, x, c.w, f, SIZE),
                    top + li as f32 * LH,
                    f,
                    SIZE,
                    INK,
                );
            }
            x += c.w;
        }
        self.hline(MARGIN, MARGIN + CONTENT_W, self.y + lay.h, GRID);
        self.y += lay.h;
    }
    fn titolo_osservazioni(&mut self, s: &str) {
        self.text(s, MARGIN, self.y + 14.0, Font::Grassetto, 14.0, NAVY);
        self.y += 24.0;
    }
}

fn impagina(s: &Scheda) -> Vec<String> {
    let mut p = Pagine {
        pagine: Vec::new(),
        y: 0.0,
    };
    p.nuova();
    p.text(
        "SCHEDA DI ALLENAMENTO",
        MARGIN,
        p.y + 16.0,
        Font::Grassetto,
        18.0,
        NAVY,
    );
    let cliente = if s.cliente.is_empty() {
        "-"
    } else {
        &s.cliente
    };
    p.text(
        &visibile(&format!("Cliente: {cliente}")),
        MARGIN,
        p.y + 36.0,
        Font::Grassetto,
        12.0,
        INK,
    );
    if let Some(d) = parse_iso(&s.modificata) {
        let data = data_locale(d);
        p.text(
            &data,
            PAGE_W - MARGIN - larghezza(&data, Font::Regolare, 11.0),
            p.y + 36.0,
            Font::Regolare,
            11.0,
            INK,
        );
    }
    p.y += 52.0;

    for g in &s.giorni {
        let layouts: Vec<Layout> = g.righe.iter().map(layout_riga).collect();
        let prima = layouts.first().map_or(0.0, |l| l.h);
        if p.y + BAR_H + HEAD_H + prima > LIMIT {
            p.nuova();
        }
        p.barra_giorno(&g.nome);
        p.intestazione();
        for (i, lay) in layouts.iter().enumerate() {
            if p.y + lay.h > LIMIT {
                p.nuova();
                p.barra_giorno(&format!("{} (segue)", g.nome));
                p.intestazione();
            }
            p.riga(i, lay);
        }
        p.y += GAP;
    }

    if p.y + 24.0 + OBS_LH * 3.0 > LIMIT {
        p.nuova();
    }
    p.titolo_osservazioni("NOTE / OSSERVAZIONI:");
    let oss = if s.osservazioni.is_empty() {
        Vec::new()
    } else {
        a_capo(&s.osservazioni, Font::Regolare, CONTENT_W - 4.0)
    };
    let n = oss
        .len()
        .max(((6.0 * OBS_LH).min(LIMIT - p.y) / OBS_LH).floor().max(0.0) as usize);
    for li in 0..n {
        if p.y + OBS_LH > LIMIT {
            p.nuova();
            p.titolo_osservazioni("NOTE / OSSERVAZIONI (segue):");
        }
        if let Some(t) = oss.get(li) {
            p.text(
                t,
                MARGIN + 2.0,
                p.y + OBS_LH - 7.0,
                Font::Regolare,
                SIZE,
                INK,
            );
        }
        p.hline(MARGIN, MARGIN + CONTENT_W, p.y + OBS_LH, GRID);
        p.y += OBS_LH;
    }

    let totale = p.pagine.len();
    let piede_top = PAGE_H - FOOTER_H + 15.0;
    for i in 0..totale {
        p.pagine.swap(i, totale - 1); // le funzioni di disegno scrivono sull'ultima pagina
        p.rect(0.0, PAGE_H - FOOTER_H, PAGE_W, FOOTER_H, RED);
        p.text(
            GYM_LINE,
            centrato(GYM_LINE, 0.0, PAGE_W, Font::Grassetto, 9.0),
            piede_top,
            Font::Grassetto,
            9.0,
            WHITE,
        );
        let pn = format!("{}/{}", i + 1, totale);
        p.text(
            &pn,
            PAGE_W - MARGIN - larghezza(&pn, Font::Grassetto, 9.0),
            piede_top,
            Font::Grassetto,
            9.0,
            WHITE,
        );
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
        assert!(pagine(&bytes) >= 3, "pagine: {}", pagine(&bytes));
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
    fn a_capo_parole_lunghe_e_testo_vuoto() {
        assert_eq!(a_capo("", Font::Regolare, 100.0), vec![String::new()]);
        let righe = a_capo(&"W".repeat(50), Font::Regolare, 100.0);
        assert!(righe.len() > 1);
        assert!(
            righe
                .iter()
                .all(|r| larghezza(r, Font::Regolare, SIZE) <= 100.0)
        );
        assert_eq!(righe.concat(), "W".repeat(50));
    }
}
