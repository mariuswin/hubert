//! Hubert: a GUI text editor programmable in Scheme (Guile).
//!
//! Rust owns the window, buffers, layout and the heavy work; Scheme, on its
//! own thread, defines the commands and keymaps (`scheme/hubert/`).

mod bench;
mod builtins;
mod dired;
mod fsops;
mod keys;
mod media;
mod picker;
mod preview;
mod process;
mod prompt;
mod script;
mod search;
mod status;
mod workspace;

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
use hubert_render::editor::EditorStyle;
use hubert_render::theme::Theme;

use workspace::Workspace;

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
}

const USAGE: &str = "usage: hubert [FILE] [--font FAMILY] [--font-size PX] [--no-wrap]
              [--size WxH] [--fullscreen]
              [--bench-scroll [--bench-out FILE] [--bench-frames-scale F]]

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

fn main() {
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

    gpui_platform::application().run(move |cx: &mut App| {
        cx.set_prompt_builder(prompt::build);
        // Scheme starts loading while the window opens; keys typed before
        // it is ready wait in the workspace's queue.
        let scheme = script::start();

        let family = pick_font(cx, args.font.as_deref(), FONT_CANDIDATES);
        let mono = pick_font(cx, None, MONO_CANDIDATES);
        let ui_font: SharedString = family.clone().into();
        let style = EditorStyle::new(px(args.font_size));
        let theme = Arc::new(Theme::light(&family, &mono, args.font_size));
        cx.set_global(workspace::CurrentTheme(theme.clone()));

        let (w, h) = args.size.unwrap_or((1100.0, 800.0));
        let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
        let window_bounds =
            if args.fullscreen { WindowBounds::Fullscreen(bounds) } else { WindowBounds::Windowed(bounds) };
        let file = args.file.clone();
        let bench = args.bench.then(|| bench::ScrollBench::new(args.bench_out.clone(), args.bench_scale));
        let wrap = args.wrap;
        let bench_mode = args.bench;

        let window = cx.open_window(
            WindowOptions {
                window_bounds: Some(window_bounds),
                titlebar: Some(TitlebarOptions { title: Some("Hubert".into()), ..Default::default() }),
                app_id: Some("hubert".into()),
                // The benchmark measures the editor, not GPUI's power
                // policy (about 30 fps for inactive windows and in
                // low-power mode, 60 under thermal pressure).
                inactive_frame_interval: if bench_mode {
                    None
                } else {
                    WindowOptions::default().inactive_frame_interval
                },
                low_power_frame_interval: if bench_mode {
                    None
                } else {
                    WindowOptions::default().low_power_frame_interval
                },
                thermal_frame_interval: if bench_mode { None } else { WindowOptions::default().thermal_frame_interval },
                ..Default::default()
            },
            move |window, cx| {
                let ws = cx.new(|cx| {
                    let mut ws = Workspace::new(theme, style, wrap, ui_font, scheme, window, cx);
                    if let Some(bench) = bench {
                        ws.on_loaded = Some(Box::new(move |ws, window, cx| {
                            if let Some(e) = ws.active_editor() {
                                e.update(cx, |e, _| e.driver = Some(bench.into_driver()));
                            }
                            window.refresh();
                        }));
                    }
                    if let Some(path) = file {
                        ws.open_path(path, None, window, cx);
                    }
                    ws
                });
                // Every key goes through Hubert's dispatcher first.
                let keys_target = ws.downgrade();
                cx.intercept_keystrokes(move |ev, window, cx| {
                    let Some(ws) = keys_target.upgrade() else { return };
                    if ws.update(cx, |ws, cx| ws.on_keystroke(ev, window, cx)) {
                        cx.stop_propagation();
                    }
                })
                .detach();
                let quit_target = ws.downgrade();
                window.on_window_should_close(cx, move |window, cx| {
                    let Some(ws) = quit_target.upgrade() else { return true };
                    if !ws.read(cx).any_modified(cx) {
                        return true;
                    }
                    ws.update(cx, |ws, cx| ws.quit(&workspace::Quit, window, cx));
                    false
                });
                ws
            },
        );
        cx.spawn(async move |cx| {
            if let Err(e) = window.await {
                eprintln!("hubert: cannot open window: {e:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
