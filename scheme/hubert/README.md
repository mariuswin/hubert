# scheme/

Guile modules that define Hubert's behaviour: commands, options, modes,
keymaps, faces and hooks. Empty until milestone 3 (Guile embedding); in
milestone 1 the CUA keymap is hard-coded in `render/src/editor.rs`.

Planned layout (from ARCHITECTURE.md):

- `hubert/keymaps/cua.scm` — the default global CUA keymap
- `hubert/commands.scm` — `define-command` and the built-in commands
- `hubert/options.scm` — `define-option`
- `hubert/modes/` — major and minor modes
