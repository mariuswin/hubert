# Deviations from ARCHITECTURE.md

Where milestones 1 to 3 differ from the spec, and why, plus the additions
requested beyond it. Items that are simply scheduled for later milestones
are listed at the end.

## Build and tooling

1. **Dev shell is a Nix flake, not `guix shell -m manifest.scm`.** The
   development machine runs NixOS without Guix. `flake.nix` provides Rust,
   Guile, GStreamer, tree-sitter, pkg-config and the Wayland, X11 and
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
   Scheme modules, grammars) is not written. The Scheme files are compiled
   into the binary (item 38), so a package would only need the binary and
   the grammars.

## Text core

6. **Only UTF-8 files (with or without BOM).** Other encodings are refused
   with an error instead of being guessed, so saving can never corrupt a
   file. Encoding detection is in the spec's Services section.
7. **The core runs on the main thread.** There is no separate core thread:
   buffers live in the UI thread's GPUI entities, and the Scheme thread's
   requests are applied there (item 33). What holds: buffers publish immutable snapshots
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
11. **Fonts and the set of faces are still defined in Rust.** The spec
    defines faces in Scheme. The face names, sizes and families come from
    a built-in theme (`render/src/theme.rs`); their colours, and the
    colours of the window chrome, come from Scheme themes (item 45).
    Scheme cannot add a face of its own that Rust code would use, nor
    change sizes or families yet. The default face uses `--font` or the first installed of a list of
    sans-serif families, code spans the first installed monospace family.
    Row height is 1.45× the font size of the tallest piece in the row.
12. **"Behind its own trait".** The risk table says to keep the editor
    element behind its own trait. The layout engine talks to GPUI only
    through the `TextShaper` trait (`render/src/layout.rs`); the
    GPUI-specific code is `gpui_shaper.rs`, `element.rs` and `editor.rs`.

## Input

13. **The physical key travels beside GPUI's key event, not in it.** The
    spec patches GPUI's Linux backend to pass the xkb keycode with every key
    event. GPUI's `Keystroke` has no field for it and adding one means
    patching `gpui` itself, so the vendored `gpui_platform_linux`
    (`vendor/`) stores the keycode of the event being built and Hubert reads
    it while dispatching that event. The patch is ten lines.
14. **CUA keys beyond the spec's list** (now bindings in
    `scheme/hubert/keys.scm`). The spec names Ctrl+C/V/X/Z and
    Shift+arrows. Hubert also binds the other usual CUA keys: Ctrl+Y and
    Ctrl+Shift+Z (redo), Ctrl+A, Ctrl+Left/Right, Ctrl+Home/End,
    Ctrl+Insert, Shift+Insert, Shift+Delete, Tab, Ctrl+S, Ctrl+Shift+S,
    Ctrl+W (close buffer) and Ctrl+Q; and the word and line keys of
    VS Code and other CUA editors (asked for on 2026-12-26):
    Ctrl+(Shift+)Backspace/Delete delete by word (to the line edge),
    Ctrl+Shift+K deletes lines, Ctrl+(Shift+)Enter opens a line,
    Shift+Tab outdents, Alt+(Shift+)Up/Down moves (duplicates) lines,
    Ctrl+L selects lines, Escape drops cursors and the selection. In a
    picker, the keys that would add a line break accept instead, and
    Alt+Up/Down move the selection. Since the search commands arrived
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
(milestone 6) and has no file browser. Since milestone 3 the searches are
Scheme commands (`scheme/hubert/search.scm`) that open pickers over
candidate sources in Rust (matching, directory walks, content search,
zoxide), and the file browser's commands are Scheme over a Rust view
(item 43; `files.scm`).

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

## Scheme (milestone 3)

31. **Guile 3, as in the spec, after a detour through Chez Scheme.** On
    2026-12-26 the user first chose Chez for speed: a spike measured the
    same Scheme code in both (`bench/results/2026-12-26-chez-vs-guile.txt`),
    and logic written in Scheme (loops, comparisons, calls) ran 3–5 times
    faster in Chez (natural sort of 10,000 names 19 ms against 82–93 ms;
    fib 27 1.9 ms against 5.4 ms); string building ran the same. Later that
    day they switched to Guile 3 as the spec says, accepting the slower
    Scheme logic. What remains from the Chez version:
    - Data still crosses as copies (item 32), not as Scheme objects.
      Guile's collector does not move objects and scans the Scheme
      thread's stack, so Rust may keep a Scheme procedure if it protects it
      (`Runtime::procedure`).
    - libguile is linked as the shared library from nixpkgs
      (`guile-sys/`, found with pkg-config); the dev shell puts it on
      `LD_LIBRARY_PATH`, as for GPUI's libraries.
    - All of Hubert's Scheme, `init.scm` included, runs in the
      `(guile-user)` module with the R6RS hashtables, records, sorting and
      list procedures imported; `format` returns a string when called
      without a port (`(format "~a" x)`) and `error` also takes an R6RS
      `who` first.
    - `manifest.scm` lists Guile (still untested).
32. **A generic boundary of plain data.** The spec registers one Guile
    primitive per operation (`scm_c_define_gsubr`). Hubert's Scheme talks to
    Rust through five procedures: `%request` (do something; returns
    at once, applied in order), `%query` (answer something), `%next-event`,
    `%set-keymaps` and `%log`. Requests, queries and events are plain data
    (lists, strings, numbers, symbols), copied both ways, e.g.
    `(open "/path" 12 0)` or `(picker 7 ((prompt . "File") ...))`. Adding a
    primitive means a new request name, not a new C function. Procedures
    never cross: a picker's preview procedure stays in a Scheme table and
    Rust refers to it by id. Bindings are a hand-written C shim over
    `libguile.h`'s macros (70 lines) rather than bindgen output.
33. **Scheme asks the UI thread; there are no snapshots for it yet.** The
    spec answers snapshot reads directly. Hubert's queries go to the UI
    thread, which answers between frames: 10–16 µs per query while idle
    (measured with 1,000 queries), up to the length of a frame while it
    paints. The answer always reflects every request sent before, so a
    command that edits and then reads sees its edit. Bulk queries (a whole
    listing, every buffer) keep the count low.
34. **Requests are applied by the UI thread** (follows from item 7). The
    UI thread never waits for Scheme; a Scheme query waits for the UI
    thread.
35. **Key names, layout-aware keys and virtual keyboards.**
    - A binding written as one character (`"."`, `"Ctrl+z"`) matches the
      produced character; when a key matches both a character binding and
      a position binding in the same keymap, the character binding wins,
      as it is the explicit opt-in.
    - Named keys (Enter, Escape, arrows, F-keys, Tab, Backspace) are taken
      from the key's name, not its keycode, and a keycode is used only if
      it is a character position on a character key. Virtual keyboards such
      as wtype (used for dictation) make up their own keycodes; without this
      rule a dictated "a" could arrive as Enter.
    - Addition: `(set-key-positions! 'layout)` makes code names follow the
      layout's labels (Ctrl+KeyZ = the key labelled Z), for anyone who
      prefers that over the spec's positions.
36. **Keymap contexts.** The spec stacks minor-mode, major-mode,
    editor-state and global keymaps. Hubert has no modes yet, so each part
    of the window has a stack: text `(cua-map global-map)`, picker
    `(picker-map cua-map global-map)`, file browser
    `(dired-map cua-map global-map)`, renaming
    `(dired-rename-map cua-map global-map)`. Prefix sequences have no
    timeout (as in Emacs); an unbound sequence says so in the status line.
37. **Waiting commands suspend with delimited continuations, not Fibers.**
    A command that waits (`pick`, `read-string`) aborts to a prompt around
    the event being handled, which stores the rest of the command and
    returns to the event loop; the editor's answer resumes it. Fibers for background work (timers, LSP) do not exist yet.
38. **The built-in Scheme files are compiled at build time.** `app/build.rs`
    compiles `scheme/hubert/*.scm` as one unit with `guild compile`, fails
    the build on unbound variables and wrong argument counts, and embeds
    the object code in the binary. At start Guile boots in about 25 ms and
    loads it in under 10 ms, on the Scheme thread while the window opens;
    keys typed before that wait in the queue. `init.scm` (and the files in
    `$HUBERT_SCHEME_DIR`) are evaluated form by form, not compiled: Guile's
    auto-compilation cache is not renewed when the macros a file uses
    change, which would leave a stale `init.scm` after an update.
39. **Only part of the extension layer exists.** Built: commands with
    docstrings, built-in commands, keymaps, options (item 40), the
    `after-command`, `option-changed` and `dired-visit` hooks, pickers,
    prompts and dialogs, file jobs, error reporting, slow-command logging
    (over 50 ms, to stderr; a command that waited for a picker or a dialog
    is not timed). Not yet: major and minor modes, the other hooks (edit,
    open, save, mode change, focus, idle), packages from a user directory
    beyond `init.scm`, SRFI-64 tests (the Scheme is tested from Rust:
    `script::tests` drives the real Scheme thread).
40. **Options are not typed and not buffer-local yet.** The spec asks for
    typed variables with defaults, docstrings and change hooks, global or
    buffer-local. `define-option` has a default, a docstring and an
    optional list of allowed values (checked by `set-option!`); there is
    one `option-changed` hook for all options instead of one per option,
    and every option is global until buffers have modes.
19. **Keys bound to built-in commands skip the Scheme thread.** Decided
    before milestone 3, now built (`app/src/keys.rs`,
    `Workspace::on_keystroke`). The spec sends every key event through the
    Scheme dispatcher; then anything that keeps the Scheme thread busy
    delays typing. Instead Scheme publishes its keymaps to Rust whenever
    they change, Rust looks every key up there, and a key bound to a
    built-in runs at once; Scheme is told afterwards (`builtin-ran`) so its
    hooks run. A key bound to a Scheme command goes to the Scheme thread,
    and keys typed meanwhile queue behind it, so they keep their order:
    a key can only be delayed by a command the user invoked. Rebinding a
    key to a Scheme command sends it through Scheme. Checked by hand in the
    headless session: with an after-command hook busy for 300 ms per key,
    five Down presses moved the cursor within 150 ms while Scheme needed
    1.5 s; a Scheme command busy for 1 s followed by a typed letter
    inserted its text first, then the letter.

## Additions requested beyond the spec: status line, picker layouts, file browser in Scheme

Asked for on 2026-12-26: a status line configured in Scheme, pickers that
can float with a preview pane as in VS Code (configurable, next to the
consult style), and the file browser's logic in Scheme, with commands.

41. **The status line is a layout, drawn by Rust.** Scheme sends, per
    context, lists of segment names, strings and groups
    (`set-status-line!`); Rust fills the built-in segments from its own
    state every frame, so drawing never waits for Scheme. Segments written
    in Scheme (`define-status-segment`) are computed after every event and
    sent only when their text changes, so they lag by at most one event.
    Colours are still fixed in Rust (item 11).
42. **Picker layout and preview are options** (`picker-layout`,
    `picker-preview`, item 40). The floating layout is drawn inside the
    window over a dimmed editor, not as a separate OS window. The preview
    pane is filled in Rust without asking Scheme: open buffers from memory,
    files and folders read on a background thread (files over 4 MB and
    files with a NUL byte in their first 8 KiB are not shown; files read
    stay cached while the picker is open). Entries from Scheme lists show
    nothing in the pane. With the pane, a picker's `'live` editor preview
    is dropped (the pane replaces it); Alt+. still previews in the editor.
43. **The file browser is Scheme over a Rust view.** Rust keeps what must
    be immediate or touches the disk: reading folders, drawing the listing,
    the cursor, type-to-select, editing names during a rename, and file
    operations on a background thread. Every command is Scheme: open, up,
    history (kept in Scheme, fed by the `dired-visit` hook), marks, the file
    clipboard, trash and delete with their dialog (`confirm`), rename,
    create, copy path, open with the system app. A command asks for the
    browser's state with one query (10–16 µs) and changes the view with
    requests; file jobs suspend the command until they finish, so keys go
    on working during a long copy. The browser's built-in commands were
    removed; `dired-parent` was dropped (Alt+Up runs `dired-up`).
44. **Fixed on the way:** picking from a list of Scheme items returned the
    whole candidate instead of its value, so the command palette could not
    run what it listed; and the slow-command log counted the time a picker
    was open.

45. **Colour schemes are Scheme data laid over the built-in theme**
    (asked for on 2026-12-26: dark mode and a few colour schemes, in
    Scheme). `themes.scm` defines `light`, `dark`, `solarized-light`,
    `solarized-dark`, `gruvbox-dark` and `nord`, each from a palette of 13
    colours that `palette->theme` expands into chrome colours and every
    face; `define-theme` gives colours and faces directly and can inherit.
    Loading sends one `theme` request; Rust rebuilds the built-in theme,
    merges the faces over it by name (so face ids, and the highlights that
    use them, stay valid), and hands the new theme to every editor, the
    picker and the dialog. The pickers, status line and dialog had fixed
    colours before; they now read the theme's chrome colours. The window
    draws the built-in light theme until Scheme has loaded (about 100 ms),
    so a dark theme set in `init.scm` follows a brief light first frame.
    The theme does not follow the desktop's dark-mode setting yet.

46. **A paper flavour** (asked for on 2026-12-26; plan in PAPER.md).
    Flavours are sets of options (`flavours.scm`). Built so far: the text
    column (`measure`, centred, in units of the width of "0"), the running
    head and passing messages (`status-style`), fonts chosen from Scheme at
    run time (`set-fonts!`, which rebuilds the built-in theme and lays the
    colour scheme over it again), and the paper themes. A theme face may
    now set a size (`(scale 1.35)`), which replaces the built-in face's
    size. Fonts set in `init.scm` follow the same brief first frame as
    themes (item 45). Hard wrap: auto-fill and `fill-paragraph` (Alt+Q) are
    Rust (`core/src/fill.rs`, run on each keystroke inside the typing undo
    step); Scheme turns them on per file extension (`auto-fill`,
    `fill-column`).

47. **Rendered markup comes from regex rules, not the parse tree.** The
    spec gives modes "styling rules"; for hidden markup these are regular
    expressions per syntax with an action per capture group, run on each
    visible line (`render/src/markup.rs`, rules in `markup.scm`). The
    tree-sitter grammars arrive late and incomplete for this purpose
    (helix's Org query marks only single-word emphasis), and a rule list
    is easy to change from Scheme. Multi-line constructs (code blocks,
    formulas over several lines) come from one scan of the buffer per
    version, only for files with rendered markup.

48. **Pictures, simpler than the spec's media pipeline** (milestone 5).
    Pictures decode on a small pool of object workers (`hubert-media`),
    at their size times the scale factor, capped at 2400 pixels a side,
    not downscaled to the display width. They are cached by path for the
    session, with no memory cap and no modification-time check yet
    (rendering never touches the disk; `reload-pictures` drops the cache).
    The size is known only once a picture is decoded, so the text below
    it moves down then, instead of keeping a placeholder of the known
    size. Pictures load when their line is laid out, which is the viewport
    and what cursor motion walks over. No `add-block-image!` from Scheme
    yet: pictures come from the markup rules' `image` action.

49. **Formulas: Typst as a library, LaTeX through mitex** (paper flavour,
    PAPER.md). Not in the spec. `hubert-media` compiles each formula as a
    Typst page that fits it, with Typst's bundled fonts only (New Computer
    Modern Math), on the object workers; every worker keeps its own Typst
    world. LaTeX is converted by the `mitex` crate; the Typst definitions
    its output needs are vendored from `@preview/mitex` (Apache-2.0) with
    its GPL-3.0 `xarrow` import replaced (`vendor/mitex/README.md`).
    Cost: a clean release build takes about four minutes longer, and the
    binary grows by the bundled fonts.

## Scheduled for later milestones (not deviations)

- Modes in Scheme (item 39), faces of its own (item 11); the REPL server and the
  describe commands (milestone 4).
- Golden-image rendering tests and Scheme-side tests.
- Commands for adding cursors (Ctrl+D, add cursor above or below, split
  selection into lines). Every command already acts on every selection
  range.
- File watching, encoding detection, large-file mode, LSP.
- Block objects and inline objects in the layout (milestone 5); rows
  already have their own heights and baselines.
