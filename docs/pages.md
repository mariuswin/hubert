# Pages: search, shell, help, REPL, agenda

## Find your things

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

## Shell page

**Alt+S** (`shell`) focuses a Hubert window showing a shell in the folder
you are looking at, or opens one with a Bash of your own and your `~/.bashrc`.
`cd` changes which folder matches. **Alt+Shift+S** always opens a fresh
window. Use Gliver to return; the window you came from stays as it was.

What you write after the prompt is text like any other; **Enter** runs
it. Colours, progress bars and programs that ask something work as in a
terminal, and `[exit N]` shows when a command failed.

| Keys | Action |
|---|---|
| Enter | Run the command, or send the line to the program that runs. In the output: open the file, folder or address under the cursor (also Ctrl+click) |
| Shift+Enter | A new line in the command |
| Up, Down | Earlier and later commands that start with what you typed (in a command of several lines: move, until its first or last) |
| Ctrl+R | Pick an earlier command; the history is kept over restarts |
| Tab | Complete, as Bash does; a picker shows several choices |
| Ctrl+C | Stop the program; copy, if something is selected; at the prompt, drop the line |
| Ctrl+D | End of input for the program that runs |
| Alt+S, Alt+Shift+S | Focus or open a shell window here, open a fresh one |
| Ctrl+W | Close the shell (asks if something runs); the window stays if it has other work |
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
([Project environments](code.md#project-environments)).

## Help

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

## REPL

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

## Agenda page

**Alt+T** (`agenda`) gathers the Org headings marked TODO, NEXT or
WAITING from the `.org` files in `(option 'agenda-folders)` (`~/chats`,
where Schemer keeps each project's `tasks.org` and `inbox.org`, `~/org`,
`~/notes`). Tasks with a `SCHEDULED:` or `DEADLINE:` on the next line come
first by date (`!` when overdue), then the rest by project. **Enter** opens
the task, **T** cycles TODO → NEXT → WAITING, **D** marks it DONE (both
edit the file; an open buffer follows), **G** reads the files again.
