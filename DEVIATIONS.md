# Deviations from ARCHITECTURE.md

Where milestone 1 differs from the spec, and why. Items that are simply
scheduled for later milestones are listed at the end.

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
   What already holds in milestone 1: buffers publish immutable snapshots
   (`Buffer::snapshot`), file reads and writes run on background threads,
   and the UI never waits on disk.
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
11. **Fonts are chosen in Rust.** There are no faces yet (milestone 2), so
    the editor uses one font: `--font`, or the first installed of a list of
    common sans-serif families. Line height is 1.45× the font size.
12. **"Behind its own trait".** The risk table says to keep the editor
    element behind its own trait. The layout engine talks to GPUI only
    through the `TextShaper` trait (`render/src/layout.rs`); the
    GPUI-specific code is `gpui_shaper.rs`, `element.rs` and `editor.rs`.

## Input

13. **Keys are matched through GPUI's layout-dependent keystrokes.**
    Physical key positions need the GPUI patch planned for milestone 3, so
    Ctrl+Z is currently the key labelled Z on the active layout.
14. **CUA keys beyond the spec's list.** The spec names Ctrl+C/V/X/Z and
    Shift+arrows. Milestone 1 also binds the other usual CUA keys: Ctrl+Y
    and Ctrl+Shift+Z (redo), Ctrl+A, Ctrl+Left/Right, Ctrl+Home/End,
    Ctrl+Insert, Shift+Insert, Shift+Delete, Tab, and Ctrl+O, Ctrl+S,
    Ctrl+Shift+S, Ctrl+Q.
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

- Faces, styled ranges, mixed sizes, variable line heights, tree-sitter
  (milestone 2). The layout code already stores a height per line and
  per row, and the cache key includes a style hash.
- Guile embedding, the C interface, keymaps in Scheme, physical keys
  (milestone 3); `guile-sys/`, `guile/` and `scheme/` are placeholders.
- Golden-image rendering tests and SRFI-64 Scheme tests.
- Commands for adding cursors (Ctrl+D, add cursor above or below, split
  selection into lines). Every command already acts on every selection
  range.
- File watching, encoding detection, large-file mode, search, LSP.
