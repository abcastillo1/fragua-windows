//! My writing style measured from the WhatsApp cache (only the numbers, no message text):
//! `cargo run -p whatsapp --example style`.
fn main() {
    let path = whatsapp::accounts::dir(&whatsapp::accounts::selected()).join("cache.db");
    let store = whatsapp::store::Store::open_read_only(&path).expect("cache.db");
    let texts: Vec<String> = store.my_texts(None, None, 400, 25).into_iter().map(|(_, t)| t).collect();
    match whatsapp::style::measure(&texts) {
        Some(st) => print!("{}", st.describe()),
        None => println!("pocos mensajes propios ({})", texts.len()),
    }
}
