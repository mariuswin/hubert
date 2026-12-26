//! The Scheme thread and its link to the UI thread.
//!
//! Chez Scheme runs on its own thread. The UI thread sends it events
//! (commands to run, picker results) through a channel; Scheme sends back
//! requests (do something) and queries (tell me something), which the
//! workspace handles in order on the UI thread. The UI thread never waits
//! for Scheme; a Scheme query waits for the UI thread's answer.
//!
//! Scheme sources: the built-in files in `scheme/hubert/` are compiled into
//! the binary (or read from `$HUBERT_SCHEME_DIR` when set, for working on
//! them without rebuilding), then `~/.config/hubert/init.scm` if present.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use hubert_chez::{Runtime, Value, ptr};

use crate::keys::Keymaps;

/// The built-in Scheme files, in load order.
const SOURCES: &[(&str, &str)] = &[
    ("core.scm", include_str!("../../scheme/hubert/core.scm")),
    ("ui.scm", include_str!("../../scheme/hubert/ui.scm")),
    ("markup.scm", include_str!("../../scheme/hubert/markup.scm")),
    ("themes.scm", include_str!("../../scheme/hubert/themes.scm")),
    ("flavours.scm", include_str!("../../scheme/hubert/flavours.scm")),
    ("keys.scm", include_str!("../../scheme/hubert/keys.scm")),
    ("search.scm", include_str!("../../scheme/hubert/search.scm")),
    ("files.scm", include_str!("../../scheme/hubert/files.scm")),
];

/// From Scheme to the UI thread.
pub enum Request {
    /// Something to do, e.g. `(open "/path")`.
    Do(Value),
    /// Something to answer; the reply goes back on the sender.
    Query(Value, mpsc::Sender<Value>),
}

struct Host {
    events: Mutex<mpsc::Receiver<Value>>,
    requests: UnboundedSender<Request>,
    keymaps: Arc<Mutex<Arc<Keymaps>>>,
}

static HOST: OnceLock<Host> = OnceLock::new();

/// The UI thread's end of the link.
pub struct Link {
    events: mpsc::Sender<Value>,
    /// The keymaps Scheme published last.
    pub keymaps: Arc<Mutex<Arc<Keymaps>>>,
}

impl Link {
    /// Sends an event; false if the Scheme thread is gone.
    pub fn send(&self, event: Value) -> bool {
        self.events.send(event).is_ok()
    }

    pub fn keymaps(&self) -> Arc<Keymaps> {
        self.keymaps.lock().unwrap().clone()
    }
}

/// Starts the Scheme thread. Requests arrive on the returned receiver.
pub fn start() -> (Link, UnboundedReceiver<Request>) {
    let (ev_tx, ev_rx) = mpsc::channel();
    let (req_tx, req_rx) = unbounded();
    let keymaps = Arc::new(Mutex::new(Arc::new(Keymaps::default())));
    let host = Host { events: Mutex::new(ev_rx), requests: req_tx, keymaps: keymaps.clone() };
    if HOST.set(host).is_err() {
        panic!("the Scheme thread was started twice");
    }
    std::thread::Builder::new().name("scheme".into()).spawn(run).expect("cannot start the Scheme thread");
    (Link { events: ev_tx, keymaps }, req_rx)
}

fn host() -> &'static Host {
    HOST.get().expect("Scheme host not set up")
}

fn message(text: String) {
    eprintln!("hubert: {text}");
    let _ = host().requests.unbounded_send(Request::Do(Value::List(vec![Value::sym("message"), Value::Str(text)])));
}

fn run() {
    let t = Instant::now();
    let rt = Runtime::init();
    rt.register("hubert_next_event", next_event as *const c_void);
    rt.register("hubert_request", request as *const c_void);
    rt.register("hubert_query", query as *const c_void);
    rt.register("hubert_set_keymaps", set_keymaps as *const c_void);
    rt.register("hubert_log", log as *const c_void);
    let boot = t.elapsed();

    let dir = std::env::var_os("HUBERT_SCHEME_DIR").map(PathBuf::from);
    for (name, builtin) in SOURCES {
        let src = match &dir {
            Some(d) => match std::fs::read_to_string(d.join(name)) {
                Ok(s) => s,
                Err(e) => {
                    message(format!("Cannot read {}: {e}; using the built-in copy", d.join(name).display()));
                    builtin.to_string()
                }
            },
            None => builtin.to_string(),
        };
        if let Err(e) = rt.eval(&src) {
            message(format!("Error in {name}: {e}"));
        }
    }
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|c| c.join("hubert/init.scm"));
    if let Some(init) = config.filter(|p| p.exists()) {
        match std::fs::read_to_string(&init) {
            Ok(src) => {
                if let Err(e) = rt.eval(&src) {
                    message(format!("Error in {}: {e}", init.display()));
                }
            }
            Err(e) => message(format!("Cannot read {}: {e}", init.display())),
        }
    }
    if crate::debug() {
        eprintln!(
            "hubert: Scheme booted in {:.1} ms, loaded in {:.1} ms",
            boot.as_secs_f64() * 1e3,
            (t.elapsed() - boot).as_secs_f64() * 1e3
        );
    }
    if let Err(e) = rt.eval("(hubert-main-loop)") {
        message(format!("The Scheme event loop stopped: {e}"));
    }
}

/// Runs `f`, turning a panic into `fallback` (a panic must not unwind into
/// Chez's C frames).
fn guard<T>(fallback: impl FnOnce() -> T, f: impl FnOnce() -> T) -> T {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(v) => v,
        Err(_) => fallback(),
    }
}

/// `(%next-event)`: blocks until the UI thread sends an event. `(quit)`
/// when it is gone.
extern "C" fn next_event() -> ptr {
    guard(
        || Value::List(vec![Value::sym("quit")]).to_scheme(),
        || {
            let ev = host().events.lock().unwrap().recv().unwrap_or(Value::List(vec![Value::sym("quit")]));
            ev.to_scheme()
        },
    )
}

/// `(%request data)`.
extern "C" fn request(x: ptr) {
    guard(
        || (),
        || {
            let _ = host().requests.unbounded_send(Request::Do(unsafe { Value::from_scheme(x) }));
        },
    )
}

/// `(%query data)`: waits for the UI thread's answer; #f if there is none.
extern "C" fn query(x: ptr) -> ptr {
    guard(
        || Value::Bool(false).to_scheme(),
        || {
            let (tx, rx) = mpsc::channel();
            if host().requests.unbounded_send(Request::Query(unsafe { Value::from_scheme(x) }, tx)).is_err() {
                return Value::Bool(false).to_scheme();
            }
            rx.recv().unwrap_or(Value::Bool(false)).to_scheme()
        },
    )
}

/// `(%set-keymaps data)`.
extern "C" fn set_keymaps(x: ptr) {
    guard(
        || (),
        || {
            let (km, bad) = Keymaps::from_value(&unsafe { Value::from_scheme(x) });
            *host().keymaps.lock().unwrap() = Arc::new(km);
            if !bad.is_empty() {
                message(format!("Bad key names: {}", bad.join(", ")));
            }
        },
    )
}

/// `(%log string)`.
extern "C" fn log(x: ptr) {
    guard(
        || (),
        || {
            if let Some(s) = unsafe { Value::from_scheme(x) }.as_str() {
                eprintln!("hubert: {s}");
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{Focus, Lookup, parse_sequence};
    use futures::StreamExt;

    fn head(v: &Value) -> &str {
        v.items().first().and_then(Value::as_str).unwrap_or("")
    }

    /// The test plays the UI thread: it answers queries and checks requests.
    #[test]
    fn scheme_runs_commands_and_waits_for_pickers() {
        let config = std::env::temp_dir().join(format!("hubert-test-config-{}", std::process::id()));
        // SAFETY: the only test in this binary that reads the environment.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &config) };
        let (link, mut rx) = start();
        fn next_from(rx: &mut UnboundedReceiver<Request>, answer: &dyn Fn(&Value) -> Value) -> Value {
            loop {
                match futures::executor::block_on(rx.next()).expect("Scheme thread gone") {
                    Request::Query(q, reply) => reply.send(answer(&q)).unwrap(),
                    Request::Do(v) if head(&v) == "status-line" => {}
                    Request::Do(v) if head(&v) == "markup-rules" => {
                        // The built-in rules must all compile.
                        let (rules, bad) = crate::workspace::parse_rules(v.items().get(2));
                        assert!(bad.is_empty(), "{bad:?}");
                        assert!(rules.rules.len() > 10);
                    }
                    Request::Do(v) => return v,
                }
            }
        }
        let mut next = |answer: &dyn Fn(&Value) -> Value| next_from(&mut rx, answer);
        let answer = |q: &Value| match head(q) {
            "current-directory" => Value::str("/tmp/proj"),
            "home" => Value::str("/home/u"),
            _ => Value::Bool(false),
        };

        // Loading shows the default theme, publishes the keymaps, then says
        // it is ready.
        let v = next(&answer);
        assert_eq!(head(&v), "theme", "{v:?}");
        let v = next(&answer);
        assert_eq!(head(&v), "ready", "loading failed: {v:?}");
        let km = link.keymaps();
        let seq = |s: &str| parse_sequence(s).unwrap();
        assert!(
            matches!(km.lookup(Focus::Text, &seq("Ctrl+KeyS")), Lookup::Bound(b) if b.builtin && b.command == "save")
        );
        assert!(matches!(km.lookup(Focus::Text, &seq("Ctrl+KeyP")), Lookup::Bound(b) if !b.builtin));
        assert!(
            matches!(km.lookup(Focus::Picker, &seq("Ctrl+KeyP")), Lookup::Bound(b) if b.command == "picker-previous")
        );
        assert!(matches!(km.lookup(Focus::Dired, &seq("Ctrl+KeyC")), Lookup::Bound(b) if b.command == "dired-copy"));
        assert!(matches!(km.lookup(Focus::Dired, &seq("(")), Lookup::Bound(b) if b.command == "dired-toggle-details"));
        assert!(matches!(km.lookup(Focus::Text, &seq("Alt+KeyO")), Lookup::Prefix));

        // A command that opens a picker suspends: the loop says done while
        // the picker is open...
        assert!(link.send(Value::List(vec![Value::sym("command"), Value::sym("find-file")])));
        let v = next(&answer);
        assert_eq!(head(&v), "picker", "{v:?}");
        let id = v.items()[1].clone();
        let spec = &v.items()[2];
        assert_eq!(spec.get_str("prompt").as_deref(), Some("File in /tmp/proj"));
        assert_eq!(spec.get_list("sources").unwrap()[0].items()[0], Value::sym("walk"));
        assert_eq!(head(&next(&answer)), "done");

        // ...and the choice resumes it.
        let choice = Value::List(vec![Value::sym("file"), Value::str("/tmp/proj/a.txt")]);
        assert!(link.send(Value::List(vec![Value::sym("resume"), id, choice])));
        let v = next(&answer);
        assert_eq!(v, Value::List(vec![Value::sym("open"), Value::str("/tmp/proj/a.txt")]));
        assert_eq!(head(&next(&answer)), "done");

        // Errors are reported, and the loop goes on.
        assert!(link.send(Value::List(vec![Value::sym("eval"), Value::str("(car '())")])));
        let v = next(&answer);
        assert_eq!(head(&v), "message");
        assert!(v.items()[1].as_str().unwrap().contains("car"), "{v:?}");
        assert_eq!(head(&next(&answer)), "done");

        // The file browser's trash: state query, a dialog, a background
        // job, then the report and a reload.
        let dired = |q: &Value| match head(q) {
            "dired-state" => Value::List(vec![
                Value::List(vec![Value::sym("dir"), Value::str("/d")]),
                Value::List(vec![Value::sym("current"), Value::str("/d/a.txt")]),
                Value::List(vec![Value::sym("marked"), Value::List(vec![])]),
            ]),
            "home" => Value::str("/home/u"),
            _ => Value::Bool(false),
        };
        assert!(link.send(Value::List(vec![Value::sym("command"), Value::sym("dired-trash")])));
        let v = next(&dired);
        assert_eq!(head(&v), "confirm", "{v:?}");
        assert_eq!(v.items()[2], Value::str("Move a.txt to the trash?"));
        let id = v.items()[1].clone();
        assert_eq!(head(&next(&dired)), "done");
        assert!(link.send(Value::List(vec![Value::sym("resume"), id, Value::Int(0)])));
        let v = next(&dired);
        assert_eq!(head(&v), "fs-job", "{v:?}");
        assert_eq!(v.items()[2], Value::sym("trash"));
        assert_eq!(v.items()[3], Value::List(vec![Value::str("/d/a.txt")]));
        let id = v.items()[1].clone();
        assert_eq!(head(&next(&dired)), "done");
        let result = Value::List(vec![
            Value::List(vec![Value::sym("done"), Value::Int(1)]),
            Value::List(vec![Value::sym("errors"), Value::List(vec![])]),
            Value::List(vec![Value::sym("paths"), Value::List(vec![Value::str("/t/a.txt")])]),
        ]);
        assert!(link.send(Value::List(vec![Value::sym("resume"), id, result])));
        assert_eq!(next(&dired), Value::List(vec![Value::sym("message"), Value::str("Trashed 1 item(s)")]));
        assert_eq!(next(&dired), Value::List(vec![Value::sym("dired"), Value::sym("reload")]));
        assert_eq!(head(&next(&dired)), "done");

        // History comes from the dired-visit hook, which is not waited for.
        for d in ["/a", "/a/b"] {
            assert!(link.send(Value::List(vec![Value::sym("hook"), Value::sym("dired-visit"), Value::str(d)])));
            assert_eq!(next(&dired), Value::List(vec![Value::sym("zoxide-add"), Value::str(d)]));
        }
        let state_b = |q: &Value| match head(q) {
            "dired-state" => Value::List(vec![Value::List(vec![Value::sym("dir"), Value::str("/a/b")])]),
            _ => Value::Bool(false),
        };
        assert!(link.send(Value::List(vec![Value::sym("command"), Value::sym("dired-history-back")])));
        assert_eq!(next(&state_b), Value::List(vec![Value::sym("open-dir"), Value::str("/a"), Value::str("/a/b")]));
        assert_eq!(head(&next(&state_b)), "done");

        // Options reach the picker spec.
        assert!(link.send(Value::List(vec![
            Value::sym("eval"),
            Value::str(
                "(begin (set-option! 'picker-layout 'floating) (set-option! 'picker-preview 'window) (search-lines))"
            ),
        ])));
        let v = next(&answer);
        assert_eq!(head(&v), "picker", "{v:?}");
        let spec = &v.items()[2];
        assert_eq!(spec.get_str("layout").as_deref(), Some("floating"));
        assert_eq!(spec.get_str("preview-style").as_deref(), Some("window"));
        assert!(spec.get("live").is_none(), "the pane replaces the live editor preview");
        let id = v.items()[1].clone();
        assert_eq!(head(&next(&answer)), "done");
        assert!(link.send(Value::List(vec![Value::sym("resume"), id, Value::Bool(false)])));
        assert_eq!(head(&next(&answer)), "done");

        // Picking a Scheme item returns its value: the palette runs it.
        assert!(link.send(Value::List(vec![Value::sym("command"), Value::sym("command-palette")])));
        let v = next(&answer);
        assert_eq!(head(&v), "picker", "{v:?}");
        let id = v.items()[1].clone();
        let items = v.items()[2].get_list("items").unwrap();
        let i = items.iter().position(|it| it.items()[0] == Value::str("picker-toggle-layout")).unwrap();
        assert_eq!(head(&next(&answer)), "done");
        let pick = Value::List(vec![Value::sym("item"), Value::Int(i as i64)]);
        assert!(link.send(Value::List(vec![Value::sym("resume"), id, pick])));
        assert_eq!(next(&answer), Value::List(vec![Value::sym("message"), Value::str("Pickers: bottom")]));
        assert_eq!(head(&next(&answer)), "done");

        // Themes: loading one sends its colours and faces.
        assert!(link.send(Value::List(vec![Value::sym("eval"), Value::str("(set-option! 'theme 'nord)")])));
        let v = next(&answer);
        assert_eq!(head(&v), "theme", "{v:?}");
        assert_eq!(v.items()[1], Value::str("nord"));
        let colors = v.items()[2].items();
        assert!(colors.contains(&Value::List(vec![Value::sym("background"), Value::str("#2e3440")])));
        assert_eq!(head(&next(&answer)), "done");
        assert!(link.send(Value::List(vec![
            Value::sym("eval"),
            Value::str(
                "(begin (define-theme red-nord \"Nord, red comments.\" 'dark 'inherit 'nord                  'faces '((comment \"#ff0000\" italic))) (apply-theme 'red-nord))"
            ),
        ])));
        let v = next(&answer);
        assert_eq!(v.items()[1], Value::str("red-nord"), "{v:?}");
        let faces = v.items()[3].items();
        let last_comment = faces.iter().rev().find(|f| f.items().first() == Some(&Value::sym("comment"))).unwrap();
        assert_eq!(last_comment.items()[1], Value::str("#ff0000"), "the child's face comes last and wins");
        assert!(v.items()[2].items().contains(&Value::List(vec![Value::sym("background"), Value::str("#2e3440")])));
        assert_eq!(head(&next(&answer)), "done");
        assert!(link.send(Value::List(vec![Value::sym("command"), Value::sym("toggle-dark-mode")])));
        let v = next(&answer);
        assert_eq!(v.items()[1], Value::str("light"), "{v:?}");
        assert_eq!(head(&next(&answer)), "message");
        assert_eq!(head(&next(&answer)), "done");

        // The paper flavour: fonts, theme, a measure and a running head.
        assert!(link.send(Value::List(vec![Value::sym("eval"), Value::str("(set-option! 'flavour 'paper)")])));
        let v = next(&answer);
        assert_eq!(head(&v), "fonts", "{v:?}");
        assert_eq!(v.items()[1].items()[0], Value::str("NewComputerModern"));
        assert_eq!(v.items()[4], Value::Int(19));
        let v = next(&answer);
        assert_eq!((head(&v), &v.items()[1]), ("theme", &Value::str("paper-light")));
        assert_eq!(next(&answer), Value::List(vec![Value::sym("measure"), Value::Int(80)]));
        assert_eq!(next(&answer), Value::List(vec![Value::sym("auto-fill"), Value::Int(80), Value::Nil]));
        let prose = Value::List(["md", "markdown", "org", "txt"].into_iter().map(Value::str).collect());
        assert_eq!(next(&answer), Value::List(vec![Value::sym("auto-fill"), Value::Int(80), prose]));
        let v = next(&answer);
        assert_eq!(head(&v), "render-markup", "{v:?}");
        assert_eq!(next(&answer), Value::List(vec![Value::sym("status-style"), Value::sym("running-head")]));
        assert_eq!(head(&next(&answer)), "done");

        // Scheme status segments are sent when their text changes.
        assert!(
            link.send(Value::List(vec![Value::sym("eval"), Value::str("(define-status-segment (hello) \"hi\")"),]))
        );
        let v = next(&answer);
        assert_eq!(head(&v), "status-segments", "{v:?}");
        assert_eq!(v.items()[1], Value::List(vec![Value::List(vec![Value::sym("hello"), Value::str("hi")])]));
        assert_eq!(head(&next(&answer)), "done");

        // Every declared built-in exists in Rust.
        assert!(link.send(Value::List(vec![
            Value::sym("eval"),
            Value::str(
                "(for-each (lambda (c) (when (and (eq? (command-kind c) 'builtin) \
                 (not (memq (command-name c) (%query '(builtins))))) \
                 (message \"unknown builtin ~a\" (command-name c)))) (all-commands))"
            ),
        ])));
        let names = Value::List(crate::builtins::NAMES.iter().map(|n| Value::sym(*n)).collect());
        let v = next(&|q: &Value| if head(q) == "builtins" { names.clone() } else { Value::Bool(false) });
        assert_eq!(head(&v), "done", "{v:?}");
    }
}
