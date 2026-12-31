# Looks: flavours, fonts, markup, themes

## Flavours

`(set-option! 'flavour 'paper)`, first thing in `init.scm`,
makes Hubert look like a typeset article: New Computer Modern (or
Libertinus) for text and Cascadia Code for code, a centred column of 80
characters with hard wrap while you type in Markdown, Org and text files,
warm paper colours (`paper-light`, `paper-dark`), a quiet
running head instead of a status line, floating pickers with a preview
pane. `hubert` is the default. A flavour only sets options, so settings
after it win; the paper flavour is described in [DESIGN.md](../DESIGN.md#the-paper-flavour).
The pieces work alone too: `(set-option! 'measure 80)` (Ctrl+Shift+P
`toggle-measure`), `(set-option! 'auto-fill '("md" "org" "txt"))` with
`(set-option! 'fill-column 72)` (Ctrl+Shift+P `toggle-auto-fill`; Alt+Q
`fill-paragraph` refills a paragraph anywhere), `(set-option! 'status-style 'running-head)` (or `'bar`,
`'none`), `(set-fonts! 'text '("Libertinus Serif") 'code '("Cascadia Code")
'size 18)`, `(set-running-head! 'text '((name modified)))`.

## A drawing on the page

`(set-option! 'page-drawing "~/village.png")`
puts a picture at the top of the page, with the text column laid over its
lower part. It scrolls away with the text:

<p align="center">
  <img src="img/page-drawing.png" alt="A Markdown page in the paper flavour: a pen drawing of hills, trees and a church spire at the top, the text on a sheet laid over its lower part" width="860"><br>
  <sub>A Markdown file in the paper flavour with a <code>page-drawing</code>: a detail of an etching by Augustin Hirschvogel, 1546 (Cleveland Museum of Art, CC0).</sub>
</p>

It shows with a `measure`, in the files `page-drawing-in` lists
(`'("md" "markdown" "org" "txt")`; add `"/"` for folders). A PNG with a
transparent background, about 2200 pixels wide and a third as high, works
best; [schemium](https://github.com/mariuswin/schemium) has two and a script
that makes one from a scanned etching. No picture comes with Hubert.

## Like a code editor

The same Hubert with one monospaced face, the full
width and dark colours, here in the flavours of
[schemium](https://github.com/mariuswin/schemium/blob/main/docs/flavours.md), beside its browser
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
  <img src="img/neon-deck.png" alt="Two Hubert windows in loud neon colours on dark purple: Rust code on the left, the init.scm that makes this look on the right, a hot pink status line below" width="860"><br>
  <sub>Example of what an <code>init.scm</code> can do, not a part of Hubert: not built in, not maintained, not a recommendation. Left some Rust, right the file that makes the look.</sub>
</p>

The whole look is the 42 lines on the right,
[docs/examples/neon-deck.scm](examples/neon-deck.scm): a palette, faces
with backgrounds and sizes, and a status line with a segment of its own.

## Fonts

Ctrl+Shift+P `choose-text-font`, `choose-code-font`,
`choose-ui-font` list the installed families and show each as you move
(Escape goes back). To keep a choice, put it in `init.scm`:
`(set-fonts! 'text '("Libertinus Serif" "DejaVu Serif") 'code '("Cascadia Code") 'size 18)`
(the first installed family in each list wins; families left out stay as
they are). Ctrl+Plus, Ctrl+Minus and Ctrl+0 zoom.

The serif faces must be installed (on NixOS: `newcomputermodern` and
`libertinus` in `fonts.packages`); Hubert says which are missing.

## Rendered markup

`(set-option! 'render-markup '("md" "org"))` (on in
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

## Themes

`(set-option! 'theme 'nord)` picks a colour scheme: `light`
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

## Status line

`set-status-line!` gives, per context (`text` or `dired`),
the segments on the left and on the right. Built-in segments are filled in
by Rust as it draws, so drawing never waits for Scheme: `modified`, `name`,
`path`, `message`, `position`, `cursors`, `lines`, `language`,
`line-ending`, `wrap`, `encoding`, `mode-name`, and in the file browser
`chosen` ("3 chosen" when several lines are), `entries`, `hidden`. A string is shown as it is; a list of
segments is joined by single spaces; empty segments are left out. A segment
from `define-status-segment` is computed by Scheme after every event and
sent when its text changes, so keep it quick.
