# Hubert

A native GUI text editor in Rust with [GPUI](https://crates.io/crates/gpui),
programmable in Guile Scheme. Proportional fonts, soft wrap by pixels, smooth
at 4K and high refresh rates. The design is in [ARCHITECTURE.md](ARCHITECTURE.md).

**Status: milestone 1 of 8** (core and view). Hubert opens, edits and saves
plain-text files with hard-coded CUA keys. Guile, styling, media, LSP and
large-file mode come in later milestones. Linux only (Wayland and X11).

## Build and run

Everything comes from the Nix dev shell (`flake.nix`): the pinned Rust
toolchain (`rust-toolchain.toml`), Guile 3, GStreamer, tree-sitter,
pkg-config and the Wayland, X11 and Vulkan libraries. Nothing is installed
globally.

```sh
nix develop                      # enter the dev shell
cargo run --release -- FILE      # open FILE (created on first save if missing)
cargo test --workspace           # unit tests
```

Or without entering the shell: `nix develop -c cargo run --release -- FILE`.
A Guix manifest (`guix shell -m manifest.scm`) is included as the spec
asks, but it is untested (see [DEVIATIONS.md](DEVIATIONS.md)).

Options:

```
hubert [FILE] [--font FAMILY] [--font-size PX] [--no-wrap] [--size WxH] [--fullscreen]
       [--bench-scroll [--bench-out FILE] [--bench-frames-scale F]]
```

Without `--font`, Hubert uses the first installed family of Inter, Noto Sans,
IBM Plex Sans, Cantarell, Source Sans 3, Ubuntu, DejaVu Sans, Liberation Sans,
FreeSans.

## Keys (CUA, hard-coded until milestone 3)

| Keys | Action |
|---|---|
| Arrows, Home, End, PageUp, PageDown | Move (Up/Down keep the cursor's x-position in pixels) |
| Shift + any of the above | Extend the selection |
| Ctrl+Left/Right (+Shift) | Word left/right |
| Ctrl+Home/End (+Shift) | Start/end of file |
| Ctrl+A | Select all |
| Ctrl+C, Ctrl+X, Ctrl+V (also Ctrl+Insert, Shift+Delete, Shift+Insert) | Copy, cut, paste |
| Ctrl+Z; Ctrl+Shift+Z or Ctrl+Y | Undo; redo (typing is grouped into one undo step) |
| Backspace, Delete, Enter, Tab | Edit |
| Ctrl+O, Ctrl+S, Ctrl+Shift+S | Open, save, save as (portal file dialogs) |
| Ctrl+Q | Quit (asks before discarding unsaved changes) |

Mouse: click to place the cursor, Shift+click and drag to select, wheel to
scroll, drag the scrollbar on the right.

## Repository layout

| Path | Contents |
|---|---|
| `core/` | `hubert-core`: buffers on helix-core (rope, selection set, transactions, undo history), line-edit tracking, atomic file IO |
| `render/` | `hubert-render`: the layout engine (shaping adapter, pixel tab stops, pixel soft wrap, hit-testing by x, height index, line cache, viewport-only layout) and the GPUI editor element |
| `guile-sys/`, `guile/` | Placeholders for the libguile bindings and the Rust–Guile boundary (milestone 3) |
| `app/` | The `hubert` binary (window, status line, file commands, scroll benchmark) and `hubert-gen-text` |
| `scheme/` | Guile modules (empty until milestone 3) |
| `bench/` | Scroll benchmark script and recorded results |

Pinned dependencies: `gpui = "=0.3.0"` and `gpui_platform = "=0.3.0"`,
`helix-core` from git tag `25.07.1`, Rust 1.100.1, nixpkgs via `flake.lock`.

## How the view works

The editor view is a custom GPUI element. Each frame it lays out only the
lines in the viewport, starting from a scroll anchor (line, pixel offset).
Lines are shaped by GPUI's text system (cosmic-text) and cached by content,
style and wrap width, so scrolling, cursor blink and selection changes reuse
cached shapes and only edited or newly visible lines are shaped. Tabs advance
to pixel tab stops; soft wrap breaks rows by pixel width. A height index (a
sum tree of line heights) maps y to line for scrolling and the scrollbar;
lines not laid out yet carry an estimate. Cursor motion and hit-testing work
on x-positions; Up and Down keep a goal x. Files load and save on a
background thread (atomic save: temp file, then rename).

## Scroll benchmark

Milestone 1 is done when a 100,000-line file scrolls at 120 Hz on a 4K
display. `--bench-scroll` drives the editor once per frame and prints, per
phase, the editor element's CPU time per frame (layout and paint) and the
interval between presented frames:

- **smooth**: 30 px per frame (fast wheel or touchpad scrolling)
- **page**: one viewport per frame; every visible line is new and shaped
- **jump**: a random position in the file every frame (scrollbar drags)

```sh
cargo run --release --bin hubert-gen-text -- /tmp/100k.txt 100000
cargo run --release -- /tmp/100k.txt --fullscreen --bench-scroll
```

On a real 4K/120 Hz monitor, run that fullscreen with the window focused.
Without one, `bench/scroll-4k-headless.sh` runs the benchmark in a nested
headless sway with a virtual 3840x2160 @ 120 Hz output at scale 1 and 2, so
nothing appears on your desktop:

```sh
nix develop -c bench/scroll-4k-headless.sh   # reports go to bench/results/
```

In benchmark mode GPUI's frame throttling (about 30 fps for inactive
windows and in low-power mode) is turned off, because it measures power
policy rather than the editor.

Results from the development machine (Intel UHD 630 + Quadro T2000 laptop,
Mesa Vulkan, virtual 4K @ 120 Hz output, DejaVu Sans 16 px, soft wrap on)
are in [bench/results/](bench/results/): one run of the script and one
earlier manual run. Editor CPU per frame (mean / p99, range over both runs)
and the presented frame rate:

| Phase | 4K, scale 1 (93 lines visible) | 4K, scale 2 (44 lines visible) |
|---|---|---|
| smooth | 1.0–2.8 / 1.9–4.3 ms, 116–121 fps, 0 frames over budget | 0.5–1.9 / 0.8–3.0 ms, 114–121 fps, 0 over |
| page | 3.7–3.9 / 6.9–8.1 ms, 117–119 fps, 2–3 of 300 over | 1.9–2.6 / 3.9–4.8 ms, 119–121 fps, 0–1 over |
| jump | 3.5–3.6 / 5.2–6.4 ms, 120–121 fps, 1–2 of 300 over | 1.7–3.0 / 3.1–4.9 ms, 118–121 fps, 0 over |

The budget at 120 Hz is 8.33 ms per frame.

## License

MPL-2.0 (helix-core, which Hubert uses and may vendor, is MPL-2.0).
