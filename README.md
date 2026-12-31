<picture>
  <source media="(prefers-color-scheme: dark)" srcset="logo/hubert-dark.svg">
  <img src="logo/hubert-light.svg" alt="Hubert: a brush-stroke h cut out of a square" width="120">
</picture>

# Hubert

**A calm text editor that looks like paper and is programmed in Scheme.**

[Install](#build-and-run) | [Keys](docs/keys.md) | [Configure](docs/scheme.md) | [Design](DESIGN.md) | [schemium.dev](https://schemium.dev)

Hubert is a native editor for Linux, in Rust with
[GPUI](https://crates.io/crates/gpui) and
[Guile](https://www.gnu.org/software/guile/). It is as open to change as
Emacs, and meant to be pleasant before you have changed anything:

- **Typeset while you write:** In the paper flavour, tables, pictures and
  formulas (Typst or LaTeX) in Markdown and Org are rendered in the text you
  edit. Put the cursor on one and you see its source.
- **Scheme all the way up:** Every command and every key is Guile. Change
  one at the REPL (Alt+R) and the running editor uses it.
- **Keys you already know:** Ctrl+C, Ctrl+V and Ctrl+Z do what you think.
  Every command is one chord, and it stays in the same place on every
  keyboard layout.
- **Fast:** A 100,000-line file scrolls at 116 to 119 fps in 4K, measured on
  a laptop ([how](docs/internals.md#scroll-benchmark)). Drawing never waits
  for Scheme or the parser.
- **One way to find things:** Files, lines, commands, notes and bookmarks
  all come up in the same picker, with a preview.
- **For code too:** Tree-sitter, language servers, git and jj. It loads a
  project's `guix shell` or `nix develop` tools, and asks you first.
- **Folders, pictures and a shell:** They open in the same window as your
  text, and mostly take the same keys.
- **Room for an agent:** [Schemer](https://github.com/mariuswin/schemer)
  uses Hubert's commands as its tools. Its edits are proposals in your
  text, for you to accept or reject.

<p align="center">
  <a href="docs/media/paper-org-edit.mp4"><img src="docs/media/paper-org-edit.gif" alt="Screen recording: the cursor moves through an Org file; the formula, picture link and table header it stands on turn into their source, and back into typeset form when it leaves" width="680"></a><br>
  <sub>An Org file in the paper flavour. Where the cursor stands you edit the source; when it leaves, the line is typeset again. <a href="docs/media/paper-org-edit.mp4">Full video (MP4)</a></sub>
</p>

## Build and run

With [Nix](https://nixos.org), which brings the Rust toolchain, Guile and the
libraries:

```sh
git clone https://github.com/mariuswin/hubert && cd hubert
nix develop -c cargo run --release -- README.md
```

Give it a folder instead of a file and you get the file browser.
`scripts/install.sh` puts a `hubert` command on your `PATH`.

On Guix, Hubert is packaged in
[Schemium](https://github.com/mariuswin/schemium), a whole desktop built
around it. Linux only, on Wayland or X11.

Options, `EDITOR`, and keeping the installed one current:
[docs/install.md](docs/install.md).

## Make it yours

```scheme
;; ~/.config/hubert/init.scm
(set-option! 'flavour 'paper)

(define-command (open-notes)
  "Open my notes."
  (open-file (string-append (home-directory) "/notes.md")))
(bind! global-map "Alt+KeyN" 'open-notes)
```

The command is in the palette (Ctrl+Shift+P) with its description, like the
built-in ones. If you lose track of what a key does, press **F1** and then
the key.

How far this goes is up to you. Both of these are Hubert:

| The paper flavour, with a drawing | 42 lines of `init.scm` |
|---|---|
| ![A Markdown page in the paper flavour: a pen drawing of hills, trees and a church spire at the top, the text on a sheet laid over its lower part](docs/img/page-drawing.png) | ![Two Hubert windows in loud neon colours on dark purple: Rust code on the left, the init.scm that makes this look on the right, a hot pink status line below](docs/img/neon-deck.png) |

The right one is an [example](docs/examples/neon-deck.scm), not a
recommendation.

## Documentation

| Document | What is in it |
|---|---|
| [Install](docs/install.md) | Building, options, one process for all windows, crash recovery |
| [Keys](docs/keys.md) | Editing, searches, the file browser, the image viewer |
| [Pages](docs/pages.md) | Finding your things, the shell, help, the REPL, the agenda |
| [Code](docs/code.md) | Compiling, project tools, language servers, git and jj |
| [Looks](docs/looks.md) | Flavours, fonts, rendered markup, themes, the status line |
| [Scheme](docs/scheme.md) | Commands, keymaps, pickers, hooks, and the main procedures |
| [Internals](docs/internals.md) | Repository layout, how the view works, the benchmark |
| [Design](DESIGN.md) | How it is built, and why |

## Status

Young, and changing daily. Everything above works. Still to come: a mode for
very large files, video, and modal editing. See the
[milestones](DESIGN.md#milestones).

## License

MPL-2.0 (helix-core, which Hubert uses and may vendor, is MPL-2.0).
