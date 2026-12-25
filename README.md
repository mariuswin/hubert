# Hubert

A native GUI text editor in Rust with [GPUI](https://crates.io/crates/gpui),
programmable in Guile Scheme. Proportional fonts, soft wrap by pixels, smooth
at 4K and high refresh rates. The design is in [ARCHITECTURE.md](ARCHITECTURE.md).

**Status: milestones 1 and 2 of 8** (core and view; styling). Hubert opens,
edits and saves plain-text files with hard-coded CUA keys, highlights them
with tree-sitter (mixed font sizes, variable line heights), browses folders
in a text buffer like dired, and has the search commands of an Emacs
vertico/consult setup. Guile, media, LSP and large-file mode come in later
milestones. Linux only (Wayland and X11).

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
FILE may be a folder; it opens in the file browser.

Syntax highlighting needs tree-sitter grammars and queries from helix's
runtime directory. The dev shell sets `HELIX_RUNTIME` to the runtime of
nixpkgs' helix 25.07.1 (the same version as the pinned helix-core). Outside
the dev shell, set `HELIX_RUNTIME` yourself; without it files open
unhighlighted.
A Guix manifest (`guix shell -m manifest.scm`) is included as the spec
asks, but it is untested (see [DEVIATIONS.md](DEVIATIONS.md)).

### Install `hubert` on PATH

`scripts/install.sh` builds the commit at the tip of `main` in a separate
worktree (`~/.cache/hubert/build`), so uncommitted changes never reach the
installed binary. It installs a `hubert` wrapper to `~/.local/bin`, which sets
the run-time libraries and `HELIX_RUNTIME`. The dev shell is kept as a
Nix profile in `~/.local/state/hubert/devshell` so garbage collection does not
remove what the wrapper needs.

To keep the installed binary current, turn on the repo's git hooks once:

```sh
git config core.hooksPath .githooks
```

After that, every commit, merge, pull or rebase on `main` rebuilds and
reinstalls in the background. The log is in
`~/.local/state/hubert/install.log`. If a build fails, the previous binary
stays installed.

Options:

```
hubert [FILE] [--font FAMILY] [--font-size PX] [--no-wrap] [--size WxH] [--fullscreen]
       [--bench-scroll [--bench-out FILE] [--bench-frames-scale F]]
```

Without `--font`, Hubert uses the first installed family of Inter, Noto Sans,
IBM Plex Sans, Cantarell, Source Sans 3, Ubuntu, DejaVu Sans, Liberation Sans,
FreeSans.

## Keys (hard-coded until milestone 3)

### Editing (CUA)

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
| Ctrl+S, Ctrl+Shift+S | Save, save as (portal file dialog) |
| Ctrl+W | Close the buffer (asks before discarding unsaved changes) |
| Ctrl+Q | Quit (asks before discarding unsaved changes) |

Mouse: click to place the cursor, Shift+click and drag to select, wheel to
scroll, drag the scrollbar on the right.

### Searches

Each search opens a picker under the text: Up/Down or Ctrl+N/Ctrl+P move,
PageUp/PageDown page, Enter accepts, Escape cancels, Alt+. previews.
Matching is orderless (space-separated words in any order, each a literal
or a regular expression, case-insensitive unless it has a capital) or fzf
(`foo bar`, `'exact`, `^start`, `end$`, `!not`, `a | b`, ranked like fzf);
**Alt+Z** switches between them.

| Keys | Search | Starts in |
|---|---|---|
| Ctrl+P | Recent files | fzf |
| Ctrl+Shift+O | Folders: zoxide's first, then the folders of recent files, then every other folder under ~ (hidden and git-ignored ones skipped) | fzf |
| Ctrl+F | Lines in this buffer; the cursor follows the selection, Escape returns | orderless |
| Ctrl+O | Files below this folder, like fd (hidden and git-ignored skipped, up to 50,000) | orderless |
| Ctrl+Shift+F | File contents in the project (nearest folder with `.git`), like ripgrep; every word must match. `#term#filter` searches for `term` and filters the results by `filter` | orderless |
| Ctrl+R (file browser), Alt+M F Z | zoxide's folders, then all others | orderless |
| Alt+O B | Open buffers | orderless |
| Ctrl+Shift+P | Command palette (also has the portal Open dialog) | orderless |

The Emacs `M-m f` leader works too: Alt+M F R (recent), F G (project
search), F L (lines), F D (folders), F F (Open dialog). Alt+O Alt+J opens
the file browser at the current file.

### File browser

A folder opens as a read-only text buffer (one at a time; opening another
folder reuses it). Every folder you visit is added to zoxide.

| Keys | Action |
|---|---|
| Enter, Right | Open the file or folder |
| Left, Backspace | Parent folder (with the cursor on the folder you came from) |
| Alt+Left, Alt+Right, Alt+Up | History back, forward; parent |
| Letters, digits, `-`, `_` | Jump to the best match (keys within 500 ms form one query; Space and `.` extend it, Backspace shortens it, Escape clears it) |
| `.` | Show or hide dotfiles (hidden at first) |
| `(` | Show or hide size and date |
| Tab | Open or close the folder as a subtree |
| Ctrl+Shift+Down/Up, Ctrl+Space, Ctrl+A, Escape | Mark and move, toggle mark, toggle all marks, unmark all |
| Ctrl+C, Ctrl+X, Ctrl+V | Copy, cut, paste files (marked ones, or the one at the cursor) |
| Delete, Shift+Delete | Move to the trash, delete permanently (both ask first) |
| F2 | Rename: edit the names as text, then Ctrl+S or Ctrl+Enter applies, Escape aborts. A name with `/` moves the file into that folder |
| Ctrl+Shift+N | New file, or a folder if the name ends with `/` |
| F5 | Refresh |
| Shift+Enter | Open with the system app (`xdg-open`) |
| Alt+Shift+C | Copy the full path |
| Ctrl+O, Ctrl+R | Find a file below this folder; jump to a zoxide folder |

The trash follows the freedesktop.org specification. A file on another
drive (or btrfs subvolume) goes to `.Trash-$UID` at the top of that drive,
so trashing it is a rename rather than a copy to your home drive.

## Repository layout

| Path | Contents |
|---|---|
| `core/` | `hubert-core`: buffers on helix-core (rope, selection set, transactions, undo history), line-edit tracking, atomic file IO, faces and styled ranges, the tree-sitter worker |
| `render/` | `hubert-render`: the layout engine (styled runs, mixed font sizes, pixel tab stops, pixel soft wrap, hit-testing by x, height index, line cache, viewport-only layout), the theme and the GPUI editor element |
| `guile-sys/`, `guile/` | Placeholders for the libguile bindings and the Rust–Guile boundary (milestone 3) |
| `app/` | The `hubert` binary (window, buffers, status line, file commands, pickers and search sources, file browser, scroll benchmark) and `hubert-gen-text` |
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
are in [bench/results/](bench/results/). With milestone 2 (styling layer in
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

## License

MPL-2.0 (helix-core, which Hubert uses and may vendor, is MPL-2.0).
