//! Set up whisper (first run downloads it) and transcribe a voice note:
//! `cargo run -p whatsapp --example transcribe -- <nota.ogg>`.
fn main() {
    let t = std::time::Instant::now();
    if let Err(e) = whatsapp::transcribe::ensure() {
        eprintln!("setup: {e}");
        std::process::exit(1);
    }
    println!("listo en {:?} → {}", t.elapsed(), whatsapp::transcribe::tools_dir().display());
    if let Some(f) = std::env::args().nth(1) {
        let t = std::time::Instant::now();
        let work = std::env::temp_dir().join("fragua-whisper-test");
        match whatsapp::transcribe::transcribe(std::path::Path::new(&f), &work) {
            Ok(text) => println!("({:?}) {text}", t.elapsed()),
            Err(e) => eprintln!("transcribe: {e}"),
        }
    }
}
