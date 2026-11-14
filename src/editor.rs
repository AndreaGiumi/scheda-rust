//! Scheda in modifica: cronologia annulla/ripeti e operazioni su righe e allenamenti. Nessuna interfaccia.

use std::time::{Duration, Instant};

use crate::model::{Contenuto, Giorno, MAX_GIORNI, MAX_RIGHE, Riga, Scheda};

const MAX_PASSI: usize = 100;
/// Le battute consecutive nello stesso campo entro questo intervallo formano un solo passo di annullamento.
const RAGGRUPPA: Duration = Duration::from_secs(1);

pub struct Editor {
    pub scheda: Scheda,
    passato: Vec<Contenuto>,
    futuro: Vec<Contenuto>,
    istantanea: Contenuto,
    ultimo_campo: String,
    ultimo_istante: Option<Instant>,
    /// Ci sono modifiche non ancora salvate su disco.
    pub da_salvare: bool,
}

impl Editor {
    pub fn new(scheda: Scheda) -> Self {
        let istantanea = scheda.contenuto();
        Editor {
            scheda,
            passato: Vec::new(),
            futuro: Vec::new(),
            istantanea,
            ultimo_campo: String::new(),
            ultimo_istante: None,
            da_salvare: false,
        }
    }

    pub fn puo_annullare(&self) -> bool {
        !self.passato.is_empty()
    }

    /// Registra lo stato attuale nella cronologia. `campo` vuoto = modifica strutturale (sempre un passo a sé).
    /// Restituisce vero se qualcosa è cambiato.
    pub fn registra(&mut self, campo: &str, ora: Instant) -> bool {
        let attuale = self.scheda.contenuto();
        if attuale == self.istantanea {
            return false;
        }
        let stesso_campo = !campo.is_empty()
            && campo == self.ultimo_campo
            && self
                .ultimo_istante
                .is_some_and(|t| ora.duration_since(t) < RAGGRUPPA);
        if !stesso_campo {
            let prima = std::mem::replace(&mut self.istantanea, attuale);
            self.passato.push(prima);
            if self.passato.len() > MAX_PASSI {
                self.passato.remove(0);
            }
        } else {
            self.istantanea = attuale;
        }
        self.futuro.clear();
        self.ultimo_campo = campo.to_string();
        self.ultimo_istante = Some(ora);
        self.da_salvare = true;
        true
    }

    fn ripristina(&mut self, c: Contenuto) {
        self.scheda.ripristina(c.clone());
        self.istantanea = c;
        self.ultimo_campo.clear();
        self.da_salvare = true;
    }

    pub fn annulla(&mut self) {
        if let Some(c) = self.passato.pop() {
            let ora = std::mem::replace(&mut self.istantanea, c.clone());
            self.futuro.push(ora);
            self.ripristina(c);
        }
    }

    pub fn ripeti(&mut self) {
        if let Some(c) = self.futuro.pop() {
            let ora = std::mem::replace(&mut self.istantanea, c.clone());
            self.passato.push(ora);
            self.ripristina(c);
        }
    }

    fn strutturale(&mut self, f: impl FnOnce(&mut Scheda)) {
        f(&mut self.scheda);
        self.registra("", Instant::now());
    }

    /// Restituisce l'indice della riga aggiunta.
    pub fn aggiungi_riga(&mut self, gi: usize) -> Result<usize, String> {
        if self.scheda.giorni[gi].righe.len() >= MAX_RIGHE {
            return Err(format!("Massimo {MAX_RIGHE} righe per allenamento."));
        }
        self.strutturale(|s| s.giorni[gi].righe.push(Riga::default()));
        Ok(self.scheda.giorni[gi].righe.len() - 1)
    }

    /// Restituisce quanti allenamenti erano già pieni e non sono stati toccati.
    pub fn aggiungi_riga_a_tutti(&mut self) -> Result<usize, String> {
        let pieni = self
            .scheda
            .giorni
            .iter()
            .filter(|g| g.righe.len() >= MAX_RIGHE)
            .count();
        if pieni == self.scheda.giorni.len() {
            return Err(format!(
                "Tutti gli allenamenti hanno già {MAX_RIGHE} righe."
            ));
        }
        self.strutturale(|s| {
            s.giorni
                .iter_mut()
                .filter(|g| g.righe.len() < MAX_RIGHE)
                .for_each(|g| g.righe.push(Riga::default()))
        });
        Ok(pieni)
    }

    pub fn elimina_riga(&mut self, gi: usize, ri: usize) {
        self.strutturale(|s| {
            s.giorni[gi].righe.remove(ri);
        });
    }

    /// Sposta la riga `da` al punto di inserimento `verso`, contato sulle righe attuali:
    /// 0 = prima della prima riga, `n` = dopo l'ultima (come la linea mostrata durante il trascinamento).
    pub fn sposta_riga(&mut self, gi: usize, da: usize, verso: usize) {
        let n = self.scheda.giorni[gi].righe.len();
        if da >= n || verso > n || verso == da || verso == da + 1 {
            return;
        }
        let arrivo = if verso > da { verso - 1 } else { verso };
        self.strutturale(|s| {
            let riga = s.giorni[gi].righe.remove(da);
            s.giorni[gi].righe.insert(arrivo, riga);
        });
    }

    pub fn sposta_giorno(&mut self, gi: usize, su: bool) {
        let n = self.scheda.giorni.len();
        if (su && gi == 0) || (!su && gi + 1 >= n) {
            return;
        }
        let altro = if su { gi - 1 } else { gi + 1 };
        self.strutturale(|s| s.giorni.swap(gi, altro));
    }

    pub fn aggiungi_giorno(&mut self) -> Result<(), String> {
        if self.scheda.giorni.len() >= MAX_GIORNI {
            return Err(format!("Massimo {MAX_GIORNI} allenamenti per scheda."));
        }
        let max = self
            .scheda
            .giorni
            .iter()
            .filter_map(|g| {
                g.nome
                    .trim()
                    .strip_prefix("GIORNO ")
                    .and_then(|n| n.parse::<u32>().ok())
            })
            .max()
            .unwrap_or(0);
        self.strutturale(|s| s.giorni.push(Giorno::nuovo(format!("GIORNO {}", max + 1))));
        Ok(())
    }

    pub fn elimina_giorno(&mut self, gi: usize) -> Result<(), String> {
        if self.scheda.giorni.len() <= 1 {
            return Err("La scheda deve avere almeno un allenamento.".into());
        }
        self.strutturale(|s| {
            s.giorni.remove(gi);
        });
        Ok(())
    }
}

/// Testo digitato in un campo: maiuscolo; negli altri campi niente a capo (diventano spazi).
pub fn normalizza_campo(s: &mut String, a_capo_ammessi: bool) -> bool {
    let mut nuovo = s.to_uppercase();
    if !a_capo_ammessi {
        nuovo = nuovo.replace(['\r', '\n'], " ");
    }
    if nuovo != *s {
        *s = nuovo;
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> Editor {
        Editor::new(Scheda::nuova())
    }

    #[test]
    fn battute_nello_stesso_campo_sono_un_passo() {
        let mut e = editor();
        let t0 = Instant::now();
        e.scheda.cliente = "A".into();
        assert!(e.registra("cliente", t0));
        e.scheda.cliente = "AB".into();
        e.registra("cliente", t0 + Duration::from_millis(300));
        e.scheda.cliente = "ABC".into();
        e.registra("cliente", t0 + Duration::from_millis(2000));
        e.annulla();
        assert_eq!(e.scheda.cliente, "AB");
        e.annulla();
        assert_eq!(e.scheda.cliente, "");
        assert!(!e.puo_annullare());
        e.ripeti();
        e.ripeti();
        assert_eq!(e.scheda.cliente, "ABC");
        e.ripeti(); // niente da ripetere: resta com'è
        assert_eq!(e.scheda.cliente, "ABC");
    }

    #[test]
    fn nessun_passo_se_niente_cambia() {
        let mut e = editor();
        assert!(!e.registra("cliente", Instant::now()));
        assert!(!e.puo_annullare());
        assert!(!e.da_salvare);
    }

    #[test]
    fn una_modifica_dopo_annulla_cancella_il_futuro() {
        let mut e = editor();
        e.aggiungi_riga(0).unwrap();
        e.annulla();
        e.aggiungi_giorno().unwrap();
        e.ripeti(); // la riga annullata non deve tornare
        assert_eq!(e.scheda.giorni[0].righe.len(), 6);
        assert_eq!(e.scheda.giorni.len(), 2);
    }

    #[test]
    fn cronologia_limitata() {
        let mut e = editor();
        for i in 0..(MAX_PASSI + 20) {
            e.scheda.cliente = i.to_string();
            e.registra("", Instant::now());
        }
        let mut n = 0;
        while e.puo_annullare() {
            e.annulla();
            n += 1;
        }
        assert_eq!(n, MAX_PASSI);
    }

    fn nomi(e: &Editor) -> String {
        e.scheda.giorni[0]
            .righe
            .iter()
            .map(|r| r.esercizio.as_str())
            .collect::<Vec<_>>()
            .join("")
    }

    #[test]
    fn trascinamento_delle_righe() {
        let mut e = editor();
        for (i, r) in e.scheda.giorni[0].righe.iter_mut().enumerate() {
            r.esercizio = ["A", "B", "C", "D", "E", "F"][i].into();
        }
        e.registra("", Instant::now());
        e.sposta_riga(0, 0, 6); // in fondo
        assert_eq!(nomi(&e), "BCDEFA");
        e.sposta_riga(0, 5, 0); // in cima
        assert_eq!(nomi(&e), "ABCDEF");
        e.sposta_riga(0, 4, 1); // verso l'alto, in mezzo
        assert_eq!(nomi(&e), "AEBCDF");
        // Rilasciata sopra o subito sotto sé stessa, o fuori dai limiti: non cambia niente
        for verso in [1, 2, 7] {
            e.sposta_riga(0, 1, verso);
            assert_eq!(nomi(&e), "AEBCDF");
        }
        e.sposta_riga(0, 9, 0);
        assert_eq!(nomi(&e), "AEBCDF");
        e.annulla();
        assert_eq!(
            nomi(&e),
            "ABCDEF",
            "ogni spostamento è un passo di annullamento"
        );
    }

    #[test]
    fn righe_e_giorni() {
        let mut e = editor();
        assert_eq!(e.aggiungi_riga(0).unwrap(), 6);
        e.scheda.giorni[0].righe[0].esercizio = "PRIMA".into();
        e.registra("x", Instant::now());
        e.sposta_riga(0, 0, 2); // tra la seconda e la terza riga
        assert_eq!(e.scheda.giorni[0].righe[1].esercizio, "PRIMA");
        e.elimina_riga(0, 1);
        assert_eq!(e.scheda.giorni[0].righe.len(), 6);
        assert!(e.elimina_giorno(0).unwrap_err().contains("almeno un"));
        e.scheda.giorni[0].nome = "GIORNO 7".into();
        e.registra("", Instant::now());
        e.aggiungi_giorno().unwrap();
        assert_eq!(e.scheda.giorni[1].nome, "GIORNO 8");
        e.sposta_giorno(1, true);
        assert_eq!(e.scheda.giorni[0].nome, "GIORNO 8");
        e.elimina_giorno(0).unwrap();
        assert_eq!(e.scheda.giorni.len(), 1);
    }

    #[test]
    fn limiti() {
        let mut e = editor();
        e.scheda.giorni[0].righe = vec![Riga::default(); MAX_RIGHE];
        assert!(e.aggiungi_riga(0).is_err());
        assert!(e.aggiungi_riga_a_tutti().is_err());
        e.aggiungi_giorno().unwrap();
        assert_eq!(e.aggiungi_riga_a_tutti().unwrap(), 1);
        while e.scheda.giorni.len() < MAX_GIORNI {
            e.aggiungi_giorno().unwrap();
        }
        assert!(e.aggiungi_giorno().is_err());
    }

    #[test]
    fn campi_in_maiuscolo() {
        let mut s = "panca\npiana".to_string();
        assert!(normalizza_campo(&mut s, false));
        assert_eq!(s, "PANCA PIANA");
        let mut o = "a\nb".to_string();
        normalizza_campo(&mut o, true);
        assert_eq!(o, "A\nB");
        assert!(!normalizza_campo(&mut o, true));
    }
}
