# Internals

The design and its reasons are in [DESIGN.md](../DESIGN.md).

## Repository layout

| Path | Contents |
|---|---|
| `core/` | `hubert-core`: buffers on helix-core (rope, selection set, transactions, undo history), line-edit tracking, atomic file IO, faces and styled ranges, the tree-sitter worker |
| `render/` | `hubert-render`: the layout engine (styled runs, mixed font sizes, pixel tab stops, pixel soft wrap, hit-testing by x, height index, line cache, viewport-only layout), the theme and the GPUI editor element |
| `guile-sys/` | `hubert-guile-sys`: links libguile-3.0, a C shim over the macros of `libguile.h` |
| `guile/` | `hubert-guile`: the safe boundary (start-up, guarded calls and loads, plain data both ways) |
| `app/` | The `hubert` binary (window, buffers, status line, key dispatcher, Scheme thread, file commands, pickers and search sources, file browser, image viewer, shell pages and their terminals, scroll benchmark) and `hubert-gen-text`; `build.rs` compiles the built-in Scheme |
| `scheme/hubert/` | The built-in Scheme: runtime and event loop, options and the status line, colour schemes, built-in commands and default keymaps, searches, file browser |
| `vendor/gpui_platform_linux/` | GPUI's Linux backend 0.3.0 with a small patch that exposes physical key codes (`vendor/README.md`) |
| `bench/` | Scroll benchmark script and recorded results |

Pinned dependencies: `gpui = "=0.3.0"`, `gpui_platform = "=0.3.0"` and the
patched `gpui_platform_linux` 0.3.0, Guile 3.0.11 from nixpkgs,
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

Styling is a separate layer of styled ranges over the text (start, end,
face, priority, owner), moved through every edit. A line is resolved into
runs of merged faces (higher priority wins per attribute, unset ones fall
through to the default face), cut into segments of one font size and
shaped run by run. A row is as tall as its tallest piece, and all pieces in
a row share one baseline, so a 1.6x heading and normal text line up.
Tree-sitter parses on a worker thread; after each frame the editor asks it
for highlights around the visible lines, and keeps the previous ones
(moved through edits) until the new batch for the current version arrives,
so typing and scrolling never wait for the parser.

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
are in [bench/results/](../bench/results/). With milestone 2 (styling layer in
place) on generated plain text, editor CPU per frame (mean / p99), frame
rate, and frames over budget:

| Phase | 4K, scale 1 (93 lines visible) | 4K, scale 2 (44 lines visible) |
|---|---|---|
| smooth | 1.75 / 3.5 ms, 119 fps, 0 of 600 over | 1.44 / 3.3 ms, 116 fps, 0 of 600 over |
| page | 3.95 / 7.2 ms, 119 fps, 3 of 300 over | 2.75 / 5.7 ms, 119 fps, 1 of 300 over |
| jump | 3.82 / 6.4 ms, 119 fps, 2 of 300 over | 2.89 / 5.6 ms, 119 fps, 1 of 300 over |

A 100,000-line Rust file with live tree-sitter highlighting
(`BENCH_FILE=… bench/scroll-4k-headless.sh`) stays at 116–117 fps with no
frame over budget (mean 0.9–2.0 ms). That file repeats the Hubert sources,
so most of its lines hit the line cache: it measures the highlighting
pipeline and painting rather than shaping. Milestone 1's numbers are in the
`2026-12-17-*` reports.

The budget at 120 Hz is 8.33 ms per frame.
