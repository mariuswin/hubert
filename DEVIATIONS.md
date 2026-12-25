# Deviations from ARCHITECTURE.md

Where milestones 1 and 2 differ from the spec, and why, plus the additions
requested beyond it. Items that are simply scheduled for later milestones
are listed at the end.

## Build and tooling

1. **Dev shell is a Nix flake, not `guix shell -m manifest.scm`.** The
   development machine runs NixOS without Guix. `flake.nix` provides Rust,
   Guile 3, GStreamer, tree-sitter, pkg-config and the Wayland, X11 and
   Vulkan libraries. `manifest.scm` exists with the equivalent package list
   but has not been tested.
2. **CI runs in the Nix dev shell, not inside `guix shell`**
   (`.github/workflows/ci.yml`: fmt, build, clippy, test on every push).
3. **Rust is pinned to 1.100.1 through rust-overlay** (`rust-toolchain.toml`).
   GPUI 0.3.0 needs a newer Rust than nixpkgs ships (1.99.1 when this was
   written); GPUI tracks the latest stable release.
4. **GPUI 0.3.0 comes as two crates.** The Linux backend is in
   `gpui_platform`, pinned to `=0.3.0` like `gpui`. Rendering goes through
   wgpu (Vulkan).
5. **No Guix package yet.** The spec's Guix package (binary, compiled
   Scheme modules, grammars) has nothing to package until there are Scheme
   modules and grammars.

## Text core

6. **Only UTF-8 files (with or without BOM).** Other encodings are refused
   with an error instead of being guessed, so saving can never corrupt a
   file. Encoding detection is in the spec's Services section.
7. **The core runs on the main thread.** The spec's separate core thread,
   Guile thread and queues arrive with the Guile embedding (milestone 3).
   What already holds: buffers publish immutable snapshots
   (`Buffer::snapshot`), file reads and writes run on background threads,
   tree-sitter parses on its own worker thread, and the UI never waits on
   disk or the parser.
8. **Undo grouping.** Consecutive typing, Backspace or Delete within one
   second and without cursor motion in between form one undo step, as in
   other CUA editors. The spec does not say how undo steps are grouped.

## Layout and rendering

9. **Height index implementation.** The sum tree of line heights is
   two-level: chunks of up to 512 heights, with a Fenwick tree over chunk
   sums. Lookups and updates are O(log n); splices rebuild the Fenwick
   tree in O(n / 512).
10. **Left-to-right text only.** Wrapping and hit-testing assume glyph x
    grows with the byte offset. Right-to-left and bidirectional text render,
    but cursor placement in them is wrong.
11. **Fonts and faces are defined in Rust.** The spec defines faces in
    Guile; until milestone 3 a built-in light theme (`render/src/theme.rs`)
    does. The default face uses `--font` or the first installed of a list of
    sans-serif families, code spans the first installed monospace family.
    Row height is 1.45× the font size of the tallest piece in the row.
12. **"Behind its own trait".** The risk table says to keep the editor
    element behind its own trait. The layout engine talks to GPUI only
    through the `TextShaper` trait (`render/src/layout.rs`); the
    GPUI-specific code is `gpui_shaper.rs`, `element.rs` and `editor.rs`.

## Input

13. **Keys are matched through GPUI's layout-dependent keystrokes.**
    Physical key positions need the GPUI patch planned for milestone 3, so
    Ctrl+Z is currently the key labelled Z on the active layout.
14. **CUA keys beyond the spec's list.** The spec names Ctrl+C/V/X/Z and
    Shift+arrows. Hubert also binds the other usual CUA keys: Ctrl+Y and
    Ctrl+Shift+Z (redo), Ctrl+A, Ctrl+Left/Right, Ctrl+Home/End,
    Ctrl+Insert, Shift+Insert, Shift+Delete, Tab, Ctrl+S, Ctrl+Shift+S,
    Ctrl+W (close buffer) and Ctrl+Q. Since the search commands arrived
    (see below), Ctrl+O searches files below the current folder as in the
    user's Emacs setup; the portal Open dialog moved to the command palette
    and Alt+M F F.
15. **A keyboard-usable confirmation dialog.** GPUI's fallback dialog on
    Linux works only with the mouse, so Hubert installs its own
    (`app/src/prompt.rs`): Enter, Tab/arrows, Escape.

## Benchmark

16. **Measured on a virtual 4K/120 Hz output, not on a 4K/120 Hz display.**
    The development machine has only a 1080p 60 Hz panel. The benchmark
    runs in a nested headless sway with a 3840x2160 @ 120 Hz output
    (`bench/scroll-4k-headless.sh`). That checks the editor's CPU cost per
    frame and the frame rate GPUI can present at 4K, but not scan-out on
    real hardware. It still needs a run on a real 4K/120 Hz monitor.
17. **GPUI's frame throttling is off in benchmark mode.** GPUI limits
    windows to about 30 fps while inactive or in low-power mode, and the
    nested window never becomes active. `--bench-scroll` turns those limits
    off; normal runs keep GPUI's defaults.
18. **Spec benchmarks not yet built**: open a 1 GB log (milestone 6) and
    type at 120 Hz. Only "scroll at 4K" exists.

## Styling (milestone 2)

20. **Markdown and Org sizes come from tree-sitter scopes.** The spec has
    mode rules written in Guile set heading sizes. Until Guile exists, the
    built-in theme gives helix's `markup.heading.N` scopes their sizes
    (1.6×, 1.4×, 1.25×, 1.15×, 1.05×, 1×), which also shows mixed sizes and
    variable line heights working.
21. **Styled-range storage is a sorted vector, not a tree.** Ranges are
    sorted by start with a running maximum of their ends, so an overlap
    query is a binary search plus a short scan. Adding ranges and mapping
    them through an edit are O(n); n stays small because tree-sitter ranges
    are kept only for the visible region (next item).
22. **Highlights cover the visible region plus two screens.** After each
    frame the editor asks the worker for that window and replaces the
    previous batch. Lines scrolled far away from it show without
    highlighting for a frame or two until the next batch arrives, which is
    the spec's "layout uses what is ready".
23. **One highlight per span.** Where tree-sitter captures nest, the
    innermost capture's face is used; helix layers all of them.
24. **Grammars come from helix's runtime.** Hubert uses helix-core's syntax
    layer, which loads compiled grammars and queries from
    `$HELIX_RUNTIME`. The dev shell points it at nixpkgs' helix 25.07.1
    runtime; there is no Hubert grammar package yet.

## Additions requested beyond the spec: searches and file browser

The user asked for a file browser as a text buffer (like dired) and the
search commands of their Emacs setup (vertico, orderless, consult,
consult-dir, zoxide, fzf). The spec lists project search under Services
(milestone 6) and has no file browser. Like the CUA keys, all of it is
hard-coded in Rust until milestone 3 moves commands and keymaps into
Scheme; the parts that stay in Rust (matching, directory walks, content
search, file operations) are the primitives those Scheme commands will
call.

25. **fzf matching runs in process** with nucleo (the matcher helix uses)
    instead of piping candidates through the `fzf` binary. It accepts
    fzf's syntax, including `a | b`, and ranks by score, then length.
    nucleo 0.3 finds no case-sensitive `^`, `$` or exact matches, so those
    terms match case-insensitively and are checked against the text
    afterwards.
26. **fd and ripgrep are libraries, not programs.** File and folder lists
    use the `ignore` crate and content search uses `grep-searcher`, both
    from ripgrep, with the same defaults (hidden and git-ignored files
    skipped, binary files skipped). Ctrl+O lists every file (up to 50,000)
    and filters in the picker, like the fuzzy mode of the Emacs setup,
    instead of passing part of the input to fd.
27. **zoxide is a program.** Hubert reads `zoxide query --list` and runs
    `zoxide add` for every visited folder, so it shares the shell's
    database. It uses the `zoxide` on `PATH` (not one from the dev shell,
    whose version may read a different database).
28. **Hubert keeps its own recent-files list** in
    `$XDG_STATE_HOME/hubert/recent-files` (300 entries), not Emacs's
    recentf file.
29. **Short lists filter on the UI thread, long ones in the background.**
    Up to 5,000 candidates are filtered synchronously per keystroke (well
    under a millisecond). Longer lists are split into chunks and filtered in
    parallel on background threads; the list keeps showing the previous
    result until the new one arrives, and keystrokes typed meanwhile are
    coalesced into one job. Measured: 50k candidates in 2.4 ms (orderless)
    / 6.9 ms (fuzzy), 500k in 12 / 77 ms.
30. **Not carried over from the Emacs setup:** embark actions and the
    wgrep export-and-edit workflow, preview buffers (Alt+. opens the file
    for real), narrowing keys, editing the path in a find-file prompt,
    dirvish icons and git columns, the side bar, opening in another window
    (no split windows yet), and the dispatch menu on `?` (the command
    palette lists the commands instead).

## Planned deviations (decided, not yet built)

19. **Keys bound to built-in commands skip the Guile thread (milestone 3).**
    The spec sends every key event through the Guile dispatcher. Then a
    package that keeps the Guile thread busy (a hook, a timer, an LSP
    handler, a slow fiber) delays typing even though rendering keeps
    going. Instead:
    - Guile still owns keymaps. Whenever the keymap stack or the editor
      state layer changes, it publishes a read-only copy to Rust.
    - Rust looks every key up in that copy, including prefix sequences.
      Typed text from the input method goes the same way.
    - When the key resolves to a built-in Rust primitive (insert text,
      cursor motion, selection, delete, undo, clipboard), the core thread
      runs it directly. Guile is told afterwards, so its after-edit and
      after-command hooks still run, asynchronously.
    - When the key resolves to a Scheme command, or the copy is stale, the
      event goes into the Guile queue as the spec describes.
    - Keys keep their order. While an earlier key event is still waiting
      in the Guile queue or its command is running, later keys queue
      behind it rather than overtaking it. A key can therefore only be
      delayed by a command the user invoked, never by background Scheme
      work.
    - Rebinding a key to a Scheme command, or attaching a synchronous hook
      to it, sends that key through Guile again. Nothing is lost in
      programmability.
    - Test: typing stays within one frame while Scheme runs a busy loop in
      a fiber or a timer.

## Scheduled for later milestones (not deviations)

- Guile embedding, the C interface, keymaps in Scheme, physical keys
  (milestone 3); `guile-sys/`, `guile/` and `scheme/` are placeholders.
- Golden-image rendering tests and SRFI-64 Scheme tests.
- Commands for adding cursors (Ctrl+D, add cursor above or below, split
  selection into lines). Every command already acts on every selection
  range.
- File watching, encoding detection, large-file mode, LSP.
- Block objects and inline objects in the layout (milestone 5); rows
  already have their own heights and baselines.
