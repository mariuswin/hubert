//! Links libguile-3.0 and libgc (found with pkg-config; the dev shell
//! provides them) and compiles the C shim over the macros in `libguile.h`.

fn main() {
    println!("cargo:rerun-if-changed=csrc/shim.c");
    let guile = pkg_config::Config::new()
        .atleast_version("3.0")
        .probe("guile-3.0")
        .expect("guile-3.0 not found by pkg-config; run inside `nix develop`");
    // The shim calls libgc directly (which roots the collector scans).
    let gc = pkg_config::Config::new().probe("bdw-gc").expect("bdw-gc not found by pkg-config");
    let mut build = cc::Build::new();
    build.file("csrc/shim.c").warnings(true).opt_level(2);
    for dir in guile.include_paths.iter().chain(&gc.include_paths) {
        build.include(dir);
    }
    build.compile("hubert_guile_shim");
}
