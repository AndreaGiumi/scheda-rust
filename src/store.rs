//! Archivio locale: un file JSON per scheda, più gli esercizi personali. Backup in un unico file JSON.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::catalogo::{Personali, valida_personali};
use crate::model::{Scheda, valida_scheda};

const ARCHIVE_FORMAT: &str = "relax-fitness-archivio";
pub const MAX_ARCHIVE_BYTES: u64 = 50 * 1024 * 1024;
const FILE_PERSONALI: &str = "esercizi-personali.json";

pub struct Store {
    dir: PathBuf,
}

/// Esito della lettura dell'archivio: le schede valide e i file che non si sono potuti leggere.
pub struct Caricate {
    pub schede: Vec<Scheda>,
    pub illeggibili: Vec<String>,
}

fn is_id(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Scrive in un file temporaneo e poi lo rinomina: un'interruzione non lascia mai un file a metà.
fn scrivi_atomico(path: &Path, dati: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(dati)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

impl Store {
    /// I dati stanno nel profilo dell'utente (`%LOCALAPPDATA%\SchedeRelaxFitness\dati`), non accanto al
    /// programma: sostituire la cartella del programma con una versione nuova non li cancella.
    pub fn predefinito() -> Result<Store, String> {
        let base = std::env::var_os("LOCALAPPDATA")
            .ok_or("cartella dei dati utente (LOCALAPPDATA) non trovata")?;
        Store::in_cartella(PathBuf::from(base).join("SchedeRelaxFitness").join("dati"))
    }

    pub fn in_cartella(dir: PathBuf) -> Result<Store, String> {
        fs::create_dir_all(dir.join("schede"))
            .map_err(|e| format!("impossibile creare {}: {e}", dir.display()))?;
        Ok(Store { dir })
    }

    fn file_scheda(&self, id: &str) -> Result<PathBuf, String> {
        if !is_id(id) {
            return Err("identificativo scheda non valido".into());
        }
        Ok(self.dir.join("schede").join(format!("{id}.json")))
    }

    pub fn tutte(&self) -> Result<Caricate, String> {
        let cartella = self.dir.join("schede");
        let voci = fs::read_dir(&cartella)
            .map_err(|e| format!("lettura di {}: {e}", cartella.display()))?;
        let mut out = Caricate {
            schede: Vec::new(),
            illeggibili: Vec::new(),
        };
        for voce in voci {
            let path = voce.map_err(|e| e.to_string())?.path();
            let Some(id) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".json"))
            else {
                continue;
            };
            if !is_id(id) {
                continue;
            }
            let letta = fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string()))
                .and_then(|v| valida_scheda(&v, true))
                .and_then(|s| {
                    if s.id == id {
                        Ok(s)
                    } else {
                        Err("identificativo diverso dal nome del file".into())
                    }
                });
            match letta {
                Ok(s) => out.schede.push(s),
                Err(e) => out.illeggibili.push(format!("{} ({e})", path.display())),
            }
        }
        Ok(out)
    }

    pub fn salva(&self, s: &Scheda) -> Result<(), String> {
        let path = self.file_scheda(&s.id)?;
        let dati = serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?;
        scrivi_atomico(&path, &dati).map_err(|e| format!("salvataggio di {}: {e}", path.display()))
    }

    pub fn salva_tante(&self, schede: &[Scheda]) -> Result<(), String> {
        schede.iter().try_for_each(|s| self.salva(s))
    }

    pub fn elimina(&self, id: &str) -> Result<(), String> {
        let path = self.file_scheda(id)?;
        match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("eliminazione di {}: {e}", path.display()))
            }
            _ => Ok(()),
        }
    }

    pub fn personali(&self) -> Result<Personali, String> {
        let path = self.dir.join(FILE_PERSONALI);
        match fs::read_to_string(&path) {
            Ok(t) => serde_json::from_str::<Value>(&t)
                .map(|v| valida_personali(&v))
                .map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Personali::new()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn salva_personali(&self, p: &Personali) -> Result<(), String> {
        let dati = serde_json::to_vec_pretty(p).map_err(|e| e.to_string())?;
        scrivi_atomico(&self.dir.join(FILE_PERSONALI), &dati)
            .map_err(|e| format!("salvataggio degli esercizi: {e}"))
    }
}

/// Stesso formato della versione precedente; `esercizi_personali` è in più e la versione precedente lo ignora.
pub fn esporta_archivio(schede: &[Scheda], personali: &Personali) -> String {
    json!({ "formato": ARCHIVE_FORMAT, "versione": 1, "schede": schede, "esercizi_personali": personali }).to_string()
}

/// Restituisce le schede validate (con il loro id) e gli esercizi personali; non scrive nulla.
pub fn leggi_archivio(testo: &str) -> Result<(Vec<Scheda>, Personali), String> {
    if testo.len() as u64 > MAX_ARCHIVE_BYTES {
        return Err("archivio troppo grande.".into());
    }
    let data: Value = serde_json::from_str(testo)
        .map_err(|_| "file non valido: non è un archivio JSON.".to_string())?;
    let schede = match (
        data.get("formato").and_then(Value::as_str),
        data.get("schede").and_then(Value::as_array),
    ) {
        (Some(ARCHIVE_FORMAT), Some(s)) => s,
        _ => return Err("il file non è un archivio di schede di questa applicazione.".into()),
    };
    let schede = schede
        .iter()
        .map(|s| valida_scheda(s, true))
        .collect::<Result<Vec<_>, _>>()?;
    let personali = data
        .get("esercizi_personali")
        .map(valida_personali)
        .unwrap_or_default();
    Ok((schede, personali))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cartella_prova(nome: &str) -> PathBuf {
        // Nome casuale: la cartella non esiste ancora
        std::env::temp_dir().join(format!("schede-test-{nome}-{}", crate::model::random_id()))
    }

    #[test]
    fn salva_rilegge_elimina() {
        let dir = cartella_prova("crud");
        let st = Store::in_cartella(dir.clone()).unwrap();
        let mut s = Scheda::nuova();
        s.cliente = "ANNA".into();
        st.salva(&s).unwrap();
        s.cliente = "ANNA B".into();
        st.salva(&s).unwrap();
        fs::write(
            dir.join("schede").join(format!("{}.json", "f".repeat(32))),
            "{rotto",
        )
        .unwrap();
        let c = st.tutte().unwrap();
        assert_eq!(c.schede, vec![s.clone()]);
        assert_eq!(c.illeggibili.len(), 1);
        st.elimina(&s.id).unwrap();
        st.elimina(&s.id).unwrap();
        assert!(st.tutte().unwrap().schede.is_empty());
        assert!(st.elimina("../../x").is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn archivio_andata_e_ritorno() {
        let mut p = Personali::new();
        p.insert("PETTO".into(), vec!["MIO ESERCIZIO".into()]);
        let s = Scheda::nuova();
        let (schede, pers) =
            leggi_archivio(&esporta_archivio(std::slice::from_ref(&s), &p)).unwrap();
        assert_eq!(schede, vec![s]);
        assert_eq!(pers, p);
    }

    #[test]
    fn legge_archivio_della_versione_web() {
        // Esportato da store.js della versione web, con gli esercizi personali
        let (schede, pers) =
            leggi_archivio(include_str!("../tests/fixtures/archivio_v2.json")).unwrap();
        let attesa: Value =
            serde_json::from_str(include_str!("../tests/fixtures/scheda_v2.json")).unwrap();
        assert_eq!(schede, vec![valida_scheda(&attesa, true).unwrap()]);
        assert_eq!(pers["PETTO"], vec!["CROCI SU PALLA SVIZZERA"]);
        assert_eq!(pers["STRETCHING E MOBILITÀ"], vec!["ALLUNGAMENTO PSOAS"]);
    }

    #[test]
    fn legge_archivio_senza_esercizi_personali() {
        // Archivi esportati prima di questa versione: il campo manca
        let scheda = include_str!("../tests/fixtures/scheda_v2.json");
        let testo =
            format!(r#"{{"formato":"relax-fitness-archivio","versione":1,"schede":[{scheda}]}}"#);
        let (schede, pers) = leggi_archivio(&testo).unwrap();
        assert_eq!(schede.len(), 1);
        assert!(pers.is_empty());
    }

    #[test]
    fn rifiuta_archivi_non_validi() {
        assert!(
            leggi_archivio("[")
                .unwrap_err()
                .contains("non è un archivio JSON")
        );
        assert!(
            leggi_archivio("{\"formato\":\"altro\",\"schede\":[]}")
                .unwrap_err()
                .contains("non è un archivio di schede")
        );
        assert!(
            leggi_archivio(
                "{\"formato\":\"relax-fitness-archivio\",\"schede\":[{\"id\":\"x\",\"giorni\":[]}]}"
            )
            .unwrap_err()
            .contains("Identificativo")
        );
    }

    #[test]
    fn personali_salvati_e_riletti() {
        let dir = cartella_prova("pers");
        let st = Store::in_cartella(dir.clone()).unwrap();
        assert!(st.personali().unwrap().is_empty());
        let mut p = Personali::new();
        p.insert("SPALLE".into(), vec!["ALZATE STRANE".into()]);
        st.salva_personali(&p).unwrap();
        assert_eq!(st.personali().unwrap(), p);
        fs::remove_dir_all(dir).unwrap();
    }
}
