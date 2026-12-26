# scheme/hubert

The Scheme that defines Hubert's behaviour, loaded in this order and
compiled into the binary (set `HUBERT_SCHEME_DIR` to this folder to load
them from disk instead):

| File | Contents |
|---|---|
| `core.scm` | The boundary to Rust (`%request`, `%query`, `%next-event`, `%set-keymaps`), commands, keymaps, hooks, the event loop with suspendable commands, pickers |
| `keys.scm` | Built-in commands (carried out in Rust) and the CUA, global and picker keymaps |
| `search.scm` | The searches: recent files, folders, files, project search, lines, buffers, command palette |
| `files.scm` | The file browser's commands and keymaps |

Then `~/.config/hubert/init.scm`, if it exists. See the README's "Programming
Hubert in Scheme".
