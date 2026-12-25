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
use hubert_core::style::{OWNER_SYNTAX, StyledRange};
use hubert_core::syntax::{SyntaxEvent, SyntaxWorker};
use hubert_core::{Buffer, EditKind, Rope};

use crate::element::EditorElement;
use crate::gpui_shaper::{GpuiShaper, StyleTable};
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
    ]
);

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
}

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
        };
        e.restart_blink(cx);
        e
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

    /// Call after replacing the text through [`Buffer::replace_all`] or
    /// changing styles directly: re-syncs layout state.
    pub fn text_replaced(&mut self, cx: &mut Context<Self>) {
        let edits = self.buffer.drain_line_edits();
        self.buffer.drain_changes();
        self.view.apply_edits(self.buffer.text(), &edits);
        self.marked = None;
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
        worker.open(self.buffer.version(), self.buffer.text().clone(), self.buffer.path().map(Into::into));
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
        self.view.goal_x = None;
        self.autoscroll = true;
        self.restart_blink(cx);
        cx.notify();
        cx.emit(EditorEvent::Moved);
    }

    /// After a command that edited the text.
    fn edited(&mut self, cx: &mut Context<Self>) {
        let edits = self.buffer.drain_line_edits();
        self.view.apply_edits(self.buffer.text(), &edits);
        let changes = self.buffer.drain_changes();
        if let Some(w) = &self.syntax {
            let n = changes.len() as u64;
            let v = self.buffer.version();
            for (i, (_, cs)) in changes.into_iter().enumerate() {
                w.edit(v + 1 + i as u64 - n, cs);
            }
        }
        self.marked = None;
        self.moved(cx);
        cx.emit(EditorEvent::Edited);
    }

    fn restart_blink(&mut self, cx: &mut Context<Self>) {
        self.cursor_visible = true;
        self.blink_epoch += 1;
        let epoch = self.blink_epoch;
        self._blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(530)).await;
                let alive = this.update(cx, |e, cx| {
                    if e.blink_epoch != epoch {
                        return false;
                    }
                    e.cursor_visible = !e.cursor_visible;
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

    fn horizontal(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        self.buffer.move_horizontally(forward, extend);
        self.moved(cx);
    }

    fn vertical_by(&mut self, dy: f32, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        let goal = self.view.goal_x;
        let tab = self.style.tab_width();
        let mut shaper =
            GpuiShaper::new(window.text_system(), &mut self.table, &self.buffer.styles, &self.theme.faces, tab);
        let rope = self.buffer.text().clone();
        let view = &mut self.view;
        // All ranges share one goal x; it comes from the primary when unset.
        let primary_head = self.buffer.selection().primary().head;
        view.goal_x = goal;
        let _ = view.move_vertical(&rope, primary_head, 0.0, &mut shaper);
        let goal = view.goal_x;
        let mut heads = Vec::new();
        for r in self.buffer.selection().iter() {
            view.goal_x = goal;
            heads.push(view.move_vertical(&rope, r.head, dy, &mut shaper));
        }
        let mut it = heads.into_iter();
        self.buffer.move_heads(extend, |_, _| it.next().unwrap_or(0));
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
    fn tab(&mut self, _: &Tab, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.insert_text("\t");
        self.edited(cx)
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
            self.edited(cx);
        }
    }
    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.redo() {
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
        if self.buffer.is_read_only() {
            cx.emit(EditorEvent::TypedReadOnly(text.to_string()));
            return;
        }
        let range = range_utf16.map(|r| self.range_from_utf16(&r)).or(self.marked.clone());
        match range {
            Some(r) => self.buffer.replace_range(r.start, r.end, text, EditKind::Insert),
            None => self.buffer.insert_text(text),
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
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(|e, ev, _, cx| e.mouse_drag(ev, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|e, ev, _, cx| e.mouse_up(ev, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|e, ev, _, cx| e.mouse_up(ev, cx)))
            .on_scroll(cx.listener(|e, ev, _, cx| e.scroll(ev, cx)))
            .child(EditorElement { editor: cx.entity() })
    }
}

/// The CUA key bindings of milestone 1, for the "Editor" key context.
pub fn cua_bindings() -> Vec<gpui::KeyBinding> {
    use gpui::KeyBinding as K;
    let c = Some("Editor");
    vec![
        K::new("left", MoveLeft, c),
        K::new("right", MoveRight, c),
        K::new("up", MoveUp, c),
        K::new("down", MoveDown, c),
        K::new("shift-left", SelectLeft, c),
        K::new("shift-right", SelectRight, c),
        K::new("shift-up", SelectUp, c),
        K::new("shift-down", SelectDown, c),
        K::new("ctrl-left", MoveWordLeft, c),
        K::new("ctrl-right", MoveWordRight, c),
        K::new("ctrl-shift-left", SelectWordLeft, c),
        K::new("ctrl-shift-right", SelectWordRight, c),
        K::new("home", MoveLineStart, c),
        K::new("end", MoveLineEnd, c),
        K::new("shift-home", SelectLineStart, c),
        K::new("shift-end", SelectLineEnd, c),
        K::new("ctrl-home", MoveDocStart, c),
        K::new("ctrl-end", MoveDocEnd, c),
        K::new("ctrl-shift-home", SelectDocStart, c),
        K::new("ctrl-shift-end", SelectDocEnd, c),
        K::new("pageup", PageUp, c),
        K::new("pagedown", PageDown, c),
        K::new("shift-pageup", SelectPageUp, c),
        K::new("shift-pagedown", SelectPageDown, c),
        K::new("ctrl-a", SelectAll, c),
        K::new("backspace", Backspace, c),
        K::new("shift-backspace", Backspace, c),
        K::new("delete", Delete, c),
        K::new("enter", Newline, c),
        K::new("shift-enter", Newline, c),
        K::new("tab", Tab, c),
        K::new("ctrl-c", Copy, c),
        K::new("ctrl-insert", Copy, c),
        K::new("ctrl-x", Cut, c),
        K::new("shift-delete", Cut, c),
        K::new("ctrl-v", Paste, c),
        K::new("shift-insert", Paste, c),
        K::new("ctrl-z", Undo, c),
        K::new("ctrl-shift-z", Redo, c),
        K::new("ctrl-y", Redo, c),
    ]
}
