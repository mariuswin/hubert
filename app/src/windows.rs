//! Every window of the one Hubert process, and the socket other `hubert`
//! commands hand their file to.
//!
//! All windows share the Scheme thread. Requests Scheme makes while it
//! handles an event go back to the window the event came from; those that
//! set something for every window (theme, fonts, status line, markup rules)
//! go to all of them, and a new window copies the settings of one already
//! open.
//!
//! The first `hubert` listens on a Unix socket (one per display). A later
//! `hubert FILE` on the same display sends FILE there, and the running
//! process opens it in a new window, without a second process (as
//! `emacsclient -c` does). With `--wait` the command returns only when that
//! window closes, so Hubert can be `EDITOR` for git. `--standalone` starts a
//! process of its own.
//!
//! `hubert --repl` uses the same socket: its lines reach Scheme as the hook
//! `repl-input`, and `(repl-send ID TEXT)` answers (`repl.scm`).

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Entity, Global, SharedString, TitlebarOptions, WeakEntity, WindowBounds,
    WindowOptions, px, size,
};
use hubert_guile::Value;
use hubert_render::editor::{Editor, EditorStyle};
use hubert_render::theme::Theme;

use crate::script::{Link, Request, WindowId};
use crate::workspace::{Workspace, is_global};

/// Scheme's tick hook runs this often; the status segments are refreshed
/// after it.
const TICK: Duration = Duration::from_secs(10);

/// What a window starts with before Scheme's settings reach it.
#[derive(Clone)]
pub struct Defaults {
    pub theme: Arc<Theme>,
    pub style: EditorStyle,
    pub wrap: bool,
    pub ui_font: SharedString,
    pub size: (f32, f32),
}

/// How one window opens.
#[derive(Default)]
pub struct Open {
    /// Source window and its live background editor, not a path to reload.
    pub proposal: Option<(WindowId, Entity<Editor>)>,
    pub shell: Option<PathBuf>,
    pub file: Option<PathBuf>,
    pub fullscreen: bool,
    /// The scroll benchmark: frame pacing off, and a hook once the file is
    /// loaded.
    pub bench: Option<crate::bench::ScrollBench>,
    /// A `hubert --wait` waiting on the socket: told `done` when the window
    /// closes.
    pub waiter: Option<UnixStream>,
    /// `hubert --run COMMAND`: the window runs COMMAND at once and closes
    /// when it is done.
    pub run: Option<String>,
}

struct Entry {
    handle: AnyWindowHandle,
    ws: WeakEntity<Workspace>,
    waiter: Option<UnixStream>,
}

pub struct Windows {
    link: Link,
    defaults: Defaults,
    next: WindowId,
    open: HashMap<WindowId, Entry>,
    opening: Vec<WindowId>,
    // From the open request until Scheme starts the page (or opening fails).
    starting: HashMap<WindowId, PathBuf>,
}

impl Global for Windows {}

/// Sets up the windows: Scheme's requests are routed from here on.
pub fn init(link: Link, requests: UnboundedReceiver<Request>, defaults: Defaults, cx: &mut App) {
    cx.set_global(Windows {
        link,
        defaults,
        next: 1,
        open: HashMap::new(),
        opening: Vec::new(),
        starting: HashMap::new(),
    });
    route(requests, cx);
    // A closed window leaves the table; a `hubert --wait` on it is let go.
    cx.on_window_closed(|cx, closed| {
        let windows = cx.global_mut::<Windows>();
        let gone: Vec<WindowId> =
            windows.open.iter().filter(|(_, e)| e.handle.window_id() == closed).map(|(id, _)| *id).collect();
        for id in gone {
            crate::recover::forget_window(id);
            windows.starting.remove(&id);
            windows.link.for_window(id).send(Value::List(vec![
                Value::sym("hook"),
                Value::sym("shell-window-closed"),
                Value::Int(id as i64),
            ]));
            if let Some(Entry { waiter: Some(mut w), .. }) = windows.open.remove(&id) {
                let _ = w.write_all(b"done\n");
            }
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(TICK).await;
            cx.update(|cx| {
                if let Some(ws) = current(cx) {
                    ws.read(cx).tick();
                }
            });
        }
    })
    .detach();
}

/// Opens a new window with its own workspace.
pub fn open(how: Open, cx: &mut App) {
    let windows = cx.global_mut::<Windows>();
    let source = how.proposal.as_ref().map(|(id, _)| *id);
    if let Some(id) = source {
        if windows.opening.contains(&id) {
            return;
        }
        windows.opening.push(id);
    }
    let id = windows.next;
    windows.next += 1;
    if let Some(folder) = &how.shell {
        windows.starting.insert(id, folder.clone());
    }
    let link = windows.link.for_window(id);
    let d = windows.defaults.clone();
    // A new window looks like the others.
    let settings = current(cx).map(|ws| ws.read(cx).settings());

    let bounds = Bounds::centered(None, size(px(d.size.0), px(d.size.1)), cx);
    let window_bounds = if how.fullscreen { WindowBounds::Fullscreen(bounds) } else { WindowBounds::Windowed(bounds) };
    let bench_mode = how.bench.is_some();
    let defaults = WindowOptions::default();
    let options = WindowOptions {
        window_bounds: Some(window_bounds),
        titlebar: Some(TitlebarOptions { title: Some("Hubert".into()), ..Default::default() }),
        app_id: Some("hubert".into()),
        // The benchmark measures the editor, not GPUI's power policy (about
        // 30 fps for inactive windows and in low-power mode, 60 under
        // thermal pressure).
        inactive_frame_interval: if bench_mode { None } else { defaults.inactive_frame_interval },
        low_power_frame_interval: if bench_mode { None } else { defaults.low_power_frame_interval },
        thermal_frame_interval: if bench_mode { None } else { defaults.thermal_frame_interval },
        ..Default::default()
    };
    let Open { file, bench, waiter, run, proposal, shell, .. } = how;
    let window = cx.open_window(options, move |window, cx| {
        let ws = cx.new(|cx| {
            let mut ws = Workspace::new(d.theme, d.style, d.wrap, d.ui_font, link, settings, window, cx);
            // Only transfer ownership once the platform has created the window.
            if let Some((source, editor)) = proposal
                && let Some((_, chat)) = workspace(source, cx)
            {
                ws.take_proposal(chat, editor, window, cx);
            }
            if let Some(bench) = bench {
                ws.on_loaded = Some(Box::new(move |ws, window, cx| {
                    if let Some(e) = ws.active_editor() {
                        e.update(cx, |e, _| e.driver = Some(bench.into_driver()));
                    }
                    window.refresh();
                }));
            }
            if let Some(path) = file {
                // Closing the waited-for file closes its window, as
                // emacsclient's C-x # finishes the edit.
                if waiter.is_some() {
                    ws.close_window_with = Some(path.clone());
                }
                ws.open_path(path, None, window, cx);
            }
            if let Some(folder) = shell {
                ws.hook("shell-window-open", vec![folder.display().to_string().into()]);
            }
            if let Some(command) = run {
                ws.run_alone(command, cx);
            }
            ws
        });
        // Every key of this window goes through Hubert's dispatcher first.
        let keys_target = ws.downgrade();
        let this_window = window.window_handle();
        cx.intercept_keystrokes(move |ev, window, cx| {
            if window.window_handle() != this_window {
                return;
            }
            let Some(ws) = keys_target.upgrade() else { return };
            if ws.update(cx, |ws, cx| ws.on_keystroke(ev, window, cx)) {
                cx.stop_propagation();
            }
        })
        .detach();
        let quit_target = ws.downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let Some(ws) = quit_target.upgrade() else { return true };
            if ws.read(cx).shell_page.is_none() && !ws.read(cx).any_modified(cx) {
                return true;
            }
            ws.update(cx, |ws, cx| ws.quit(&crate::workspace::Quit, window, cx));
            false
        });
        cx.global_mut::<Windows>()
            .open
            .insert(id, Entry { handle: window.window_handle(), ws: ws.downgrade(), waiter });
        ws
    });
    cx.spawn(async move |cx| {
        let opened = window.await;
        if let Some(id) = source {
            cx.update(|cx| cx.global_mut::<Windows>().opening.retain(|w| *w != id));
        }
        // The renderer has its Vulkan instance now.
        crate::gpu::release();
        if let Err(e) = opened {
            eprintln!("hubert: cannot open window: {e:#}");
            cx.update(|cx| {
                cx.global_mut::<Windows>().starting.remove(&id);
                if cx.global::<Windows>().open.is_empty() {
                    cx.quit();
                }
            });
        }
    })
    .detach();
}

/// The workspace of window `id`, if it is still open.
pub(crate) fn workspace(id: WindowId, cx: &App) -> Option<(AnyWindowHandle, Entity<Workspace>)> {
    let e = cx.global::<Windows>().open.get(&id)?;
    Some((e.handle, e.ws.upgrade()?))
}

/// Never borrow the requesting workspace: it is handling the Scheme request.
pub(crate) fn document(source: WindowId, path: &Path, canon: &Path, cx: &App) -> Option<(WindowId, Entity<Editor>)> {
    cx.global::<Windows>()
        .open
        .iter()
        .filter(|&(&id, _)| id != source)
        .filter_map(|(&id, entry)| Some((id, entry.ws.upgrade()?.read(cx).file_editor(path, canon, cx)?)))
        .max_by_key(|(id, e)| (e.read(cx).buffer.is_modified(), *id))
}

/// Search every live buffer, not paths or the review list. The source
/// workspace is already borrowed to handle the request.
pub(crate) fn proposal_editor(source: &Workspace, id: u64, cx: &App) -> Option<Entity<Editor>> {
    let others = cx
        .global::<Windows>()
        .open
        .iter()
        .filter(|&(&window, _)| window != source.window_id())
        .filter_map(|(_, entry)| entry.ws.upgrade())
        .map(|ws| ws.read(cx).all_editors());
    unique_proposal(std::iter::once(source.all_editors()).chain(others), id, |e| &e.read(cx).buffer)
}

fn unique_proposal<'a, E>(
    windows: impl Iterator<Item = Vec<E>>,
    id: u64,
    buffer: impl Fn(&E) -> &'a hubert_core::Buffer,
) -> Option<E> {
    let mut matches = windows.flatten().filter(|e| buffer(e).proposals().iter().any(|p| p.id == id));
    let editor = matches.next()?;
    matches.next().is_none().then_some(editor)
}

/// The window Hubert last had focus in, else any open one.
fn current(cx: &App) -> Option<Entity<Workspace>> {
    let active = cx.active_window();
    let alive: Vec<_> =
        cx.global::<Windows>().open.values().filter_map(|e| Some((e.handle, e.ws.upgrade()?))).collect();
    alive.iter().find(|(h, _)| Some(*h) == active).or(alive.last()).map(|(_, ws)| ws.clone())
}

/// Routes Scheme's requests to their windows.
fn route(mut requests: UnboundedReceiver<Request>, cx: &mut App) {
    cx.spawn(async move |cx| {
        while let Some(req) = requests.next().await {
            cx.update(|cx| deliver(req, cx));
        }
    })
    .detach();
}

/// Focus only a visible shell. Never switch buffers, even in the caller.
fn shell_window(source: WindowId, folder: &Path, fresh: bool, cx: &mut App) {
    let windows = cx.global::<Windows>();
    if !windows.open.contains_key(&source) {
        return;
    }
    if !fresh {
        let target = windows
            .open
            .iter()
            .filter_map(|(&id, entry)| {
                let ws = entry.ws.upgrade()?;
                ws.read(cx).shows_shell(folder, cx).then_some((id, entry.handle))
            })
            .max_by_key(|(id, _)| (*id == source, *id));
        if let Some((_, handle)) = target
            && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
        {
            return;
        }
        if cx.global::<Windows>().starting.values().any(|d| d == folder) {
            return;
        }
    }
    open(Open { shell: Some(folder.to_owned()), ..Default::default() }, cx);
}

fn deliver(req: Request, cx: &mut App) {
    if let Request::Do(_, v) = &req
        && (repl_request(v) || hook_request(v, cx))
    {
        return;
    }
    let id = match &req {
        Request::Do(id, v) => {
            let kind = v.items().first().and_then(Value::as_str);
            if kind == Some("shell-window") {
                if let [_, Value::Str(folder), Value::Bool(fresh)] = v.items() {
                    shell_window(*id, Path::new(folder), *fresh, cx);
                }
                return;
            }
            if kind == Some("shell-start") {
                cx.global_mut::<Windows>().starting.remove(id);
            }
            if kind.is_some_and(is_global) {
                let ids: Vec<WindowId> = cx.global::<Windows>().open.keys().copied().collect();
                for id in ids {
                    if let Some((h, ws)) = workspace(id, cx) {
                        let req = Request::Do(id, v.clone());
                        let _ =
                            h.update(cx, |_, window, cx| ws.update(cx, |ws, cx| ws.handle_request(req, window, cx)));
                    }
                }
                return;
            }
            *id
        }
        Request::Query(id, ..) => *id,
    };
    // Only startup has no owner. Late output, close requests and `done`
    // from a closed window must never land in the current one.
    let target = workspace(id, cx).or_else(|| {
        if id != 0 {
            return None;
        }
        let ws = current(cx)?;
        let id = ws.read(cx).window_id();
        workspace(id, cx)
    });
    match target {
        Some((h, ws)) => {
            let _ = h.update(cx, |_, window, cx| ws.update(cx, |ws, cx| ws.handle_request(req, window, cx)));
        }
        None => {
            if let Request::Query(_, _, reply) = req {
                let _ = reply.send(Value::Bool(false));
            }
        }
    }
}

/// `(run-hook WINDOW NAME ARG ...)`: sends the hook back to Scheme as an
/// event of that window, if it is open. False for any other request.
fn hook_request(v: &Value, cx: &App) -> bool {
    let [kind, id, name, args @ ..] = v.items() else { return false };
    if kind != &Value::sym("run-hook") {
        return false;
    }
    if let (Some(id), Some(name)) = (id.as_int(), name.as_str())
        && let Some((_, ws)) = workspace(id as WindowId, cx)
    {
        ws.read(cx).hook(name, args.to_vec());
    }
    true
}

// ----- the socket ------------------------------------------------------------------

/// The socket for this display, so a Hubert on another display (a nested
/// compositor, a test) is a separate one.
fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let display = std::env::var("WAYLAND_DISPLAY")
        .or_else(|_| std::env::var("DISPLAY"))
        .unwrap_or_default()
        .replace(['/', ':'], "_");
    dir.join(format!("hubert-{display}.sock"))
}

/// Hands `file` to a Hubert running on this display. True if one took it;
/// with `wait`, only once its window has closed. The line is
/// `open<TAB>FLAGS<TAB>PATH`: FLAGS a comma list of `fullscreen`, `wait`
/// and `run=COMMAND`, PATH absolute or empty.
pub fn hand_over(file: Option<&Path>, fullscreen: bool, wait: bool, run: Option<&str>) -> bool {
    let Ok(mut stream) = UnixStream::connect(socket_path()) else { return false };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let file = file.map(|f| std::path::absolute(f).unwrap_or_else(|_| f.to_path_buf()));
    let mut flags: Vec<String> =
        [(fullscreen, "fullscreen"), (wait, "wait")].iter().filter(|f| f.0).map(|f| f.1.to_string()).collect();
    if let Some(c) = run {
        flags.push(format!("run={c}"));
    }
    let line =
        format!("open\t{}\t{}\n", flags.join(","), file.as_deref().map(|f| f.to_string_lossy()).unwrap_or_default());
    if stream.write_all(line.as_bytes()).is_err() {
        return false;
    }
    let mut reader = BufReader::new(stream);
    let mut reply = String::new();
    if reader.read_line(&mut reply).is_err() || reply.trim() != "ok" {
        return false;
    }
    if wait {
        // As long as the window is open; a Hubert that ends also ends it.
        let _ = reader.get_ref().set_read_timeout(None);
        let mut done = String::new();
        let _ = reader.read_line(&mut done);
    }
    true
}

/// What a line from `hand_over` asks for, and whether it waits.
fn parse_line(line: &str) -> Option<(Open, bool)> {
    let mut fields = line.trim_end_matches('\n').splitn(3, '\t');
    if fields.next()? != "open" {
        return None;
    }
    let flags: Vec<&str> = fields.next()?.split(',').collect();
    let path = fields.next()?;
    let file = (!path.is_empty()).then(|| PathBuf::from(path));
    let run = flags.iter().find_map(|f| f.strip_prefix("run=")).filter(|c| !c.is_empty()).map(str::to_string);
    Some((Open { file, fullscreen: flags.contains(&"fullscreen"), run, ..Default::default() }, flags.contains(&"wait")))
}

// ----- the REPL's end of the socket -------------------------------------------------

/// What each `hubert --repl` still has to be sent, by connection number. A
/// thread per connection writes it, so a client that does not read holds up
/// nobody.
static REPLS: Mutex<BTreeMap<i64, mpsc::Sender<String>>> = Mutex::new(BTreeMap::new());

/// `(repl-send ID TEXT)` and `(repl-close ID)` from Scheme; false for any
/// other request.
fn repl_request(v: &Value) -> bool {
    let items = v.items();
    let id = items.get(1).and_then(Value::as_int);
    match (items.first().and_then(Value::as_str), id) {
        (Some("repl-send"), Some(id)) => {
            if let (Some(tx), Some(text)) = (REPLS.lock().unwrap().get(&id), items.get(2).and_then(Value::as_str)) {
                let _ = tx.send(text.to_string());
            }
            true
        }
        (Some("repl-close"), Some(id)) => {
            REPLS.lock().unwrap().remove(&id);
            true
        }
        _ => false,
    }
}

/// Serves one `hubert --repl`: a thread sends its lines on as events, one
/// writes the answers. `early` came in with the first line. `script`: its input is not a terminal.
fn serve_repl(
    stream: UnixStream,
    early: Vec<u8>,
    script: bool,
    events: UnboundedSender<Incoming>,
) -> std::io::Result<()> {
    static NEXT: AtomicI64 = AtomicI64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    stream.set_read_timeout(None)?;
    let mut out = stream.try_clone()?;
    let (tx, rx) = mpsc::channel::<String>();
    REPLS.lock().unwrap().insert(id, tx);
    std::thread::Builder::new().name(format!("repl {id} out")).spawn(move || {
        for text in rx {
            if out.write_all(text.as_bytes()).is_err() {
                break;
            }
        }
        // Closed by Scheme (or the client is gone): the reader ends too.
        let _ = out.shutdown(std::net::Shutdown::Both);
    })?;
    std::thread::Builder::new().name(format!("repl {id} in")).spawn(move || {
        let send = |v: Value| events.unbounded_send(Incoming::Repl(id, v)).is_ok();
        if !send(Value::sym(if script { "script" } else { "open" })) {
            return;
        }
        for line in BufReader::new(std::io::Cursor::new(early).chain(stream)).lines() {
            let Ok(line) = line else { break };
            let event = if line == REPL_STOP {
                // SAFETY: as Workspace::interrupt_scheme: stops what runs.
                unsafe { libc::kill(libc::getpid(), libc::SIGUSR2) };
                Value::sym("stop")
            } else {
                Value::Str(line)
            };
            if !send(event) {
                return;
            }
        }
        send(Value::sym("end"));
    })?;
    Ok(())
}

/// The line `hubert --repl` sends for Ctrl+C.
const REPL_STOP: &str = "\u{3}";

/// `hubert --repl`: stdin goes to the running Hubert as Scheme, its answers
/// to stdout. False when none runs on this display.
pub fn repl() -> bool {
    /// The connection, for the Ctrl+C handler.
    static FD: AtomicI32 = AtomicI32::new(-1);
    extern "C" fn stop(_: libc::c_int) {
        // SAFETY: write(2) may be called in a signal handler.
        unsafe { libc::write(FD.load(Ordering::Relaxed), c"\x03\n".as_ptr().cast(), 2) };
    }
    let Ok(mut stream) = UnixStream::connect(socket_path()) else { return false };
    let terminal = std::io::stdin().is_terminal();
    let hello: &[u8] = if terminal { b"repl\n" } else { b"repl\tscript\n" };
    let mut ok = [0; 3];
    if stream.write_all(hello).is_err() || stream.read_exact(&mut ok).is_err() || &ok != b"ok\n" {
        return false;
    }
    if terminal {
        FD.store(stream.as_raw_fd(), Ordering::Relaxed);
        // SAFETY: the handler only writes to the socket.
        unsafe { libc::signal(libc::SIGINT, stop as *const () as libc::sighandler_t) };
    }
    if let Ok(mut input) = stream.try_clone() {
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin(), &mut input);
            let _ = input.shutdown(std::net::Shutdown::Write);
        });
    }
    let mut out = std::io::stdout();
    let mut buf = [0; 4096];
    while let Ok(n) = stream.read(&mut buf) {
        if n == 0 || out.write_all(&buf[..n]).and_then(|_| out.flush()).is_err() {
            break;
        }
    }
    if terminal {
        println!();
    }
    true
}

/// What another `hubert` command asks of this one.
enum Incoming {
    Open(Box<Open>),
    /// Something a `hubert --repl` sent, for Scheme's `repl-input` hook.
    Repl(i64, Value),
}

/// Listens for other `hubert` commands on this display.
pub fn serve(cx: &mut App) {
    let path = socket_path();
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(_) => {
            // A socket nobody answers on is left from a Hubert that ended.
            if UnixStream::connect(&path).is_ok() {
                return;
            }
            let _ = std::fs::remove_file(&path);
            match UnixListener::bind(&path) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("hubert: cannot listen on {}: {e}", path.display());
                    return;
                }
            }
        }
    };
    let (tx, mut rx) = unbounded::<Incoming>();
    let spawned = std::thread::Builder::new().name("socket".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            // A client that sends nothing does not hold up the next one.
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            if let "repl" | "repl\tscript" = line.trim_end() {
                let served = (&stream)
                    .write_all(b"ok\n")
                    .and_then(|_| stream.try_clone())
                    .and_then(|s| serve_repl(s, reader.buffer().to_vec(), line.contains("script"), tx.clone()));
                if let Err(e) = served {
                    eprintln!("hubert: REPL: {e}");
                }
                continue;
            }
            let Some((mut how, wait)) = parse_line(&line) else { continue };
            let _ = (&stream).write_all(b"ok\n");
            if wait {
                how.waiter = stream.try_clone().ok();
            }
            if tx.unbounded_send(Incoming::Open(Box::new(how))).is_err() {
                return;
            }
        }
    });
    if let Err(e) = spawned {
        eprintln!("hubert: cannot listen on {}: {e}", path.display());
        return;
    }
    cx.spawn(async move |cx| {
        while let Some(what) = rx.next().await {
            cx.update(|cx| match what {
                Incoming::Open(how) => open(*how, cx),
                // The window you look at is the one it talks about.
                Incoming::Repl(id, input) => {
                    if let Some(ws) = current(cx) {
                        ws.read(cx).hook("repl-input", vec![Value::Int(id), input]);
                    }
                }
            });
        }
    })
    .detach();
    // The socket goes when Hubert ends.
    cx.on_app_quit(move |_| {
        let _ = std::fs::remove_file(&path);
        async {}
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_proposal_across_two_windows() {
        use hubert_core::Buffer;
        let mut left = Buffer::with_text("same");
        let mut right = Buffer::with_text("same");
        let a = left.propose(0, 4, "left").unwrap();
        let b = right.propose(0, 4, "right").unwrap();
        assert_ne!(a, b);
        let windows = [vec![&left], vec![&right]];
        let owner = unique_proposal(windows.into_iter(), b, |e| *e).unwrap();
        assert!(std::ptr::eq(owner, &right));
        let ambiguous = [vec![&right], vec![&right]];
        assert!(unique_proposal(ambiguous.into_iter(), b, |e| *e).is_none());
        right.answer_proposal(b, false, None).unwrap();
        assert!(unique_proposal([vec![&left], vec![&right]].into_iter(), b, |e| *e).is_none());
        assert_eq!(left.proposals()[0].id, a);
    }

    #[test]
    fn socket_lines() {
        let (o, wait) = parse_line("open\t\t/tmp/a b.txt\n").unwrap();
        assert_eq!(o.file.as_deref(), Some(Path::new("/tmp/a b.txt")));
        assert!(!o.fullscreen && !wait);
        let (o, wait) = parse_line("open\tfullscreen,wait\t\n").unwrap();
        assert!(o.file.is_none() && o.fullscreen && wait);
        assert!(parse_line("close\t\t/tmp/a\n").is_none());
        assert!(parse_line("open\t/tmp/a\n").is_none());
        let (o, _) = parse_line("open\tfullscreen,run=programs\t\n").unwrap();
        assert_eq!(o.run.as_deref(), Some("programs"));
        assert!(o.fullscreen);
    }

    fn first_window(cx: &mut App) {
        let theme = Arc::new(Theme::light("sans", "mono", 14.));
        cx.set_global(crate::workspace::CurrentTheme(theme.clone()));
        let defaults = Defaults {
            theme,
            style: EditorStyle::new(px(14.)),
            wrap: true,
            ui_font: "sans".into(),
            size: (800., 600.),
        };
        init(Link::disconnected(), unbounded().1, defaults, cx);
        open(Open::default(), cx);
    }

    async fn wait_for_window(id: WindowId, cx: &mut gpui::AsyncApp) {
        for _ in 0..100 {
            if cx.update(|cx| workspace(id, cx).is_some()) {
                return;
            }
            cx.background_executor().timer(Duration::from_millis(10)).await;
        }
        panic!("window {id} did not open");
    }

    #[test]
    #[ignore = "needs fonts and a temporary XDG_STATE_HOME"]
    fn stalled_child_keeps_editor_and_picker_responsive() {
        gpui_platform::headless().run(|cx| {
            first_window(cx);
            cx.spawn(async move |cx| {
                wait_for_window(1, cx).await;
                let send = |cx: &mut App, args| deliver(Request::Do(1, Value::List(args)), cx);
                let start = std::time::Instant::now();
                cx.update(|cx| {
                    let argv = vec![Value::sym("process-start"), Value::Int(42), "sleep".into(), "10".into()];
                    send(cx, argv);
                    send(cx, vec![Value::sym("process-send"), Value::Int(42), Value::Str("x".repeat(2 << 20))]);
                });
                cx.background_executor().timer(Duration::from_millis(100)).await;
                cx.update(|cx| {
                    let (handle, ws) = workspace(1, cx).unwrap();
                    let editor = ws.read(cx).active_editor().unwrap().clone();
                    editor.update(cx, |e, _| e.buffer.insert_text("draft"));
                    send(cx, vec![Value::sym("picker"), Value::Int(1), Value::List(vec![])]);
                    handle.update(cx, |_, window, cx| {
                        ws.update(cx, |w, cx| w.test_cancel_picker(window, cx));
                    }).unwrap();
                    editor.update(cx, |e, _| e.buffer.insert_text(" saved"));
                    assert_eq!(editor.read(cx).buffer.text().to_string(), "draft saved");
                    send(cx, vec![Value::sym("process-stop"), Value::Int(42)]);
                    assert!(start.elapsed() < Duration::from_secs(3));
                    cx.quit();
                });
            }).detach();
        });
    }

    #[test]
    #[ignore = "needs fonts and a temporary XDG_STATE_HOME"]
    fn shell_windows() {
        gpui_platform::headless().run(|cx| {
            first_window(cx);
            cx.spawn(async move |cx| {
                let send = |cx: &mut App, id, args| deliver(Request::Do(id, Value::List(args)), cx);
                let show = |cx: &mut App, fresh| {
                    send(cx, 1, vec![Value::sym("shell-window"), "/one".into(), Value::Bool(fresh)]);
                };
                let page = |cx: &mut App, id, name: &str| {
                    send(cx, id, vec![Value::sym("output-buffer"), name.into(), true.into()]);
                };
                wait_for_window(1, cx).await;
                cx.update(|cx| {
                    page(cx, 1, "Chat");
                    send(cx, 1, vec![Value::sym("output-input"), "Chat".into()]);
                    let chat = workspace(1, cx).unwrap().1;
                    let e = chat.read(cx).active_editor().unwrap().clone();
                    e.update(cx, |e, _| e.buffer.set_input("draft", 2));
                    show(cx, false);
                    show(cx, false);
                    assert_eq!(cx.global::<Windows>().next, 3);
                });
                wait_for_window(2, cx).await;
                cx.update(|cx| {
                    // Simulate the Scheme hook. Even a failed Bash start leaves a restartable page.
                    let ws = workspace(2, cx).unwrap().1;
                    let dirty = ws.read(cx).active_editor().unwrap().clone();
                    dirty.update(cx, |e, _| e.buffer.insert_text("unsaved"));
                    page(cx, 2, "*shell*");
                    let cd = |cx: &mut App, dir: &str| {
                        send(cx, 2, vec![Value::sym("output-folder"), "*shell*".into(), dir.into()])
                    };
                    cd(cx, "/one");
                    let mut start = vec![Value::sym("shell-start"), Value::Int(5000), "*shell*".into()];
                    start.extend(["/one".into(), Value::Int(100), "/nonexistent/bash".into()]);
                    send(cx, 2, start);
                    assert!(cx.global::<Windows>().starting.is_empty());
                    show(cx, false);
                    assert_eq!(cx.global::<Windows>().next, 3);
                    show(cx, true);
                    assert_eq!(cx.global::<Windows>().next, 4);
                    cd(cx, "/two");
                    assert!(ws.read(cx).shows_shell(Path::new("/two"), cx));
                    page(cx, 2, "Other");
                    assert!(!ws.read(cx).shows_shell(Path::new("/two"), cx));
                    let close = vec![Value::sym("shell-close-confirmed"), "*shell*".into(), false.into()];
                    send(cx, 2, close.clone()); // stale answer while looking at another page
                    assert!(ws.read(cx).page("Other", cx).is_some());
                    page(cx, 2, "*shell*");
                    send(cx, 2, close);
                    assert!(ws.read(cx).page("*shell*", cx).is_none());
                    assert!(ws.read(cx).any_modified(cx));
                });
                // Closed before the hook: a retry must not be swallowed or affect chat.
                wait_for_window(3, cx).await;
                cx.update(|cx| workspace(3, cx).unwrap().0.update(cx, |_, w, _| w.remove_window()).unwrap());
                cx.update(|cx| {
                    assert!(workspace(3, cx).is_none());
                    page(cx, 3, "late");
                    show(cx, false);
                    assert_eq!(cx.global::<Windows>().next, 5);
                    let chat = workspace(1, cx).unwrap().1;
                    let page = chat.read(cx).active_editor().unwrap();
                    assert_eq!(page.read(cx).buffer.input(), Some(("draft".into(), Some(2))));
                    cx.quit();
                });
            })
            .detach();
        });
    }

    #[test]
    #[ignore = "needs fonts and a temporary XDG_STATE_HOME for recent files and recovery"]
    fn review_from_chat() {
        gpui_platform::headless().run(|cx| {
            first_window(cx);
            cx.spawn(async move |cx| {
                for id in 1..=2 {
                    wait_for_window(id, cx).await;
                    cx.update(|cx| {
                        let send = |cx: &mut App, args| deliver(Request::Do(1, Value::List(args)), cx);
                        let (handle, chat) = workspace(1, cx).unwrap();
                        let path = "/nonexistent/hubert-review-test";
                        let propose = |cx: &mut App, old: &str, new: &str| {
                            send(cx, vec![Value::sym("propose"), Value::Int(id as i64), path.into(), old.into(), new.into()]);
                        };
                        if id == 1 {
                            send(cx, vec![Value::sym("output-buffer"), "Chat".into(), Value::Bool(true)]);
                            send(cx, vec![Value::sym("output-append"), "Chat".into(), "history\n".into()]);
                            for command in ["output-input", "proposal-chat"] {
                                send(cx, vec![Value::sym(command), "Chat".into()]);
                            }
                            let page = chat.read(cx).active_editor().unwrap().clone();
                            page.update(cx, |e, _| e.buffer.set_input("draft", 2));
                            propose(cx, "", "first");
                            // Repeated requests before the window opens must not create duplicates.
                            for _ in 0..2 {
                                send(cx, vec![Value::sym("next-proposal")]);
                            }
                        } else {
                            let doc = workspace(2, cx).unwrap().1;
                            let e = doc.read(cx).active_editor().unwrap().clone();
                            // Auto must still find the exact ID after the buffer moved out of chat.
                            let moved = e.read(cx).buffer.proposals()[0].id;
                            assert!(proposal_editor(chat.read(cx), moved, cx).as_ref() == Some(&e));
                            e.update(cx, |e, _| {
                                e.buffer.reject_proposal(moved).unwrap();
                                e.buffer.insert_text("unsaved work");
                            });
                            assert!(proposal_editor(chat.read(cx), moved, cx).is_none());
                            let (tx, rx) = mpsc::channel();
                            let query = Value::List(vec![Value::sym("buffer-text"), path.into()]);
                            deliver(Request::Query(1, query, tx), cx);
                            assert_eq!(rx.recv().unwrap().as_str(), Some("unsaved work"));
                            propose(cx, "work", "edit");
                            send(cx, vec![Value::sym("next-proposal")]);
                            let b = &e.read(cx).buffer;
                            assert_eq!(b.text().to_string(), "unsaved edit");
                            assert_eq!(b.selection().primary().head, 8);
                            assert_eq!(cx.global::<Windows>().next, 3);
                            // Simulate returning to the same window, without an agent command.
                            handle.update(cx, |_, window, _| window.activate_window()).unwrap();
                            let page = chat.read(cx).active_editor().unwrap();
                            assert_eq!(page.read(cx).buffer.text().to_string(), "history\ndraft");
                            assert_eq!(page.read(cx).buffer.input(), Some(("draft".into(), Some(2))));
                            cx.quit();
                        }
                    });
                }
            })
            .detach();
        });
    }
}
