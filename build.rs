fn main() {
    // Icona dell'eseguibile in Esplora risorse. Senza, l'app funziona ma ha l'icona generica:
    // meglio fermare la compilazione che distribuirla così senza accorgersene.
    println!("cargo:rerun-if-changed=assets/icona.ico");
    embed_resource::compile("assets/icona.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("icona dell'eseguibile non compilata (serve rc.exe dei Visual Studio Build Tools)");
}
