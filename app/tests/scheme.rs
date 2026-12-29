//! Runs the Scheme tests (scheme/tests/run.scm) with Guile: kinds and q,
//! and what the agent may do. They need no editor.

use std::process::Command;

#[test]
fn scheme_tests_pass() {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../scheme/tests/run.scm");
    let out = Command::new("guile")
        .args(["--no-auto-compile", "-s", script])
        .env("GUILE_AUTO_COMPILE", "0")
        // SRFI-64 writes its log into the working folder.
        .current_dir(std::env::temp_dir())
        .output()
        .expect("cannot run guile (part of the dev shell)");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "Scheme tests failed:\n{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
}
