# Working on code

Compiling, the tools of a project, language servers, and jj and git.

## Compile page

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

## Project environments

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

## Language servers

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

## The vc folder (jj)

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

## Changes page (git and jj)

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
