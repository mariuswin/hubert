//! The editor view: one buffer, its layout state and the hard-coded CUA
//! commands of milestone 1. Keymaps move to Guile in milestone 3.

use std::ops::Range;
use std::time::Duration;

use std::sync::Arc;

use futures::StreamExt;
use gpui::{
    App, Bounds, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, ScrollEvent, ShapedLine, Task, UTF16Selection, Window, actions, div, point,
    prelude::*, px, size,
};
use hubert_core::fill::{self, Syntax};
use hubert_core::style::{OWNER_PROPOSAL, OWNER_SYNTAX, StyledRange};
use hubert_core::syntax::{SyntaxEvent, SyntaxWorker};
use hubert_core::{Buffer, EditKind, Rope, Selection};

use crate::element::EditorElement;
use crate::gpui_shaper::{GpuiShaper, MarkupContext, StyleTable};
use crate::markup::{Regions, Rules};
use crate::objects::ObjectStore;
use crate::theme::Theme;
use crate::view::ViewLayout;

actions!(
    editor,
    [
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        MoveWordLeft,
        MoveWordRight,
        SelectWordLeft,
        SelectWordRight,
        MoveLineStart,
        MoveLineEnd,
        SelectLineStart,
        SelectLineEnd,
        MoveDocStart,
        MoveDocEnd,
        SelectDocStart,
        SelectDocEnd,
        PageUp,
        PageDown,
        SelectPageUp,
        SelectPageDown,
        SelectAll,
        Backspace,
        Delete,
        Newline,
        Tab,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        FillParagraph,
        DeleteWordBackward,
        DeleteWordForward,
        DeleteToLineStart,
        DeleteToLineEnd,
        DeleteLine,
        OpenLineBelow,
        OpenLineAbove,
        Outdent,
        MoveLinesUp,
        MoveLinesDown,
        DuplicateLinesUp,
        DuplicateLinesDown,
        SelectLine,
        CollapseSelection,
        AddCursorAbove,
        AddCursorBelow,
        SelectNextOccurrence,
        SelectAllOccurrences,
        SplitLines,
        SeekRight,
        SeekLeft,
        SelectSeekRight,
        SelectSeekLeft,
        MoveParagraphUp,
        MoveParagraphDown,
        SelectParagraphUp,
        SelectParagraphDown,
        FlashJump,
        FlashSelect,
    ]
);

/// A cursor motion over more lines than this is a jump, which Alt+Left
/// returns from.
pub const JUMP_LINES: usize = 10;

/// Label characters for flash jumps, the home row first.
const FLASH_LABELS: &str = "asdfghjklqwertyuiopzxcvbnm";

/// A flash jump in progress.
pub(crate) struct Flash {
    /// Shift+F2: select from the cursor to the target.
    extend: bool,
    query: String,
    /// (match start, where its label sits, the label).
    pub(crate) labels: Vec<(usize, usize, char)>,
}

/// Inserts text at every cursor, as typing does. Used for keys that were
/// queued behind a running Scheme command and for Scheme's `insert`.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = editor, no_json)]
pub struct InsertText(pub String);

/// Layout parameters of the editor. Colours and fonts come from the
/// [`Theme`]'s faces.
#[derive(Clone)]
pub struct EditorStyle {
    pub font_size: Pixels,
    /// Row height as a multiple of the font size.
    pub line_height: f32,
    /// Tab stop width in multiples of the font size.
    pub tab_width_em: f32,
    pub padding: Pixels,
}

impl EditorStyle {
    pub fn new(font_size: Pixels) -> Self {
        Self { font_size, line_height: 1.45, tab_width_em: 2.0, padding: px(12.) }
    }

    /// Row height of the default face.
    pub fn row_height(&self) -> f32 {
        (f32::from(self.font_size) * self.line_height).round()
    }

    pub fn tab_width(&self) -> f32 {
        f32::from(self.font_size) * self.tab_width_em
    }
}

/// Events for the views that embed an editor (file browser, pickers).
#[derive(Debug, Clone)]
pub enum EditorEvent {
    /// Text typed into a read-only buffer.
    TypedReadOnly(String),
    /// The text changed.
    Edited,
    /// The cursor or selection moved.
    Moved,
    /// The cursor jumped (more than [`JUMP_LINES`] lines) from this
    /// position, for the window's jump list (Alt+Left).
    Jumped(usize),
    /// The text area has room for another number of rows and columns.
    Resized,
    /// Ctrl+click: go where the text at the cursor points.
    Followed,
}

/// A shell page is at least this wide (in characters) where the window has
/// the room, whatever the measure for prose.
const TERMINAL_COLUMNS: usize = 100;

/// One measured frame of the editor element.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameSample {
    /// Time spent laying out the viewport (shaping only lines not cached).
    pub layout_us: u32,
    /// Time spent painting the visible lines, selection and cursor.
    pub paint_us: u32,
    /// Lines in the viewport.
    pub lines: u32,
    /// Lines that had to be shaped (cache misses) this frame.
    pub shaped: u32,
}

/// Something that drives the editor once per frame (used by the scroll
/// benchmark). Returns false when finished.
pub type FrameDriver = Box<dyn FnMut(&mut Editor, Option<FrameSample>, &mut Window, &mut App) -> bool>;

pub struct Editor {
    pub buffer: Buffer,
    pub view: ViewLayout<ShapedLine>,
    pub style: EditorStyle,
    pub theme: Arc<Theme>,
    pub(crate) table: StyleTable,
    pub soft_wrap: bool,
    pub show_scrollbar: bool,
    /// Fill the element with the theme background (off when embedded).
    pub paint_background: bool,
    /// Tree-sitter highlighting for this editor's buffers.
    pub highlighting: bool,
    /// Text column width in characters (the width of "0" in the default
    /// face), centred in the element; None uses the full width.
    pub measure: Option<usize>,
    /// A drawing at the top of the page, the text column laid over its
    /// lower part; only with a [`Self::measure`] and an object store.
    pub drawing: Option<std::path::PathBuf>,
    /// A shell page: the code font, tabs of eight columns, and room for
    /// at least [`TERMINAL_COLUMNS`]. See [`Self::set_terminal`].
    terminal: bool,
    /// Rows and columns the text area has room for, in the default face.
    pub(crate) grid: (usize, usize),
    /// Hard wrap while typing: (fill column in characters, markup).
    pub auto_fill: Option<(usize, Syntax)>,
    /// For a buffer without a file: a file name whose language and markup
    /// it is shown with ("page.md"). See [`Editor::set_page_type`].
    page_type: Option<std::path::PathBuf>,
    /// Rendered markup: the rules and the syntax they are for.
    pub markup: Option<(Arc<Rules>, Syntax)>,
    /// The first line of the table the cursor is in (see
    /// [`Self::align_table`]), and whether the next edit is an undo or
    /// redo, which leaves tables as they are.
    table_at: Option<usize>,
    undoing: bool,
    /// The cursor after the last command, for which way it went into a
    /// table's hidden pipes.
    last_head: usize,
    /// A seek waiting for its character (Ctrl+Alt+Right/Left): forward,
    /// extend.
    seek: Option<(bool, bool)>,
    /// The character of the last seek, which the same keys pressed twice
    /// seek again.
    last_seek: Option<char>,
    /// A seek just landed and Ctrl+Alt are still held: the arrow alone
    /// seeks the same character again.
    seek_held: bool,
    /// A flash jump in progress (F2): what is typed, and the labels on
    /// the screen's matches.
    pub(crate) flash: Option<Flash>,
    /// The cursor after the last command, the start of the next jump.
    jump_from: usize,
    /// Code blocks and multi-line formulas, for a buffer version.
    pub(crate) regions: Option<(u64, Arc<Regions>)>,
    /// Rendered formulas and pictures (shared by the app).
    pub objects: Option<ObjectStore>,
    _objects_task: Option<Task<()>>,
    /// Width of "0" for the style key it was measured with.
    pub(crate) zero_width: Option<(u64, f32)>,
    /// Language of the buffer, once the syntax worker found one.
    pub language: Option<String>,
    syntax: Option<SyntaxWorker>,
    _syntax_task: Option<Task<()>>,
    /// Highlights requested and received: (version, chars start, end).
    syntax_inflight: Option<(u64, usize, usize)>,
    syntax_have: Option<(u64, usize, usize)>,
    focus_handle: FocusHandle,
    pub(crate) autoscroll: bool,
    pub(crate) selecting: bool,
    pub(crate) cursor_visible: bool,
    blink_epoch: usize,
    _blink_task: Option<Task<()>>,
    /// IME composition range (chars).
    pub(crate) marked: Option<Range<usize>>,
    pub(crate) text_bounds: Option<Bounds<Pixels>>,
    pub(crate) scrollbar_drag: Option<f32>,
    pub(crate) scrollbar_track: Option<Bounds<Pixels>>,
    /// Per-frame driver (benchmark); receives the previous frame's sample.
    pub driver: Option<FrameDriver>,
    pub last_sample: Option<FrameSample>,
    /// Proposals version and faces generation the proposal marks were
    /// made for.
    proposals_marked: Option<(u64, u64)>,
}

impl Editor {
    pub fn new(buffer: Buffer, style: EditorStyle, theme: Arc<Theme>, cx: &mut Context<Self>) -> Self {
        let view = ViewLayout::new(buffer.text().len_lines(), style.row_height());
        let table = StyleTable::new(style.line_height);
        let mut e = Self {
            buffer,
            view,
            style,
            theme,
            table,
            soft_wrap: true,
            show_scrollbar: true,
            paint_background: true,
            highlighting: true,
            measure: None,
            drawing: None,
            terminal: false,
            grid: (0, 0),
            auto_fill: None,
            page_type: None,
            markup: None,
            table_at: None,
            undoing: false,
            last_head: 0,
            seek: None,
            last_seek: None,
            seek_held: false,
            flash: None,
            jump_from: 0,
            regions: None,
            objects: None,
            _objects_task: None,
            zero_width: None,
            language: None,
            syntax: None,
            _syntax_task: None,
            syntax_inflight: None,
            syntax_have: None,
            focus_handle: cx.focus_handle(),
            autoscroll: false,
            selecting: false,
            cursor_visible: true,
            blink_epoch: 0,
            _blink_task: None,
            marked: None,
            text_bounds: None,
            scrollbar_drag: None,
            scrollbar_track: None,
            driver: None,
            last_sample: None,
            proposals_marked: None,
        };
        e.restart_blink(cx);
        e
    }

    /// Lays the proposal face over the proposals, when they or the faces
    /// changed.
    pub(crate) fn mark_proposals(&mut self) {
        let now = (self.buffer.proposals_version(), self.theme.faces.generation());
        if self.proposals_marked == Some(now) {
            return;
        }
        self.proposals_marked = Some(now);
        self.buffer.styles.clear_owner(OWNER_PROPOSAL);
        let Some(face) = self.theme.faces.id("proposal") else { return };
        let ranges: Vec<StyledRange> = self
            .buffer
            .proposals()
            .iter()
            .filter(|p| p.start < p.end)
            .map(|p| StyledRange { start: p.start, end: p.end, face, priority: 10, owner: OWNER_PROPOSAL })
            .collect();
        self.buffer.styles.add(ranges);
    }

    /// Replaces the buffer (a file was opened).
    pub fn set_buffer(&mut self, buffer: Buffer, cx: &mut Context<Self>) {
        self.buffer = buffer;
        self.buffer.drain_line_edits();
        self.view.reset(self.buffer.text());
        self.marked = None;
        self.start_syntax(cx);
        cx.notify();
    }

    /// The file name that says what the text is: the buffer's path, else
    /// the page type.
    pub fn type_path(&self) -> Option<&std::path::Path> {
        self.buffer.path().or(self.page_type.as_deref())
    }

    /// Highlights a buffer without a file as if it were called `name`.
    pub fn set_page_type(&mut self, name: Option<std::path::PathBuf>, cx: &mut Context<Self>) {
        if self.page_type != name {
            self.page_type = name;
            self.start_syntax(cx);
            cx.notify();
        }
    }

    /// Shows rendered markup with `rules` (None: the plain source).
    pub fn set_markup(&mut self, markup: Option<(Arc<Rules>, Syntax)>, cx: &mut Context<Self>) {
        self.markup = markup;
        self.regions = None;
        cx.notify();
    }

    /// The store rendered objects come from; the editor repaints whenever
    /// one is ready.
    pub fn set_objects(&mut self, store: ObjectStore, cx: &mut Context<Self>) {
        let mut done = store.subscribe();
        self.objects = Some(store);
        self._objects_task = Some(cx.spawn(async move |this, cx| {
            while done.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));
    }

    /// Switches the colour scheme (face ids stay the same).
    pub fn set_theme(&mut self, theme: Arc<Theme>, cx: &mut Context<Self>) {
        self.theme = if self.terminal { Arc::new(theme.in_code_font()) } else { theme };
        cx.notify();
    }

    /// Shows the page as a shell's: see [`Self::terminal`].
    pub fn set_terminal(&mut self, cx: &mut Context<Self>) {
        self.terminal = true;
        self.set_theme(self.theme.clone(), cx);
    }

    /// The column's width in characters: the measure, but not less than a
    /// shell page needs.
    pub(crate) fn columns(&self) -> Option<usize> {
        self.measure.map(|m| if self.terminal { m.max(TERMINAL_COLUMNS) } else { m })
    }

    /// Rows and columns the text area has room for; (0, 0) before the
    /// first frame.
    pub fn grid(&self) -> (usize, usize) {
        self.grid
    }

    /// The width of a tab, `zero` being the width of "0".
    pub(crate) fn tab_width(&self, zero: f32) -> f32 {
        if self.terminal { 8.0 * zero } else { self.style.tab_width() }
    }

    /// Whether the cursor is on the screen (or nothing was shown yet).
    fn cursor_in_view(&self) -> bool {
        if self.view.visible().is_empty() {
            return true;
        }
        let head = self.buffer.selection().primary().head;
        self.view
            .cursor_point(self.buffer.text(), head)
            .is_some_and(|(_, y, h)| y + h > 0.0 && y < self.view.viewport_height())
    }

    /// Puts `text` in the place of what is typed on a page, the cursor `at`
    /// characters into it.
    pub fn change_input(&mut self, text: &str, at: usize, cx: &mut Context<Self>) {
        self.buffer.set_input(text, at);
        self.edited(cx);
    }

    /// Changes the output of a page with `f`, which returns how many lines
    /// it dropped at the top. The view follows the cursor only if it was
    /// on the screen: who scrolled up to read stays there.
    pub fn change_output(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Buffer) -> usize) {
        let follow = self.cursor_in_view();
        let dropped = f(&mut self.buffer);
        self.sync_edits();
        if dropped > 0 {
            self.view.scroll.line = self.view.scroll.line.saturating_sub(dropped);
        }
        self.autoscroll |= follow;
        cx.notify();
    }

    /// Call after replacing the text through [`Buffer::replace_all`],
    /// adding to it with [`Buffer::append_generated`] or changing styles
    /// directly: re-syncs layout state.
    pub fn text_replaced(&mut self, cx: &mut Context<Self>) {
        if !self.sync_edits()
            && let Some(w) = &self.syntax
        {
            // Replaced as a whole: parse it anew.
            w.open(self.buffer.version(), self.buffer.text().clone(), self.type_path().map(Into::into));
        }
        self.autoscroll = true;
        cx.notify();
    }

    pub fn focus_handle_ref(&self) -> &FocusHandle {
        &self.focus_handle
    }

    // ----- syntax highlighting ----------------------------------------------

    /// (Re)starts the syntax worker for the current buffer.
    fn start_syntax(&mut self, cx: &mut Context<Self>) {
        self.buffer.drain_changes();
        self.buffer.styles.clear_owner(OWNER_SYNTAX);
        self.syntax = None;
        self._syntax_task = None;
        self.syntax_inflight = None;
        self.syntax_have = None;
        self.language = None;
        if !self.highlighting {
            return;
        }
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let worker = SyntaxWorker::spawn(self.theme.scopes.clone(), move |e| {
            let _ = tx.unbounded_send(e);
        });
        worker.open(self.buffer.version(), self.buffer.text().clone(), self.type_path().map(Into::into));
        self.syntax = Some(worker);
        self._syntax_task = Some(cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.next().await {
                if this.update(cx, |e, cx| e.on_syntax(ev, cx)).is_err() {
                    break;
                }
            }
        }));
    }

    fn on_syntax(&mut self, ev: SyntaxEvent, cx: &mut Context<Self>) {
        match ev {
            SyntaxEvent::Language(l) => self.language = l,
            SyntaxEvent::Highlights(b) => {
                self.syntax_inflight = None;
                if b.version == self.buffer.version() {
                    let faces = &self.theme.scope_faces;
                    self.buffer.styles.clear_owner(OWNER_SYNTAX);
                    self.buffer.styles.add(b.spans.iter().filter_map(|&(start, end, scope)| {
                        Some(StyledRange {
                            start,
                            end,
                            face: *faces.get(scope as usize)?,
                            priority: 0,
                            owner: OWNER_SYNTAX,
                        })
                    }));
                    self.syntax_have = Some((b.version, b.start, b.end));
                }
            }
        }
        cx.notify();
    }

    /// Asks the worker for highlights around the visible lines unless the
    /// current ones already cover them. Called after each layout.
    pub(crate) fn request_highlights(&mut self) {
        let (Some(worker), Some(_)) = (&self.syntax, &self.language) else { return };
        let (Some(first), Some(last)) = (self.view.visible().first(), self.view.visible().last()) else { return };
        let rope = self.buffer.text();
        let version = self.buffer.version();
        let lines = rope.len_lines();
        let (first, last) = (first.line, last.line);
        let vis = (rope.line_to_char(first), rope.line_to_char((last + 1).min(lines)));
        let covers =
            |r: Option<(u64, usize, usize)>| r.is_some_and(|(v, a, b)| v == version && a <= vis.0 && b >= vis.1);
        if covers(self.syntax_have) || covers(self.syntax_inflight) {
            return;
        }
        if self.syntax_inflight.is_some_and(|(v, ..)| v == version) {
            return; // one request per version in flight
        }
        let margin = (last - first + 1) * 2;
        let start = rope.line_to_char(first.saturating_sub(margin));
        let end = rope.line_to_char((last + 1 + margin).min(lines));
        worker.highlight(version, start, end);
        self.syntax_inflight = Some((version, start, end));
    }

    // ----- bookkeeping after commands --------------------------------------

    /// After a command that moved the cursor without editing.
    pub fn moved(&mut self, cx: &mut Context<Self>) {
        self.seek = None;
        self.flash = None;
        self.seek_held = false;
        self.note_jump(cx);
        if self.align_table(false) {
            self.sync_edits();
            cx.emit(EditorEvent::Edited);
        }
        self.view.goal_x = None;
        self.autoscroll = true;
        self.restart_blink(cx);
        cx.notify();
        cx.emit(EditorEvent::Moved);
    }

    /// After an edit not made by typing here (the agent's proposal, an
    /// answer to one): like [`Self::edited`], but the view stays where it is.
    pub fn edited_elsewhere(&mut self, cx: &mut Context<Self>) {
        self.sync_edits();
        cx.notify();
        cx.emit(EditorEvent::Edited);
    }

    /// Hands the buffer's edits to the view and the syntax worker; whether
    /// there were any.
    fn sync_edits(&mut self) -> bool {
        let edits = self.buffer.drain_line_edits();
        self.view.apply_edits(self.buffer.text(), &edits);
        let changes = self.buffer.drain_changes();
        let any = !changes.is_empty();
        if let Some(w) = &self.syntax {
            let n = changes.len() as u64;
            let v = self.buffer.version();
            for (i, (_, cs)) in changes.into_iter().enumerate() {
                w.edit(v + 1 + i as u64 - n, cs);
            }
        }
        self.marked = None;
        any
    }

    /// After a command that edited the text.
    fn edited(&mut self, cx: &mut Context<Self>) {
        self.flash = None;
        self.jump_from = self.buffer.selection().primary().head;
        self.sync_edits();
        if self.align_table(true) {
            self.sync_edits();
        }
        self.moved(cx);
        cx.emit(EditorEvent::Edited);
    }

    // ----- tables ----------------------------------------------------------

    /// Keeps the Org or Markdown table the cursor is in aligned, as Emacs
    /// does: when the cursor comes into it, and after an edit in it (not
    /// an undo or redo), its lines are padded so the pipes line up; the
    /// cursor stays in its cell. The alignment joins the edit's undo step.
    /// Returns whether it changed the text.
    fn align_table(&mut self, edited: bool) -> bool {
        let undoing = std::mem::take(&mut self.undoing);
        let syntax = match &self.markup {
            Some((_, s @ (Syntax::Markdown | Syntax::Org))) => *s,
            _ => return false,
        };
        let text = self.buffer.text().clone();
        let sel = self.buffer.selection();
        // A selection being made stays as it is; the table aligns once the
        // cursor is a point again.
        if sel.iter().count() > 1 || !sel.primary().is_empty() {
            return false;
        }
        let mut head = sel.primary().head;
        let last_head = std::mem::replace(&mut self.last_head, head);
        let n = text.char_to_line(head);
        let line_of = |i: usize| -> String { text.line(i).chars().filter(|c| *c != '\n' && *c != '\r').collect() };
        let is_table = |l: &str| l.trim_start().starts_with('|');
        if !is_table(&line_of(n)) {
            self.table_at = None;
            return false;
        }
        // The pipes and padding are hidden: the cursor goes on past them
        // into the next cell (or back to the previous one), never stays
        // where typing would break the row.
        let line = line_of(n);
        let start = text.line_to_char(n);
        let col = head - start;
        let ranges: Vec<(usize, usize)> = hubert_core::table::cell_ranges(&line, syntax)
            .into_iter()
            .map(|(a, b)| (line[..a].chars().count(), line[..b].chars().count()))
            .collect();
        if !ranges.is_empty() && !ranges.iter().any(|&(a, b)| a <= col && col <= b) {
            let forward = head >= last_head;
            let before = ranges.iter().rev().find(|&&(_, b)| b < col).map(|r| r.1);
            let after = ranges.iter().find(|&&(a, _)| a > col).map(|r| r.0);
            let to = if forward { after.or(before) } else { before.or(after) };
            if let Some(to) = to {
                head = start + to;
                self.buffer.set_selection(Selection::point(head));
                self.last_head = head;
            }
        }
        let (mut first, mut last) = (n, n);
        while first > 0 && is_table(&line_of(first - 1)) {
            first -= 1;
        }
        while last + 1 < text.len_lines() && is_table(&line_of(last + 1)) {
            last += 1;
        }
        let entered = self.table_at != Some(first);
        self.table_at = Some(first);
        if undoing || !(entered || edited) || self.buffer.is_read_only() {
            return false;
        }
        let above: Vec<String> = text.lines().take(first).map(|l| l.to_string()).collect();
        if fill::in_code_block(above.iter().map(String::as_str), first, syntax) {
            return false;
        }
        let lines: Vec<String> = (first..=last).map(line_of).collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let Some(aligned) = hubert_core::table::align_table(&refs, syntax) else { return false };
        if aligned == lines {
            return false;
        }
        let from = text.line_to_char(first);
        let to = from + lines.iter().map(|l| l.chars().count()).sum::<usize>() + (last - first);
        // A proposal waiting for an answer stays as it was proposed (and
        // where it is): the table aligns after the answer.
        if self.buffer.proposals().iter().any(|p| p.start <= to && from <= p.end) {
            return false;
        }
        let col = head - text.line_to_char(n);
        let (cell, offset) = hubert_core::table::cursor_in_cell(&lines[n - first], col, syntax);
        let new_col = hubert_core::table::cell_column(&aligned[n - first], cell, offset, syntax);
        let line_start = from + aligned[..n - first].iter().map(|l| l.chars().count() + 1).sum::<usize>();
        let kind = self.buffer.pending_kind().unwrap_or(EditKind::Other);
        self.buffer.replace_range(from, to, &aligned.join("\n"), kind);
        self.buffer.set_selection(Selection::point(line_start + new_col));
        self.last_head = line_start + new_col;
        true
    }

    // ----- hard wrap -------------------------------------------------------

    /// Hard wrap while typing, as part of the typing undo step (single
    /// cursor only). A line longer than the fill column breaks at its last
    /// space that fits; if the break is after the cursor (an edit inside a
    /// paragraph), the overflow joins the next line of the paragraph, and
    /// that line is checked in turn. Lines are never joined otherwise, so
    /// deliberate line breaks stay.
    fn auto_fill_line(&mut self) {
        let Some((width, syntax)) = self.auto_fill else { return };
        if self.buffer.selection().len() != 1 {
            return;
        }
        let line_of =
            |text: &Rope, n: usize| -> String { text.line(n).chars().filter(|c| *c != '\n' && *c != '\r').collect() };
        let mut n = self.buffer.text().char_to_line(self.buffer.selection().primary().head);
        let lines: Vec<String> = self.buffer.text().lines().take(n).map(|l| l.to_string()).collect();
        if fill::in_code_block(lines.iter().map(String::as_str), n, syntax) {
            return;
        }
        for _ in 0..256 {
            let text = self.buffer.text();
            let cursor = self.buffer.selection().primary().head;
            let start = text.line_to_char(n);
            let line = line_of(text, n);
            let Some((from, to, cont)) = fill::break_line(&line, width, syntax) else { return };
            let ins = format!("\n{cont}");
            self.buffer.replace_range(start + from, start + to, &ins, EditKind::Insert);
            if start + to <= cursor {
                let cursor = cursor + ins.chars().count() - (to - from);
                self.buffer.set_selection(Selection::point(cursor));
                n += 1;
                continue;
            }
            let cursor = cursor.min(start + from); // it may sit in the replaced spaces
            self.buffer.set_selection(Selection::point(cursor));
            // The overflow (now line n + 1) runs on into the next line if
            // that continues the paragraph.
            let text = self.buffer.text();
            if n + 2 < text.len_lines() {
                let next = line_of(text, n + 2);
                if let fill::LineKind::Text { first, item: false, .. } = fill::classify(&next, syntax) {
                    let end = text.line_to_char(n + 1) + line_of(text, n + 1).chars().count();
                    let resume = text.line_to_char(n + 2) + first;
                    self.buffer.replace_range(end, resume, " ", EditKind::Insert);
                    self.buffer.set_selection(Selection::point(cursor));
                }
            }
            n += 1;
        }
    }

    /// Refills the paragraph around the cursor at the fill column (80 when
    /// auto-fill is off). Returns false if the cursor is not in fillable
    /// text.
    pub fn fill_paragraph(&mut self, cx: &mut Context<Self>) -> bool {
        if self.buffer.is_read_only() {
            return false;
        }
        let (width, syntax) = self.auto_fill.unwrap_or((80, Syntax::Text));
        let text = self.buffer.text();
        let cursor = self.buffer.selection().primary().head;
        let n = text.char_to_line(cursor);
        let owned: Vec<String> =
            text.lines().map(|l| l.chars().filter(|c| *c != '\n' && *c != '\r').collect()).collect();
        let lines: Vec<&str> = owned.iter().map(String::as_str).collect();
        let Some((first, last)) = fill::paragraph_at(&lines, n, syntax) else { return false };
        let from = text.line_to_char(first);
        let to = from + lines[first..=last].iter().map(|l| l.chars().count()).sum::<usize>() + (last - first);
        // The cursor stays after the same number of non-blank chars.
        let solid = text.slice(from..cursor.max(from)).chars().filter(|c| !c.is_whitespace()).count();
        let filled = fill::fill_lines(&lines[first..=last], width, syntax).join("\n");
        if text.slice(from..to) == filled.as_str() {
            return true;
        }
        let mut seen = 0;
        let mut offset = filled.chars().count();
        for (i, c) in filled.chars().enumerate() {
            if seen == solid {
                offset = i;
                break;
            }
            if !c.is_whitespace() {
                seen += 1;
            }
        }
        self.buffer.replace_range(from, to, &filled, EditKind::Other);
        self.buffer.set_selection(Selection::point(from + offset));
        self.edited(cx);
        true
    }

    fn restart_blink(&mut self, cx: &mut Context<Self>) {
        self.cursor_visible = true;
        self.blink_epoch += 1;
        let epoch = self.blink_epoch;
        // Blinks for about ten seconds after the last key, then stays on, so
        // an idle window draws nothing (Emacs stops after ten blinks too).
        const BLINKS: usize = 20;
        self._blink_task = Some(cx.spawn(async move |this, cx| {
            for n in 1..=BLINKS {
                cx.background_executor().timer(Duration::from_millis(530)).await;
                let alive = this.update(cx, |e, cx| {
                    if e.blink_epoch != epoch {
                        return false;
                    }
                    e.cursor_visible = n == BLINKS || !e.cursor_visible;
                    cx.notify();
                    true
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        }));
    }

    // ----- motion ----------------------------------------------------------

    /// Tells the window where the cursor was when it went far (not by
    /// rows or pages: those are walking, not jumping).
    fn note_jump(&mut self, cx: &mut Context<Self>) {
        let text = self.buffer.text();
        let head = self.buffer.selection().primary().head.min(text.len_chars());
        let from = self.jump_from.min(text.len_chars());
        if text.char_to_line(head).abs_diff(text.char_to_line(from)) > JUMP_LINES {
            cx.emit(EditorEvent::Jumped(from));
        }
        self.jump_from = head;
    }

    /// Puts the cursor at `pos` without it counting as a jump (the window's
    /// Alt+Left/Right going back to it).
    pub fn go_to(&mut self, pos: usize, cx: &mut Context<Self>) {
        let pos = pos.min(self.buffer.text().len_chars());
        self.buffer.set_selection(Selection::point(pos));
        self.jump_from = pos;
        self.autoscroll = true;
        self.moved(cx);
    }

    /// Ctrl+Alt+Right/Left (Shift: selecting): the next typed character is
    /// sought on the line. The same keys again before a character seek the
    /// last one again.
    fn start_seek(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        match (self.seek, self.last_seek) {
            (Some(pending), Some(c)) if pending == (forward, extend) || self.seek_held => {
                self.seek_char(c, forward, extend, cx);
            }
            (None, Some(c)) if self.seek_held => self.seek_char(c, forward, extend, cx),
            _ => self.seek = Some((forward, extend)),
        }
    }

    fn seek_char(&mut self, c: char, forward: bool, extend: bool, cx: &mut Context<Self>) {
        self.last_seek = Some(c);
        self.buffer.seek_char(c, forward, extend);
        self.moved(cx);
        self.seek_held = true;
    }

    /// F2 (Shift+F2: selecting): jump to a match on the screen. Typed
    /// characters narrow the matches, a label jumps.
    fn start_flash(&mut self, extend: bool, cx: &mut Context<Self>) {
        self.seek = None;
        self.flash = Some(Flash { extend, query: String::new(), labels: Vec::new() });
        cx.notify();
    }

    /// Whether a flash jump takes the keys.
    pub fn flash_active(&self) -> bool {
        self.flash.is_some()
    }

    /// What the status line shows while a flash jump runs.
    pub fn flash_prompt(&self) -> Option<String> {
        self.flash.as_ref().map(|f| format!("Jump: {}", f.query))
    }

    pub fn cancel_flash(&mut self, cx: &mut Context<Self>) {
        self.flash = None;
        cx.notify();
    }

    /// A character typed during a flash jump: a label jumps, anything else
    /// lengthens the query.
    pub fn flash_type(&mut self, c: char, cx: &mut Context<Self>) {
        let Some(f) = &mut self.flash else { return };
        if let Some(&(target, _, _)) = f.labels.iter().find(|l| l.2 == c) {
            let extend = f.extend;
            self.flash_jump(target, extend, cx);
            return;
        }
        f.query.push(c);
        self.flash_matches();
        cx.notify();
    }

    /// Backspace during a flash jump.
    pub fn flash_backspace(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &mut self.flash else { return };
        f.query.pop();
        self.flash_matches();
        cx.notify();
    }

    /// Labels every match of the query on the screen, nearest the cursor
    /// first. A label is never a character that follows a match, so typing
    /// on narrows and a label always jumps. Lower case matches either case.
    fn flash_matches(&mut self) {
        let Some(f) = &mut self.flash else { return };
        f.labels.clear();
        if f.query.is_empty() {
            return;
        }
        let fold = !f.query.chars().any(char::is_uppercase);
        let norm = |t: &str| if fold { t.to_lowercase() } else { t.to_string() };
        let query: Vec<char> = norm(&f.query).chars().collect();
        let head = self.buffer.selection().primary().head;
        let mut found: Vec<(usize, Option<char>)> = Vec::new();
        for line in self.view.visible() {
            let chars: Vec<char> = line.text.chars().collect();
            // Fold char by char so indices stay char indices.
            let folded: Vec<char> =
                chars.iter().map(|&c| if fold { c.to_lowercase().next().unwrap_or(c) } else { c }).collect();
            if folded.len() < query.len() {
                continue;
            }
            for i in 0..=folded.len() - query.len() {
                if folded[i..i + query.len()] == query[..] {
                    found.push((line.char_start + i, folded.get(i + query.len()).copied()));
                }
            }
        }
        let next: std::collections::HashSet<char> = found.iter().filter_map(|m| m.1).collect();
        found.sort_by_key(|m| m.0.abs_diff(head));
        let mut labels = FLASH_LABELS.chars().filter(|c| !next.contains(c));
        let n = query.len();
        for (start, _) in found {
            let Some(l) = labels.next() else { break };
            f.labels.push((start, start + n, l));
        }
    }

    fn flash_jump(&mut self, target: usize, extend: bool, cx: &mut Context<Self>) {
        let from = self.buffer.selection().primary().head;
        cx.emit(EditorEvent::Jumped(from));
        self.flash = None;
        if extend {
            self.buffer.move_heads(true, |_, _| target);
        } else {
            self.buffer.set_selection(Selection::point(target));
        }
        self.jump_from = target;
        self.moved(cx);
    }

    /// Whether a seek waits for its character.
    pub fn seek_pending(&self) -> bool {
        self.seek.is_some()
    }

    /// The character for a pending seek, typed with Ctrl+Alt still held
    /// (the keymap would take it otherwise).
    pub fn seek_with(&mut self, c: char, cx: &mut Context<Self>) -> bool {
        let mut buf = [0u8; 4];
        self.take_seek(c.encode_utf8(&mut buf), cx)
    }

    /// Takes typed `text` as the character a pending seek waits for.
    fn take_seek(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some((forward, extend)) = self.seek else { return false };
        let mut chars = text.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            self.seek = None;
            return false;
        };
        self.seek_char(c, forward, extend, cx);
        true
    }

    fn horizontal(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        self.buffer.move_horizontally(forward, extend);
        self.moved(cx);
    }

    fn vertical_by(&mut self, dy: f32, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        let heads: Vec<usize> = self.buffer.selection().iter().map(|r| r.head).collect();
        let heads = self.heads_by(dy, &heads, window);
        let mut it = heads.into_iter();
        self.buffer.move_heads(extend, |_, _| it.next().unwrap_or(0));
        self.after_vertical(cx);
    }

    /// Ctrl+Alt+Up/Down: a new cursor a row above the topmost cursor (below
    /// the lowest), at the same x as the primary.
    fn add_cursor_by(&mut self, dy: f32, window: &mut Window, cx: &mut Context<Self>) {
        let heads = self.buffer.selection().iter().map(|r| r.head);
        let edge = if dy < 0.0 { heads.min() } else { heads.max() }.unwrap_or(0);
        let new = self.heads_by(dy, &[edge], window)[0];
        if new != edge {
            self.buffer.add_cursor(new);
        }
        self.after_vertical(cx);
    }

    /// Where each of `heads` goes a distance `dy` down (up when negative),
    /// all at the primary's goal x, through the lines as they are painted.
    fn heads_by(&mut self, dy: f32, heads: &[usize], window: &mut Window) -> Vec<usize> {
        let goal = self.view.goal_x;
        let tab = self.tab_width(self.zero_width.map_or(0.0, |(_, w)| w));
        let rope = self.buffer.text().clone();
        // Lines laid out as they are painted (rendered markup, a table's
        // source unwrapped), so a row down is the row below on screen.
        if let Some((_, syntax)) = &self.markup {
            let version = self.buffer.version();
            if self.regions.as_ref().is_none_or(|(v, _)| *v != version) {
                self.regions = Some((version, Arc::new(crate::markup::scan(&rope, *syntax))));
            }
        }
        let mut cursors: Vec<usize> = self.buffer.selection().iter().map(|r| r.head).collect();
        cursors.sort_unstable();
        let base_dir = self.buffer.path().and_then(|p| p.parent()).map(|p| p.to_path_buf());
        let math_color = self.theme.faces.default_face().foreground.unwrap_or(hubert_core::style::Rgba(0x000000ff));
        let measure = self.text_bounds.map_or(0.0, |b| f32::from(b.size.width));
        let mut shaper = GpuiShaper::new(window.text_system(), &mut self.table, &self.buffer, &self.theme.faces, tab);
        if let (Some((rules, _)), Some((_, regions))) = (&self.markup, &self.regions) {
            shaper.markup = Some(MarkupContext {
                rules,
                regions,
                cursors: &cursors,
                objects: self.objects.as_ref(),
                base_dir: base_dir.as_deref(),
                math_size: f32::from(self.style.font_size),
                math_color,
                scale: window.scale_factor(),
                measure,
            });
        }
        let view = &mut self.view;
        // All ranges share one goal x; it comes from the primary when unset.
        let primary_head = self.buffer.selection().primary().head;
        view.goal_x = goal;
        let _ = view.move_vertical(&rope, primary_head, 0.0, &mut shaper);
        let goal = view.goal_x;
        let mut moved = Vec::new();
        for &head in heads {
            view.goal_x = goal;
            moved.push(view.move_vertical(&rope, head, dy, &mut shaper));
        }
        view.goal_x = goal;
        moved
    }

    /// The end of a vertical motion: it keeps the goal x, unlike `moved`.
    fn after_vertical(&mut self, cx: &mut Context<Self>) {
        self.seek = None;
        self.jump_from = self.buffer.selection().primary().head;
        let goal = self.view.goal_x;
        if self.align_table(false) {
            self.sync_edits();
            cx.emit(EditorEvent::Edited);
        }
        self.view.goal_x = goal;
        self.autoscroll = true;
        self.restart_blink(cx);
        cx.notify();
        cx.emit(EditorEvent::Moved);
    }

    fn row(&self) -> f32 {
        self.style.row_height()
    }

    fn page(&self) -> f32 {
        (self.view.viewport_height() - self.row()).max(self.row())
    }

    fn page_by(&mut self, down: bool, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        let dy = if down { self.page() } else { -self.page() };
        self.view.scroll_by(dy);
        self.vertical_by(dy, extend, window, cx);
    }

    fn move_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.horizontal(false, false, cx)
    }
    fn move_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        self.horizontal(true, false, cx)
    }
    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.horizontal(false, true, cx)
    }
    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.horizontal(true, true, cx)
    }
    fn move_up(&mut self, _: &MoveUp, w: &mut Window, cx: &mut Context<Self>) {
        let r = self.row();
        self.vertical_by(-r, false, w, cx)
    }
    fn move_down(&mut self, _: &MoveDown, w: &mut Window, cx: &mut Context<Self>) {
        let r = self.row();
        self.vertical_by(r, false, w, cx)
    }
    fn select_up(&mut self, _: &SelectUp, w: &mut Window, cx: &mut Context<Self>) {
        let r = self.row();
        self.vertical_by(-r, true, w, cx)
    }
    fn select_down(&mut self, _: &SelectDown, w: &mut Window, cx: &mut Context<Self>) {
        let r = self.row();
        self.vertical_by(r, true, w, cx)
    }
    fn move_word_left(&mut self, _: &MoveWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_word(false, false);
        self.moved(cx)
    }
    fn move_word_right(&mut self, _: &MoveWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_word(true, false);
        self.moved(cx)
    }
    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_word(false, true);
        self.moved(cx)
    }
    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_word(true, true);
        self.moved(cx)
    }
    fn move_line_start(&mut self, _: &MoveLineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_line_start(false);
        self.moved(cx)
    }
    fn move_line_end(&mut self, _: &MoveLineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_line_end(false);
        self.moved(cx)
    }
    fn select_line_start(&mut self, _: &SelectLineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_line_start(true);
        self.moved(cx)
    }
    fn select_line_end(&mut self, _: &SelectLineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_line_end(true);
        self.moved(cx)
    }
    fn move_doc_start(&mut self, _: &MoveDocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_doc_start(false);
        self.moved(cx)
    }
    fn move_doc_end(&mut self, _: &MoveDocEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_doc_end(false);
        self.moved(cx)
    }
    fn select_doc_start(&mut self, _: &SelectDocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_doc_start(true);
        self.moved(cx)
    }
    fn select_doc_end(&mut self, _: &SelectDocEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_doc_end(true);
        self.moved(cx)
    }
    fn page_up(&mut self, _: &PageUp, w: &mut Window, cx: &mut Context<Self>) {
        self.page_by(false, false, w, cx)
    }
    fn page_down(&mut self, _: &PageDown, w: &mut Window, cx: &mut Context<Self>) {
        self.page_by(true, false, w, cx)
    }
    fn select_page_up(&mut self, _: &SelectPageUp, w: &mut Window, cx: &mut Context<Self>) {
        self.page_by(false, true, w, cx)
    }
    fn select_page_down(&mut self, _: &SelectPageDown, w: &mut Window, cx: &mut Context<Self>) {
        self.page_by(true, true, w, cx)
    }
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.select_all();
        self.moved(cx)
    }

    // ----- editing ---------------------------------------------------------

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.delete_backward();
        self.edited(cx)
    }
    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.delete_forward();
        self.edited(cx)
    }
    fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.insert_newline();
        self.edited(cx)
    }
    /// Tab: indents the lines when a selection spans several, else
    /// inserts a tab.
    fn tab(&mut self, _: &Tab, _: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.selection_spans_lines() {
            self.buffer.indent_lines(false);
        } else {
            self.buffer.insert_text("\t");
        }
        self.edited(cx)
    }
    fn delete_word_backward(&mut self, _: &DeleteWordBackward, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.delete_word(false);
        self.edited(cx)
    }
    fn delete_word_forward(&mut self, _: &DeleteWordForward, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.delete_word(true);
        self.edited(cx)
    }
    fn delete_to_line_start(&mut self, _: &DeleteToLineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.delete_to_line_edge(false);
        self.edited(cx)
    }
    fn delete_to_line_end(&mut self, _: &DeleteToLineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.delete_to_line_edge(true);
        self.edited(cx)
    }
    fn delete_line(&mut self, _: &DeleteLine, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.delete_lines();
        self.edited(cx)
    }
    fn open_line_below(&mut self, _: &OpenLineBelow, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.open_line(true);
        self.edited(cx)
    }
    fn open_line_above(&mut self, _: &OpenLineAbove, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.open_line(false);
        self.edited(cx)
    }
    fn outdent(&mut self, _: &Outdent, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.indent_lines(true);
        self.edited(cx)
    }
    fn move_lines_up(&mut self, _: &MoveLinesUp, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_lines(true);
        self.edited(cx)
    }
    fn move_lines_down(&mut self, _: &MoveLinesDown, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_lines(false);
        self.edited(cx)
    }
    fn duplicate_lines_up(&mut self, _: &DuplicateLinesUp, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.duplicate_lines(false);
        self.edited(cx)
    }
    fn duplicate_lines_down(&mut self, _: &DuplicateLinesDown, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.duplicate_lines(true);
        self.edited(cx)
    }
    fn select_line(&mut self, _: &SelectLine, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.select_lines();
        self.moved(cx)
    }
    fn collapse_selection(&mut self, _: &CollapseSelection, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.collapse_selection();
        self.moved(cx)
    }
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let s = self.buffer.selected_text();
        if !s.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(s));
        }
    }
    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        let s = self.buffer.selected_text();
        if !s.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(s));
            self.buffer.delete_selection();
            self.edited(cx);
        }
    }
    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.buffer.paste(&text);
            self.edited(cx);
        }
    }
    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.undo() {
            self.undoing = true;
            self.edited(cx);
        }
    }
    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.redo() {
            self.undoing = true;
            self.edited(cx);
        }
    }

    // ----- mouse -----------------------------------------------------------

    fn point_to_char(&self, p: gpui::Point<Pixels>) -> Option<usize> {
        let b = self.text_bounds?;
        let x = f32::from(p.x - b.origin.x);
        let y = f32::from(p.y - b.origin.y);
        Some(self.view.char_at_point(self.buffer.text(), x, y))
    }

    pub(crate) fn mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        if let Some(track) = self.scrollbar_track
            && track.contains(&ev.position)
        {
            self.scrollbar_drag = Some(f32::from(ev.position.y - track.origin.y));
            self.scroll_to_track_y(f32::from(ev.position.y - track.origin.y), cx);
            return;
        }
        let Some(pos) = self.point_to_char(ev.position) else { return };
        if ev.modifiers.shift {
            self.buffer.move_heads(true, |_, _| pos);
        } else {
            self.buffer.set_selection(hubert_core::Selection::point(pos));
        }
        if ev.modifiers.control {
            self.moved(cx);
            cx.emit(EditorEvent::Followed);
            return;
        }
        self.selecting = true;
        self.moved(cx);
    }

    fn scroll_to_track_y(&mut self, y: f32, cx: &mut Context<Self>) {
        let Some(track) = self.scrollbar_track else { return };
        let frac = (y / f32::from(track.size.height)).clamp(0.0, 1.0) as f64;
        self.view.scroll_to_y(frac * self.view.scroll_range());
        cx.notify();
    }

    pub(crate) fn mouse_drag(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.scrollbar_drag.is_some() {
            if let Some(track) = self.scrollbar_track {
                self.scroll_to_track_y(f32::from(ev.position.y - track.origin.y), cx);
            }
            return;
        }
        if !self.selecting {
            return;
        }
        if let Some(pos) = self.point_to_char(ev.position) {
            let anchor = self.buffer.selection().primary().anchor;
            self.buffer.set_selection(hubert_core::Selection::single(anchor, pos));
            self.moved(cx);
        }
    }

    pub(crate) fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Context<Self>) {
        self.selecting = false;
        self.scrollbar_drag = None;
    }

    pub(crate) fn scroll(&mut self, ev: &ScrollEvent, cx: &mut Context<Self>) {
        let d = ev.delta.pixel_delta(px(self.row()));
        self.view.scroll_by(-f32::from(d.y));
        cx.notify();
    }

    // ----- UTF-16 helpers for the platform input handler ---------------------

    fn rope(&self) -> &Rope {
        self.buffer.text()
    }
    fn char_to_utf16(&self, c: usize) -> usize {
        self.rope().char_to_utf16_cu(c.min(self.rope().len_chars()))
    }
    fn char_from_utf16(&self, u: usize) -> usize {
        let r = self.rope();
        r.utf16_cu_to_char(u.min(r.len_utf16_cu()))
    }
    fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.char_from_utf16(r.start)..self.char_from_utf16(r.end)
    }
}

impl EventEmitter<EditorEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl gpui::EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.char_to_utf16(r.start)..self.char_to_utf16(r.end));
        Some(self.rope().slice(r).to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let p = self.buffer.selection().primary();
        Some(UTF16Selection {
            range: self.char_to_utf16(p.from())..self.char_to_utf16(p.to()),
            reversed: p.head < p.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|m| self.char_to_utf16(m.start)..self.char_to_utf16(m.end))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.take_seek(text, cx) {
            return;
        }
        if self.buffer.is_read_only() {
            cx.emit(EditorEvent::TypedReadOnly(text.to_string()));
            return;
        }
        let range = range_utf16.map(|r| self.range_from_utf16(&r)).or(self.marked.clone());
        match range {
            Some(r) => self.buffer.replace_range(r.start, r.end, text, EditKind::Insert),
            None => self.buffer.insert_text(text),
        }
        if !text.contains('\n') {
            self.auto_fill_line();
        }
        self.edited(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.buffer.is_read_only() {
            return;
        }
        let p = self.buffer.selection().primary();
        let r = range_utf16.map(|r| self.range_from_utf16(&r)).or(self.marked.clone()).unwrap_or(p.from()..p.to());
        self.buffer.replace_range(r.start, r.end, new_text, EditKind::Insert);
        self.edited(cx);
        let len = new_text.chars().count();
        if len > 0 {
            self.marked = Some(r.start..r.start + len);
        }
        if let Some(sel) = new_selected_range_utf16 {
            let base = self.char_to_utf16(r.start);
            let a = self.char_from_utf16(base + sel.start);
            let b = self.char_from_utf16(base + sel.end);
            self.buffer.set_selection(hubert_core::Selection::single(a, b));
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let b = self.text_bounds?;
        let start = self.char_from_utf16(range_utf16.start);
        let (x, y, h) = self.view.cursor_point(self.buffer.text(), start)?;
        Some(Bounds::new(point(b.origin.x + px(x), b.origin.y + px(y)), size(px(2.), px(h))))
    }

    fn character_index_for_point(
        &mut self,
        p: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let c = self.point_to_char(p)?;
        Some(self.char_to_utf16(c))
    }
}

impl Render for Editor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("Editor")
            .track_focus(&self.focus_handle)
            .size_full()
            .cursor_text()
            .on_action(cx.listener(Self::move_left))
            .on_action(cx.listener(Self::move_right))
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::delete_word_backward))
            .on_action(cx.listener(Self::delete_word_forward))
            .on_action(cx.listener(Self::delete_to_line_start))
            .on_action(cx.listener(Self::delete_to_line_end))
            .on_action(cx.listener(Self::delete_line))
            .on_action(cx.listener(Self::open_line_below))
            .on_action(cx.listener(Self::open_line_above))
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(Self::move_lines_up))
            .on_action(cx.listener(Self::move_lines_down))
            .on_action(cx.listener(Self::duplicate_lines_up))
            .on_action(cx.listener(Self::duplicate_lines_down))
            .on_action(cx.listener(Self::select_line))
            .on_action(cx.listener(Self::collapse_selection))
            .on_modifiers_changed(cx.listener(|e: &mut Editor, ev: &gpui::ModifiersChangedEvent, _, _| {
                if !(ev.modifiers.control && ev.modifiers.alt) {
                    e.seek_held = false;
                }
            }))
            .on_action(cx.listener(|e: &mut Editor, _: &AddCursorAbove, w, cx| {
                let r = e.row();
                e.add_cursor_by(-r, w, cx)
            }))
            .on_action(cx.listener(|e: &mut Editor, _: &AddCursorBelow, w, cx| {
                let r = e.row();
                e.add_cursor_by(r, w, cx)
            }))
            .on_action(cx.listener(|e: &mut Editor, _: &SelectNextOccurrence, _, cx| {
                e.buffer.select_next_occurrence();
                e.moved(cx)
            }))
            .on_action(cx.listener(|e: &mut Editor, _: &SelectAllOccurrences, _, cx| {
                e.buffer.select_all_occurrences();
                e.moved(cx)
            }))
            .on_action(cx.listener(|e: &mut Editor, _: &SplitLines, _, cx| {
                e.buffer.split_lines();
                e.moved(cx)
            }))
            .on_action(cx.listener(|e: &mut Editor, _: &FlashJump, _, cx| e.start_flash(false, cx)))
            .on_action(cx.listener(|e: &mut Editor, _: &FlashSelect, _, cx| e.start_flash(true, cx)))
            .on_action(cx.listener(|e: &mut Editor, _: &SeekRight, _, cx| e.start_seek(true, false, cx)))
            .on_action(cx.listener(|e: &mut Editor, _: &SeekLeft, _, cx| e.start_seek(false, false, cx)))
            .on_action(cx.listener(|e: &mut Editor, _: &SelectSeekRight, _, cx| e.start_seek(true, true, cx)))
            .on_action(cx.listener(|e: &mut Editor, _: &SelectSeekLeft, _, cx| e.start_seek(false, true, cx)))
            .on_action(cx.listener(|e: &mut Editor, _: &MoveParagraphUp, _, cx| {
                e.buffer.move_paragraph(false, false);
                e.moved(cx)
            }))
            .on_action(cx.listener(|e: &mut Editor, _: &MoveParagraphDown, _, cx| {
                e.buffer.move_paragraph(true, false);
                e.moved(cx)
            }))
            .on_action(cx.listener(|e: &mut Editor, _: &SelectParagraphUp, _, cx| {
                e.buffer.move_paragraph(false, true);
                e.moved(cx)
            }))
            .on_action(cx.listener(|e: &mut Editor, _: &SelectParagraphDown, _, cx| {
                e.buffer.move_paragraph(true, true);
                e.moved(cx)
            }))
            .on_action(cx.listener(Self::move_word_left))
            .on_action(cx.listener(Self::move_word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::move_line_start))
            .on_action(cx.listener(Self::move_line_end))
            .on_action(cx.listener(Self::select_line_start))
            .on_action(cx.listener(Self::select_line_end))
            .on_action(cx.listener(Self::move_doc_start))
            .on_action(cx.listener(Self::move_doc_end))
            .on_action(cx.listener(Self::select_doc_start))
            .on_action(cx.listener(Self::select_doc_end))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::select_page_up))
            .on_action(cx.listener(Self::select_page_down))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(|e: &mut Editor, _: &FillParagraph, _, cx| {
                e.fill_paragraph(cx);
            }))
            .on_action(cx.listener(|e: &mut Editor, a: &InsertText, window, cx| {
                gpui::EntityInputHandler::replace_text_in_range(e, None, &a.0, window, cx)
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(|e, ev, _, cx| e.mouse_drag(ev, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|e, ev, _, cx| e.mouse_up(ev, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|e, ev, _, cx| e.mouse_up(ev, cx)))
            .on_scroll(cx.listener(|e, ev, _, cx| e.scroll(ev, cx)))
            .child(EditorElement { editor: cx.entity() })
    }
}
