# Default keys

These are the bindings in `scheme/hubert/*.scm`. Every command is one
chord, held together; there are no key sequences. The grammar: an arrow
moves, **Shift** selects on the way (or reverses: Shift+Tab, Shift+F8),
**Ctrl** takes a bigger unit (word, paragraph, file) or the CUA action,
**Ctrl+Shift** the wider form of a Ctrl key (Ctrl+F this buffer,
Ctrl+Shift+F the project; Ctrl+O files, Ctrl+Shift+O folders), **Alt**
moves lines and goes back and forth in history, **Ctrl+Alt** works on
cursors, and **Alt+letter** turns to a page (Alt+G version control,
Alt+S shell ...).

## Editing (CUA)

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

## Searches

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

## File browser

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

## Image viewer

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
