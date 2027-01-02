//! The Scheme thread and its link to the UI thread.
//!
//! Guile runs on its own thread. The UI thread sends it events
//! (commands to run, picker results) through a channel; Scheme sends back
//! requests (do something) and queries (tell me something), which the
//! workspace handles in order on the UI thread. The UI thread never waits
//! for Scheme; a Scheme query waits for the UI thread's answer.
//!
//! One Scheme thread serves every window. Each event carries the number of
//! the window it came from, and the requests Scheme makes while it handles
//! that event go back to that window.
//!
//! Scheme sources: the built-in files in `scheme/hubert/`, compiled at build
//! time and embedded in the binary (or loaded from `$HUBERT_SCHEME_DIR` when
//! set, for working on them without rebuilding), then
//! `~/.config/hubert/init.scm` if present (see [`Config`]).

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use hubert_guile::{Runtime, Value, ptr, unspecified};

use crate::keys::Keymaps;

// SOURCES (the built-in file names) and COMPILED (their compiled code).
include!(concat!(env!("OUT_DIR"), "/scheme.rs"));

/// The text of the built-in Scheme file compiled from PATH, unless the
/// files are loaded from a folder, which then has the text.
pub fn builtin_source(path: &str) -> Option<&'static str> {
    if std::env::var_os("HUBERT_SCHEME_DIR").is_some() {
        return None;
    }
    let is = |name: &str| Path::new(path).ends_with(Path::new("scheme/hubert").join(name));
    TEXTS.iter().find(|(name, _)| is(name)).map(|(_, text)| *text)
}

/// A window's number, for routing.
pub type WindowId = u64;

/// From Scheme to the UI thread, for the window whose event Scheme was
/// handling.
pub enum Request {
    /// Something to do, e.g. `(open "/path")`.
    Do(WindowId, Value),
    /// Something to answer; the reply goes back on the sender.
    Query(WindowId, Value, mpsc::Sender<Value>),
}

/// The window of the event Scheme handles now (0 before the first).
static CURRENT: AtomicU64 = AtomicU64::new(0);

fn current() -> WindowId {
    CURRENT.load(Ordering::Relaxed)
}

struct Host {
    events: Mutex<mpsc::Receiver<(WindowId, Value)>>,
    requests: UnboundedSender<Request>,
    keymaps: Arc<Mutex<Arc<Keymaps>>>,
}

static HOST: OnceLock<Host> = OnceLock::new();

/// One window's end of the link.
#[derive(Clone)]
pub struct Link {
    id: WindowId,
    events: mpsc::Sender<(WindowId, Value)>,
    /// The keymaps Scheme published last.
    pub keymaps: Arc<Mutex<Arc<Keymaps>>>,
}

/// Sends events for one window from other threads (child process output).
#[derive(Clone)]
pub struct EventSender {
    id: WindowId,
    events: mpsc::Sender<(WindowId, Value)>,
}

impl EventSender {
    /// False if the Scheme thread is gone.
    pub fn send(&self, event: Value) -> bool {
        self.events.send((self.id, event)).is_ok()
    }
}

impl Link {
    #[cfg(test)]
    pub fn disconnected() -> Self {
        Self { id: 0, events: mpsc::channel().0, keymaps: Default::default() }
    }

    /// This window's number.
    pub fn id(&self) -> WindowId {
        self.id
    }

    /// The same link for another window.
    pub fn for_window(&self, id: WindowId) -> Link {
        Link { id, ..self.clone() }
    }

    /// Sends an event; false if the Scheme thread is gone.
    pub fn send(&self, event: Value) -> bool {
        self.events.send((self.id, event)).is_ok()
    }

    /// A sender for events from other threads (child process output).
    pub fn sender(&self) -> EventSender {
        EventSender { id: self.id, events: self.events.clone() }
    }

    pub fn keymaps(&self) -> Arc<Keymaps> {
        self.keymaps.lock().unwrap().clone()
    }
}

/// Which file of yours is loaded after the built-in ones.
pub enum Config {
    /// `~/.config/hubert/init.scm`, if it exists.
    Init,
    /// None: a start that a mistake in `init.scm`, or in what it loads,
    /// cannot spoil.
    Safe,
    /// This one (`--check-config`).
    File(PathBuf),
}

/// `$XDG_CONFIG_HOME/hubert/init.scm`, whether it exists or not.
pub fn init_file() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|c| c.join("hubert/init.scm"))
}

/// Set when something in the Scheme files was wrong while they loaded.
static FAILED: AtomicBool = AtomicBool::new(false);

/// Loads the built-in files and `file` without a window, and says on stderr
/// what is wrong. True if nothing is. Questions about the editor get #f, as
/// if nothing were open, and what the file asks the editor to do (start a
/// program, change the theme) is not done. The caller ends the process
/// afterwards: a file that never ends is still running.
pub fn check(file: &Path, limit: Duration) -> bool {
    let (_link, mut requests) = start(Config::File(file.to_path_buf()));
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        while let Some(r) = futures::executor::block_on(futures::StreamExt::next(&mut requests)) {
            match r {
                Request::Query(_, q, reply) => {
                    let _ = reply.send(answer_without_window(&q));
                }
                // The event loop's first word: everything is loaded.
                Request::Do(_, v) if v.items().first().and_then(Value::as_str) == Some("ready") => {
                    let _ = tx.send(());
                }
                Request::Do(..) => {}
            }
        }
    });
    if rx.recv_timeout(limit).is_err() {
        eprintln!("hubert: {} did not finish loading within {} seconds", file.display(), limit.as_secs());
        return false;
    }
    !FAILED.load(Ordering::Relaxed)
}

fn answer_without_window(q: &Value) -> Value {
    let path = |p: &Path| Value::Str(p.display().to_string());
    let items = q.items();
    match items.first().and_then(Value::as_str) {
        Some("home") => path(&crate::search::sources::home()),
        Some("current-directory") => std::env::current_dir().map_or(Value::Bool(false), |d| path(&d)),
        Some("project-root") => items
            .get(1)
            .and_then(Value::as_str)
            .map_or(Value::Bool(false), |d| path(&crate::search::sources::project_root(Path::new(d)))),
        Some("builtins") => Value::List(crate::builtins::NAMES.iter().map(|n| Value::sym(*n)).collect()),
        Some("buffers" | "font-families" | "dired-entries") => Value::List(vec![]),
        _ => Value::Bool(false),
    }
}

/// Starts the Scheme thread, with a link for window 1. Requests arrive on
/// the returned receiver.
pub fn start(config: Config) -> (Link, UnboundedReceiver<Request>) {
    let (ev_tx, ev_rx) = mpsc::channel();
    let (req_tx, req_rx) = unbounded();
    let keymaps = Arc::new(Mutex::new(Arc::new(Keymaps::default())));
    let host = Host { events: Mutex::new(ev_rx), requests: req_tx, keymaps: keymaps.clone() };
    if HOST.set(host).is_err() {
        panic!("the Scheme thread was started twice");
    }
    std::thread::Builder::new()
        .name("scheme".into())
        .spawn(move || run(config))
        .expect("cannot start the Scheme thread");
    (Link { id: 1, events: ev_tx, keymaps }, req_rx)
}

fn host() -> &'static Host {
    HOST.get().expect("Scheme host not set up")
}

fn message(text: String) {
    eprintln!("hubert: {text}");
    let _ = host()
        .requests
        .unbounded_send(Request::Do(current(), Value::List(vec![Value::sym("message"), Value::Str(text)])));
}

/// Something in the Scheme files is wrong.
fn problem(text: String) {
    FAILED.store(true, Ordering::Relaxed);
    message(text);
}

fn run(config: Config) {
    let t = Instant::now();
    let rt = Runtime::init();
    // SAFETY: each function matches its argument count and catches panics.
    unsafe {
        rt.register("%next-event", 0, next_event as *const c_void);
        rt.register("%request", 1, request as *const c_void);
        rt.register("%query", 1, query as *const c_void);
        rt.register("%set-keymaps", 1, set_keymaps as *const c_void);
        rt.register("%log", 1, log as *const c_void);
    }
    let boot = t.elapsed();

    let load = |path: &Path| {
        if let Err(e) = rt.load(&path.to_string_lossy()) {
            problem(format!("Error in {}: {e}", path.display()));
        }
    };
    match std::env::var_os("HUBERT_SCHEME_DIR").map(PathBuf::from) {
        Some(dir) => SOURCES.iter().for_each(|name| load(&dir.join(name))),
        None => {
            if let Err(e) = rt.load_compiled(COMPILED) {
                problem(format!("Error in the built-in Scheme: {e}"));
            }
        }
    }
    match config {
        Config::Init => {
            if let Some(init) = init_file().filter(|p| p.exists()) {
                load(&init);
            }
        }
        Config::Safe => message("Safe start: your init.scm is not loaded".into()),
        Config::File(file) => load(&file),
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
/// Guile's frames).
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
            let Ok((id, ev)) = host().events.lock().unwrap().recv() else {
                return Value::List(vec![Value::sym("quit")]).to_scheme();
            };
            CURRENT.store(id, Ordering::Relaxed);
            ev.to_scheme()
        },
    )
}

/// `(%request data)`.
extern "C" fn request(x: ptr) -> ptr {
    guard(unspecified, || {
        let _ = host().requests.unbounded_send(Request::Do(current(), unsafe { Value::from_scheme(x) }));
        unspecified()
    })
}

/// `(%query data)`: waits for the UI thread's answer; #f if there is none.
extern "C" fn query(x: ptr) -> ptr {
    guard(
        || Value::Bool(false).to_scheme(),
        || {
            let (tx, rx) = mpsc::channel();
            if host().requests.unbounded_send(Request::Query(current(), unsafe { Value::from_scheme(x) }, tx)).is_err()
            {
                return Value::Bool(false).to_scheme();
            }
            rx.recv().unwrap_or(Value::Bool(false)).to_scheme()
        },
    )
}

/// `(%set-keymaps data)`.
extern "C" fn set_keymaps(x: ptr) -> ptr {
    guard(unspecified, || {
        let (km, bad) = Keymaps::from_value(&unsafe { Value::from_scheme(x) });
        *host().keymaps.lock().unwrap() = Arc::new(km);
        if !bad.is_empty() {
            problem(format!("Bad key names: {}", bad.join(", ")));
        }
        unspecified()
    })
}

/// `(%log string)`.
extern "C" fn log(x: ptr) -> ptr {
    guard(unspecified, || {
        if let Some(s) = unsafe { Value::from_scheme(x) }.as_str() {
            eprintln!("hubert: {s}");
        }
        unspecified()
    })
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
        let (link, mut rx) = start(Config::Init);
        // Status segments (the built-in ones change as files open) are
        // skipped unless `segments`.
        fn next_from(rx: &mut UnboundedReceiver<Request>, answer: &dyn Fn(&Value) -> Value, segments: bool) -> Value {
            loop {
                match futures::executor::block_on(rx.next()).expect("Scheme thread gone") {
                    Request::Query(_, q, reply) => reply.send(answer(&q)).unwrap(),
                    Request::Do(_, v) if head(&v) == "status-line" => {}
                    Request::Do(_, v) if head(&v) == "status-segments" && !segments => {}
                    Request::Do(_, v) if head(&v) == "markup-rules" => {
                        // The built-in rules must all compile.
                        let (rules, bad) = crate::workspace::parse_rules(v.items().get(2));
                        assert!(bad.is_empty(), "{bad:?}");
                        assert!(rules.rules.len() > 10);
                    }
                    Request::Do(_, v) => return v,
                }
            }
        }
        let segments = std::cell::Cell::new(false);
        let mut next = |answer: &dyn Fn(&Value) -> Value| next_from(&mut rx, answer, segments.get());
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
            matches!(km.lookup(Focus::Text, None, &seq("Ctrl+KeyS")), Lookup::Bound(b) if b.builtin && b.command == "save")
        );
        assert!(matches!(km.lookup(Focus::Text, None, &seq("Ctrl+KeyP")), Lookup::Bound(b) if !b.builtin));
        assert!(
            matches!(km.lookup(Focus::Picker, None, &seq("ArrowUp")), Lookup::Bound(b) if b.command == "picker-previous")
        );
        assert!(
            matches!(km.lookup(Focus::Dired, None, &seq("Ctrl+KeyC")), Lookup::Bound(b) if b.command == "dired-copy")
        );
        assert!(
            matches!(km.lookup(Focus::Dired, None, &seq("(")), Lookup::Bound(b) if b.command == "dired-toggle-details")
        );
        // No key starts a sequence: every command is one chord.
        assert!(matches!(km.lookup(Focus::Text, None, &seq("Alt+KeyG")), Lookup::Bound(b) if b.command == "vc"));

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

        // Escape's signal stops an event that runs on and on; the loop goes on.
        assert!(link.send(Value::List(vec![Value::sym("eval"), Value::str("(let loop () (loop))")])));
        std::thread::sleep(std::time::Duration::from_millis(200));
        unsafe { libc::kill(libc::getpid(), libc::SIGUSR2) };
        assert_eq!(next(&answer), Value::List(vec![Value::sym("message"), Value::str("Stopped eval")]));
        assert_eq!(head(&next(&answer)), "done");

        // The file browser's trash: state query, a dialog, a background
        // job, then the report and a reload.
        let dired = |q: &Value| match head(q) {
            "dired-state" => Value::List(vec![
                Value::List(vec![Value::sym("dir"), Value::str("/d")]),
                Value::List(vec![Value::sym("current"), Value::str("/d/a.txt")]),
                Value::List(vec![Value::sym("chosen"), Value::List(vec![])]),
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
        // An item reads "name  first docstring line".
        let i = items
            .iter()
            .position(|it| it.items()[0].as_str().is_some_and(|t| t.starts_with("picker-toggle-layout  ")))
            .unwrap();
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
        segments.set(true);
        let v = next(&answer);
        assert_eq!(head(&v), "status-segments", "{v:?}");
        let hello = Value::List(vec![Value::sym("hello"), Value::str("hi")]);
        assert!(v.items()[1].items().contains(&hello), "{v:?}");
        assert_eq!(head(&next(&answer)), "done");
        segments.set(false);

        // A function redefined while Hubert runs reaches the compiled code
        // that calls it (build.rs: not declarative).
        assert!(link.send(Value::List(vec![Value::sym("eval"), Value::str("(define (abbreviate p) \"elsewhere\")")])));
        assert_eq!(head(&next(&answer)), "done");
        assert!(link.send(Value::List(vec![Value::sym("command"), Value::sym("find-file")])));
        let v = next(&answer);
        assert_eq!(v.items()[2].get_str("prompt").as_deref(), Some("File in elsewhere"));
        assert_eq!(head(&next(&answer)), "done");

        // ,source finds the text of a built-in function, a command and a
        // redefined one, though the build folder may be gone.
        let source = |q: &Value| match q.items() {
            [name, Value::Str(path)] if *name == Value::sym("builtin-source") => {
                builtin_source(path).map_or(Value::Bool(false), Value::str)
            }
            _ => Value::Bool(false),
        };
        for (name, file, start) in [
            ("*options*", "", "No source is known"),
            ("repl-prompt!", "repl.scm", "(define (repl-prompt! s)"),
            ("shell-enter", "shell.scm", "(define-command (shell-enter)"),
        ] {
            let form = format!("(message \"~a\" (repl-help \",source {name}\"))");
            assert!(link.send(Value::List(vec![Value::sym("eval"), Value::str(&form)])));
            let v = next(&source);
            let text = v.items()[1].as_str().unwrap_or_default().to_string();
            assert!(text.contains(start) && text.contains(file), "{name}: {text}");
            assert!(text.lines().count() < 40, "only the definition: {text}");
            assert_eq!(head(&next(&source)), "done");
        }

        // The *help* page shows a command's source and a procedure's
        // arguments, compiled as they are here.
        for (name, part) in [("shell-enter", "(define-command (shell-enter)"), ("bind!", "(bind! km keys command)")] {
            let form = format!("(message \"~a\" (help-text '{name}))");
            assert!(link.send(Value::List(vec![Value::sym("eval"), Value::str(&form)])));
            let v = next(&source);
            let text = v.items()[1].as_str().unwrap_or_default().to_string();
            assert!(text.contains(part), "{name}: {text}");
            assert_eq!(head(&next(&source)), "done");
        }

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
