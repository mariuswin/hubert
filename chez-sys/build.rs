//! Links Chez Scheme's static kernel and compiles the C shim over the
//! macros in `scheme.h`. `CHEZ_DIR` (set by the dev shell) is the
//! machine-type directory holding libkernel.a, scheme.h and the boot files.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=CHEZ_DIR");
    println!("cargo:rerun-if-changed=csrc/shim.c");
    let dir = PathBuf::from(std::env::var("CHEZ_DIR").expect("CHEZ_DIR is not set; run inside `nix develop`"));
    for f in ["libkernel.a", "scheme.h", "petite.boot", "scheme.boot"] {
        assert!(dir.join(f).exists(), "{} missing in CHEZ_DIR", f);
    }
    cc::Build::new().file("csrc/shim.c").include(&dir).warnings(true).compile("hubert_chez_shim");
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=static=kernel");
    for lib in ["z", "lz4", "ncursesw", "m", "dl", "pthread"] {
        println!("cargo:rustc-link-lib={lib}");
    }
    // Boot files are embedded into the binary (see lib.rs).
    println!("cargo:rustc-env=HUBERT_CHEZ_DIR={}", dir.display());
}
