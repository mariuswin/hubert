<picture>
  <source media="(prefers-color-scheme: dark)" srcset="logo/hubert-dark.svg">
  <img src="logo/hubert-light.svg" alt="Hubert: a brush-stroke h cut out of a square" width="120">
</picture>

# Hubert

<p align="center">
  <a href="docs/media/paper-org-edit.mp4"><img src="docs/media/paper-org-edit.gif" alt="Screen recording: the cursor moves through an Org file; the formula, picture link and table header it stands on turn into their source, and back into typeset form when it leaves" width="680"></a><br>
  <sub>An Org file in the paper flavour, with formulas in Typst and LaTeX. The formulas, the table and the pictures are rendered in the text you edit. Where the cursor stands you see and edit the source; when it leaves, the line is typeset again. <a href="docs/media/paper-org-edit.mp4">Full video (MP4)</a></sub>
</p>

SHORT: Extremely zen text editor, with paper like user interface and super immersive and natural cooperation with your AI. Infinitely configurable like emacs but delivered with a sane, polished and opinionated standard configuration.

Can be used in conjunction with Gliver in Guix for a fully configured Guile Scheme system: [Schemium](https://schemium.dev).

A native GUI text editor in Rust with [GPUI](https://crates.io/crates/gpui),
programmable in Scheme ([Guile](https://www.gnu.org/software/guile/)).
Proportional fonts, soft wrap by pixels, smooth at 4K and high refresh rates.
How it is built, and what is still open, is in [DESIGN.md](DESIGN.md).

**Status: milestones 1, 2, 3 and 5 of 8** (core and view; styling; Scheme;
pictures, formulas and tables). Hubert opens, edits and saves plain-text
files, highlights them with tree-sitter (mixed font sizes, variable line
heights), renders Markdown and Org markup, browses folders in a text buffer
like dired, and has the search commands of an Emacs vertico/consult setup.
Commands and keymaps are defined in Scheme and keys match physical key
positions. The editor side of an AI agent (commands as tools, edits as
proposals) is built; the agent itself is [Schemer](https://github.com/mariuswin/schemer).
Large-file mode, video and modal editing come later. Linux only (Wayland and X11).

## Build and run

Everything comes from the Nix dev shell (`flake.nix`): the pinned Rust
toolchain (`rust-toolchain.toml`), Guile 3 (embedded; `guild` compiles the
built-in Scheme at build time), GStreamer, tree-sitter, pkg-config and the Wayland, X11
and Vulkan libraries. Nothing is installed globally.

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
A Guix manifest (`guix shell -m manifest.scm`) is included, but it is
untested; the Guix package is in
[Schemium](https://github.com/mariuswin/schemium) (`my/packages.scm`).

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
       [--standalone] [--wait] [--run COMMAND] [--bench-scroll [--bench-out FILE] [--bench-frames-scale F]]
```

One Hubert process serves every window on a display: when one is already
running, `hubert FILE` opens FILE in a new window of it and returns at once
(like `emacsclient -c`). The new window looks like the others; `--font`,
`--size` and `--no-wrap` apply only when a new process starts.
`--standalone` starts a separate process, for example to measure startup.
`hubert --wait FILE` returns only when that window closes, or when Ctrl+W
closes FILE: set `EDITOR="hubert --wait"` and git's commit messages open in
Hubert. `hubert --run COMMAND` opens a window that runs COMMAND and closes
when it is done: `hubert --run programs` is a launcher for a window
manager key.

Unsaved text survives a crash: modified buffers are copied every 5 seconds
to `~/.local/state/hubert/recover/`, and after a crash the next start says
so; `recover-files` opens that folder.

Files that other programs change (git checkout, jj, a build, an agent)
are read again within a second when their buffer has no unsaved changes;
otherwise the status line tells you, and saving overwrites the file.

Without `--font`, Hubert uses the first installed family of Inter, Noto Sans,
IBM Plex Sans, Cantarell, Source Sans 3, Ubuntu, DejaVu Sans, Liberation Sans,
FreeSans.

## Programming Hubert in Scheme

Hubert embeds Guile 3 on its own thread. Every command and every key
binding is Scheme: the built-in files in [`scheme/hubert/`](scheme/hubert)
(compiled into the binary), then `~/.config/hubert/init.scm` if it exists.
Everything runs in Guile's `(guile-user)` module with the R6RS hashtables,
records, sorting and list procedures available; `(format "~a" x)` returns a
string.

```scheme
;; ~/.config/hubert/init.scm
(bind! global-map "Ctrl+KeyE" 'find-folder)        ; rebind a key
(bind! global-map "Alt+KeyM KeyF KeyF" #f)          ; unbind one

(define-command (open-notes)
  "Open my notes."
  (open-file (string-append (home-directory) "/notes.md")))
(bind! global-map "Alt+KeyN" 'open-notes)

;; A picker of your own. `pick` waits for the choice without blocking
;; anything: the command is suspended and resumed when you press Enter.
(define-command (open-project)
  "Show one of my projects in the file browser."
  (let ((dir (pick "Project"
                   'items (map (lambda (name)
                                 (candidate name (string-append (home-directory) "/projects/" name)))
                               '("hubert" "website" "notes")))))
    (when dir (open-folder dir))))
(bind! global-map "Alt+KeyP" 'open-project)

(add-hook! 'after-command (lambda (name) (log-line "ran ~a" name)))

;; Pickers floating near the top with a preview pane, like VS Code
;; (the default is under the text, previewing in the editor, like consult).
(set-option! 'picker-layout 'floating)
(set-option! 'picker-preview 'window)

;; The status line: built-in segments, strings, and segments of your own.
(define-status-segment (clock)
  (let ((d (current-date))) (format "~2,'0d:~2,'0d" (date-hour d) (date-minute d))))
(set-status-line! 'text '((modified path) message) '(clock position language))
```

Keys are named by **position**, as in the W3C `KeyboardEvent.code`
standard: `"Ctrl+KeyZ"` is the key in the Z position of a US keyboard,
whatever the active layout prints on it (on German QWERTZ it is labelled
Y), so shortcuts stay in the same place on every layout. Modifiers are
`Ctrl`, `Alt`, `Shift`, `Super`; a sequence is space-separated
(`"Alt+KeyO KeyB"`). A key written as a single character (`"."`, `"("`,
`"Ctrl+z"`) matches the character the key produces on the current layout
instead. `(set-key-positions! 'layout)` makes every code name follow the
layout's labels.

Keymaps are searched in order for the focused part: text
`(cua-map global-map)`, picker `(picker-map cua-map global-map)`, file
browser `(dired-map cua-map global-map)`; `set-keymap-stack!` changes them.
A buffer without a file can have a keymap of its own, searched first:
`(set-buffer-keymap! "*shell*" 'shell-map)` is how the shell page's Enter
runs a command while Enter stays a line break everywhere else.

**Speed.** Every key is looked up in Rust, in a copy of the keymaps Scheme
publishes when they change. A key bound to a built-in command (motion,
editing, clipboard, undo, picker movement) runs at once on the UI thread, even while Scheme is busy; Scheme hears about it afterwards for
its hooks. A key bound to a Scheme command is sent to the Scheme thread;
keys typed while that command runs wait and then run in order, for 100 ms
at most: a longer command runs on in the background, typing and built-in
keys work again, and the status line says so. **Escape** stops a Scheme
command that runs too long. Rendering
never waits for Scheme. The built-in files are compiled to Guile bytecode at
build time and load in under 10 ms; `init.scm` is evaluated without
compiling. Commands over 50 ms are logged as slow.

The main procedures (docstrings in the sources):

| Procedure | Does |
|---|---|
| `(define-command (name arg ...) "doc" [#:ai 'free\|'ask\|'never] body ...)` | A command, listed in Ctrl+Shift+P; arguments are asked for when run by a key. `#:ai` makes it a tool for the agent: free runs at once, ask confirms with you first, never (the default) hides it |
| `(q 'note "word" (field 'tags "guix") (since "30d") (sort-by 'changed >) (limit 10))`, `(search "note tag:guix")`, `(define-kind 'name #:paths ... #:fields ... #:open ... #:rename ... #:delete ...)` | Search your things by kind (note, mark, visit, file, project, site, pass); records are alists, read with `title`, `tags`, `changed`, `record-path`, `record-ref` |
| `(define-keymap name)`, `(bind! km keys command)`, `(bind-all! km keys command ...)` | Keymaps |
| `(set-keymap-stack! context keymaps)`, `(set-buffer-keymap! name keymap)`, `(set-key-positions! 'physical/'layout)` | Lookup |
| `(pick prompt 'items ... 'sources ... 'mode 'fuzzy ...)`, `(candidate text value [detail])`, `(read-string prompt)` | Pickers and prompts (wait for the answer) |
| `(open-file path [line col])`, `(open-folder path [focus])`, `(goto-char pos)`, `(insert text)` | Act on the editor |
| `(current-file)`, `(current-directory*)`, `(project-root dir)`, `(home-directory)`, `(buffer-list)` | Ask the editor |
| `(message fmt arg ...)`, `(log-line fmt arg ...)` | Status line, stderr |
| `(confirm message [detail yes-label])`, `(ask message detail buttons)` | Dialogs over the window (wait for the answer) |
| `(copy-files paths dir)`, `(move-files paths dir)`, `(trash-files paths)`, `(delete-files paths)`, `(rename-files pairs)`, `(create-path dir name)` | File operations on a background thread; the command waits for the result, nothing else does |
| `(edit-text path edits)`, `(set-marks path marks)` | Change many places of a file as one undo step (on disk if it is not open); underline places |
| `(set-clipboard! text)`, `(run-detached program arg ...)` | Clipboard, start a program |
| `(add-agent-path-guard! proc)`, `(agent-blocked-path? path)` | Keep paths from the agent (as `~/pass` always is) |
| `(process-start id program arg ...)`, `(process-send id text)`, `(process-stop id)` | A child process that talks in lines: its output runs the `process-output` hook, its end `process-exit` |
| `(process-start-json id program arg ...)`, `(process-send-json id data)`, `(window-id)` | A JSON-RPC child (a language server): messages arrive as data, objects as alists, arrays as vectors |
| `(with-environment path proc)`, `(environment-command vars argv)`, `(known-environment path)` | The variables of a project's environment, once they are known (`'()`: none), and a command run with them |
| `(later window thunk)` | Run something soon, as an event of that window |
| `(output-buffer name [show])`, `(output-append name text)`, `(output-clear name)`, `(output-type name file-name)`, `(output-input name)`, `(output-take-input name [remove])`, `(output-typed name)`, `(output-set-input name text)`, `(output-folder name folder)`, `(output-edit name)`, `(output-text name)`, `(edit-page! name apply)`, `(editor-context)`, `(cursor-lines)` | Buffers that Scheme writes to, read-only or with room to type below (the text above is protected, output goes in above what you type), shown plain or as a file of a name would be (`"page.md"`: highlighted, its markup rendered); the file, cursor and selection you are looking at; the text of every line a cursor or selection is on; a page edited as text, `apply` getting the old and the new lines on Ctrl+S (Escape puts it back) |
| `(propose path old new)`, `(answer-proposal accept?)`, `(proposal-here?)`, `(set-agent-cursor! path [pos])` | Proposed edits: in the text and the undo history at once, as one step, marked (face `proposal`, the old text below in `proposal.old`, in a rendered table as rows in its columns) until you answer; accepting drops the marks, so one undo takes the change back; rejecting puts the old text back. Commands `accept-proposal`, `reject-proposal`, `next-proposal`. The agent's cursor shows where it reads or writes, in its own colour (`agent-cursor`) |
| `(dired-state)`, `(dired-entries)`, `(dired-do op arg ...)` | The file browser's state and view (see `files.scm`) |
| `(define-option name default "doc" [choices])`, `(option 'name)`, `(set-option! 'name value)` | Options (Ctrl+Shift+P `set-option` changes them too) |
| `(define-theme ...)`, `(define-palette-theme ...)`, `(apply-theme 'name)` | Colour schemes (`themes.scm`) |
| `(set-status-line! context left right [separator])`, `(define-status-segment (name) body ...)` | The status line |
| `(add-hook! 'after-command proc)`, `'option-changed`, `'dired-visit`, `'process-output`, `'process-exit`, `'shell-event`, `'proposal-answered`, `'repl-input`, `'environment-changed`, `'tick` (every 10 s) | Hooks |
| `(run-command 'name)`, `(all-commands)`, `(keys-for-command 'name)` | The registry |

**Flavours.** `(set-option! 'flavour 'paper)`, first thing in `init.scm`,
makes Hubert look like a typeset article: New Computer Modern (or
Libertinus) for text and Cascadia Code for code, a centred column of 80
characters with hard wrap while you type in Markdown, Org and text files,
warm paper colours (`paper-light`, `paper-dark`), a quiet
running head instead of a status line, floating pickers with a preview
pane. `hubert` is the default. A flavour only sets options, so settings
after it win; the paper flavour is described in [DESIGN.md](DESIGN.md#the-paper-flavour).
The pieces work alone too: `(set-option! 'measure 80)` (Ctrl+Shift+P
`toggle-measure`), `(set-option! 'auto-fill '("md" "org" "txt"))` with
`(set-option! 'fill-column 72)` (Ctrl+Shift+P `toggle-auto-fill`; Alt+Q
`fill-paragraph` refills a paragraph anywhere), `(set-option! 'status-style 'running-head)` (or `'bar`,
`'none`), `(set-fonts! 'text '("Libertinus Serif") 'code '("Cascadia Code")
'size 18)`, `(set-running-head! 'text '((name modified)))`.

**A drawing on the page.** `(set-option! 'page-drawing "~/village.png")`
puts a picture at the top of the page, with the text column laid over its
lower part. It scrolls away with the text:

<p align="center">
  <img src="docs/img/page-drawing.png" alt="A Markdown page in the paper flavour: a pen drawing of hills, trees and a church spire at the top, the text on a sheet laid over its lower part" width="860"><br>
  <sub>A Markdown file in the paper flavour with a <code>page-drawing</code>: a detail of an etching by Augustin Hirschvogel, 1546 (Cleveland Museum of Art, CC0).</sub>
</p>

It shows with a `measure`, in the files `page-drawing-in` lists
(`'("md" "markdown" "org" "txt")`; add `"/"` for folders). A PNG with a
transparent background, about 2200 pixels wide and a third as high, works
best; [schemium](https://github.com/mariuswin/schemium) has two and a script
that makes one from a scanned etching. No picture comes with Hubert.

**Like a code editor.** The same Hubert with one monospaced face, the full
width and dark colours, here in the flavours of
[schemium](https://github.com/mariuswin/schemium#flavours), beside its browser
and a terminal:

| Nord | Catppuccin | Gruvbox |
|---|---|---|
| ![Hubert in Nord's cool greys and blues, beside a web page and a terminal](https://raw.githubusercontent.com/mariuswin/schemium/main/docs/media/flavour-nord.png) | ![The same in Catppuccin's dark violet and pastel colours](https://raw.githubusercontent.com/mariuswin/schemium/main/docs/media/flavour-catppuccin.png) | ![The same in Gruvbox's warm browns and yellow](https://raw.githubusercontent.com/mariuswin/schemium/main/docs/media/flavour-gruvbox.png) |

`nord` and `gruvbox-dark` are themes of Hubert's; Catppuccin is a palette in
[schemium's settings](https://github.com/mariuswin/schemium/blob/main/my/settings.scm),
and the flavour itself is 12 lines of its
[init.scm](https://github.com/mariuswin/schemium/blob/main/config/hubert/init.scm).

A flavour of your own is a `define-flavour` in `init.scm`, and it can go as
far as you like:

<p align="center">
  <img src="docs/img/neon-deck.png" alt="Two Hubert windows in loud neon colours on dark purple: Rust code on the left, the init.scm that makes this look on the right, a hot pink status line below" width="860"><br>
  <sub>Example of what an <code>init.scm</code> can do, not a part of Hubert: not built in, not maintained, not a recommendation. Left some Rust, right the file that makes the look.</sub>
</p>

The whole look is the 42 lines on the right,
[docs/examples/neon-deck.scm](docs/examples/neon-deck.scm): a palette, faces
with backgrounds and sizes, and a status line with a segment of its own.

**Fonts.** Ctrl+Shift+P `choose-text-font`, `choose-code-font`,
`choose-ui-font` list the installed families and show each as you move
(Escape goes back). To keep a choice, put it in `init.scm`:
`(set-fonts! 'text '("Libertinus Serif" "DejaVu Serif") 'code '("Cascadia Code") 'size 18)`
(the first installed family in each list wins; families left out stay as
they are). Ctrl+Plus, Ctrl+Minus and Ctrl+0 zoom.

The serif faces must be installed (on NixOS: `newcomputermodern` and
`libertinus` in `fonts.packages`); Hubert says which are missing.

**Rendered markup.** `(set-option! 'render-markup '("md" "org"))` (on in
the paper flavour; Ctrl+Shift+P `toggle-render-markup`) shows Markdown and
Org as they read: emphasis, heading and link markup hidden, bullets as
"•", task boxes as ☐ and ☑, pictures (`![…](fig.png)`, `[[file:fig.svg]]`)
below their line, centred and scaled to the text width. The lines with a
cursor show their source; Ctrl+Shift+P `reload-pictures` after a picture
changed on disk.

Formulas render with Typst: `$pi r^2$` in the line, `$$ … $$` displayed
(also over several lines). LaTeX works too, converted by mitex:
`$\frac{a}{b}$`, `\(…\)`, `\[…\]` (a formula with a backslash counts as
LaTeX). They use Typst's New Computer Modern Math in the text colour; one
that does not compile shows its source.

Tables, Markdown (with its `|---|` row) and Org, look like a table in a
paper, as Typst would set them: rules above, below and under the header,
no vertical lines, cells in the text font with their markup rendered,
columns sized as an HTML table's (a long cell wraps inside its column)
and aligned as the `:--:` row says (in Org, columns of numbers to the
right). They are their own text laid out in columns, so a table looks
the same while you edit it; only the cursor's row shows its markup. The
source is kept aligned as in Emacs's org-mode: moving into a table and
every edit in it pad the cells so the pipes line up in the file.
The rules are Scheme data in `markup.scm`: a regular expression with an
action per group (`hide`, a replacement string, `(face "markup.bold")`,
`math`, `image`, ...); `(add-markup-rule! 'markdown (markup-rule
"(==)([^=]+)(==)" '(hide (face "search.match") hide)))` adds one.

**Themes.** `(set-option! 'theme 'nord)` picks a colour scheme: `light`
(default), `dark`, `solarized-light`, `solarized-dark`, `gruvbox-dark`,
`nord`, `paper-light`, `paper-dark`. Ctrl+Shift+P `load-theme` shows each as you move through the list
(Escape goes back); `toggle-dark-mode` switches between the `light-theme`
and `dark-theme` options. A theme of your own is a palette:

```scheme
(define-palette-theme my-dark "My colours." 'dark
  '((bg . "#101418") (bg-alt . "#181d23") (border . "#2c333b")
    (fg . "#dde3ea") (dim . "#7f8b96") (accent . "#5fb3ff")
    (red . "#ff7a85") (orange . "#ffad66") (yellow . "#e8c66a") (green . "#8bd17c")
    (blue . "#7ab8ff") (magenta . "#c9a2ff") (cyan . "#7fd6e0")))

(define-theme nord-red-comments "Nord with red comments." 'dark
  'inherit 'nord
  'faces '((comment "#ff0000" italic)))
(set-option! 'theme 'my-dark)
```

**Status line.** `set-status-line!` gives, per context (`text` or `dired`),
the segments on the left and on the right. Built-in segments are filled in
by Rust as it draws, so drawing never waits for Scheme: `modified`, `name`,
`path`, `message`, `position`, `cursors`, `lines`, `language`,
`line-ending`, `wrap`, `encoding`, `mode-name`, and in the file browser
`chosen` ("3 chosen" when several lines are), `entries`, `hidden`. A string is shown as it is; a list of
segments is joined by single spaces; empty segments are left out. A segment
from `define-status-segment` is computed by Scheme after every event and
sent when its text changes, so keep it quick.

A failing command shows its error in the status line (and on stderr); the
editor keeps running. Set `HUBERT_SCHEME_DIR=scheme/hubert` to load the
built-in files from disk instead of the binary, to change them without
rebuilding, and `HUBERT_DEBUG=1` to log Scheme's start-up time and every key
with its physical code.

## Default keys

These are the bindings in `scheme/hubert/*.scm`. Every command is one
chord, held together; there are no key sequences. The grammar: an arrow
moves, **Shift** selects on the way (or reverses: Shift+Tab, Shift+F8),
**Ctrl** takes a bigger unit (word, paragraph, file) or the CUA action,
**Ctrl+Shift** the wider form of a Ctrl key (Ctrl+F this buffer,
Ctrl+Shift+F the project; Ctrl+O files, Ctrl+Shift+O folders), **Alt**
moves lines and goes back and forth in history, **Ctrl+Alt** works on
cursors, and **Alt+letter** turns to a page (Alt+G version control,
Alt+S shell ...).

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
| Ctrl+Plus, Ctrl+Minus, Ctrl+0 | Zoom in, out, back (`zoom-in`, `zoom-out`, `zoom-reset`; any layout, numpad too) |
| Alt+Q | Refill the paragraph at the fill column (`fill-paragraph`) |
| Backspace, Delete, Enter, Tab | Edit (Tab with a selection over several lines indents them) |
| Ctrl+Backspace, Ctrl+Delete | Delete to the previous word start, to the next word end |
| Ctrl+Shift+Backspace, Ctrl+Shift+Delete | Delete to the start, to the end of the line (at the edge: join the lines) |
| Ctrl+Shift+K | Delete the whole line (every line with a cursor or selection) |
| Ctrl+Enter, Ctrl+Shift+Enter | New line below, above |
| Shift+Tab | Outdent the selected lines (a tab or up to four spaces) |
| Alt+Up/Down | Move the selected lines up, down |
| Alt+Shift+Up/Down | Duplicate the selected lines (the cursor stays above, goes below) |
| Ctrl+L | Select the line; again, the next one too |
| Escape | Drop extra cursors, then the selection |
| Alt+Left, Alt+Right | Back to where the cursor was before its last jump, forward again. A jump is a motion over more than ten lines (a search, a definition, Ctrl+End) or into another buffer; the list is the window's, across files |
| Ctrl+Up/Down (+Shift) | Start of this or the previous paragraph, of the next one |
| Ctrl+Alt+Right/Left, then a character (+Shift: select) | To the next, previous occurrence of the character on the line, just before it (vim's `f`/`t`). Keep Ctrl+Alt held and the arrow alone seeks the same character again (Ctrl+Alt+Right `,` Right Right: the third comma); after letting go, the chord twice does |
| F2, Shift+F2 | Jump (flash): type a character or two, every match on the screen gets a label, type the label to go there (Shift: select to it). Escape cancels, Backspace shortens; F2 is the other mode, as in the file browser where letters jump and F2 edits |
| Ctrl+Alt+Up/Down | Add a cursor a row above, below |
| Ctrl+D, Ctrl+Shift+D | Select the word; add the next occurrence; select every occurrence |
| Ctrl+Shift+L | Split the selections into one per line (then End: a cursor at every line end) |
| Ctrl+S, Ctrl+Shift+S | Save, save as (portal file dialog) |
| Ctrl+W | Close the buffer (asks before discarding unsaved changes) |
| Ctrl+Q | Close this window (asks before discarding its unsaved changes); Hubert ends with its last window |

Mouse: click to place the cursor, Shift+click and drag to select, wheel to
scroll, drag the scrollbar on the right.

### Searches

Each search opens a picker: Up/Down or Tab/Shift+Tab
move, PageUp/PageDown page, Enter accepts, Escape cancels, Alt+. previews in the editor. Where
typed text is an answer too (the compile command), Alt+Enter takes it as
written.

Two options set how pickers look (Ctrl+Shift+P runs the commands in
brackets):

| Option | Values |
|---|---|
| `picker-layout` (`picker-toggle-layout`) | `bottom`: under the text, like vertico (default). `floating`: a box near the top of the window, like VS Code's quick open |
| `picker-preview` (`picker-cycle-preview`) | `editor`: previews go to the editor itself, like consult; the line search moves the cursor as you go (default). `window`: a pane next to the list always shows the selected file, folder, line or buffer, with syntax highlighting. `off` |

`vscode-pickers` sets floating with a pane, `emacs-pickers` goes back to the
defaults. The pane reads files on a background thread (files over 4 MB and
binary files are not shown) and shows open buffers from memory, unsaved
changes included.
Matching is orderless (space-separated words in any order, each a literal
or a regular expression, case-insensitive unless it has a capital) or fzf
(`foo bar`, `'exact`, `^start`, `end$`, `!not`, `a | b`, ranked like fzf);
**Alt+Z** switches between them.

| Keys | Search | Starts in |
|---|---|---|
| Ctrl+P | Recent files | fzf |
| Ctrl+Shift+O | Folders: your projects first (folders under `(option 'project-folders)`, default `~/Sync/Code`, with `.git` or `.jj`, the most recently worked on at the top), then zoxide's, then the folders of recent files, then every other folder under ~ (hidden and git-ignored ones skipped) | fzf |
| Ctrl+F | Lines in this buffer; the cursor follows the selection, Escape returns | orderless |
| Ctrl+O | Files below this folder, like fd (hidden and git-ignored skipped, up to 50,000) | orderless |
| Ctrl+Shift+F | File contents in the project (nearest folder with `.git`), like ripgrep; every word must match. `#term#filter` searches for `term` and filters the results by `filter`. Up to 200,000 hits | orderless |
| Ctrl+Alt+F | The same, but the typed text is one fixed string, spaces and punctuation included, like `rg -F` | orderless |
| Alt+B | Open buffers | orderless |
| Ctrl+Shift+P | Command palette: every command with its docstring and key; words match the name and the first line of the docstring (`jj` finds `vc`). A page's commands appear only on that page, the file browser's only in it | orderless |

Alt+O opens the portal's Open dialog; Alt+E opens the file browser at the
current file.

Programs are commands: `(define-program 'firefox "firefox" "The web
browser")` in your config makes `firefox`, which Ctrl+Shift+P finds by
name or description ("browser") and starts on its own, outside Hubert;
`#:terminal #t` runs it in `(option 'terminal)`. The `programs` command
picks among programs only. Hubert reads no
`.desktop` files: the programs are the ones your config names.

File lists come from `fd` and content search from `rg`, which must be on
`PATH` (the dev shell has both); your `~/.config/fd/ignore` and
`RIPGREP_CONFIG_PATH` apply.

### Find your things

Notes, bookmarks (page's, in `~/marks`), projects, files, sites, page's
history and passwords are *kinds*: things with fields, read from their own
files.

**Alt+F** picks among your notes, bookmarks and projects, then the files of
this project. **Alt+Enter** there takes what you typed as a search, also
through their text, and lists what it finds on the `*find*` page
(Ctrl+Shift+P `find-things` asks for a search directly):

| Write | To find |
|---|---|
| `guile picker` | both words, in any field or the text; `"two words"` together |
| `note,mark guile` | only these kinds (first word; `notes` works too) |
| `tag:docs` `title:guix` | in one field |
| `since:7d` `before:2026-01-01` `changed:<2025-01-01` `size:>1000` | by date, age or number |
| `!draft` `!tag:old` | what does not match |
| `sort:title` `sort:-changed` `limit:20` | in this order, at most so many |

On the page **Enter** opens (a bookmark in the browser), **F2** renames (a
note's file, a bookmark's title), **Delete** moves to the trash, **F** changes
the search and **G** repeats it. Several cursors (Ctrl+Alt+Down) open or
delete several. The option `find-kinds` says where a search without kinds
looks, `note-folders` where your notes are. In Scheme: `(search "note
tag:guix since:30d")`, or `q`.

### Shell page

**Alt+S** (`shell`) turns to the `*shell*` page: a Bash of your own, with
your `~/.bashrc`, in the folder you are looking at. What you write after
the prompt is text like any other; **Enter** runs it. Colours, progress
bars and programs that ask something work as in a terminal, and `[exit N]`
shows when a command failed.

| Keys | Action |
|---|---|
| Enter | Run the command, or send the line to the program that runs. In the output: open the file, folder or address under the cursor (also Ctrl+click) |
| Shift+Enter | A new line in the command |
| Up, Down | Earlier and later commands that start with what you typed (in a command of several lines: move, until its first or last) |
| Ctrl+R | Pick an earlier command; the history is kept over restarts |
| Tab | Complete, as Bash does; a picker shows several choices |
| Ctrl+C | Stop the program; copy, if something is selected; at the prompt, drop the line |
| Ctrl+D | End of input for the program that runs |
| Alt+S, Alt+Shift+S | The next shell page, a new one |
| Ctrl+W | Close the page (asks if something runs) |
| F8, Shift+F8 | The next and previous place (`FILE:LINE`) in the last output |

A password goes straight to the program that asks (`sudo`, `ssh`, `git`):
it is not shown, not in the buffer and not in the history. A program that
takes single keys (Python, `fzf --height`) gets them, all but Alt and
Ctrl+Shift chords. One that wants the whole screen (`htop`, `vim`) waits:
**Enter** shows it in `(option 'terminal)`, and the page goes on when it
ends. `git commit` opens its message in Hubert. A command that starts with
a space is not remembered. If a command took over ten seconds and you are
elsewhere, a message says that it ended. Commands without a key:
`shell-suspend` (then `fg` or `bg`), `shell-kill`.

Options: `shell-lines` (how many a page keeps, 100000),
`shell-history-size` (10000), `shell-full-screen` (`'ask` or `'open`),
`shell-program` (a Bash) and `shell-variables`, set after your
`~/.bashrc`: pagers are `cat`, because the page scrolls, and `EDITOR` is
Hubert. The colours are the theme's; the faces `ansi.red`,
`ansi.bright-red` … change them. The page is `scheme/hubert/shell.scm`.
Commands have the tools of the project whose folder the page is in
([Project environments](#project-environments)).

### Help

Hubert describes itself, your `init.scm` included.

| Key | Shows |
|---|---|
| F1, then a key | What that key runs (without running it), the keymap it is bound in, what it does below that, and the command's source |
| Shift+F1 | Any command, option, keymap, hook or procedure, picked by name or by what it does; the name at the cursor comes first |
| Ctrl+F1 | Every key that works where you are |

The answers are on the `*help*` page: **Enter** follows the name at the
cursor (or the first one on the line), **Backspace** goes back. An option
shows its value, its default and the line for `init.scm`. Ctrl+Shift+P
`recent-commands` lists what you ran last, for "what did I just press?".
In Scheme: `(describe-name 'save)`; describe a hook of your own with
`(define-hook! 'name "What it is for.")`.

### REPL

**Alt+R** (`repl`) turns to the `*repl*` page: write Scheme after the
prompt and **Enter** evaluates it in the running Hubert, once it is a whole
expression (**Shift+Enter** makes a new line). Everything is there, the
built-in code and your `init.scm`, and a definition takes effect at once:
redefine a function and the commands that call it use the new one. An
expression may wait for you, as `(pick …)` and `(confirm …)` do.
`,doc NAME` describes a command, option or procedure,
`,source NAME` shows how it is defined, `,apropos TEXT` finds names; **Ctrl+R** picks an earlier expression and
**Ctrl+C** drops one that is unfinished or waits.

`hubert --repl` is the same from a terminal, for the Hubert on this
display. There Ctrl+C also stops an expression that runs on, and Ctrl+D
leaves. With a script on its input it prints only the results:

```sh
echo '(open-file "/etc/hosts")' | hubert --repl
```

Other programs that run Guile can be talked to from the same prompt.
`,to NAME` (or the command `repl-to`) turns to one, `,to hubert` back:

```scheme
(set-option! 'repl-programs
  '(("services" "schemium" "repl" "services")))
```

`(in 'NAME EXPRESSION …)` asks one inside an expression and gives you the
value, so parts can be put together; `,x` in it is the value of `x` here:

```scheme
(when (in 'services (service-running? (lookup-service 'backup)))
  (message "~a pages are open" (in 'page (length (all-pages)))))
```

Data (numbers, strings, symbols, lists, vectors) comes back as it is,
anything else (a window, a procedure) as the text it is written as. It
works in commands and at the prompt, not while `init.scm` loads.

Each expression is the last argument of that command, and what the command
prints is the answer. [Schemium](https://schemium.dev) sets it up for its
window manager, its browser and your Shepherd.

`hubert --repl` uses the socket `hubert FILE` uses, in your `$XDG_RUNTIME_DIR`: whoever
can write to that (your own programs) can run code in Hubert.

### Agenda page

**Alt+T** (`agenda`) gathers the Org headings marked TODO, NEXT or
WAITING from the `.org` files in `(option 'agenda-folders)` (`~/chats`,
where Schemer keeps each project's `tasks.org` and `inbox.org`, `~/org`,
`~/notes`). Tasks with a `SCHEDULED:` or `DEADLINE:` on the next line come
first by date (`!` when overdue), then the rest by project. **Enter** opens
the task, **T** cycles TODO → NEXT → WAITING, **D** marks it DONE (both
edit the file; an open buffer follows), **G** reads the files again.

### Compile page

**Alt+C** (`compile`) asks for a command to run in the project (the
nearest folder with `.git` or `.jj`): it offers the project's earlier
commands and what its files suggest (`cargo test`, `make`, `nix build`,
`guix build -f guix.scm` …); write any other and press Enter, or
**Alt+Enter** to take the text as written. The output streams into the
`*compile*` page and ends with `[done in 3.2 s]` or `[exit N …]`. **Enter**
on a line that names `file:line` or `file:line:col` opens it there;
**F8** and **Shift+F8** go to the next and previous one from anywhere.
On the page, **G** runs the command again and **Ctrl+C** stops it. The
command has the project's tools
([Project environments](#project-environments)).

### Project environments

A project can say which programs it needs, in a file `guix shell` or `nix
develop` reads. Hubert takes the nearest one, from your file's folder
upwards, and gives language servers, `compile` and the shell page these
programs: open the project and its compiler and language server are there.

| File | Loaded with |
|---|---|
| `manifest.scm` | `guix shell -m manifest.scm` |
| `guix.scm` | `guix shell -D -f guix.scm` |
| `flake.nix` | `nix develop` |

A file counts only when its program (`guix`, `nix`) is installed; if a
folder has several, the first in the table wins. `(option 'project-environments)` is
the table: take a row out, or set it to `'()` to turn this off.

**Hubert asks first.** These files are programs that come with the
project. Nothing of one runs until you say **Use them**, once per project;
the question comes with the first source file, compile or shell command
that needs an answer. Enter only shows you the file. When the file (or
`flake.lock`) changes, Hubert asks again before it loads the new version,
within ten seconds and without a restart. It looks at these files only, not
at others they load. **Never here** is remembered too; **Not now** holds
until Hubert ends. The answers are in
`~/.local/state/hubert/environments.scm`. The agent cannot give this
permission.

Loading runs in the background and can take minutes the first time; the
status line says so and `*environment*` shows the output. Meanwhile
compile and the shell page wait (Ctrl+C gives up) and the language server
starts when it is done. If it fails, you see the error and everything goes
on with Hubert's own `PATH`. The `project-environment` command loads it again.

Not covered: a Guix project with a `.fhs` file (see Schemium's `dev`). It
needs a container, so put `dev` before its commands yourself.

### Language servers

Opening a file starts its language server when the program is on `PATH`,
the project's own ([Project environments](#project-environments)) or yours
(`(option 'language-servers)`: rust-analyzer, pyright, gopls, nil,
clangd, typescript-language-server, guile-lsp-server), one per project
and language.

| Key | Command | |
|---|---|---|
| **Ctrl+Space** | `complete` | Names that fit at the cursor, in a picker: type on to narrow it, Enter takes one (with the import or include it needs, if the server adds that) |
| **F12**, **Alt+.** | `goto-definition` | The definition of what is at the cursor (several: a picker) |
| **Alt+I** | `describe-at-point` | The problem underlined at the cursor, else what the server knows about the name, in the status line |
| **Shift+F6** | `rename-symbol` | Another name, everywhere in the project |
| **Alt+Shift+F** | `format-text` | Format the file |
| **Alt+P** | `problems` | Everything the server reports, on the `*problems*` page, errors first; Enter or **F8** / **Shift+F8** go there |

What a server reports is underlined in the text while you type (a moment
after you stop), in the colours of the faces `diagnostic.error`,
`diagnostic.warning`, `diagnostic.info` and `diagnostic.hint`. The
`problems-count` status segment gives `E2 W5`.

Completion, a rename and formatting are one undo step each. A rename does
not save the files you have open; files that are not open change on disk,
and Hubert asks before it does that.

### The vc folder (jj)

**Alt+Shift+G** (`vc-folder`) shows the history of a jj repository as a
folder: `.vc/working` has your changes, a diff per file, `.vc/log` a folder
per change with its `message` and its diffs. You work on it with the file
browser and the editor, and Hubert runs jj:

- a new folder in `log/`, and diffs cut and pasted into it: a commit, its
  name the message
- a diff moved to another change's folder, or back to `working/`: it
  belongs there now
- a diff with some hunks deleted, saved (Save As) in a change's folder:
  that part goes there
- `message` edited, or the folder renamed: the description; a last line
  `bookmarks: main` sets bookmarks
- a diff deleted: that file is as it was before; a change's folder deleted:
  the change is abandoned
- **Ctrl+Z** takes back the last of these (what you typed in your files
  since stays), **F5** reads everything again, **F12** in a diff goes to
  that line of the file

`(set-option! 'vc-folder-changes 200)` shows more than the last 100
changes. It needs `jj`; for a git repository run `jj git init --colocate`
once.

### Changes page (git and jj)

**Alt+G** (`vc`) shows the repository of the folder you are looking
at on the `*changes*` page: jj when it has a `.jj` folder (also next to
`.git`), else git. Its lines are what the program prints (`git status
--porcelain`, `jj diff --summary`). On a file's line: **Enter** opens it,
**S** stages, **U** unstages (several files: put a cursor on each with
Ctrl+Alt+Down, or select their lines; **Shift+S**, **Shift+U**: everything),
**D** shows its diff on `*diff*` (on a heading line: the whole diff).
**C** commits (git) or describes the change (jj): the message opens in a
Hubert window through `hubert --wait`; save and close it to finish. **N**
starts a new jj change, **P** pushes, **L** shows the log on `*log*`,
**G** reads the repository again. Alt+G from `*diff*` or `*log*` returns
to the same repository.

For jj, **L** shows the stack from trunk to the working copy on `*log*`,
a change a line (`id  bookmarks | description`), and **F2** makes it text
you edit; **Ctrl+S** (or Ctrl+Enter) runs what the edits mean, **Escape**
puts it back:

| Edit | Runs |
|---|---|
| Change a description | `jj describe` (only the first line is shown; the rest is kept) |
| Delete a line (Ctrl+Shift+K) | `jj abandon` |
| Join a line to the one above (End, Delete) | `jj squash -u` into the one above |
| Change the bookmarks before the `|` | `jj bookmark set` / `jj bookmark delete` |
| Move lines (Alt+Up/Down) | `jj rebase -r`, each into its new place |

Every text key and cursor works meanwhile: Ctrl+D on a word in several
descriptions, Ctrl+Shift+L then End to append to each. **D** on a line
shows that change's diff.

### File browser

A folder opens as a read-only text buffer (one at a time; opening another
folder reuses it). Every folder you visit is added to zoxide. The commands
are Scheme (`scheme/hubert/files.scm`); Rust reads the folders, draws the
listing and does type-to-select.

| Keys | Action |
|---|---|
| Enter, Right | Open the file or folder |
| Left, Backspace | Parent folder (with the cursor on the folder you came from) |
| Alt+Left, Alt+Right, Alt+Up | History back, forward; parent |
| Space | Next entry (extends a type-to-select query while one runs) |
| Letters, digits, `-`, `_` | Jump to the best match (keys within 500 ms form one query; Space and `.` extend it, Backspace shortens it, Escape clears it) |
| `.` | Show or hide dotfiles (hidden at first) |
| `(` | Show or hide size and date |
| Tab | Open or close the folder as a subtree |
| Shift+Down/Up, Ctrl+Alt+Up/Down, Ctrl+A, Escape | Choose files as you select text: a selection over lines, a cursor on each (Ctrl+Alt+Down), all; Escape drops them. No marks of its own: the file commands act on every line a cursor or selection is on |
| Ctrl+C, Ctrl+X, Ctrl+V | Copy, cut, paste files (the chosen ones, or the one at the cursor) |
| Delete, Shift+Delete | Move to the trash, delete permanently (both ask first) |
| F2 | Rename: edit the names as text, then Ctrl+S or Ctrl+Enter applies, Escape aborts. A name with `/` moves the file into that folder |
| Ctrl+Shift+N | New file, or a folder if the name ends with `/` |
| F5 | Refresh |
| Shift+Enter | Open with the system app (`xdg-open`) |
| Alt+Shift+C | Copy the full path |
| Ctrl+O | Find a file below this folder (Ctrl+Shift+O picks any folder, zoxide's among them) |

Without keys, from Ctrl+Shift+P: `dired-copy-to` and `dired-move-to` (pick
the destination among zoxide's and recent folders), `dired-select-matching`
(select the names containing a text).

The trash follows the freedesktop.org specification. A file on another
drive (or btrfs subvolume) goes to `.Trash-$UID` at the top of that drive,
so trashing it is a rename rather than a copy to your home drive.

### Image viewer

A picture (PNG, JPEG, GIF, WebP, BMP, SVG) opens in the window like a file:
Enter in the file browser, or `hubert photo.jpg`. The arrows go through the
folder's pictures in the order the file browser lists them.

| Keys | Action |
|---|---|
| Right, Down, Space, Page Down | Next picture |
| Left, Up, Shift+Space, Page Up | Previous picture |
| Home, End | First, last |
| `+`, `-`, mouse wheel, pinch, Ctrl+two fingers | Zoom (the mouse: where it points) |
| `0`, `1`, Enter or double click | All of it, actual size, turn between them |
| Dragging, two fingers, Shift+arrows | Move in a picture larger than the window |
| Escape, Backspace | Back to the file browser, at this picture |
| Ctrl+C, Ctrl+X | Copy, cut the file (paste it in the file browser) |
| Delete, Shift+Delete, F2 | Trash, delete, rename |
| Shift+Enter, Alt+Shift+C | Open with the system app, copy the path |
| Ctrl+U | An SVG's text |

The pictures before and after are decoded ahead, so turning to them is
immediate. An SVG is drawn again at each size and stays sharp. Animations
play. The commands are Scheme (`scheme/hubert/images.scm`).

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
