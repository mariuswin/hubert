# scheme/hubert

The Scheme that defines Hubert's behaviour, loaded in this order and
compiled into the binary (set `HUBERT_SCHEME_DIR` to this folder to load
them from disk instead):

| File | Contents |
|---|---|
| `core.scm` | The boundary to Rust (`%request`, `%query`, `%next-event`, `%set-keymaps`, `%log`), commands, keymaps, options, hooks, status line segments, the event loop with suspendable commands, pickers, dialogs, file jobs |
| `kinds.scm` | Kinds and `q`: `define-kind`, the built-in kinds (note, mark, visit, file, project, site, pass), `search` (a search as text), `act`, `field`, `since`, `before`, `sort-by`, `limit` and the record accessors; the agent never sees hidden kinds (pass) or anything under `~/pass` |
| `ai.scm` | What the agent may do: commands with `#:ai 'free` or `'ask` are its tools (`ai-tools`), `ai-call` checks and runs each call, the tools `eval-scheme` (Guile's sandbox with `q`), `read-file` and `propose-edit` (which asks first when an edit adds an `#:ai`); `accept-proposal`, `reject-proposal`, `next-proposal` |
| `ui.scm` | The picker options (`picker-layout`, `picker-preview`) and their commands, `set-option`, the default status line, the page (`measure`, `fill-column`, `auto-fill`, `status-style`, `set-running-head!`, `set-fonts!`, zoom) |
| `markup.scm` | Rendered markup: `markup-rule`, `set-markup-rules!`, `add-markup-rule!`, the Markdown and Org rules, the `render-markup` option |
| `themes.scm` | Colour schemes: `define-theme`, `define-palette-theme`, the built-in themes, the `theme` option, `load-theme`, `toggle-dark-mode` |
| `flavours.scm` | Whole looks as sets of options: `define-flavour`, the `hubert` and `paper` flavours, the `flavour` option |
| `keys.scm` | Built-in commands (carried out in Rust) and the CUA, global and picker keymaps |
| `search.scm` | The searches: recent files, folders, files, project search, lines, buffers, command palette |
| `files.scm` | The file browser: every command (open, history, marks, file clipboard, copy, move, trash, rename, create) over Rust's listing primitives, and its keymaps |
| `images.scm` | The image viewer: every command (through the folder, zoom, trash, rename) over Rust's primitives, and its keymap |
| `shell.scm`, `shell.bash` | Shell pages: running commands in a page's Bash, history, completion, full-screen programs, and the keymap; what that Bash reads at its start |
| `find.scm` | One search over your things: `find-thing`, the `*find*` page (open, rename, delete) |
| `help.scm` | Self-description: `describe-key`, `describe`, `describe-keys`, `recent-commands`, `describe-name`, the `*help*` page |

`scheme/tests/run.scm` tests what runs without the editor (kinds, q, ai.scm);
`cargo test` runs it.

Then `~/.config/hubert/init.scm`, if it exists. See
[docs/scheme.md](../../docs/scheme.md).
