//! Catalogo degli esercizi per i suggerimenti: quelli inclusi più quelli aggiunti dall'utente.

use std::collections::BTreeMap;

use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

use crate::esercizi::CATALOGO;

pub const NOME_MAX: usize = 60;

/// Esercizi aggiunti dall'utente, per gruppo muscolare: `{ "PETTO": ["NOME", ...] }`.
pub type Personali = BTreeMap<String, Vec<String>>;

pub struct Voce {
    pub gruppo: &'static str,
    pub nome: String,
    chiave: String,
}

/// Per i confronti: senza accenti, maiuscolo, senza spazi ai bordi.
pub fn normalizza(s: &str) -> String {
    s.nfd()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .collect::<String>()
        .to_uppercase()
        .trim()
        .to_string()
}

fn gruppo_noto(g: &str) -> Option<&'static str> {
    CATALOGO.iter().find(|x| x.nome == g).map(|x| x.nome)
}

/// Dati non attendibili (file): tiene solo gruppi noti e nomi validi, scarta il resto.
pub fn valida_personali(v: &Value) -> Personali {
    let mut out = Personali::new();
    let Some(o) = v.as_object() else { return out };
    for (g, nomi) in o {
        let (Some(g), Some(nomi)) = (gruppo_noto(g), nomi.as_array()) else {
            continue;
        };
        let nomi: Vec<String> = nomi
            .iter()
            .filter_map(Value::as_str)
            .map(pulisci_nome)
            .filter(|n| !n.is_empty() && n.chars().count() <= NOME_MAX)
            .collect();
        if !nomi.is_empty() {
            out.insert(g.to_string(), nomi);
        }
    }
    out
}

fn pulisci_nome(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase()
}

pub struct Catalogo {
    personali: Personali,
    voci: Vec<Voce>,
}

impl Catalogo {
    pub fn new(personali: Personali) -> Self {
        let mut c = Catalogo {
            personali,
            voci: Vec::new(),
        };
        c.ricostruisci();
        c
    }

    fn ricostruisci(&mut self) {
        self.voci.clear();
        for g in CATALOGO {
            let propri = self
                .personali
                .get(g.nome)
                .into_iter()
                .flatten()
                .map(String::as_str);
            for nome in g.esercizi.iter().copied().chain(propri) {
                self.voci.push(Voce {
                    gruppo: g.nome,
                    nome: nome.to_string(),
                    chiave: normalizza(nome),
                });
            }
        }
    }

    pub fn personali(&self) -> &Personali {
        &self.personali
    }

    pub fn gruppi() -> impl Iterator<Item = &'static str> {
        CATALOGO.iter().map(|g| g.nome)
    }

    /// `tutti`: elenco completo (clic sulla cella); altrimenti filtrato da quello che si sta scrivendo,
    /// escludendo il nome già scritto per intero.
    pub fn suggerimenti(&self, testo: &str, tutti: bool) -> Vec<&Voce> {
        let q = normalizza(testo);
        if tutti || q.is_empty() {
            return self.voci.iter().collect();
        }
        let parole: Vec<&str> = q.split_whitespace().collect();
        self.voci
            .iter()
            .filter(|v| v.chiave != q && parole.iter().all(|p| v.chiave.contains(p)))
            .collect()
    }

    /// Restituisce i nuovi esercizi personali, oppure il messaggio d'errore. Non modifica il catalogo:
    /// lo si aggiorna con [`Catalogo::imposta`] dopo averli salvati.
    pub fn con_aggiunto(&self, gruppo: &str, nome: &str) -> Result<Personali, String> {
        let Some(gruppo) = gruppo_noto(gruppo) else {
            return Err("Scegli un gruppo muscolare.".into());
        };
        let nome = pulisci_nome(nome);
        if nome.is_empty() {
            return Err("Scrivi il nome dell'esercizio.".into());
        }
        if nome.chars().count() > NOME_MAX {
            return Err(format!(
                "Il nome può avere al massimo {NOME_MAX} caratteri."
            ));
        }
        let chiave = normalizza(&nome);
        if let Some(v) = self.voci.iter().find(|v| v.chiave == chiave) {
            return Err(format!("Questo esercizio esiste già in {}.", v.gruppo));
        }
        let mut nuovi = self.personali.clone();
        nuovi.entry(gruppo.to_string()).or_default().push(nome);
        Ok(nuovi)
    }

    pub fn senza(&self, gruppo: &str, nome: &str) -> Personali {
        let mut nuovi = self.personali.clone();
        if let Some(v) = nuovi.get_mut(gruppo) {
            v.retain(|n| n != nome);
            if v.is_empty() {
                nuovi.remove(gruppo);
            }
        }
        nuovi
    }

    /// Aggiunge gli esercizi di un archivio importato, saltando quelli già presenti.
    pub fn con_uniti(&self, altri: &Personali) -> (Personali, usize) {
        let mut cat = Catalogo::new(self.personali.clone());
        let mut aggiunti = 0;
        for (g, nomi) in altri {
            for n in nomi {
                if let Ok(p) = cat.con_aggiunto(g, n) {
                    cat.imposta(p);
                    aggiunti += 1;
                }
            }
        }
        (cat.personali, aggiunti)
    }

    pub fn imposta(&mut self, personali: Personali) {
        self.personali = personali;
        self.ricostruisci();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizza_toglie_accenti() {
        assert_eq!(normalizza("  mobilità "), "MOBILITA");
    }

    #[test]
    fn suggerimenti_filtrati_per_parole() {
        let c = Catalogo::new(Personali::new());
        let s = c.suggerimenti("panca manubri", false);
        assert!(!s.is_empty());
        assert!(
            s.iter()
                .all(|v| v.nome.contains("PANCA") && v.nome.contains("MANUBRI"))
        );
        assert!(
            c.suggerimenti("PANCA PIANA CON BILANCIERE", false)
                .iter()
                .all(|v| v.nome != "PANCA PIANA CON BILANCIERE")
        );
        assert_eq!(
            c.suggerimenti("", false).len(),
            c.suggerimenti("x", true).len()
        );
    }

    #[test]
    fn aggiunta_controlla_duplicati_e_gruppo() {
        let mut c = Catalogo::new(Personali::new());
        assert!(
            c.con_aggiunto("NON ESISTE", "X")
                .unwrap_err()
                .contains("gruppo")
        );
        assert!(
            c.con_aggiunto("PETTO", "   ")
                .unwrap_err()
                .contains("Scrivi")
        );
        assert!(
            c.con_aggiunto("SPALLE", "panca  piana con bilanciere")
                .unwrap_err()
                .contains("PETTO")
        );
        assert!(
            c.con_aggiunto("PETTO", &"X".repeat(NOME_MAX + 1))
                .unwrap_err()
                .contains("massimo")
        );
        let p = c.con_aggiunto("PETTO", "  croci   speciali ").unwrap();
        assert_eq!(p["PETTO"], vec!["CROCI SPECIALI"]);
        c.imposta(p);
        assert_eq!(c.suggerimenti("speciali", false).len(), 1);
        c.imposta(c.senza("PETTO", "CROCI SPECIALI"));
        assert!(c.personali().is_empty());
    }

    #[test]
    fn personali_da_file_e_unione() {
        let p = valida_personali(
            &json!({ "PETTO": ["nuovo uno", 5, "", "X".repeat(NOME_MAX + 1)], "IGNOTO": ["A"], "SPALLE": "no" }),
        );
        assert_eq!(p.len(), 1);
        assert_eq!(p["PETTO"], vec!["NUOVO UNO"]);
        let c = Catalogo::new(p.clone());
        let (uniti, n) = c.con_uniti(&valida_personali(
            &json!({ "PETTO": ["NUOVO UNO", "NUOVO DUE"] }),
        ));
        assert_eq!(n, 1);
        assert_eq!(uniti["PETTO"], vec!["NUOVO UNO", "NUOVO DUE"]);
    }
}
