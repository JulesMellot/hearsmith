//! Embeds the application manifest: Common Controls 6 (task dialogs),
//! per-monitor DPI awareness, UTF-8, and `asInvoker` (no admin rights).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        use embed_manifest::{embed_manifest, new_manifest};
        embed_manifest(new_manifest("Hearsmith.App")).expect("unable to embed manifest");
    }
}
