# The paper flavour

A plan for one flavour of Hubert: a text editor that looks like a typeset
scientific article, and a file system you move through by folders and by
tags alike. Agreed with the user on 2026-12-26. ARCHITECTURE.md stays the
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
| Tags | In the path only; folder names are tags and are inherited (see below) |
| Dates, attributes | In the file name too (Denote style, ID to the second), hidden in normal mode; tags shown quietly |
| Search | One syntax for words, tags and every attribute, dates included |
| Status line | None: a running head and passing messages |
| Product | A profile of Hubert |

## Part 1: the page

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

## Part 2: everything is a folder

### Virtual folders

The file browser and the picker become one thing: a folder is a list of
entries, a picker is a folder with a filter line. Providers, written in
Scheme over Rust primitives, list entries and say what Enter, Delete and
rename do:

| Folder | Entries | Enter | Delete |
|---|---|---|---|
| `/…` | Files and folders | Open | Trash |
| `tags:/a/b/` | Files tagged a and b, flat; other tags as subfolders | Open | Remove the tag (asks) |
| `commands:/` | Every command | Run | — |
| `folders:/` | Every folder, zoxide's first | Go there | — |
| `search:/` | ripgrep hits for the typed text | Open at the hit | — |
| `git:/` | `status/`, `log/`, `branches/` | Diff, show, check out | Discard (asks) |
| `processes:/` | Processes | Details as a text file | End it (asks) |

Rust primitives: directory walks, ripgrep, zoxide and matching exist; new
are the tag index and process listing; git runs as a program on a
background thread.

### Tags and attributes: the name is the only store

Everything a user assigns to a file (its creation date, tags and other
attributes) lives in its path. No database, no extended attributes
(Syncthing does not sync them by default), no front matter. Editing tags,
attributes and location are the same operation: changing a path. Agreed
on 2026-12-26.

**Names** extend Emacs's Denote:

```
20261226T141205--linear-operators__math_physics+status=draft+rating=4.md
└─── created ───┘  └──── title ───┘ └─ tags ─┘ └──── attributes ────┘
```

| Part | Form | Meaning |
|---|---|---|
| `20261226T141205--` | Date and time to the second | `created`, and the file's identity (links use it) |
| `linear-operators` | Words joined by `-` | The title, shown as "linear operators" |
| `__math_physics` | Lowercase tags joined by `_` | The file's own tags |
| `+key=value` | Any number of them | Attributes (`status=draft`, `rating=4`) |

All parts are optional; a plain `notes.md` is a file with only a title.
The characters are safe on Windows and Android (Syncthing). With the date
first, `ls` and `fd` sort by creation without Hubert. Folders follow the
same grammar, and a folder's title is a tag too (`physics/` gives
`physics`; `physics__lectures/` gives `physics` and `lectures`).

**Tags**:

- A file's tags are its own plus those of every folder between a tag root
  (e.g. `~/Sync`, option `tag-roots`) and the file.
- A tag appears once on a path; a name tag a folder above already gives is
  redundant, and `tidy` drops it.
- A file in two top-level topics lives in one folder and carries the other
  as a name tag: `physics/linear-operators__math.md` has `physics` and
  `math`, like `math/linear-operators__physics.md`. Where it lives is
  storage, not meaning.
- **Real folders also show the files elsewhere that carry their tag**, set
  apart (dimmed, with where they live); option `folders-show-tagged`, on
  by default. Browsing the tree thus works like a tag folder.
- Operations are renames: adding a tag appends it to the name (in a tag
  folder: copy or move a file into `tags:/x/`); removing a tag the name
  carries renames; an inherited tag goes only by moving the file out,
  which the tag folder offers. Moving a file keeps its tag set: tags the
  old folders gave and the new ones don't move into the name, name tags
  the new folders give are dropped.
- **Tag folders are faceted**: `tags:/physics/` lists every file with
  `physics`, flat, and as subfolders the tags that occur with it, with
  counts; `tags:/physics/quantum/` narrows to both.

**Attributes** are declared in Scheme with a type, so searches compare
them correctly; a plugin may add any:

```scheme
(define-attribute rating 'number "How good, 1 to 5.")
(define-attribute status 'text "Where the note is." '(draft review done))
(set-attribute! path 'status 'done)       ; a rename
```

Built in: `created` (from the ID, else the file system's birth time, else
the modification time), and the file system's `modified`, `size`, `ext`
and `kind`, which change too often to live in names (renaming on every
save would be bad for Syncthing and git) but are searched the same way.
Undeclared attributes are text.

**Display.** Normal mode shows the title and, quietly, the tags; the date
and attributes are hidden. `(` shows them as columns. F2 edits the raw
names, where title, tags, date, attributes and location are all one text.
Type-to-select and plain search words match the title only.

**Search and sort**, one syntax in every folder's filter line:

```
operators #math -#draft  created:2026-12  modified:<7d  status:draft  rating:>=4  sort:-created
```

- Plain words match the title (orderless or fzf); `#tag`, `-#tag`.
- `key:value` equality; `key:>v`, `<`, `>=`, `<=`; ranges `key:a..b`.
- Dates as dates: `2026`, `2026-12`, `2026-12-26`, and relative (`<7d`,
  `>3w`).
- `sort:key`, `-` for descending, several keys allowed.
- Evaluated in Rust over the index; Scheme declares and decides. A saved
  view is a virtual folder: `query:/#physics modified:<30d sort:-modified`.

**Limits and rules**:

- Only files inside the tag roots are ever renamed into this form. Code
  folders stay out (renaming `main.rs` breaks builds); elsewhere names are
  read, never rewritten.
- Existing files without an ID keep working; they get the full form only
  on request (`file-it`, or when a tag is added), with the best creation
  date known. New notes are created in the full form.
- File names are limited to 255 bytes; Hubert warns before a rename would
  exceed it.
- Links between notes use the ID (`[[id:20261226T141205]]`), so renames and
  moves never break them.
- The index: a Rust walk of the tag roots (like fd: hidden and ignored
  entries skipped), parsing names into tags and attributes, kept in memory,
  refreshed on file operations, later by file watching.

Still open: folder names that should not be tags (`src`, `2024`: a stop
list or a marker), and whether tags follow symlinks.

## Order

1. Page: column, running head, paper themes and fonts — done.
2. Hard wrap (auto-fill) — done.
3. Hidden markup — done.
4. Inline and block objects (spec milestone 5) — done, with pictures;
   math with Typst — done.
5. Virtual folders: the provider API and one browser for folders and
   pickers; `commands:/`, `folders:/`, `search:/`.
6. Names, tags and attributes: the index, the search syntax, `tags:/`,
   the rename rules, `define-attribute`.
7. `git:/`, `processes:/`.
