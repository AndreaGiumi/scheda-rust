# Schede allenamento - Relax Fitness (v3, Rust)

App desktop per Windows: un solo `.exe`, nessun browser, nessun server, nessuna rete.

## Dati

- Schede: un file JSON per scheda in `%LOCALAPPDATA%\SchedeRelaxFitness\dati\schede\`, scritto in modo atomico (file temporaneo + rinomina) a ogni modifica.
- Esercizi aggiunti a mano: `%LOCALAPPDATA%\SchedeRelaxFitness\dati\esercizi-personali.json`.
- I dati non stanno accanto al programma: sostituire l'`.exe` con una versione nuova non li cancella.

## Passaggio dalla versione web (v2)

La versione web teneva i dati nel profilo del browser, che questa app non legge. Per portarli:

1. Nella versione web: **Esporta**. L'archivio `.json` contiene le schede e gli esercizi aggiunti a mano.
2. In questa app: **Importa**, scegliendo quel file.

Compatibilità:

- archivi `.json`: stesso formato nei due sensi (la versione web ignora il campo `esercizi_personali`);
- PDF: quelli creati da una delle due versioni si riaprono nell'altra (dati incorporati in `scheda.json`);
- i PDF ancora più vecchi, senza dati incorporati, non si aprono: vanno ricostruiti con la versione web e poi esportati.

## Sviluppo

Serve Rust (toolchain `stable-x86_64-pc-windows-msvc`) con i Visual Studio Build Tools (strumenti C++).

```
cargo test                               # prove automatiche
cargo clippy --all-targets -- -D warnings
cargo build --release                    # target\release\schede-relax-fitness.exe
```

| File | Contenuto |
|---|---|
| `src/model.rs` | modello dati, limiti, validazione di tutto ciò che arriva da file |
| `src/pdf.rs` | creazione del PDF (stessa impaginazione della v2) e lettura dei dati incorporati |
| `src/store.rs` | archivio su disco, import/export |
| `src/catalogo.rs` | catalogo esercizi e suggerimenti |
| `src/editor.rs` | annulla/ripeti e operazioni su righe e allenamenti |
| `src/app.rs` | interfaccia (egui) |
| `src/esercizi.rs` | catalogo generato da `scheda-v2/data/esercizi.js` |
| `src/font_metrics.rs` | codifica WinAnsi e larghezze Helvetica, estratte da pdf-lib |
| `tests/fixtures/` | PDF e archivio creati dalla versione web, per le prove di compatibilità |

Le dipendenze sono fissate a versioni esatte in `Cargo.toml`.

L'eseguibile non richiede installazioni sul PC dell'utente:

- il runtime C è incluso nell'eseguibile (`+crt-static` in `.cargo/config.toml`), quindi non serve il Visual C++ Redistributable;
- l'icona viene inserita da `build.rs` (`embed-resource`, solo in compilazione, usa `rc.exe` dei Build Tools);
- l'icona della finestra è in `assets/icona_64.rgba`: pixel RGBA 64x64 ricavati da `assets/icona.ico`.

I PDF letti sono dati non attendibili, quindi la lettura ha dei limiti:

- dimensione massima di file, allegato e flussi decompressi;
- visita dell'albero dei nomi senza ripassare dagli stessi nodi;
- un errore della libreria non chiude l'app.
