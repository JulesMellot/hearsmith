//! Compiles the vendored libldac (Apache-2.0).
//!
//! When checking the Windows target from another OS (`cargo check --target
//! x86_64-pc-windows-msvc` on Linux) there is no MSVC compiler; the C build
//! is skipped, which is fine because nothing is linked in that case.

use std::env;
use std::path::PathBuf;

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ldac = root.join("vendor/libldac");
    println!("cargo:rerun-if-changed=vendor/libldac");
    println!("cargo:rerun-if-changed=compat");

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let host = env::var("HOST").unwrap_or_default();
    if target_env == "msvc" && !host.contains("windows") {
        println!("cargo:warning=cross-checking for MSVC: libldac not compiled");
        return;
    }

    let mut build = cc::Build::new();
    build
        .file(ldac.join("src/ldaclib.c"))
        .file(ldac.join("src/ldacBT.c"))
        .include(ldac.join("inc"))
        .include(ldac.join("src"))
        .warnings(false);
    if target_env == "msvc" {
        // libldac is written for GCC/Clang: provide <unistd.h> and drop
        // __attribute__ without touching the vendored sources.
        build
            .include(root.join("compat/msvc"))
            .flag(format!("/FI{}", root.join("compat/msvc/ldac_msvc.h").display()))
            .define("_USE_MATH_DEFINES", None)
            .define("_CRT_SECURE_NO_WARNINGS", None);
    }
    build.compile("ldacBT");
}
