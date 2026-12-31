//! Hubert: a GUI text editor programmable in Scheme (Guile).
//!
//! Rust owns the window, buffers, layout and the heavy work; Scheme, on its
//! own thread, defines the commands and keymaps (`scheme/hubert/`).

mod bench;
mod builtins;
mod dired;
mod fsops;
mod gpu;
mod json;
mod keys;
mod media;
mod picker;
mod preview;
mod process;
mod prompt;
mod pty;
mod recover;
mod script;
mod search;
mod shell;
mod status;
mod viewer;
mod windows;
mod workspace;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, SharedString, px};
use hubert_render::editor::EditorStyle;
use hubert_render::theme::Theme;

/// Proportional families tried in order when --font is not given.
pub(crate) const FONT_CANDIDATES: &[&str] = &[
    "Inter",
    "Noto Sans",
    "IBM Plex Sans",
    "Cantarell",
    "Source Sans 3",
    "Ubuntu",
    "DejaVu Sans",
    "Liberation Sans",
    "FreeSans",
];

/// Monospace families for code spans, tried in order.
pub(crate) const MONO_CANDIDATES: &[&str] =
    &["JetBrains Mono", "Fira Code", "Source Code Pro", "Noto Sans Mono", "DejaVu Sans Mono", "Liberation Mono"];

struct Args {
    file: Option<PathBuf>,
    font: Option<String>,
    font_size: f32,
    wrap: bool,
    bench: bool,
    bench_out: Option<PathBuf>,
    bench_scale: f32,
    size: Option<(f32, f32)>,
    fullscreen: bool,
    standalone: bool,
    wait: bool,
    run: Option<String>,
    repl: bool,
    safe: bool,
    check_config: bool,
    terminal: Option<PathBuf>,
}

const USAGE: &str = "usage: hubert [FILE] [--font FAMILY] [--font-size PX] [--no-wrap]
              [--size WxH] [--fullscreen] [--standalone] [--wait]
              [--run COMMAND] [--repl] [--safe]
       hubert --check-config [INIT.SCM]
              [--bench-scroll [--bench-out FILE] [--bench-frames-scale F]]

A Hubert already running on this display opens FILE in a new window that
looks like its others (--font, --size and --no-wrap apply to a new process
only); --standalone starts a process of its own instead. With --wait,
hubert returns only when that window closes (or the file's buffer is closed
with Ctrl+W), so it can be EDITOR for git. --run opens a window for COMMAND alone: it
runs at once, and the window closes when the command is done (Super+O
runs `hubert --run programs`). --repl talks to the running Hubert in
Scheme, on a terminal or with a script on its input. --safe starts a
process of its own without ~/.config/hubert/init.scm and what it loads,
to mend them when Hubert no longer works with them. --check-config loads
the file (default: that one) in a process without a window, says what is
wrong with it and exits with 1 if anything is. (--terminal SOCKET
is what a shell page starts in a terminal for a full-screen program.)

Keys and commands are defined in Scheme (scheme/hubert/*.scm, then
~/.config/hubert/init.scm). Ctrl+Shift+P lists every command.";

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        file: None,
        font: None,
        font_size: 16.0,
        wrap: true,
        bench: false,
        bench_out: None,
        bench_scale: 1.0,
        size: None,
        fullscreen: false,
        standalone: false,
        wait: false,
        run: None,
        repl: false,
        safe: false,
        check_config: false,
        terminal: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut val = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "-h" | "--help" => return Err(String::new()),
            "--font" => a.font = Some(val("--font")?),
            "--font-size" => a.font_size = val("--font-size")?.parse().map_err(|e| format!("--font-size: {e}"))?,
            "--no-wrap" => a.wrap = false,
            "--bench-scroll" => a.bench = true,
            "--bench-out" => a.bench_out = Some(val("--bench-out")?.into()),
            "--bench-frames-scale" => {
                a.bench_scale = val("--bench-frames-scale")?.parse().map_err(|e| format!("{e}"))?
            }
            "--fullscreen" => a.fullscreen = true,
            "--standalone" => a.standalone = true,
            "--wait" => a.wait = true,
            "--repl" => a.repl = true,
            "--safe" => a.safe = true,
            "--check-config" => a.check_config = true,
            "--terminal" => a.terminal = Some(val("--terminal")?.into()),
            "--run" => a.run = Some(val("--run")?),
            "--size" => {
                let v = val("--size")?;
                let (w, h) = v.split_once('x').ok_or("--size takes WxH")?;
                a.size = Some((w.parse().map_err(|_| "bad width")?, h.parse().map_err(|_| "bad height")?));
            }
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            _ if a.file.is_none() => a.file = Some(arg.into()),
            _ => return Err("only one file can be opened".into()),
        }
    }
    if a.bench && a.file.is_none() {
        return Err("--bench-scroll needs a FILE".into());
    }
    Ok(a)
}

pub(crate) fn pick_font(cx: &App, wanted: Option<&str>, candidates: &[&str]) -> String {
    let names = cx.text_system().all_font_names();
    if let Some(w) = wanted {
        if !names.iter().any(|n| n == w) {
            eprintln!("hubert: font {w:?} not found, using fallback fonts");
        }
        return w.to_string();
    }
    candidates
        .iter()
        .find(|c| names.iter().any(|n| n == *c))
        .map(|s| s.to_string())
        .unwrap_or_else(|| ".SystemUIFont".to_string())
}

/// The physical key of the keystroke being dispatched (evdev scancode),
/// from the patched GPUI Linux backend.
pub fn physical_key() -> Option<u32> {
    match gpui_platform_linux::last_key_code() {
        0..=8 => None,
        code => Some(code - 8),
    }
}

/// `HUBERT_DEBUG` is set: log Scheme start-up times and every key.
pub fn debug() -> bool {
    static DEBUG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DEBUG.get_or_init(|| std::env::var_os("HUBERT_DEBUG").is_some())
}

/// `--check-config`: whether FILE (default: your init.scm) loads.
fn check_config(file: Option<&Path>) -> bool {
    let Some(file) = file.map(Path::to_path_buf).or_else(script::init_file) else {
        eprintln!("hubert: no home folder");
        return false;
    };
    if !file.exists() {
        eprintln!("hubert: {} does not exist", file.display());
        return false;
    }
    let good = script::check(&file, std::time::Duration::from_secs(10));
    if good {
        println!("{} loads without errors", file.display());
    }
    good
}

fn main() {
    gpu::restrict();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("hubert: {e}");
            }
            eprintln!("{USAGE}");
            std::process::exit(if e.is_empty() { 0 } else { 2 });
        }
    };

    if let Some(socket) = &args.terminal {
        if let Err(e) = pty::relay(socket) {
            eprintln!("hubert: {}: {e}", socket.display());
            std::process::exit(1);
        }
        return;
    }

    if args.repl {
        if !windows::repl() {
            eprintln!("hubert: no Hubert runs on this display");
            std::process::exit(1);
        }
        return;
    }

    if args.check_config {
        std::process::exit(if check_config(args.file.as_deref()) { 0 } else { 1 });
    }

    // One process for every window: a running Hubert takes the file. (Not
    // in a safe start: the running one has loaded your files.)
    let shared = !args.standalone && !args.bench && !args.safe;
    if shared && windows::hand_over(args.file.as_deref(), args.fullscreen, args.wait, args.run.as_deref()) {
        return;
    }
    // Waiting with no Hubert running: a process of its own, which ends with
    // its window instead of serving later ones.
    let shared = shared && !args.wait;

    gpui_platform::application().run(move |cx: &mut App| {
        cx.set_prompt_builder(prompt::build);
        // Scheme starts loading while the window opens; keys typed before
        // it is ready wait in the workspace's queue.
        let (link, requests) = script::start(if args.safe { script::Config::Safe } else { script::Config::Init });

        let family = pick_font(cx, args.font.as_deref(), FONT_CANDIDATES);
        let mono = pick_font(cx, None, MONO_CANDIDATES);
        let theme = Arc::new(Theme::light(&family, &mono, args.font_size));
        cx.set_global(workspace::CurrentTheme(theme.clone()));
        let defaults = windows::Defaults {
            theme,
            style: EditorStyle::new(px(args.font_size)),
            wrap: args.wrap,
            ui_font: SharedString::from(family),
            size: args.size.unwrap_or((1100.0, 800.0)),
        };
        windows::init(link, requests, defaults, cx);
        let bench = args.bench.then(|| bench::ScrollBench::new(args.bench_out.clone(), args.bench_scale));
        windows::open(
            windows::Open {
                file: args.file.clone(),
                fullscreen: args.fullscreen,
                bench,
                run: args.run.clone(),
                ..Default::default()
            },
            cx,
        );
        if shared {
            windows::serve(cx);
        }
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
