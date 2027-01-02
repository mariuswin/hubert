# Programming Hubert in Scheme

Hubert embeds Guile 3 on its own thread. Every command and every key
binding is Scheme: the built-in files in [`scheme/hubert/`](../scheme/hubert)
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

After a change, `check-config` (or `hubert --check-config`) loads your
`init.scm` in a separate process and says what is wrong; `hubert --safe`
starts without it ([Installing](install.md)).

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
| `(answer-proposal-by-id id accept? [expected-before])` | `propose` returns an integer ID unique for the process (including across windows and closed buffers), or an error string. Answer only that live proposal, without cursor fallback, focus changes or saving. Like `answer-proposal`, returns `(path old proposed now accepted?)`, where `now` is the proposal range just before answering. Missing, stale or ambiguous IDs and failed guards return `#f` without answering. Optional `expected-before` is the **full original text**, not just `old`: the buffer must have been clean and free of proposals, this must be its only proposal, and no text edits (even undone ones) may have intervened. Checked atomically with the answer. |
| `(proposal-chat! name)` | After creating the chat output page, register its name in that window (`#f` clears it). While it is active, `buffer-text` and `propose` can use a document open in another window. `next-proposal` opens or focuses the document without switching away from the chat page. Return with the window manager. |
| `(dired-state)`, `(dired-entries)`, `(dired-do op arg ...)` | The file browser's state and view (see `files.scm`) |
| `(define-option name default "doc" [choices])`, `(option 'name)`, `(set-option! 'name value)` | Options (Ctrl+Shift+P `set-option` changes them too) |
| `(define-theme ...)`, `(define-palette-theme ...)`, `(apply-theme 'name)` | Colour schemes (`themes.scm`) |
| `(set-status-line! context left right [separator])`, `(define-status-segment (name) body ...)` | The status line |
| `(add-hook! 'after-command proc)`, `'option-changed`, `'dired-visit`, `'process-output`, `'process-exit`, `'shell-event`, `'proposal-answered`, `'repl-input`, `'environment-changed`, `'tick` (every 10 s) | Hooks |
| `(run-command 'name)`, `(all-commands)`, `(keys-for-command 'name)` | The registry |

Process sends queue in order on a worker. The queue holds up to 64 waiting
messages and charges up to 8 MiB including the active message. A full queue,
a failed write or 30 seconds without progress while writing stops that child
process group. The exit hook lets the caller abandon outstanding requests.
An idle process with nothing to write has no such deadline.

A failing command shows its error in the status line (and on stderr); the
editor keeps running. Set `HUBERT_SCHEME_DIR=scheme/hubert` to load the
built-in files from disk instead of the binary, to change them without
rebuilding, and `HUBERT_DEBUG=1` to log Scheme's start-up time and every key
with its physical code.
