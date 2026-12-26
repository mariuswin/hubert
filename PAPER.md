# The paper flavour

A plan for one flavour of Hubert: a text editor that looks like a typeset
scientific article. Agreed with the user on 2026-12-26. ARCHITECTURE.md stays the
spec for the core; this file is the plan for the flavour and the parts of
the core it needs. Deviations from the spec go into DEVIATIONS.md as usual.

A flavour is a Scheme profile, not a fork: `(set-option! 'flavour 'paper)`
(`scheme/hubert/flavours.scm`). Every primitive it needs is part of Hubert,
so any flavour can use it.

## Decisions

| Question | Decision |
|---|---|
| Column width | Configurable (`measure`), 80 characters to start |
| Hard wrap | Real line breaks, automatically while typing (auto-fill) |
| Fonts | New Computer Modern and Libertinus for text; Cascadia Code for code |
| Math | Typst syntax, and LaTeX converted to Typst (mitex) |
| Markup | Hidden outside the cursor's line (`**bold**` shows as bold) |
| Status line | None: a running head and passing messages |
| Product | A profile of Hubert |

## The page

1. **A centred column** — done. `measure` sets the text width in
   characters (the width of "0" in the text face, the CSS `ch` unit),
   centred; soft wrap follows it. Applies to text and the file browser.
2. **No status line** — done. `status-style`: `bar`, `running-head` (a
   small centred header: file name and an unsaved dot,
   `set-running-head!`) or `none`; without the bar, messages appear in the
   bottom margin for four seconds.
3. **Paper themes and fonts** — done. `paper-light` and `paper-dark`
   (warm paper, near-black ink, quiet syntax colours, headings in the ink
   colour at 1.35, 1.18, 1.06× size); `set-fonts!` chooses text, code and
   UI families at run time.
4. **Hard wrap** — done. Auto-fill breaks lines at `fill-column` (80) as
   you type, in the file types listed in the `auto-fill` option (the paper
   flavour lists md, markdown, org, txt); Alt+Q `fill-paragraph` refills
   the paragraph around the cursor. By character count; a list item
   continues with a hanging indent, a quote repeats its `>`. Headings,
   tables, Org keywords and code blocks are never filled. An edit inside
   a paragraph reflows it downwards like a word processor: the words that
   no longer fit move to the start of the next line of the paragraph.
   Lines are never joined by deleting, so deliberate line breaks stay
   (Alt+Q joins). The break runs in Rust on every keystroke, as part of
   the typing undo step, rather than in Scheme as first planned: a round
   trip per key would let typed keys queue behind it. Scheme decides where
   it is on and at which column. A line filled at 80 characters fits an
   80-character column in a proportional face, because prose is narrower
   on average than "0".
5. **Hidden markup** — done. The layout can show a byte range as
   nothing, as other text or as an object; such a range holds no cursor
   position. Rules are Scheme data (`markup.scm`): a regular expression
   with an action per capture group (hide, replace, lay a face, render as
   formula or picture), tried in order, `'opaque` rules protecting their
   content. Markdown and Org rules come built in: emphasis markers (the
   rule also sets the face, so Org's multi-word emphasis is bold even
   where the grammar does not say so), heading marks, link targets, code
   backticks, bullets as "•", task boxes as ☐ and ☑, Org's `#+title:`.
   Code blocks are left alone. The lines with a cursor show their source.
   Option `render-markup` (file extensions; the paper flavour turns it on
   for md, markdown and org). Rules run per visible line; what spans
   lines (code blocks, multi-line formulas) is found by one scan per
   buffer version.
   Objects (spec milestone 5) — done: an inline object sits in a line like
   a large glyph (the row grows to it); a block object sits below its
   line, centred, scaled down to the text width. Pictures are block
   objects: `![…](path)` in Markdown, `[[file:x.png]]` in Org (PNG, JPEG,
   GIF, WebP, BMP, SVG), decoded on worker threads; until then the link
   shows. A line holding only a picture link takes no height; under the
   cursor its source shows above the picture.
6. **Math** — done. `$…$` sits in the line on the text's baseline;
   `$$…$$` and `\[…\]` on a line of their own (also over several lines)
   are displayed, centred. Typst math by default; LaTeX (`\(…\)`, `\[…\]`,
   or any formula with a backslash) is converted by mitex first. Rendered
   by the Typst library on the object workers (a few milliseconds each),
   cached by source, size, colour and scale, in the theme's ink colour,
   with Typst's bundled New Computer Modern Math. A formula that does not
   compile shows its source. The lines of a formula with the cursor show
   their source, and nothing is compiled while you type in it.

Smaller points to settle on the way: code files in the paper flavour
(probably set in the code face as a whole), the picker's sizes with serif
faces, hiding the scrollbar.

## Order

1. Page: column, running head, paper themes and fonts — done.
2. Hard wrap (auto-fill) — done.
3. Hidden markup — done.
4. Inline and block objects (spec milestone 5) — done, with pictures;
   math with Typst — done.

Set aside on 2026-12-26: virtual folders (one browser for folders and
pickers, `git:/`, `processes:/`) and tags and attributes kept in file
names. Not planned for now.
