# Hubert: design

A native GUI text editor, programmable in Guile Scheme, that stays smooth
on 4K displays and with large files. This document describes Hubert as it
is and, marked as such, what is still to come. It is kept up to date with
the code; how it got here is in the git history.

## Goals

| Requirement | How the design meets it | State |
|---|---|---|
| Real GUI, not a terminal | GPUI window with a custom editor element; no character grid anywhere | Done |
| Proportional fonts | Shaped text and x-offset layout; no column assumptions | Done |
| Mixed font sizes and styles | Styled ranges; variable line heights | Done |
| Inline images | Inline and block objects anchored to buffer positions | Pictures and formulas done; tables as text |
| Inline video | GStreamer decoding into textures, visible items only | Planned (milestone 7) |
| Physical key codes | xkb keycodes passed through to keymaps | Done |
| Smooth 4K at high refresh rates | GPU rendering, viewport-only layout, rendering never waits | Done; measured on a virtual 4K output |
| Cross-platform | Linux first; portable boundaries so macOS can follow | Linux (Wayland and X11) |
| Modal editing | Optional keymap packages over a CUA default | Planned (milestone 8) |
| Full programmability | Guile defines commands, keymaps, hooks and options | Done; modes planned |
| Large files | Memory-mapped large-file mode with a lazy line index | Planned (milestone 6) |
| Multiple cursors | Selection sets from helix-core; every command acts on all selections | Selections done; commands to add cursors planned |
| Self-documenting | Registry with docstrings, source locations and describe commands | Done for keys, commands, options, keymaps, hooks and procedures; faces and an inspector planned |
| Working with an AI agent | Commands are its tools; its edits are proposals you answer | Editor side done; the agent itself is [Schemer](https://github.com/mariuswin/schemer) |

## Scope and principles

Version 1 targets Linux (Wayland and X11); macOS follows after v1, so
every interface stays portable.

- Files are plain text. Styling and media are derived at display time and
  never saved into the file.
- Rust owns the process, the main thread, all data and the hot paths. Guile
  owns behaviour: everything a user might want to change.
- CUA keys are the default. Vim- and Kakoune-style modal editing are
  optional packages.
- Rendering never waits on Guile, disk or network.
- The Rust–Guile boundary is small and plain data, so the extension
  language could be replaced later.

Non-goals for v1: Windows and macOS builds, rich documents saved with
formatting, collaborative editing, a terminal UI.

## System overview

The UI thread owns the buffers (in GPUI entities), lays out and paints.
Guile runs on its own thread. File reads and writes, tree-sitter parsing,
filtering long lists and decoding pictures and formulas run on background
threads. They share immutable snapshots and talk through queues.

One keypress end to end: GPUI receives the physical key and any text; Rust
looks the key up in a copy of the keymaps Scheme published. A key bound to
a built-in command runs at once on the UI thread and Scheme hears about it
afterwards; a key bound to a Scheme command goes to the Scheme thread,
which sends requests back. The UI thread applies the edit as a
transaction, re-lays out only the changed lines and paints.

There is no separate core thread: requests from Scheme are applied by the
UI thread between frames. The UI thread never waits for Scheme; a Scheme
query waits for the UI thread.

One process has every window on a display. The first `hubert` listens on
`$XDG_RUNTIME_DIR/hubert-$WAYLAND_DISPLAY.sock`; a later `hubert FILE`
sends the line `open<TAB>FLAGS<TAB>/abs/path` there (FLAGS: `fullscreen`,
`wait`, `run=COMMAND`), gets `ok` and exits, and the running process opens FILE in a new
window (as `emacsclient -c` does). With `--wait` it exits only when the
server writes `done`: when that window closes, or when Ctrl+W closes FILE's
buffer, which then closes the window too; so `hubert --wait` can be git's
editor. `--standalone`, the scroll benchmark and a `--wait` with no Hubert
running start a process of their own. `hubert --run COMMAND` opens a
window for that command alone: Scheme gets the event `(run-alone COMMAND)`,
runs it, and when it is done (a picker taken or cancelled) quits the window.
Schemium's Super+O is `hubert --run programs`, a launcher over the window
in front. `hubert --terminal SOCKET` is no window at all but the end of a
full-screen program in a terminal ("The shell page"). Ctrl+Q (`quit`) closes its own window;
the process ends with its last window and removes the socket.

A window's title is the buffer's name, then its project (the nearest folder
with `.git`): `main.rs · hubert`, `src/ · hubert`. Gliver's tabs are narrow,
and the name is what tells them apart.

Startup: Hubert's own part (Scheme boot and load included, on its thread)
is done about 8 ms after launch; the rest of the ~120 ms to the first
window is GPUI bringing up Vulkan. While the first window opens, the
Vulkan loader loads only the driver of the GPU the console is on
(`VK_LOADER_DRIVERS_SELECT`, unless something already chose; `app/src/gpu.rs`),
which saved 90 ms of 205 on an Intel and NVIDIA laptop; the variable is
removed once the window is up. Mesa's Intel driver still opens every GPU
and so wakes a suspended discrete one (1.8 s); every Vulkan program pays
that.

All windows share the one Scheme thread. Each event carries its window's
id; the requests and queries Scheme makes while it handles the event go
back to that window. Requests that set something for every window (theme,
fonts, measure, status line and its segments, markup rules, objects) go to
all of them, and a new window copies the settings of the current one. Each
window has its own buffers for now; two windows on one buffer come later.

## Text core

The core uses helix-core directly, on top of ropey, pinned to a release tag
(25.07.1).

- Selection and Range: a set of ranges with one primary. Zero-width ranges
  are plain cursors.
- Transaction and ChangeSet: every edit is one change set applied to all
  selections. Position mapping moves selections, styled ranges and objects
  through edits.
- History: undo tree. Consecutive typing, Backspace or Delete within one
  second and without cursor motion in between form one undo step.
- Text objects and the tree-sitter syntax integration.

Not used: the visual-position, doc-formatter and text-annotation code. It
assumes a character grid; the layout engine replaces it.

- A buffer holds a rope, the selections of its views, its history and
  metadata (path, line endings). Buffers publish immutable snapshots
  (`Buffer::snapshot`).
- Files are UTF-8, with or without BOM. Other encodings are refused with an
  error instead of being guessed, so saving can never corrupt a file.
- A buffer can have no file: output buffers that Scheme writes to (see
  Processes), read-only or with room to type below protected text.
- Commands are mode-agnostic primitives (move, extend, insert, delete,
  replace), each applied to every selection. *Planned:* add cursor above or
  below, add next match, split selection into lines.

helix-core is not a stable public library. If updates cost too much, vendor
it; MPL-2.0 allows that with file-level source disclosure.

## Styling

Styling is a layer of styled ranges over the rope, like Emacs text
properties. The text itself never holds formatting.

- Face: font family, size, weight, slant, foreground, background,
  underline, strikethrough.
- Styled range: start, end, face, priority, owner. Ranges are a vector
  sorted by start with a running maximum of their ends, so an overlap query
  is a binary search plus a short scan; n stays small because tree-sitter
  ranges are kept only for the visible region.
- Tree-sitter highlights cover the visible region plus two screens. After
  each frame the editor asks the worker for that window; lines scrolled far
  away show without highlighting for a frame or two. Where captures nest,
  the innermost capture's face is used.
- Grammars and queries come from helix's runtime (`$HELIX_RUNTIME`).
- Higher priority wins per attribute; unset attributes fall through to the
  default face.

The face names, sizes and families come from a built-in theme in Rust
(`render/src/theme.rs`). Scheme themes lay colours over it, and a theme
face may set a size (`(scale 1.35)`). Markdown and Org heading sizes come
from helix's `markup.heading.N` scopes (1.6×, 1.4×, 1.25×, 1.15×, 1.05×,
1×). *Planned:* faces defined in Scheme that Rust uses, and mode styling
rules in Guile.

### Colour schemes

`themes.scm` defines `light`, `dark`, `solarized-light`, `solarized-dark`,
`gruvbox-dark`, `nord`, `paper-light` and `paper-dark`, each from a palette
of 13 colours that `palette->theme` expands into chrome colours and every
face; `define-theme` gives colours and faces directly and can inherit.
Loading sends one `theme` request; Rust merges the faces over the built-in
theme by name, so face ids and highlights stay valid. The window draws the
built-in light theme until Scheme has loaded (about 100 ms). *Planned:*
following the desktop's dark-mode setting.

### Rendered markup

Hidden markup comes from rules, not the parse tree: per syntax, a regular
expression with an action per capture group (hide, replace, lay a face,
render as formula, picture or table), run on each visible line
(`render/src/markup.rs`, rules in `markup.scm`). The tree-sitter grammars
arrive late and incomplete for this (helix's Org query marks only
single-word emphasis), and a rule list is easy to change from Scheme.
Multi-line constructs (code blocks, formulas over several lines, tables)
come from one scan of the buffer per version, only for files with rendered
markup. The lines with a cursor show their source.

Everything stays within the text column, as on a page. **Tables** look
as Typst set them when they were pictures, a table in a paper
(booktabs): a heavy rule above and below, a light one under the header
and for each rule row (Markdown's delimiter row, Org's `|---+---|`), no
vertical lines, cells inset 0.6 em to the sides, rows as tall as
Typst's, the header in bold, the table centred in the measure. They are
the lines' own text, not pictures: a table row is laid out as cells side
by side (`LineStyle::cells`), each cell's bytes wrapped within its
column's width and placed at its x, the pipes and padding between them
hidden; rows on one level share a y and a baseline. The cells' inline
markup renders as on any line, and as on any line the cursor's row
shows its markup, so the table looks the same while you edit it. The
columns are an HTML table's: every column as wide as its widest cell
when that fits; else each keeps its longest word and the room left goes
to the columns that want more, in proportion (`column_widths`). The
cells are measured in their lines styled exactly as drawn
(highlighting, markup, the cursor's row as written), and the result is
cached in the style table until the table, the measure, the cursor's
row, the highlighting or the faces change. Rules are strokes of the line
layout (`Stroke`) along a line's top or bottom edge.

The source stays aligned as Emacs's org-mode keeps it: when the cursor
comes into a table and after each edit in it, `table::align_table` pads
every cell to its column's width and draws the rule rows to the full
width (Markdown's delimiter row keeps its colons), so the file reads as
a table anywhere. The cursor keeps its place in its cell, so a space
typed before the next word stays; the alignment joins the edit's undo
step, and undo and redo do not align. As the pipes are hidden, the
cursor never stays among them: moving into one, it goes on into the
next cell or back into the previous one, the way it was going. A rule
row with the cursor on it shows its source. Vertical motion lays lines
out with the same markup context as painting and moves by rows on
screen (in a table row, a cell's next line), so a row down is the row
below. **Code blocks** are set in the code font (also
under their syntax colours, so the text font's TeX ligatures never turn
two backticks into a quote) with their fences hidden, and wrap at the
measure like the text. HTML pictures as READMEs write them work too:
`<img src="…" width="120">` shows the picture at that width, and the
`<picture>` and `<source>` around it are hidden; a line that held only
hidden markup takes no height.

## Inline objects

Images and formulas are display objects anchored to buffer positions. The
file keeps only the text that refers to them.

- Inline object: sits inside a line like a large glyph; the row grows to it.
- Block object: sits below its line, centred, scaled down to the text width.

**Pictures** (`![…](path)`, `[[file:x.png]]`: PNG, JPEG, GIF, WebP, BMP,
SVG) decode on a small pool of object workers (`hubert-media`), at their
size times the scale factor, capped at 2400 pixels a side. They are cached
by path for the session (`reload-pictures` drops the cache). The size is
known only once a picture is decoded, so the text below moves down then.
Pictures load when their line is laid out. *Planned:* a memory cap,
modification-time checks, placeholders of the known size, and
`add-block-image!` from Scheme.

**The image viewer** (`app/src/viewer.rs`, decoding in
`media/src/viewer.rs`, commands in `images.scm`) shows one picture as an
item of the window, beside text and folders; there is one, like the file
browser. Not imv: a Wayland window cannot sit inside another, and the
folder's order, the file commands and the keys are Hubert's already.

- A picture is decoded once, on a background thread, together with every
  size that is drawn: one of exactly the fitted size, and levels of half
  the size each. GPUI samples textures without mipmaps, so a large picture
  drawn small would lose lines. 24 megapixels take about 0.2 s, two thirds
  of it the JPEG.
- The picture before stays until the new one is there. Then the next one in
  the direction you go is decoded, then the one behind; what you went past
  is dropped. At most 700 MB are kept, and nothing once the viewer closes.
- Levels are cut into tiles of 4096 pixels (textures have a largest size);
  only tiles in the window are sent to the GPU, and both sides of a seam
  round to the same device pixel.
- A zoom of 100% is one pixel of the picture on one of the screen, also on
  a HiDPI screen. An SVG fills the window and is drawn again for each size,
  up to 8192 pixels.
- The camera's orientation (EXIF) is applied. *Planned:* colour profiles,
  AVIF, HEIC and camera RAW (each needs another decoder).

**Formulas** are compiled by Typst as a library, each as a page that fits
it, with Typst's bundled New Computer Modern Math, on the object workers.
`$…$` sits in the line on the baseline; `$$…$$` and `\[…\]` are displayed.
LaTeX (or any formula with a backslash) is converted to Typst by the
`mitex` crate; the Typst definitions its output needs are vendored from
`@preview/mitex` (Apache-2.0) with its GPL-3.0 `xarrow` import replaced
(`vendor/mitex/README.md`). A formula that does not compile shows its
source. Cost: a clean release build takes about four minutes longer, and
the binary grows by the bundled fonts.

Tables were typeset by Typst too, until they were set as text (see
Rendered markup): a picture could not wrap to the measure as text does.

*Planned (milestone 7):* video, decoded with GStreamer on a worker thread
into textures; only visible videos play. Large-file mode turns all media
off.

## Layout and rendering

The editor view is a custom GPUI element that lays out only visible lines
and redraws only what changed, within an 8.3 ms frame at 120 Hz.

- Shaping: GPUI's text system shapes each line as runs of one face each.
  The layout engine talks to GPUI only through the `TextShaper` trait
  (`render/src/layout.rs`); the GPUI-specific code is `gpui_shaper.rs`,
  `element.rs` and `editor.rs`.
- Line cache: per visible line, the shaped runs, glyph x-offsets, line
  height, baseline and object boxes; only edited or restyled lines are
  invalidated.
- Variable heights: row height is 1.45× the font size of the tallest piece
  in the row, or the tallest object.
- Height index: line heights in chunks of up to 512, with a Fenwick tree
  over chunk sums. Lookups and updates are O(log n); splices rebuild the
  Fenwick tree in O(n / 512). Lines not yet laid out use an estimate.
- Soft wrap by pixel width, not by columns.
- Cursor motion and hit-testing by x-position; up and down keep a goal x.
- Left-to-right text only: right-to-left and bidirectional text render, but
  cursor placement in them is wrong.
- Async inputs (styles, syntax, decoded objects) are used when ready;
  layout never waits.
- HiDPI: layout in logical pixels; glyph atlas and textures at device scale.

## Input and keymaps

Shortcuts bind to physical key positions, while typed text still goes
through the input method.

- Physical keys: on Linux the xkb keycode is the physical key. GPUI's
  `Keystroke` has no field for it, so the vendored `gpui_platform_linux`
  (`vendor/`) stores the keycode of the event being built and Hubert reads
  it while dispatching that event. The patch is ten lines.
- Key names follow the W3C `KeyboardEvent.code` standard: `"Ctrl+KeyZ"`
  stays in the same place on QWERTZ or Dvorak; sequences are
  space-separated (`"Ctrl+KeyX Ctrl+KeyS"`) and have no timeout.
- A binding written as one character (`"."`, `"Ctrl+z"`) matches the
  produced character; it wins over a position binding in the same keymap.
  `(set-key-positions! 'layout)` makes code names follow the layout's
  labels.
- Named keys (Enter, Escape, arrows, F-keys, Tab, Backspace) are taken from
  the key's name, not its keycode, and a keycode is used only if it is a
  character position on a character key. Virtual keyboards such as wtype
  (used for dictation) make up their own keycodes; without this a dictated
  "a" could arrive as Enter.
- Text input (characters, dead keys, IME composition) is inserted as text
  and never matched against keymaps.
- Keymaps are Guile data. Each part of the window has a stack: text
  `(cua-map global-map)`, picker `(picker-map cua-map global-map)`, file
  browser `(dired-map cua-map global-map)`, renaming
  `(dired-rename-map cua-map global-map)`; `set-keymap-stack!` changes
  them. A buffer without a file may have its own keymap, searched before
  the text stack (`set-buffer-keymap!`, published with the stacks): the
  shell page binds Enter that way. *Planned:* minor-mode, major-mode and
  editor-state layers.
- Keys bound to built-in commands skip the Scheme thread: Scheme publishes
  its keymaps to Rust whenever they change, and a key bound to a built-in
  runs at once, even while Scheme is busy; Scheme is told afterwards
  (`builtin-ran`). Keys typed while a Scheme command runs queue behind it,
  so they keep their order, but for 100 ms at most: a command that takes
  longer runs on in the background. Typing and built-in keys work again,
  keys bound to Scheme commands still run after it in order, and the status
  line says "NAME is running … Escape stops it". Escape then sends the process
  SIGUSR2; Guile's handler stops the running event at its next safe point
  ("Stopped NAME") and ignores the signal between events. That is what
  VS Code and Sublime Text do with slow extensions (Emacs and Neovim make
  every key wait), plus Emacs' C-g (here Escape).
- CUA by default (`scheme/hubert/keys.scm`): the usual CUA keys plus the
  word and line keys of VS Code (delete by word or to the line edge, delete,
  move and duplicate lines, open a line, outdent, select lines, Escape drops
  cursors). Ctrl+O searches files below the current folder; the portal Open
  dialog is on Alt+O.
- One chord per command, no sequences (no `M-m f r`, no `Alt+O g`): the
  modifiers compose (Shift selects or reverses, Ctrl a bigger unit,
  Ctrl+Shift the wider search, Alt lines and history, Ctrl+Alt cursors,
  Alt+letter a page), and a layout like Miryoku makes four held keys
  cheap. The same grammar runs through Gliver (Super) and page; the
  overview is schemium's `KEYS.md`.
- Cursors: Ctrl+Alt+Up/Down add one, Ctrl+D / Ctrl+Shift+D the next or
  every occurrence, Ctrl+Shift+L one per selected line;
  Ctrl+Alt+Right/Left seek a typed character on the line (the cursor
  stops before it, so vim's `f` and `t` are one command, and Shift
  selects to there).
- F2 is the other mode: in the file browser letters jump and F2 edits the
  names; in text letters edit and F2 jumps (flash): typed characters
  narrow the matches on the screen, each gets a label that is never a
  character continuing a match, and the label jumps. One shot, so typing
  never goes nowhere; the jump goes into the window's jump list.
- GPUI's fallback dialog on Linux works only with the mouse, so Hubert has
  its own confirmation dialog (`app/src/prompt.rs`): Enter, Tab/arrows,
  Escape.

## Extension layer (Guile)

Guile 3 is embedded on its own thread and defines the editor's behaviour;
Rust provides the primitives. The built-in files (`scheme/hubert/`) are
compiled at build time by `app/build.rs` with `guild compile` as one unit
(failing the build on unbound variables and wrong argument counts) and
embedded in the binary: Guile boots in about 25 ms and loads them in under
10 ms, while the window opens. `~/.config/hubert/init.scm` (and
`$HUBERT_SCHEME_DIR`) is evaluated form by form, not compiled, because
Guile's auto-compilation cache is not renewed when the macros a file uses
change. Everything runs in `(guile-user)` with the R6RS hashtables,
records, sorting and list procedures; `(format "~a" x)` returns a string.

Guile is the language after a detour through Chez Scheme: on 2026-12-26 a
spike measured logic written in Scheme 3–5 times faster in Chez
(`bench/results/2026-12-26-chez-vs-guile.txt`), and Guile was chosen anyway
so Hubert shares code with the rest of the machine (Guix, `(my settings)`).

- Commands: `(define-command (name arg ...) "doc" [#:ai ...] body ...)`,
  registered with name, docstring and arguments (asked for when run by a
  key); listed in the command palette (Ctrl+Shift+P).
- Options: `define-option` with a default, a docstring and an optional list
  of allowed values (checked by `set-option!`); one `option-changed` hook.
  *Planned:* typed and buffer-local options.
- Hooks: `after-command`, `option-changed`, `dired-visit`, `process-output`,
  `process-exit`, `shell-event`, `proposal-answered`, `repl-input`, `environment-changed`, `tick` (every ten seconds).
  *Planned:* edit, open, save, mode change, focus, idle.
- Waiting commands (`pick`, `read-string`, `confirm`, file jobs) suspend
  through delimited continuations: the command aborts to a prompt around the
  event being handled and the editor's answer resumes it. *Planned:* Fibers
  for background work (timers, LSP).
- Errors: a failing command shows its error in the status line and on
  stderr; the editor keeps running. Commands over 50 ms are logged as slow
  (a command that waited for a picker or dialog is not timed).
- `init.scm` cannot lock you out: `--safe` starts without it, and
  `--check-config` loads it in a process without a window first (the event
  loop's `ready` says that it is loaded; ten seconds at most).
- *Planned:* major and minor modes; packages from a user directory and Guix
  profiles beyond `init.scm`.

## Rust–Guile boundary

Scheme talks to Rust through five procedures: `%request` (do something;
returns at once, applied in order), `%query` (answer something),
`%next-event`, `%set-keymaps` and `%log`. Requests, queries and events are
plain data (lists, strings, numbers, symbols), copied both ways, e.g.
`(open "/path" 12 0)`. Adding a primitive means a new request name, not a
new C function.

- Errors stop in C: the shim (70 lines over `libguile.h`'s macros) catches
  everything and returns a result, so Guile's non-local exits never jump
  over Rust frames. Exported Rust functions catch panics.
- Rust never holds a Guile object by accident. Procedures do not cross: a
  picker's preview procedure stays in a Scheme table and Rust refers to it
  by id. Guile's collector does not move objects and scans the Scheme
  thread's stack, so Rust may keep a procedure it protects
  (`Runtime::procedure`).
- Handles are opaque ids; a stale id is an error, never a crash.
- Queries go to the UI thread, which answers between frames: 10–16 µs per
  query while idle, up to a frame while it paints. The answer reflects every
  request sent before, so a command that edits and then reads sees its edit.
  Bulk queries (a whole listing, every buffer) keep the count low.
- libguile is linked as a shared library (`guile-sys/`, found with
  pkg-config).
- The collector scans only Hubert's and Guile's static data (graphics
  drivers load and unload libraries while it runs) and marks with two
  threads, not one per core (`GC_MARKERS` overrides).

## Searches and the file browser

The search commands of an Emacs vertico/orderless/consult/consult-dir/
zoxide/fzf setup, and a file browser as a text buffer like dired. The
commands are Scheme (`search.scm`, `files.scm`) over candidate sources and
a view in Rust.

- Pickers: orderless and fuzzy matching in process with nucleo (fzf's
  syntax, including `a | b`; ranked by score, then length). nucleo 0.3
  finds no case-sensitive `^`, `$` or exact matches, so those match
  case-insensitively and are checked against the text afterwards.
- Up to 5,000 candidates filter on the UI thread per keystroke; longer lists
  filter in parallel chunks in the background, keystrokes typed meanwhile
  coalesced. 50k candidates in 2.4 ms (orderless) / 6.9 ms (fuzzy), 500k in
  12 / 77 ms.
- Files and folders are listed by running `fd`, and content is searched by
  running `rg`, as consult does in Emacs: their own configuration and
  ignore files apply, and Hubert finds what the commands find (hidden,
  git-ignored and binary files skipped, also outside git). Matching the
  typed text against the list stays in process, with fzf's algorithm
  (nucleo) or orderless: piping every keystroke through `fzf --filter` would
  be slower on large lists and gives no match positions to highlight. Ctrl+O lists every file (up to 50,000) and filters in the
  picker. A content search keeps up to 200,000 hits (about 300 bytes
  each; the source's LIMIT changes it) and says so when it stops there;
  `(grep ROOT literal)` takes the whole term as one fixed string, like
  `rg -F`.
- zoxide is the program: Hubert reads `zoxide query --list` and runs
  `zoxide add` for every visited folder, sharing the shell's database.
- Recent files: `$XDG_STATE_HOME/hubert/recent-files` (300 entries).
- Picker layout and preview are options (`picker-layout`,
  `picker-preview`): under the text, previewing in the editor (like
  consult), or floating over a dimmed editor with a preview pane (like VS
  Code). The pane is filled in Rust: open buffers from memory, files and
  folders read in the background (not files over 4 MB or with a NUL byte in
  their first 8 KiB).
- Lists without files, folders, lines or buffers in them (commands, themes)
  and prompts for text have no preview pane. page, Schemium's browser, draws
  the same floating picker with GTK: a change to one belongs in both.
- The file browser is Scheme over a Rust view. Rust reads folders, draws
  the listing, the cursor, type-to-select, editing names during a rename,
  and runs file operations on a background thread. Every command is Scheme:
  open, up, history, the file clipboard, trash and delete with their
  dialog, rename, create, copy path, open with the system app (`xdg-open`).
  File jobs suspend the command until they finish, so keys go on working
  during a long copy.
- Programs are commands (`define-program` in `programs.scm`), so the
  command palette is the launcher and a program takes a key like any
  command. The `programs` command picks among programs only; it is what
  Super+O runs in a window of its own (`hubert --run programs`). No `.desktop` parsing: the config names the programs (Schemium
  ships a `programs.scm`, private ones go in the private overlay).
- One folder picker (Ctrl+Shift+O, zoxide among its sources); the separate
  zoxide jump is gone.
- The palette matches a command's name and the first line of its
  docstring, and hides the commands of keymaps that are not active here
  (page and file-browser keymaps).
- Not carried over from the Emacs setup: embark actions and wgrep, preview
  buffers (Alt+. opens the file for real), narrowing keys, editing the path
  in a find-file prompt, dirvish icons and git columns, the side bar,
  opening in another window, the dispatch menu on `?` (the command palette
  lists the commands instead).

## The status line

The status line is a layout drawn by Rust. Scheme sends, per context
(`text`, `dired` or `image`), lists of segment names, strings and groups
(`set-status-line!`); Rust fills the built-in segments from its own state
every frame, so drawing never waits for Scheme. Segments written in Scheme
(`define-status-segment`) are computed after every event and after `tick`,
and sent only when their text changes.

## The paper flavour

A flavour is a set of options (`flavours.scm`), not a fork:
`(set-option! 'flavour 'paper)` makes Hubert look like a typeset
scientific article. Every primitive it uses is part of Hubert, so any
flavour can use it, and settings after it win.

| Question | Decision |
|---|---|
| Column width | Configurable (`measure`), 80 characters to start |
| Hard wrap | Real line breaks, automatically while typing (auto-fill) |
| Fonts | New Computer Modern and Libertinus for text; Cascadia Code for code |
| Math | Typst syntax, and LaTeX converted to Typst (mitex) |
| Markup | Hidden outside the cursor's line (`**bold**` shows as bold) |
| Status line | None: a running head and passing messages |

- A centred column: `measure` sets the text width in characters (the width
  of "0" in the text face, the CSS `ch` unit); soft wrap follows it. Applies
  to text and the file browser.
- `page-drawing` (off by default): a picture at the top of the page, the
  text column a sheet over its lower part, with a hairline around it. The
  view counts the space above the first line as part of that line
  (`ViewLayout::set_head`), so scrolling, the scrollbar and the cursor need
  to know nothing of the picture. It is decoded once, on the object workers;
  it is half as wide again as the sheet and at most a third of the window's
  height. `page-drawing-in` lists the files that have it; the agent's page
  and the REPL never do.
- `status-style`: `bar`, `running-head` (a small centred header: file name
  and an unsaved dot, `set-running-head!`) or `none`; without the bar,
  messages appear in the bottom margin for four seconds.
- `paper-light` and `paper-dark`: warm paper, near-black ink, quiet syntax
  colours, headings in the ink colour at 1.35, 1.18, 1.06× size.
  `set-fonts!` chooses text, code and UI families at run time and rebuilds
  the built-in theme.
- Hard wrap: auto-fill breaks lines at `fill-column` (80) as you type, in
  the file types listed in `auto-fill` (the flavour lists md, markdown, org,
  txt); Alt+Q `fill-paragraph` refills. By character count; a list item
  continues with a hanging indent, a quote repeats its `>`. Headings,
  tables, Org keywords and code blocks are never filled. An edit inside a
  paragraph reflows it downwards like a word processor; lines are never
  joined by deleting (Alt+Q joins). The break runs in Rust
  (`core/src/fill.rs`) on every keystroke inside the typing undo step: a
  round trip to Scheme per key would let typed keys queue behind it.
- Rendered markup (`render-markup`, on for md, markdown and org): emphasis
  markers, heading marks, link targets and code backticks hidden, bullets as
  "•", task boxes as ☐ and ☑, Org's `#+title:`, pictures, formulas and
  tables as above.

To settle: code files in the paper flavour (probably set in the code face
as a whole), the picker's sizes with serif faces, hiding the scrollbar.
Set aside on 2026-12-26: virtual folders (`git:/`, `processes:/`) and tags
kept in file names.

## Files changed by other programs

git, jj, a build or an agent change files that are open. Every second
each buffer's file is compared with its (modified time, length) from when
Hubert last read or wrote it: an unmodified buffer takes the new text and
keeps its cursor line, column and scroll (undo starts afresh, as after
opening); a modified one keeps your text and the status line says the
file changed, so saving overwrites it knowingly. A buffer being saved is
skipped, so Hubert's own write is never mistaken for another program's.
One `stat` per open file per second; no file watcher.

## Unsaved text after a crash

Every 5 s each modified buffer is copied to
`$XDG_STATE_HOME/hubert/recover/`, named after its file with slashes as `!`
(`!home!me!notes.md`, `untitled` without a file), behind `PID-WINDOW-N~`
while its Hubert runs (`app/src/recover.rs`). A copy goes when its buffer is
saved or closed and when its window closes. After a crash the copies stay:
the next start gives them their plain name and says how many there are, and
`recover-files` opens the folder. There is no restore dialog: the copies are
files, opened, compared and deleted like any other. One process holds every
window, so this matters more than it did with one process per window.

## Processes and output buffers

`process-start`, `process-send` and `process-stop` run a child process that
talks in lines; its output reaches Scheme through the `process-output` and
`process-exit` hooks. `output-buffer` and `output-append` keep a buffer
without a file that grows as text streams in, read-only or with room to
type below (the text above is protected; output goes in above what you
type). `output-type` names the file it reads as ("page.md"): highlighted,
its markup rendered. `editor-context` gives the file, cursor, selection and open buffers.
A process runs in its own process group, and `process-stop` kills the
group, so a command's children end with it instead of holding its output
open. These are the pieces for the agent below; the shell page has its own
kind of process, on a terminal.
The agent's tools (`read-file`, `propose-edit`, `q` in `eval-scheme`) skip
`~/pass` and every path a guard from `add-agent-path-guard!` refuses;
Schemer adds one for private folders.

## The shell page

Meant as the everyday terminal: a real one (`foot`) is for programs that
draw the whole screen. The page stays an ordinary buffer: what you type
after the prompt is edited as text, output above it is protected, and
search, selection, the mouse and Escape work as anywhere.

Alt+S focuses a window showing a shell in the current folder (as of the
last Bash prompt), or opens an ordinary persistent Hubert window. Alt+Shift+S
always opens a new one. Only the new window runs the hook to start a page.
Gliver handles switching back; no buffer switch or jump in the caller.

**One Bash per page** (`shell.scm`, `shell.bash`, `app/src/pty.rs`) runs on
a pseudo-terminal of its own and keeps variables, aliases, functions, `cd`
and jobs between commands. Hubert draws the prompt and edits the line, so
Bash runs without readline. Each command goes to it on a pipe
(descriptor 9), as NUL-ended records: the variables that changed (the
project's environment, below), then the command. What is typed on the
terminal is one constant line that reads them, and the page does not show
it. So a command may have any length, lines and quotes, and what you type
while a program runs reaches that program as in any terminal. `shell.bash`
is the `--rcfile`: it reads your `~/.bashrc`, then answers with private
OSC sequences that carry a random token, so a file you `cat` cannot speak
for the shell: a command started, it ended with this status in this
folder, these are the completions. Only Bash; another shell would need its
own such file.

**Bytes to text** is `Terminal` in the core. A page is not a grid of
cells: finished lines are plain text of any length. Only the last lines,
as many as the window is high, can still change (a progress bar, `cargo`,
`fzf --height`). The reading thread collects what arrives and the window
takes it at most every 12 ms as one edit of the end of the buffer, so a
million lines cost some dozens of edits; what would be trimmed at once
(`shell-lines`, 100 000) never reaches the buffer. The program never waits
for the window, and memory stays bounded. Not followed:
scroll regions (`CSI r`), and 24-bit colours are rounded to the 256.

**Colours** are faces that say "red, bold" (packed into the face id), not
what red is: the theme does, from its own faces (`ansi.red` and so on
override it), so output follows a change of theme. A foreground too close
to its background is moved until it reads (3:1). Shell pages use the code
font, whatever the flavour, since columns count on it.

**Who gets the keys** follows how the program set its terminal, looked at
after each piece of output and a few times a second:

| The terminal | Example | Keys |
|---|---|---|
| Lines, echo | `cat`, `read` | Edited on the page, sent by Enter |
| Lines, no echo | `sudo`, `ssh`, `git` asking for a password | Straight to the program: never in the buffer, the undo history, the shell history or Scheme |
| Single keys | Python's prompt, `fzf --height` | Straight to the program, except Alt and Ctrl+Shift chords |

What was typed ahead is given to a program that takes single keys, not to
one that asks for a password.

**Full-screen programs.** At the sequence that asks for the alternate
screen, Hubert stops reading, so the program waits, and offers it: Enter
starts `(option 'terminal)` with `hubert --terminal SOCKET`, which only
passes bytes and its window's size between that terminal and the program
already running. The program does not start again and keeps its place in
the shell; when it leaves the alternate screen the terminal closes and the
page goes on. Closing the terminal's window, or Ctrl+C at the offer, hangs
the program up. `shell-full-screen` set to `'open` skips the question.
Pagers are not needed on a page that scrolls, so `shell-variables` sets
them to `cat`, and `EDITOR` to this Hubert with `--wait`.

**History** is one file for all pages
(`~/.local/state/hubert/shell-history`, readable by you alone), begun from
`~/.bash_history`. A command that starts with a space is not kept.
**Completion** asks the page's Bash, with the functions bash-completion
gives it. **Places** (`FILE:LINE`) in a finished command's output go to
the list F8 walks, against the folder the command ran in. The view follows
the output only while the cursor is on the screen: who scrolled up to read
stays there.

## Pages: list views from the same pieces

A page is an output buffer whose lines are the view, a buffer keymap whose
plain letters act on the cursor's line, or on every line a cursor or
selection is on (`cursor-lines`): several cursors and selections are the
marks, so a page (and the file browser) needs no marking of its own,
and `output-clear` to draw it again. No list widget: the page is text, so
search, selection, copy and the mouse work on it as on any buffer.

`changes.scm` is the first: a porcelain for git and jj. Each line is the
program's own output (`git status --porcelain=v1`, `jj diff --summary`), so
nothing is translated and a line is parsed back with one regular
expression. State is read synchronously (a pipe from the Scheme thread,
stderr dropped); commit, describe and push run as processes and refresh
the page when they end. Messages are written in Hubert itself:
`GIT_EDITOR`/`JJ_EDITOR` is this binary with `--wait`, which hands the file
to the running Hubert and waits for its window to close. jj has no index,
so its page has no staging; describe and new take its place. Staging
everything is Shift+S, never S on a heading line: a page opened from a
buffer without a file once landed in Hubert's own working folder.

Editing a page is the other primitive: `edit-page!` makes an output buffer
text and gives a keymap of its own (Ctrl+S, Escape) while you edit; on
Ctrl+S the page's procedure gets the old and the new lines and works out
what changed. The jj log is the first: a line per change, keyed by its
change id (stable across rewrites, so a sequence of commands can name
the same changes). Squashes go first, then abandons, describes, bookmarks,
and last the moves: the lines off the longest run still in the old order
are rebased (`-r`, `-A` the line below) from the bottom up. F2 is the
other mode on read-only listings too: it edits (the file browser's names,
the jj log), where in text it jumps.

`compile.scm` is the second: a command's output streams in, and the lines
are kept in Scheme as well, so F8 walks the `file:line[:col]` places
without asking the buffer for its text; a place counts only when the file
exists, which filters out times and URLs. Its prompt uses `'free` pickers
(entries, but the typed text may be the answer: Enter when nothing
matches, Alt+Enter always), the `completing-read` without require-match.

`agenda.scm` is the third: Org headings with a TODO keyword from the
`.org` files under the agenda folders (fd lists them, Scheme parses
them), the page lines mapped back to (file line) in a vector. T and D
rewrite the heading's keyword in the file (refused while an open buffer
has unsaved changes); the open buffer follows through the disk check. It
is the overview across projects too: Schemer's notebooks under `~/chats`
each have a `tasks.org` and an `inbox.org`, so every project's open work
and unread notes are on one page without a new mechanism.

## The vc folder

Version control by the file primitives: jj's state is a folder of plain
files, and renaming, moving, saving and deleting there are the commands
(`vc-folder.scm`, Alt+Shift+G). Reading works with every tool (rg inside
`.vc` finds when a line was written). jj only; the `*changes*` page and the
editable jj log stay, for git and until this has proven itself.

```
.vc/                                   in the project, hidden
  working/                             what changed in the working copy (@)
    app/src/picker.rs.diff             one diff per file, at the file's path
  log/                                 the last 100 changes, newest last
    2026-12-30 1412 Fix the picker/
      .id                              the change id
      message                          the description, the truth
      app/src/picker.rs.diff
      DESIGN.md.diff
  kept/                                what was edited here and jj refused
  .state                               what Hubert wrote last
```

There is no code per gesture. `.state` says what the folder looked like
when Hubert wrote it; after a file operation in `.vc` (hooks
`files-changed`, `file-saved`), when you open it and on F5, `vcf-plan`
compares the disk with it and finds the jj commands that explain the
difference: a diff that is gone here and there with the same text was
moved, one that is nowhere was deleted, a folder with another name was
renamed. Then the folder is written again from what jj says. So it does
not matter which program moved a file; what another program did is only
carried out after a question (Alt+Shift+G shows the list).

- A change's folder name is a label: the date and time the change was made
  (the author's, which stays when jj rebases it), then the first line of
  `message`. Edit `message` and the folder is renamed, with what is open
  from it; rename the folder and the first line changes. The change id in
  `.id` is what counts.
- A diff's path in the folder is the file's path. Where a moved diff lands
  does not matter: its path is in the diff, and Hubert puts it in place
  when it writes the folder again. Moving a folder of diffs moves them all.
- Bookmarks are a line at the end of `message`: `bookmarks: main`.
- The diffs show what is: editing one in place changes nothing (the edit
  goes to `kept/`). Text is changed in the files themselves; F12 in a diff
  goes to that line of the file.

| You do | jj runs |
|---|---|
| make a folder in `log/` (just the message as its name) and move diffs into it | `jj commit -m <paths>` (the new change goes below the working copy; diffs from other changes: `jj new`, then `jj squash`) |
| open a diff, delete hunks, Save As into a change's folder (or a new one) | the same with that part only: Hubert is the "diff editor" jj asks, and applies the patch |
| move a diff from one change's folder to another, or back to `working/` | `jj squash --keep-emptied --from A --into B <path>` |
| delete a working diff (to the trash) | `jj restore <path>` |
| delete a diff in a change | `jj restore --changes-in A <path>` |
| edit `message` and save, or rename the folder | `jj describe` |
| delete a change's folder (to the trash) | `jj abandon` (more than one: after a question) |
| edit the `bookmarks:` line | `jj bookmark set` / `delete` |
| Ctrl+Z in the file browser | `jj op restore` to before the last of these |
| push | a command, not a file operation |

What keeps this from losing anything:

- Before the commands run, what they are about must still be as it was
  shown. A working diff deleted after the file changed again is not
  carried out; the folder is written again and the message says so.
- A folder without `.state`, without `working/` or gone as a whole says
  nothing; it is written again.
- Undo is not `jj undo`: jj's last operation may be the snapshot of an edit
  in your files. Hubert goes back to the operation before its own and then
  restores what you changed since; when jj did anything else meanwhile, it
  declines.
- A file in `.vc` whose text is neither in jj nor used up goes to `kept/`.
- Immutable changes (pushed) are refused by jj, and Hubert says so.

Search: the changes repeat your code, so `.vc` is out of every search
from the project and in every search inside it. Hubert lists `.vc/` in the
repository's `info/exclude`: jj and git never track it, and rg and fd skip
it from the project but search it when started inside `.vc` or given it.
Hubert's project search does the same: inside `.vc` its root is `.vc`, not
the project.

## Project environments

`environment.scm` loads the environment a project describes once and keeps
the variables that differ from Hubert's own, instead of putting `guix shell`
before every command: starting a server or a compile then costs nothing
extra, and nothing in Rust knows about environments (`env NAME=VALUE …`
before the command sets them).

- **Which:** the nearest folder upwards with a file from
  `project-environments` whose program is on `PATH`. That is how a
  repository with a flake and a manifest uses Nix on NixOS and Guix on
  Schemium, and how nothing changes where neither is installed. It is
  looked up from the file, not from the repository's root, as `dev` does;
  compile, which runs in the root, looks from there.
- **Permission:** loading is running the project's code. The answer is
  stored with a SHA-256 of the file (and `flake.lock`), so another version
  asks again. Code the file loads from other files is not tracked. The
  question's first button, the one Enter presses, shows the file: a
  question that appears while you type must not take a stray Enter for a
  yes. `project-environment` has no `#:ai`.
- **When:** an allowed environment loads when a file of the project is
  opened. The question waits for the first need: a file with a language
  server configured, compile, or a shell command. Looking around in a
  project asks nothing.
- **Loading** is a process like any other. Its output goes to
  `*environment*` up to a mark; after it comes `env -0` with newlines and
  NULs swapped, a variable per line. Variables of the loading shell
  itself (`PWD`, `SHLVL`, the `TMPDIR` nix deletes) are left out.
- **Waiting:** `with-environment` takes a procedure and calls it at once or
  later. Later means `later`: an event of the window that asked, through
  the request `(run-hook WINDOW NAME ARG …)`, because an environment is
  shared by windows while processes belong to one. A window that closes
  while it loads ends the loading; whoever else waits starts it again.
- **Changes** are noticed by the file's times: when a file of the project is
  opened, before each use, and on the tick. If the variables differ
  afterwards, the project's language servers start again (hook
  `environment-changed`).
- **Not covered:** `.fhs` projects run in a container, which variables
  cannot describe.

## Language servers

LSP is built like the pages, with one new primitive: a JSON process
(`process-start-json`) whose `Content-Length` framed messages Rust
decodes with serde_json and hands to Scheme as data, guile-json style
(objects alists with symbol keys, arrays vectors, null the symbol `null`),
and encodes the same way back. `lsp.scm` is the client: a server per
(window, project, command), started when you look at a file of its
language and the program is on the project's `PATH` or Hubert's; documents are sent whole (on open,
when the text has rested 400 ms (hook `text-changed`), before a request
when modified, on save; full text is cheap at file sizes people edit).
Positions are negotiated as UTF-32, so columns are characters as everywhere
else in Hubert; for a server that only counts UTF-16 units they are
converted, which costs nothing in a text without characters past U+FFFF. Diagnostics fill `*problems*` as `file:line:col: severity:
message` lines, which `set-places!` hands to F8 like the compile page;
definition is `open-file`, hover a message. Requests from the server get
null (configuration: one null per item).

- **Underlines** are the buffer's marks (`set-marks`,
  core/src/buffer_marks.rs): char ranges moved through every edit, as
  proposals are, so they stay under their words until the server says
  something new. A text opened later gets the ones already known.
- **Edits** from a server go through one request, `edit-text`: a list of
  places and texts, one undo step in an open buffer, else written to the
  file (atomically, as saving does). Completion lets the cursor go to the
  end of its first edit; for the others the cursors stay.
- **Completion** is the picker every other list uses, asked for with
  Ctrl+Space; there is no list that pops up while you type. The answer is
  dropped when the cursor went on meanwhile. Snippets are declined, so
  servers send plain names.
- **Rename** checks that the text is still what the server saw, and asks
  before it changes files that are not open: those have no undo. A rename
  that would move files is refused.

Not yet: code actions (fixes), references, signatures, symbols.

## Kinds and q

`kinds.scm` defines kinds and `q` over the note, file and pass kinds:

```scheme
(q 'note "word" (field 'tags "guix") (since "30d") (sort-by 'changed >) (limit 10))
(define-kind 'name #:paths ... #:fields ...)
```

`search` takes the same as text, "note tag:guix since:30d sort:-changed"
(`parse-query` turns it into q's clauses), for the `*find*` page and later
the shell. A kind also says what open, rename and delete do with a record
(`act`); without it that is the file: open, rename on disk, trash. A kind
whose things are not a file each gives `#:records` (visit: the lines of
`~/history.scm`). page's history is hidden from the agent, as passwords are.

`find-thing` (Alt+F) puts the records of `find-kinds` before the project's
files, which Rust walks. The `*find*` page (`find.scm`) is a page like
`*agenda*`: a line per record, a keymap, the records kept by line.

Records are alists, read with `title`, `tags`, `changed`, `record-path`
and `record-ref`. This is the first q; the machine's shared `(sys kinds)`
library (Schemium's design) should take it over.


Projects are a kind (`project`: the folders under `project-folders` with
`.git` or `.jj`, by last change) and need no key of their own: the folder
search (Ctrl+Shift+O) shows them as its first group through the `dirs`
picker source, and `(q 'project …)` finds them in Scheme. Sites are a kind
too (`site`: a project folder, or one a level down, with a wrangler
config; fields name, title from `SITE_NAME`, domains from routes and
custom domains, project), so `(q 'site)` answers "which sites do I run"
for you and for the agent.
## The agent

The editor side of working with an AI agent is built; the agent process
that talks to a model is [Schemer](https://github.com/mariuswin/schemer), in
its own repository; what is described here is the editor side.

- Commands are its tools. `#:ai 'free` makes a command a tool that runs at
  once, `'ask` one that shows you the real call first; without `#:ai`
  (`'never`) the agent does not know the command exists. `ai.scm` lists the
  tools in a fixed order (so the model's prompt cache keeps working) and
  checks every call itself (`ai-call`): an unknown or `'never` command gets
  the same answer as one that does not exist.
- Built-in tools: `eval-scheme` (short Guile programs in Guile's sandbox,
  with q and the record accessors, 5 s and 50 MB), `read-file` (a buffer
  with your unsaved text, or a file), `propose-edit`, and for the running
  programs (the REPL, below) `look-up-scheme` and `run-scheme`.
- `look-up-scheme` finds names and shows what procedures do and how they are
  defined; it is free, so it refuses variables, whose values may be
  private. `run-scheme` evaluates with all of a program's rights and is
  `'ask`. Evaluation stays on the editor thread. Remote calls and local
  `system`, `system*` and read pipes suspend on Hubert's process hooks.
  `cancel-run-scheme` stops the latest pending child in this window; a
  `sleep` process enforces `run-scheme-timeout` (30 seconds per child).
  The answer waits for the child's exit hook. This stops a remote client,
  not necessarily the computation in the other program. Local children
  get closed input and buffered, newline-normalized text output, not
  interactive or binary pipes. These are bindings in `(guile-user)`, not
  a sandbox: module-qualified primitives, blocking library code and long
  computations can still block the editor.
- The question for an `'ask` command starts on Cancel (it may come while you
  type), shows a program line by line, and characters that are invisible or
  reorder text as escapes. A call too long to check is refused.
- While the agent calls, the pass kind does not exist and nothing under
  `~/pass` is listed.
- Its edits are proposals: in the text and the undo history at once, as one
  step, marked (face `proposal`, the old text struck through below) until
  you answer. You may change it first. Accepting drops the marks, so one
  undo takes the change back; rejecting puts the old text back.
  In a rendered table the old rows stand below the new ones, in the
  table's columns (only the cells the change touches); the table is not
  aligned in the text while a proposal in it waits.
  `accept-proposal`, `reject-proposal`, `next-proposal`; the
  `proposal-answered` hook tells the agent what you did.
- An edit of a file of Scheme that would give the agent more to do (a new
  `#:ai`, another level, a `register-command!`) is asked for in a dialog of
  its own, by the command's name, before it becomes a proposal. It is a
  help for the eye, not a wall: Scheme code can do anything once you
  accept it.
- The agent's cursor shows where it reads or writes, in its own colour
  (`agent-cursor`), moved through edits.

## Services

Heavy work runs on background threads and reports back to the UI thread.

- Syntax: tree-sitter through helix-core's syntax layer, reparsed
  incrementally on its own worker thread.
- Search: content and project search stream from `rg` and `fd` (above).
- Files: open and save on background threads, atomic writes (temp file,
  then rename).
- *Planned:* file watching, encoding detection.

## Planned: large-file mode

Files above a threshold (default 256 MB) open in large-file mode: memory
mapped, a line index built in background chunks, the first screen shown
before indexing finishes, edits in a piece table over the mapped file,
tree-sitter, styling, objects, LSP and soft wrap turned off, search
streaming over the mapped bytes, lines over 10,000 characters laid out
lazily. Open question: helix-core runs on ropey, so either large-file
buffers get an adapter that loads chunks into ropes on demand, or they use
a reduced editing model. Decide after the milestone 6 benchmarks.

## Self-documentation

Hubert describes itself from what it runs with: `help.scm` reads the
registries of `core.scm` (commands, options, keymaps, hooks) and Guile's
procedures, so `init.scm` and packages are described like the built-in
parts, and nothing is written down twice.

- `describe-key` (F1) sends the request `read-key`: the UI thread gives the
  next key, or sequence, to Scheme instead of running it, with the focus and
  the page it was pressed on. Scheme lists every keymap searched there that
  binds the key: the first one runs, the others are what it hides. In a
  picker the answer is a message, since a page would close it.
- `describe` (Shift+F1) picks from everything with a description;
  `describe-keys` (Ctrl+F1) shows the keymaps active here as tables.
- The answers are Markdown on the `*help*` page, an output buffer with a
  keymap: Enter follows the name at the cursor, Backspace goes back. A name
  that is several things (a command and its procedure) is described as each.
- Source is found as `,source` does (The REPL, below).
- A hook is declared with `define-hook!` (what it is for, what its
  procedures get); an option keeps its default beside its value.
- `recent-commands` shows the last hundred commands and their times.
  Built-ins that Rust runs have no time: nothing waits for them.

*Planned:* faces (which one is at the cursor, and why), an inspector
(buffers, views, styled ranges, objects, queue depths, frame times).

## The REPL

`repl.scm` is one session type with two ends: the `*repl*` page (built as
the shell page is) and `hubert --repl`, which joins the socket `hubert
FILE` uses. A line typed there is the hook `repl-input` for the window you
look at, the answer the request `(repl-send CONNECTION TEXT)`; a thread per
connection writes it, so a client that does not read never holds up the UI
thread.

- Not Guile's own server (`(system repl coop-server)`): it wants to be
  polled, while Hubert's Scheme thread sleeps until an event comes. As an
  event an expression gets what commands get: it may wait for a picker,
  Escape or Ctrl+C stops it, new keys are published after it. The price is
  that Geiser cannot connect.
- The built-in files are compiled as a module that is not declarative.
  Otherwise Guile's compiler inlines calls between them, and redefining a
  function (here or in `init.scm`) does nothing to its built-in callers;
  `script::tests` checks it.
- What an expression prints comes when it ends, before its value.
- `,source` finds a compiled procedure by the file and line the compiler
  kept. The text of the built-in files is in the binary, since the folder
  they were compiled in is gone on a machine that installed a package. What
  you typed is remembered with its value; `init.scm` is searched for the
  name.
- `,to NAME` (option `repl-programs`) sends expressions elsewhere: one
  process per expression, its output the answer. Hubert knows no protocol
  and holds no connection; the command does (Schemium's `schemium repl`).
  The prompt, history and the waiting are the same session's.
- `(in 'NAME EXPRESSION ...)` gives an expression the value from there. It
  sends a form that prints the value as data, and suspends the event as a
  picker does until the process ends, so Hubert goes on. Each program keeps
  its own process: one that crashes or loops does not take the others
  along. Ctrl+C stops the process there and drops the rest here.

## Plugins

v1 supports Guile packages: modules with commands, keymaps and faces, with
the same power as built-in features. Later, and only if a real need
appears: native Rust modules for hot paths (cdylib crates with an
`extern "C"` interface, loaded through Guile's FFI, given a versioned host
API table, never unloaded) and WASM modules for untrusted plugins.

## Build, packaging and tooling

- A Cargo workspace (core, render, guile-sys, guile, app, media) plus the
  `scheme/` tree.
- Pinned: GPUI 0.3.0 (`gpui` and its Linux backend `gpui_platform`, both
  `=0.3.0`; rendering through wgpu and Vulkan), helix-core by tag, Rust
  1.100.1 (`rust-toolchain.toml`; GPUI tracks the latest stable Rust).
- Dev shell: a Nix flake (`flake.nix`), because the development machine
  runs NixOS: Rust through rust-overlay, Guile, GStreamer, tree-sitter,
  pkg-config, the Wayland, X11 and Vulkan libraries, and `HELIX_RUNTIME`
  pointing at nixpkgs' helix 25.07.1 runtime. `manifest.scm` lists the
  Guix equivalents and is untested.
- Guix package: in [Schemium](https://github.com/mariuswin/schemium)'s
  `my/packages.scm` (Rust 1.100 built from Guix's 1.98, the crates, and the
  tree-sitter grammars of helix's `languages.toml`).
- CI: fmt, build, clippy and tests in the Nix dev shell on every push
  (`.github/workflows/ci.yml`).
- Tests: Rust unit tests; the Scheme tests (`scheme/tests/run.scm`) and
  `script::tests` drive the real Scheme thread under `cargo test`.
  *Planned:* golden-image rendering tests.
- Benchmark: scrolling at 4K runs in a nested headless sway with a
  3840×2160 @ 120 Hz output (`bench/scroll-4k-headless.sh`); that checks
  the CPU cost per frame and the frame rate GPUI presents, not scan-out on
  real hardware. `--bench-scroll` turns off GPUI's throttling of inactive
  windows. *Planned:* a run on a real 4K/120 Hz monitor, opening a 1 GB
  log, typing at 120 Hz.

## Milestones

The riskiest piece, the proportional layout engine, came first; each
milestone ends with something usable.

| | Milestone | State |
|---|---|---|
| 1 | Core and view: buffers, GPUI window, proportional text, CUA keys, open and save; a 100,000-line file scrolls at 120 Hz at 4K | Done |
| 2 | Styling: faces, styled ranges, mixed sizes, variable line heights, tree-sitter highlights | Done |
| 3 | Guile: embedding, the boundary, commands and keymaps in Scheme, physical keys | Done |
| 4 | Self-documentation: describe commands, apropos, command log, REPL server | Done but for faces and the inspector |
| 5 | Images: inline and block objects; Markdown and Org image rules | Done, with formulas and tables |
| 6 | Services and big files: LSP, project search, large-file mode with benchmarks | Project search and LSP done; large files open |
| 7 | Video: GStreamer element and frame-upload measurements | Open |
| 8 | Modal editing: a modal keymap package | Open |

Beyond the milestones, built: searches and the file browser, the paper
flavour, processes and output buffers, kinds and q, the editor side of the
agent, one process with many windows, the shell page.

## Risks

| Risk | Impact | Mitigation |
|---|---|---|
| GPUI breaking changes (pre-1.0) | Rework in the view layer | Pinned version; the layout engine is behind `TextShaper` |
| helix-core API churn | Merge work on every update | Pinned tag; vendor it if updates cost too much |
| Patches to GPUI (physical keys, keymap order) | Maintaining a vendored backend | About twenty lines; offer them upstream |
| Video frame upload at 4K | Dropped frames | Measure in milestone 7; fall back to lower-resolution decoding |
| Guile GC pauses on a large heap | Delayed commands (rendering unaffected) | Keep the Guile heap small; bulk data stays in Rust |
| Guile slower than Chez for Scheme logic | Slower Scheme commands | Hot paths in Rust; keys bound to built-ins skip Scheme |
| Large-file editing vs helix-core | Two buffer kinds to maintain | Decide after the milestone 6 benchmarks |
