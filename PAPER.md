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
4. **Hard wrap.** `fill-paragraph` and auto-fill at `measure` characters
   in prose modes (Markdown, Org, plain text): Rust primitive that refills
   a range (by character count, keeping list and quote prefixes), Scheme
   decides when (after a space typed past the measure). A line filled at
   80 characters fits an 80-character column in a proportional face,
   because prose is narrower on average than "0".
5. **Hidden markup.** A layout primitive to hide or replace ranges
   (zero-width or substituted runs, skipped by the cursor), and per-mode
   rules in Scheme: emphasis markers, heading marks, link targets, list
   bullets as "•". The cursor's line shows its source.
6. **Math.** `$…$` inline and `$$…$$` as a block, rendered by the Typst
   library on a background thread, cached by source and colour, ink in the
   theme's colour; LaTeX (`\(…\)`, `\[…\]`, or `$…$` with backslashes) goes
   through mitex first. The cursor on a formula shows its source. Needs the
   inline and block objects of the spec's milestone 5, which come first.
   Cost: binary size and build time, and Typst's math fonts.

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

### Tags: the path is the only store

There is exactly one place tags live: the path. No database, no extended
attributes (Syncthing does not sync them by default), no front matter.
Editing tags and moving files are the same operation: changing a path.

- **A file's tags** are the tags of every folder between a tag root (e.g.
  `~/Sync`, option `tag-roots`) and the file, plus its own tags.
- **Names** are `title__tag1_tag2.ext`. A folder's title is a tag too
  (`physics/` gives `physics`; `physics__lectures/` gives `physics` and
  `lectures`); a file's title is not. Tags are lowercase, words joined by
  `-`, separated by `_`.
- **Canonical form**: a tag appears once on a path. A name tag that a
  folder above already gives is redundant; `tidy` drops it.
- **Operations**, all renames:
  - adding a tag appends it to the name (in a tag folder: copy or move a
    file into `tags:/x/`);
  - removing a tag the name carries renames; a tag inherited from a folder
    can only go by moving the file out, which the tag folder offers;
  - moving a file keeps its tags by default: tags the old folders gave and
    the new ones don't move into the name, and name tags the new folders
    give are dropped. Reorganising the tree never loses a tag;
  - the rename-as-text of the file browser (F2) works on whole relative
    paths in tag folders: edit `research/physics/notes__exam.md` freely.
- **Tag folders are faceted**: `tags:/physics/` lists every file with
  `physics`, flat, and as subfolders the tags that occur together with it,
  with counts; `tags:/physics/quantum/` narrows to both. It feels like
  walking folders, but nothing moves.
- **The index**: a Rust walk of the tag roots (like fd: hidden and ignored
  entries skipped), parsing paths into tag sets, kept in memory, refreshed
  on file operations, later by file watching.

Open questions:

1. Folder names that should not be tags (`src`, `2024`, `misc`): a stop
   list, or a marker in the name (e.g. a leading `_`)?
2. Dates or IDs in names, Denote style (`20261226T1412--title__tags`), or
   titles only?
3. Do tags follow symlinks?
4. Can a file outside the tag roots have tags (from its name only)?

## Order

1. Page: column, running head, paper themes and fonts — done.
2. Hard wrap (auto-fill).
3. Hidden markup.
4. Inline and block objects (spec milestone 5), then math with Typst.
5. Virtual folders: the provider API and one browser for folders and
   pickers; `commands:/`, `folders:/`, `search:/`.
6. Tags: the index, `tags:/`, the rename rules.
7. `git:/`, `processes:/`.
