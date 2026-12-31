# Build, install, run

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

## Install `hubert` on PATH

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
       [--standalone] [--wait] [--run COMMAND] [--safe] [--bench-scroll [--bench-out FILE] [--bench-frames-scale F]]
hubert --check-config [FILE]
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

If Hubert no longer works with your `init.scm`, `hubert --safe` starts one
without it (and so without every file it loads), as a process of its own;
mend the file there. To find a mistake before it matters,
`hubert --check-config` loads `init.scm` in a process without a window,
prints what is wrong and exits with 1 if anything is; the command
`check-config` does it from inside Hubert. It takes another file too. It
finds errors that happen while the file loads (also one that never ends),
not those in a command you run later. The file does run: only what it asks
the editor to do is left out.

Unsaved text survives a crash: modified buffers are copied every 5 seconds
to `~/.local/state/hubert/recover/`, and after a crash the next start says
so; `recover-files` opens that folder.

Files that other programs change (git checkout, jj, a build, an agent)
are read again within a second when their buffer has no unsaved changes;
otherwise the status line tells you, and saving overwrites the file.

Without `--font`, Hubert uses the first installed family of Inter, Noto Sans,
IBM Plex Sans, Cantarell, Source Sans 3, Ubuntu, DejaVu Sans, Liberation Sans,
FreeSans.
