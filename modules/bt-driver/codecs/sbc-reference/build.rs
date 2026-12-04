//! Builds the reference libsbc (BlueZ, LGPL-2.1-or-later) with GCC/Clang.
//! Only on non-MSVC hosts: on Windows the tests that need it are skipped.

use std::env;

fn main() {
    println!("cargo:rerun-if-changed=vendor/libsbc");
    println!("cargo::rustc-check-cfg=cfg(has_libsbc)");
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" || env::var("HOST").ok() != env::var("TARGET").ok() {
        return;
    }
    let mut build = cc::Build::new();
    for entry in std::fs::read_dir("vendor/libsbc").unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "c") {
            build.file(path);
        }
    }
    build.include("vendor/libsbc").warnings(false).compile("sbcref");
    println!("cargo:rustc-cfg=has_libsbc");
}
