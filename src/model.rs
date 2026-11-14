//! Modello dati della scheda e validazione di tutto ciò che arriva da file (non attendibile).

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_GIORNI: usize = 12;
pub const MAX_RIGHE: usize = 60;
pub const MAX_TESTO: usize = 300;
pub const MAX_NOME: usize = 120;
pub const MAX_OSSERVAZIONI: usize = 3000;

pub const GYM_LINE: &str = "ASD Relax Fitness 2.0 - Via San Marco n.7 - 03043 Cassino (FR)";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Riga {
    pub esercizio: String,
    pub serie: String,
    pub peso: String,
    pub note: String,
}

impl Riga {
    pub fn ha_testo(&self) -> bool {
        !(self.esercizio.is_empty()
            && self.serie.is_empty()
            && self.peso.is_empty()
            && self.note.is_empty())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Giorno {
    pub nome: String,
    pub righe: Vec<Riga>,
}

impl Giorno {
    pub fn nuovo(nome: String) -> Self {
        Giorno {
            nome,
            righe: vec![Riga::default(); 6],
        }
    }
}

/// Le date sono testi ISO 8601 in UTC (`2026-11-14T10:00:00.000Z`), come nella versione precedente,
/// così archivi e PDF restano compatibili nei due sensi.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scheda {
    pub id: String,
    pub cliente: String,
    pub giorni: Vec<Giorno>,
    pub osservazioni: String,
    pub creata: String,
    pub modificata: String,
}

/// La parte di una scheda che l'utente modifica: è ciò che annulla/ripeti salva e ripristina.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contenuto {
    pub cliente: String,
    pub giorni: Vec<Giorno>,
    pub osservazioni: String,
}

impl Scheda {
    pub fn nuova() -> Self {
        let now = now_iso();
        Scheda {
            id: random_id(),
            cliente: String::new(),
            giorni: vec![Giorno::nuovo("GIORNO 1".into())],
            osservazioni: String::new(),
            creata: now.clone(),
            modificata: now,
        }
    }

    pub fn contenuto(&self) -> Contenuto {
        Contenuto {
            cliente: self.cliente.clone(),
            giorni: self.giorni.clone(),
            osservazioni: self.osservazioni.clone(),
        }
    }

    pub fn ripristina(&mut self, c: Contenuto) {
        self.cliente = c.cliente;
        self.giorni = c.giorni;
        self.osservazioni = c.osservazioni;
    }
}

pub fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn parse_iso(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

pub fn random_id() -> String {
    let mut b = [0u8; 16];
    // Senza un generatore casuale del sistema non si può garantire l'unicità degli id: meglio fermarsi.
    getrandom::fill(&mut b).expect("generatore casuale del sistema non disponibile");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn len(s: &str) -> usize {
    s.chars().count()
}

fn testo(v: Option<&Value>, max: usize, cosa: &str) -> Result<String, String> {
    let s = v
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{cosa}: atteso un testo."))?;
    if len(s) > max {
        return Err(format!("{cosa}: troppo lungo (massimo {max} caratteri)."));
    }
    Ok(s.replace("\r\n", "\n").replace('\r', "\n"))
}

fn data_iso(v: Option<&Value>, fallback: &str) -> String {
    match v.and_then(Value::as_str).and_then(parse_iso) {
        Some(d) => d.to_rfc3339_opts(SecondsFormat::Millis, true),
        None => fallback.to_string(),
    }
}

fn is_id(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `tieni_id`: vero solo per il ripristino di un archivio; altrimenti l'id è sempre nuovo,
/// così aprire un file non può sovrascrivere una scheda esistente.
pub fn valida_scheda(o: &Value, tieni_id: bool) -> Result<Scheda, String> {
    let o = o.as_object().ok_or("Scheda non valida.")?;
    let giorni = o
        .get("giorni")
        .and_then(Value::as_array)
        .ok_or("Scheda non valida: mancano i giorni.")?;
    if giorni.len() > MAX_GIORNI {
        return Err(format!("Troppi giorni (massimo {MAX_GIORNI})."));
    }

    let id = if tieni_id {
        match o.get("id").and_then(Value::as_str) {
            Some(id) if is_id(id) => id.to_string(),
            _ => return Err("Identificativo scheda non valido.".into()),
        }
    } else {
        random_id()
    };

    let mut out_giorni = Vec::with_capacity(giorni.len());
    for (gi, g) in giorni.iter().enumerate() {
        let n = gi + 1;
        let righe = g
            .get("righe")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("Giorno {n} non valido."))?;
        if righe.len() > MAX_RIGHE {
            return Err(format!("Giorno {n}: troppe righe (massimo {MAX_RIGHE})."));
        }
        let nome = testo(g.get("nome"), MAX_NOME, &format!("Nome del giorno {n}"))?;
        let mut out_righe = Vec::with_capacity(righe.len());
        for (ri, r) in righe.iter().enumerate() {
            let r = r
                .as_object()
                .ok_or_else(|| format!("Riga {} del giorno {n} non valida.", ri + 1))?;
            let cella = |k: &str| {
                testo(
                    r.get(k),
                    MAX_TESTO,
                    &format!("Giorno {n}, riga {}, {k}", ri + 1),
                )
            };
            out_righe.push(Riga {
                esercizio: cella("esercizio")?,
                serie: cella("serie")?,
                peso: cella("peso")?,
                note: cella("note")?,
            });
        }
        out_giorni.push(Giorno {
            nome,
            righe: out_righe,
        });
    }

    let creata = data_iso(o.get("creata"), &now_iso());
    Ok(Scheda {
        id,
        cliente: testo(o.get("cliente"), MAX_NOME, "Cliente")?,
        giorni: out_giorni,
        osservazioni: testo(o.get("osservazioni"), MAX_OSSERVAZIONI, "Osservazioni")?,
        modificata: data_iso(o.get("modificata"), &creata),
        creata,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn base() -> Value {
        json!({
            "id": "0123456789abcdef0123456789abcdef",
            "cliente": "MARIO",
            "giorni": [{ "nome": "GIORNO 1", "righe": [{ "esercizio": "PANCA", "serie": "3X10", "peso": "", "note": "A\r\nB" }] }],
            "osservazioni": "",
            "creata": "2024-01-02T03:04:05.000Z",
            "modificata": "2024-02-02T03:04:05.000Z"
        })
    }

    #[test]
    fn valida_e_normalizza_a_capo() {
        let s = valida_scheda(&base(), true).unwrap();
        assert_eq!(s.id, "0123456789abcdef0123456789abcdef");
        assert_eq!(s.giorni[0].righe[0].note, "A\nB");
        assert_eq!(s.creata, "2024-01-02T03:04:05.000Z");
        assert_eq!(s.modificata, "2024-02-02T03:04:05.000Z");
    }

    #[test]
    fn id_nuovo_se_non_si_tiene() {
        let s = valida_scheda(&base(), false).unwrap();
        assert_ne!(s.id, "0123456789abcdef0123456789abcdef");
        assert!(is_id(&s.id));
    }

    #[test]
    fn rifiuta_input_malformati() {
        let casi: Vec<(Value, &str)> = vec![
            (json!([]), "Scheda non valida."),
            (json!({ "cliente": "X" }), "mancano i giorni"),
            (
                {
                    let mut v = base();
                    v["cliente"] = json!(5);
                    v
                },
                "Cliente: atteso un testo.",
            ),
            (
                {
                    let mut v = base();
                    v["id"] = json!("../../x");
                    v
                },
                "Identificativo",
            ),
            (
                {
                    let mut v = base();
                    v["cliente"] = json!("X".repeat(MAX_NOME + 1));
                    v
                },
                "troppo lungo",
            ),
            (
                {
                    let mut v = base();
                    v["giorni"] = json!(vec![json!({"nome": "", "righe": []}); MAX_GIORNI + 1]);
                    v
                },
                "Troppi giorni",
            ),
            (
                {
                    let mut v = base();
                    v["giorni"][0]["righe"][0]["peso"] = Value::Null;
                    v
                },
                "riga 1, peso: atteso un testo",
            ),
        ];
        for (v, atteso) in casi {
            let err = valida_scheda(&v, true).unwrap_err();
            assert!(err.contains(atteso), "{err} non contiene {atteso}");
        }
    }

    #[test]
    fn data_non_valida_usa_il_ripiego() {
        let mut v = base();
        v["modificata"] = json!("ieri");
        let s = valida_scheda(&v, true).unwrap();
        assert_eq!(s.modificata, s.creata);
    }
}
