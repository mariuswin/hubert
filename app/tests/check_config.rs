//! `hubert --check-config` loads a config file without a window or display.

use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

/// A folder of its own with `init.scm` in it.
fn config(name: &str, init: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hubert-check-{}-{name}", std::process::id()));
    std::fs::create_dir_all(dir.join("hubert")).unwrap();
    std::fs::write(dir.join("hubert/init.scm"), init).unwrap();
    dir
}

fn check(dir: &PathBuf) -> Output {
    let out = Command::new(env!("CARGO_BIN_EXE_hubert"))
        .arg("--check-config")
        .env("XDG_CONFIG_HOME", dir)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .output()
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    out
}

fn err(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_good_config_passes() {
    let out = check(&config(
        "good",
        r#"(bind! global-map "Ctrl+KeyE" 'find-folder)
           (set-option! 'flavour 'paper)
           (define-command (mine) "Mine." (message "~a" (home-directory)))
           (process-start 77 "sh" "-c" "exit 1")
           (unless (string? (home-directory)) (error "no home"))"#,
    ));
    assert!(out.status.success(), "{}", err(&out));
    assert!(String::from_utf8_lossy(&out.stdout).contains("loads without errors"));
}

#[test]
fn mistakes_are_told() {
    for (name, init, says) in [
        ("unbound", "(no-such-procedure)", "no-such-procedure"),
        ("paren", "(define x (+ 1 2)", "init.scm"),
        ("option", "(set-option! 'picker-layout 'nowhere)", "picker-layout"),
        ("key", "(bind! global-map \"Strg+KeyE\" 'find-folder)", "Strg+KeyE"),
    ] {
        let out = check(&config(name, init));
        assert_eq!(out.status.code(), Some(1), "{name}: {}", err(&out));
        assert!(err(&out).contains(says), "{name}: {}", err(&out));
    }
}

#[test]
fn a_mistake_in_a_file_it_loads_counts() {
    let dir = config("private", r#"(load (string-append (getenv "XDG_CONFIG_HOME") "/hubert/private.scm"))"#);
    std::fs::write(dir.join("hubert/private.scm"), "(car '())").unwrap();
    let out = check(&dir);
    assert_eq!(out.status.code(), Some(1), "{}", err(&out));
}

#[test]
fn one_that_never_ends_is_given_up() {
    let start = Instant::now();
    let out = check(&config("loop", "(let loop () (loop))"));
    assert_eq!(out.status.code(), Some(1), "{}", err(&out));
    assert!(err(&out).contains("did not finish"), "{}", err(&out));
    assert!(start.elapsed() < Duration::from_secs(30));
}
