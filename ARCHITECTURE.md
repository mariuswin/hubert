# Hubert — GUI text editor: architecture spec

Dec 17, 2026 @Marius

## Goals and requirements

The editor is a native GUI text editor, programmable in Guile Scheme, that stays smooth on 4K displays and with multi-GB files. Each requirement maps to one part of the design.

| Requirement | How the design meets it | Section |
|---|---|---|
| Real GUI, not a terminal | GPUI window with a custom editor element; no character grid anywhere | Layout and rendering |
| Proportional fonts | Shaped text and x-offset layout; no column assumptions | Layout and rendering |
| Mixed font sizes and styles | Styled ranges computed by modes; variable line heights | Styling layer |
| Inline images | Inline and block objects anchored to buffer positions | Inline media |
| Inline video | GStreamer decoding into textures, visible items only | Inline media |
| Physical key codes | xkb keycodes passed through to keymaps | Input and keymaps |
| Smooth 4K at high refresh rates | GPU rendering, viewport-only layout, render thread never waits | Layout and rendering |
| Cross-platform | Linux first; portable boundaries so macOS can follow | Scope and principles |
| Modal editing | Optional keymap packages over a CUA default | Input and keymaps |
| Full programmability | Guile defines commands, modes, keymaps, hooks and options | Extension layer |
| Large files | Rope storage; memory-mapped large-file mode with a lazy line index | Large-file mode |
| Multiple cursors | Selection sets from helix-core; every command acts on all selections | Text core |
| Self-documenting | Registry with docstrings, source locations and describe commands | Self-documentation |

## Scope and principles

The editor is called Hubert. Version 1 targets Linux (Wayland and X11) only; macOS support follows after v1, so every interface stays portable.

- Files are plain text. Styling and media are derived at display time by modes and never saved into the file.
- Rust owns the process, the main thread, all data and the hot paths. Guile owns behaviour: everything a user might want to change.
- CUA keys are the default (Ctrl+C/V/X/Z, Shift+arrows). Vim- and Kakoune-style modal editing are optional packages.
- The render thread never waits on Guile, disk or network.
- The Rust–Guile boundary is a small C interface, so the extension language could be replaced later.

Non-goals for v1: Windows and macOS builds, rich documents saved with formatting, collaborative editing, a terminal UI.

## System overview

Four kinds of threads split the work: one owns state, one draws, one runs Scheme, and a pool does heavy jobs. They share only immutable snapshots and talk through queues.

```
[widget]
```

One keypress end to end: GPUI receives the physical key and any text, the event goes into the queue, the Guile dispatcher finds the command in the keymap stack, the command sends an edit request, the core thread applies a transaction and publishes a snapshot, and the main thread re-lays out only the changed lines and paints.

## Text core

The core uses helix-core directly, on top of ropey, pinned to a release tag as a git dependency.

Used from helix-core:

- Selection and Range: a set of ranges with one primary. Zero-width ranges are plain cursors, which CUA needs.
- Transaction and ChangeSet: every edit is one change set applied to all selections. Position mapping moves selections, styled ranges and media anchors through edits.
- History: undo tree, including undo by time.
- Text objects and the tree-sitter syntax integration.

Not used: the visual-position, doc-formatter and text-annotation code. It assumes a character grid; the layout engine replaces it.

Buffer model:

- A buffer holds a rope, one selection set per view, its history and metadata (path, encoding, line endings, active modes).
- Each applied transaction publishes an immutable snapshot (rope clones are cheap). Workers and Guile read snapshots; only the core thread mutates.
- Commands are mode-agnostic primitives (move, extend, insert, delete, replace), each applied to every selection.
- Multiple cursors: add cursor above or below, add next match (Ctrl+D), split selection into lines, select all matches.

helix-core is not a stable public library. If updates cost too much, vendor it; MPL-2.0 allows that with file-level source disclosure.

## Styling layer

Styling is a separate layer of styled ranges over the rope, like Emacs text properties. The text itself never holds formatting.

- Face: font family, size, weight, slant, foreground, background, underline, strikethrough. Faces are named and defined in Guile (heading-1, comment, link).
- Styled range: start, end, face, priority, owner (the mode or plugin that set it).
- Storage: an interval tree per buffer. Edits move ranges through ChangeSet position mapping; ranges that shrink to zero width are dropped.
- Sources: tree-sitter highlights (Rust fast path), mode rules written in Guile (Markdown headings at 1.6× size, Org levels), plugins.
- Merging: higher priority wins per attribute. Unset attributes fall through to lower layers, then to the default face.
- Timing: Guile computes styles for the visible region plus a margin from a snapshot and sends them back as one batch. Layout keeps the previous styles until the batch arrives, so typing never waits.

## Inline media

Images and video are display objects anchored to buffer positions. The file keeps only the text that refers to them, such as a Markdown image link or an Org file link.

- Inline object: sits inside a line at a position, like a large glyph. The line grows to its height.
- Block object: sits between lines, anchored after a line, at its natural width up to the text width.

Modes create objects from Guile, for example `(add-block-image! buf pos path #:max-width 600)`. Objects move through edits like styled ranges and disappear when their anchor text is deleted.

Images:

- Decoded on the worker pool with the image crate (PNG, JPEG, WebP, first frame of GIF) and resvg for SVG.
- Downscaled to display size times the scale factor before upload. Textures are cached by path, modification time and size, under an LRU memory cap.
- Loaded only within the viewport plus one screen. Placeholders of the known size keep the layout stable while loading.

Video:

- Decoded with GStreamer on a worker thread (playbin into an appsink delivering RGBA frames).
- Frames are uploaded as textures. Only visible videos play; the rest pause on a poster frame.
- Play, pause, seek and mute are Guile commands bound to keys and clicks.
- GPUI has no video element as far as known, so this is a custom element. Frame-upload cost at 4K is measured early in milestone 7.

Large-file mode turns all media off.

## Layout and rendering

The editor view is a custom GPUI element that lays out only visible lines and redraws only what changed, within an 8.3 ms frame at 120 Hz.

- Shaping: GPUI’s text system (cosmic-text on Linux) shapes each line as runs of one face each. Font fallback and ligatures come from it.
- Line cache: per visible line, the shaped runs, glyph x-offsets, line height, baseline and inline-object boxes. Keyed by line content hash, style hash and wrap width; only edited or restyled lines are invalidated.
- Variable heights: line height = the tallest face or inline object on the line. Block objects add their height below their anchor line.
- Height index: a sum tree of line heights maps y-position to line for scrolling and the scrollbar. Lines not yet laid out use an estimate.
- Soft wrap: by pixel width, not by columns.
- Cursor motion and hit-testing: by x-position. Up and down keep a goal x, not a goal column.
- Async inputs: styles, syntax and decoded media arrive from other threads. Layout uses what is ready and never waits.
- Cheap repaints: cursor blink and selection changes repaint without reshaping.
- HiDPI: layout in logical pixels; glyph atlas and image textures at device scale.

## Input and keymaps

Shortcuts bind to physical key positions, while typed text still goes through the input method.

- Physical keys: on Linux the xkb keycode is the physical key. GPUI’s Linux backend is patched to pass it with every key event.
- Key names: bindings use explicit position names from the W3C KeyboardEvent.code standard, such as "Ctrl+KeyZ"; sequences are space-separated ("Ctrl+KeyX Ctrl+KeyS"). Ctrl+KeyZ stays in the same place on QWERTZ or Dvorak. describe-key and help buffers show each position with its label on the current layout, for example “Ctrl+KeyZ (labelled Y on QWERTZ)”.
- Text input: characters, dead keys and IME composition come through GPUI’s text input path. They are inserted as text and never matched against keymaps.
- Layout-aware bindings: a binding can opt into matching the produced character instead, for punctuation-heavy keys.
- Keymaps are Guile data: a keymap maps key sequences to commands or to prefix keymaps.
- Lookup order: a stack of active keymaps (minor modes, major mode, editor-state layer, global). The first match wins.
- CUA by default: the default global keymap is a CUA package.
- Modal as packages: a vim-like or Kakoune-like package adds state layers (normal, insert, select) and a state variable. Switching state swaps the layer.
- Latency target: from key press to painted change in under one frame.

## Extension layer (Guile)

Guile 3 is embedded in the Rust process and defines all editor behaviour; Rust provides the primitives it calls.

- Commands: `(define-command (delete-line) "Delete the current line in every selection." ...)`. Each is registered with its name, docstring, interactive arguments and source location.
- Options: typed variables with defaults, docstrings and change hooks (`define-option`), global or buffer-local.
- Modes: one major mode per buffer, chosen by file type, plus toggleable minor modes. Each mode brings keymaps, faces, styling rules, media rules and hooks.
- Hooks: before and after edit, open, save, mode change, focus, idle.
- Async: long work runs in Guile Fibers on the Guile thread. Commands that wait (LSP results, prompts) suspend through delimited continuations instead of blocking.
- Packages: Guile modules loaded from a user directory and from Guix profiles. User config lives in `~/.config/hubert/init.scm`.
- Errors: a failing command is caught, logged with its backtrace and shown in the message area. The editor keeps running.
- Slow commands: anything over 50 ms on the Guile thread is flagged in the command log. Rendering continues regardless.

## Rust–Guile boundary

Rust and Guile talk through a small, versioned C interface and two queues. No Rust pointer or unprotected Guile value ever crosses it.

- Rust to Guile: events (keys, mouse, resize, file changes, LSP messages, timers) go into a queue that the Guile thread drains.
- Guile to Rust: primitives registered with `scm_c_define_gsubr` send requests to the core thread: edit a buffer, query a snapshot, create a view, add styled ranges, add a media object. Snapshot reads are answered directly.
- Handles: buffers, views, windows and objects are opaque integer IDs. A stale ID returns an error, never a crash.
- Strings and positions: strings are copied as UTF-8 both ways. Positions are character indices, ropey’s unit.
- Garbage collection: Guile’s collector does not scan Rust memory. A Guile value Rust must keep (a callback, a closure) lives in a Guile-side table keyed by ID, or is protected with `scm_gc_protect_object` and released explicitly.
- Threads: only threads registered through `scm_with_guile` touch Guile; by default that is the Guile thread alone.
- Errors: every exported Rust function catches panics with `catch_unwind`. The dispatcher catches Guile exceptions.
- Bindings: generated with bindgen from the libguile headers and wrapped in a thin safe Rust layer.

## Self-documentation

Every command, option, face, keymap, hook and mode is a registry entry the editor can describe about itself.

- Entry fields: name, kind, docstring, source file and line, package, current value (for options), bound keys (for commands). A reverse index from command to keys updates whenever a keymap changes.
- describe-key: press a key to see the command it runs in the current context, which keymap layer matched, and the command’s docs.
- describe-command, describe-option, describe-face, describe-mode: docs, current value, where it is defined, jump to source.
- apropos: fuzzy search across all entries and docstrings.
- Command log: the last key presses and the commands they ran, with timings.
- Inspector: a live view of buffers, views, the active keymap stack, modes, styled ranges at the cursor, media objects, queue depths and frame times.
- REPL: a Guile REPL server on a local socket (Geiser-compatible) plus an in-editor REPL buffer. A redefined command takes effect immediately.
- Help buffers are ordinary editor buffers with clickable links.

## Services

Heavy work runs on a worker pool and reports back through the core thread.

- Syntax: tree-sitter through helix-core’s syntax layer, reparsed incrementally after each transaction. Highlights feed the styling layer; grammars load at runtime.
- Search: streaming regex over rope chunks, as Helix does with regex-cursor. Project search uses ripgrep’s grep-searcher and ignore crates and streams results into a results buffer.
- LSP: a client on lsp-types with async I/O. Diagnostics become styled ranges and margin markers; completion and hover UIs are defined in Guile over results from the core.
- Files: async open and save, encoding detection, atomic writes (write to a temp file, then rename), file watching with notify. External changes prompt or auto-reload, per option.

## Large-file mode

Files above a threshold (default 256 MB, configurable) open in large-file mode, which keeps scrolling and search smooth by turning off whole-file features.

- Loading: the file is memory-mapped. A line index is built in background chunks, and the first screen shows before indexing finishes.
- Editing: edits go into a piece table over the mapped file (original plus added text). Saving streams the result to a temp file and renames it.
- Turned off: tree-sitter, mode styling, inline media, LSP and soft wrap. Each can be re-enabled per file.
- Search: streams over the mapped bytes on the worker pool; results appear as they are found.
- Long lines: lines over 10,000 characters are laid out lazily in segments around the viewport.

Open question: helix-core selections and transactions run on ropey. Either large-file buffers get an adapter that loads chunks into ropes on demand, or they use a reduced editing model. Decide after the milestone 6 benchmarks.

## Plugins

Hubert v1 supports one kind of plugin: Guile packages. Native and WASM plugins come after v1, and only if a real need appears.

- Guile packages (v1): modules with commands, modes, keymaps and faces. They have the same power as built-in features and load and reload at runtime.
- Native Rust modules (later, hot paths only): cdylib crates exposing an `extern "C"` interface, since Rust has no stable ABI between compiler versions. A Guile package loads them through Guile’s FFI and hands them the host API table, which starts with its size and version and only ever gains functions at the end. Panics are caught at the boundary, modules hold IDs rather than pointers, and they are never unloaded.
- WASM (later, untrusted): wasmtime-hosted modules for shareable third-party plugins, sandboxed, with a narrower API.

## Build, packaging and tooling

The project builds with cargo and ships as a Guix package; Guix also provides the development environment.

- Repository: a Cargo workspace (core, render, guile-sys, guile, app) plus a `scheme/` tree of Guile modules.
- Pinned dependencies: GPUI by exact version, helix-core by git tag, tree-sitter grammars by commit.
- Dev shell: `guix shell -m manifest.scm` provides Rust, Guile 3, GStreamer, tree-sitter, pkg-config and the Wayland and X11 libraries.
- Guix package: builds the Rust binary, compiles the Scheme modules to `.go` files and installs the grammars.
- Tests: Rust unit tests for core and layout, golden-image tests for rendering, SRFI-64 tests in Scheme for commands and keymaps.
- Benchmarks: open a 1 GB log, type at 120 Hz, scroll at 4K. Run on every release.
- CI: build and test inside `guix shell` on every push.

## Milestones

The riskiest piece, the proportional layout engine, comes first; each milestone ends with something usable.

1. Core and view: helix-core buffers, GPUI window, proportional text, CUA keys hard-coded, open and save. Done when a 100,000-line file scrolls at 120 Hz on a 4K display.
2. Styling: faces, styled ranges, mixed font sizes, variable line heights, tree-sitter highlights.
3. Guile: embedding, queues and the C interface. Commands and keymaps move into Scheme; the physical-key patch lands.
4. Self-documentation: registry, describe commands, apropos, command log, REPL server.
5. Images: inline and block objects; Markdown and Org image modes.
6. Services and big files: LSP, project search, large-file mode with benchmarks.
7. Video: GStreamer element and frame-upload measurements.
8. Modal editing: a modal keymap package.

## Risks and open questions

The largest risk is the proportional layout engine, which is why it comes first.

| Risk | Impact | Mitigation |
|---|---|---|
| Proportional layout engine complexity | Largest single work item; schedule risk | Build it in milestone 1, with benchmarks |
| GPUI breaking changes (pre-1.0) | Rework in the view layer | Pin the exact version; keep the editor element behind its own trait |
| helix-core API churn | Merge work on every update | Pin a tag; vendor it if updates cost too much |
| Physical-key patch to GPUI | Maintaining a fork | Keep the patch small and offer it upstream |
| Video frame upload at 4K | Dropped frames | Measure in milestone 7; fall back to lower-resolution decoding |
| Guile GC pauses on a large heap | Delayed commands (rendering unaffected) | Keep the Guile heap small; bulk data stays in Rust |
| Large-file editing vs helix-core | Two buffer kinds to maintain | Decide after the milestone 6 benchmarks |
