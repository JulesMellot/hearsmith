//! Regenerates `assets/hearsmith.ico` from the icon drawn in code.
//!
//! `cargo run -p hearsmith --example gen_icons`

#[path = "../src/icon.rs"]
#[allow(dead_code)]
mod icon;

fn main() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("assets");
    let ico = icon::ico_file(&[16, 20, 24, 32, 40, 48, 64, 128, 256], false);
    std::fs::write(root.join("hearsmith.ico"), ico).expect("write ico");
    println!("wrote {}", root.join("hearsmith.ico").display());
}
