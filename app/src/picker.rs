//! The picker: a prompt line with a vertical candidate list. Every search
//! (recent files, folders, files, lines, ripgrep, buffers, commands) is a
//! picker with a different candidate source.
//!
//! Two layouts: under the editor like vertico + consult, or floating near
//! the top of the window like VS Code's quick open. Either can have a
//! preview pane next to the list that shows the selected entry (the
//! workspace fills it); without one, previews go to the editor itself.
//!
//! The prompt is a one-line [`Editor`], so all editing keys work in it.
//! Up/Down (or Ctrl+N/Ctrl+P) move, PageUp/PageDown page, Enter accepts,
//! Escape cancels, Alt+Z switches between orderless and fzf matching, and
//! Alt+. previews the selected candidate without closing the picker.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures::StreamExt;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, HighlightStyle, SharedString, StyledText,
    Task, Window, actions, div, prelude::*, px, relative,
};
use hubert_core::{Buffer, Selection};
use hubert_render::editor::{Editor, EditorEvent, EditorStyle};
use hubert_render::gpui_shaper::hsla;
use hubert_render::theme::Theme;

use crate::search::matcher::{Chunk, Haystack, Mode, Query, Ranker, Scheme};
use crate::search::sources::{self, GrepHit};

actions!(picker, [SelectNext, SelectPrev, PageNext, PagePrev, Accept, AcceptInput, Cancel, ToggleFuzzy, Preview]);

/// What accepting a candidate does.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    OpenFile(PathBuf),
    /// Open a file at a 0-based line and char column.
    OpenAt(PathBuf, usize, usize),
    OpenDir(PathBuf),
    /// Move the cursor in the current buffer to a char position.
    JumpTo(usize),
    /// Switch to an open buffer by index.
    SwitchBuffer(usize),
    /// Entry `i` of a list that came from Scheme.
    Item(usize),
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub text: String,
    /// Shown dimmed at the right (like marginalia).
    pub detail: String,
    /// Index into the spec's group names.
    pub group: usize,
    pub action: Action,
}

pub enum Source {
    /// A list of candidates; more may stream in through [`Picker::append`].
    List,
    /// Content search below `root`. The input is split consult-style: with
    /// a leading punctuation character, `#term#filter` searches for `term`
    /// and matches the results against `filter`; otherwise the whole input
    /// is the search term.
    /// `literal`: the whole term is one fixed string. At most `limit` hits.
    Grep { root: PathBuf, literal: bool, limit: usize },
    /// No candidates: Enter returns the typed text ([`PickerEvent::Input`]).
    Input,
}

pub struct Spec {
    pub prompt: String,
    pub mode: Mode,
    pub scheme: Scheme,
    pub source: Source,
    /// Group titles, shown above the first candidate of each group while
    /// the list is in source order.
    pub groups: Vec<String>,
    /// Emit [`PickerEvent::Preview`] whenever the selection changes.
    pub live_preview: bool,
    /// Candidate selected when the list first fills (index into the list).
    pub initial: Option<usize>,
    /// Float near the top of the window instead of sitting under the editor.
    pub floating: bool,
    /// Show the selected entry in a pane next to the list.
    pub pane: bool,
    /// The typed text is an answer too: Enter returns it when nothing
    /// matches, [`AcceptInput`] always ([`PickerEvent::Input`]).
    pub free: bool,
    /// What the input starts with, selected up to its extension.
    pub text: String,
    /// The cursor goes after it, to type on; else it is selected.
    pub go_on: bool,
}

pub enum PickerEvent {
    Accept(Action),
    Preview(Action),
    /// The preview pane should show this entry (None: nothing selected).
    Pane(Option<Action>),
    /// The typed text, for [`Source::Input`] prompts.
    Input(String),
    Cancel,
}

const ROWS: usize = 15;
/// Lists up to this size are filtered synchronously (well under a frame).
const SYNC_FILTER_MAX: usize = 5_000;

pub struct Picker {
    spec: Spec,
    input: Entity<Editor>,
    cands: Vec<Candidate>,
    hay: Vec<Chunk>,
    filtered: Vec<u32>,
    selected: usize,
    top: usize,
    mode: Mode,
    ranker: Ranker,
    query: Arc<Query>,
    query_text: String,
    /// A background filter job is running; `filter_dirty` asks for another
    /// run when it ends (input or candidates changed meanwhile).
    filtering: bool,
    filter_dirty: bool,
    /// Bumped when the candidate list is replaced (a new grep), so results
    /// of a filter job over the old list are dropped.
    list_gen: u64,
    _filter_task: Option<Task<()>>,
    loading: bool,
    status: Option<String>,
    initial_done: bool,
    /// The candidate last sent as a live preview.
    previewed: Option<usize>,
    /// The preview pane, and the candidate it was last asked to show.
    pub pane: Option<Entity<Editor>>,
    paned: Option<Option<usize>>,
    grep_term: String,
    grep_cancel: Option<Arc<AtomicBool>>,
    _grep_task: Option<Task<()>>,
    _subscription: gpui::Subscription,
    theme: Arc<Theme>,
    ui_font: SharedString,
}

impl EventEmitter<PickerEvent> for Picker {}

impl Picker {
    pub fn new(
        spec: Spec,
        theme: Arc<Theme>,
        style: EditorStyle,
        ui_font: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pane = spec.pane.then(|| {
            let (style, theme) = (style.clone(), theme.clone());
            cx.new(|cx| {
                let mut e = Editor::new(Buffer::default(), style, theme, cx);
                e.buffer.set_read_only(true);
                e
            })
        });
        let input = cx.new(|cx| {
            let mut style = style;
            style.padding = px(6.);
            let mut buffer = Buffer::from_text(spec.text.as_str().into());
            let end = spec.text.rfind('.').filter(|&i| i > 0).unwrap_or(spec.text.len());
            let start = if spec.go_on { spec.text.chars().count() } else { 0 };
            buffer.set_selection(Selection::single(start, spec.text[..end].chars().count().max(start)));
            let mut e = Editor::new(buffer, style, theme.clone(), cx);
            e.highlighting = false;
            e.soft_wrap = false;
            e.show_scrollbar = false;
            e.paint_background = false;
            e
        });
        let sub = cx.subscribe_in(&input, window, |p: &mut Picker, _, ev: &EditorEvent, _, cx| {
            if matches!(ev, EditorEvent::Edited) {
                p.input_changed(cx);
            }
        });
        let mode = spec.mode;
        let ranker = Ranker::new(spec.scheme);
        let loading = matches!(spec.source, Source::Grep { .. });
        Picker {
            spec,
            input,
            cands: Vec::new(),
            hay: Vec::new(),
            filtered: Vec::new(),
            selected: 0,
            top: 0,
            mode,
            ranker,
            query: Arc::new(Query::All),
            query_text: String::new(),
            filtering: false,
            filter_dirty: false,
            list_gen: 0,
            _filter_task: None,
            loading: !loading,
            status: None,
            initial_done: false,
            previewed: None,
            pane,
            paned: None,
            grep_term: String::new(),
            grep_cancel: None,
            _grep_task: None,
            _subscription: sub,
            theme,
            ui_font,
        }
    }

    /// Adds candidates (from a source still producing them).
    pub fn append(&mut self, cands: Vec<Candidate>, cx: &mut Context<Self>) {
        if cands.is_empty() {
            return;
        }
        self.hay.push(Arc::new(cands.iter().map(|c| Haystack::new(c.text.clone())).collect()));
        self.cands.extend(cands);
        self.refilter(cx);
    }

    /// Marks the source as finished (or still loading).
    pub fn set_loading(&mut self, loading: bool, cx: &mut Context<Self>) {
        self.loading = loading;
        cx.notify();
    }

    pub fn set_theme(&mut self, theme: Arc<Theme>, cx: &mut Context<Self>) {
        self.theme = theme.clone();
        self.input.update(cx, |e, cx| e.set_theme(theme.clone(), cx));
        if let Some(p) = &self.pane {
            p.update(cx, |e, cx| e.set_theme(theme, cx));
        }
        cx.notify();
    }

    pub fn floating(&self) -> bool {
        self.spec.floating
    }

    pub fn set_status(&mut self, status: Option<String>, cx: &mut Context<Self>) {
        self.status = status;
        cx.notify();
    }

    fn input_text(&self, cx: &App) -> String {
        self.input.read(cx).buffer.text().to_string()
    }

    /// Splits the input into the async search term and the filter.
    fn split(&self, input: &str) -> (String, String) {
        match self.spec.source {
            Source::List | Source::Input => (String::new(), input.to_string()),
            Source::Grep { .. } => split_async(input),
        }
    }

    fn input_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.input_text(cx);
        let (term, filter) = self.split(&text);
        if let Source::Grep { root, literal, limit } = &self.spec.source
            && term != self.grep_term
        {
            self.grep_term = term.clone();
            let (root, literal, limit) = (root.clone(), *literal, *limit);
            self.start_grep(root, term, literal, limit, cx);
        }
        self.query_text = filter;
        self.query = Arc::new(Query::new(&self.query_text, self.mode));
        self.selected = 0;
        self.top = 0;
        self.refilter(cx);
    }

    fn start_grep(&mut self, root: PathBuf, term: String, literal: bool, limit: usize, cx: &mut Context<Self>) {
        if let Some(c) = self.grep_cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.cands.clear();
        self.hay.clear();
        self.filtered.clear();
        self.list_gen += 1;
        self._grep_task = None;
        // consult-async-min-input: 2 characters.
        if term.trim().chars().count() < 2 {
            self.loading = false;
            self.status = None;
            cx.notify();
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.grep_cancel = Some(cancel.clone());
        self.loading = true;
        self.status = None;
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Result<Vec<GrepHit>, String>>();
        self._grep_task = Some(cx.spawn(async move |this, cx| {
            // Debounce typing.
            cx.background_executor().timer(Duration::from_millis(150)).await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let worker_cancel = cancel.clone();
            std::thread::spawn(move || {
                let res = sources::grep(&root, &term, literal, limit, &worker_cancel, |batch| {
                    tx.unbounded_send(Ok(batch)).is_ok()
                });
                if let Err(e) = res {
                    let _ = tx.unbounded_send(Err(e));
                }
            });
            let root_for_paths = this.update(cx, |p, _| match &p.spec.source {
                Source::Grep { root, .. } => root.clone(),
                _ => PathBuf::new(),
            });
            let Ok(root) = root_for_paths else { return };
            while let Some(msg) = rx.next().await {
                let ok = this.update(cx, |p, cx| match msg {
                    Ok(batch) => {
                        let cands = batch
                            .into_iter()
                            .map(|h| Candidate {
                                text: format!("{}:{}:{}", h.path.display(), h.line, h.text.trim()),
                                detail: String::new(),
                                group: 0,
                                action: Action::OpenAt(root.join(&h.path), h.line as usize - 1, h.col),
                            })
                            .collect();
                        p.append(cands, cx);
                    }
                    Err(e) => p.set_status(Some(e), cx),
                });
                if ok.is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |p, cx| {
                p.loading = false;
                if p.cands.len() >= limit {
                    p.status = Some(format!("first {limit} matches"));
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Recomputes the visible matches. Short lists filter right away;
    /// long ones on background threads, so typing never waits for them.
    fn refilter(&mut self, cx: &mut Context<Self>) {
        let total = self.cands.len();
        if total <= SYNC_FILTER_MAX && !self.filtering {
            let filtered = Ranker::rank_chunks(&self.query, &self.hay, self.spec.scheme);
            self.apply_filtered(filtered, cx);
            return;
        }
        if self.filtering {
            self.filter_dirty = true;
            return;
        }
        self.filtering = true;
        self.filter_dirty = false;
        let (query, chunks, scheme) = (self.query.clone(), self.hay.clone(), self.spec.scheme);
        let generation = self.list_gen;
        let job = cx.background_spawn(async move { Ranker::rank_chunks(&query, &chunks, scheme) });
        self._filter_task = Some(cx.spawn(async move |this, cx| {
            let filtered = job.await;
            let _ = this.update(cx, |p, cx| {
                p.filtering = false;
                if p.list_gen == generation {
                    p.apply_filtered(filtered, cx);
                } else {
                    p.filter_dirty = true;
                }
                if p.filter_dirty {
                    p.refilter(cx);
                }
            });
        }));
    }

    fn apply_filtered(&mut self, filtered: Vec<u32>, cx: &mut Context<Self>) {
        let keep = self.selected_candidate_index();
        self.filtered = filtered;
        if !self.initial_done
            && let Some(want) = self.spec.initial
            && let Some(pos) = self.filtered.iter().position(|&i| i as usize == want)
        {
            self.initial_done = true;
            self.selected = pos;
            self.top = pos.saturating_sub(ROWS / 2);
        } else if let Some(k) = keep
            && self.query.is_all()
            && let Some(pos) = self.filtered.iter().position(|&i| i as usize == k)
        {
            self.selected = pos;
        }
        self.clamp();
        // The selected entry may be a different one now (consult previews
        // whatever is selected, also after typing).
        self.selection_changed(cx);
        cx.notify();
    }

    fn clamp(&mut self) {
        let n = self.filtered.len();
        if n == 0 {
            self.selected = 0;
            self.top = 0;
            return;
        }
        self.selected = self.selected.min(n - 1);
        if self.selected < self.top {
            self.top = self.selected;
        }
        if self.selected >= self.top + ROWS {
            self.top = self.selected + 1 - ROWS;
        }
    }

    fn selected_candidate_index(&self) -> Option<usize> {
        self.filtered.get(self.selected).map(|&i| i as usize)
    }

    pub fn selected_action(&self) -> Option<Action> {
        self.selected_candidate_index().map(|i| self.cands[i].action.clone())
    }

    fn move_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = self.filtered.len();
        if n == 0 {
            return;
        }
        // vertico-cycle: wrap around at the ends for single steps.
        let next = self.selected as isize + delta;
        self.selected = if delta.abs() == 1 {
            next.rem_euclid(n as isize) as usize
        } else {
            next.clamp(0, n as isize - 1) as usize
        };
        self.clamp();
        self.selection_changed(cx);
        cx.notify();
    }

    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        let current = self.selected_candidate_index();
        if self.pane.is_some() && self.paned != Some(current) {
            self.paned = Some(current);
            cx.emit(PickerEvent::Pane(self.selected_action()));
        }
        // Before the initial entry has arrived, nothing to preview yet.
        if self.spec.live_preview
            && (self.spec.initial.is_none() || self.initial_done)
            && current != self.previewed
            && let Some(a) = self.selected_action()
        {
            self.previewed = current;
            cx.emit(PickerEvent::Preview(a));
        }
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.move_by(1, cx)
    }
    fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.move_by(-1, cx)
    }
    fn page_next(&mut self, _: &PageNext, _: &mut Window, cx: &mut Context<Self>) {
        self.move_by(ROWS as isize, cx)
    }
    fn page_prev(&mut self, _: &PagePrev, _: &mut Window, cx: &mut Context<Self>) {
        self.move_by(-(ROWS as isize), cx)
    }
    fn accept(&mut self, _: &Accept, _: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.spec.source, Source::Input) {
            let text = self.input_text(cx);
            cx.emit(PickerEvent::Input(text));
        } else if let Some(a) = self.selected_action() {
            cx.emit(PickerEvent::Accept(a));
        } else if self.spec.free {
            let text = self.input_text(cx);
            cx.emit(PickerEvent::Input(text));
        }
    }
    fn accept_input(&mut self, _: &AcceptInput, _: &mut Window, cx: &mut Context<Self>) {
        if self.spec.free || matches!(self.spec.source, Source::Input) {
            let text = self.input_text(cx);
            cx.emit(PickerEvent::Input(text));
        }
    }
    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(PickerEvent::Cancel);
    }
    fn preview(&mut self, _: &Preview, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(a) = self.selected_action() {
            cx.emit(PickerEvent::Preview(a));
        }
    }
    fn toggle_fuzzy(&mut self, _: &ToggleFuzzy, _: &mut Window, cx: &mut Context<Self>) {
        self.mode = if self.mode == Mode::Fuzzy { Mode::Orderless } else { Mode::Fuzzy };
        self.query = Arc::new(Query::new(&self.query_text, self.mode));
        self.selected = 0;
        self.top = 0;
        self.refilter(cx);
    }

    /// Styled text of a candidate with the matched chars highlighted.
    fn row_text(&mut self, text: &str) -> StyledText {
        // Grep results without a filter show the search term's matches.
        let chars = if self.query.is_all() && matches!(self.spec.source, Source::Grep { .. }) {
            let q = Query::new(&self.grep_term, Mode::Orderless);
            self.ranker.highlights(&q, text)
        } else {
            self.ranker.highlights(&self.query, text)
        };
        let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
        let starts: Vec<usize> = text.char_indices().map(|(b, _)| b).collect();
        for c in chars {
            let Some(&b) = starts.get(c) else { continue };
            let e = starts.get(c + 1).copied().unwrap_or(text.len());
            match ranges.last_mut() {
                Some(r) if r.end == b => r.end = e,
                _ => ranges.push(b..e),
            }
        }
        let hl = HighlightStyle {
            color: Some(hsla(self.theme.ui.accent)),
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        };
        StyledText::new(text.to_string()).with_highlights(ranges.into_iter().map(|r| (r, hl)))
    }
}

impl Focusable for Picker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.filtered.len();
        let ui = self.theme.ui;
        let fuzzy_hint = match self.mode {
            Mode::Fuzzy => "[fzf]",
            Mode::Orderless => "[Alt+Z: fzf]",
        };
        let count = if self.loading { format!("{n}…") } else { format!("{n}") };
        let ordered = self.mode == Mode::Orderless || self.query.is_all();
        let mut rows = Vec::new();
        let end = (self.top + ROWS).min(n);
        let mut last_group = None;
        for pos in self.top..end {
            let i = self.filtered[pos] as usize;
            let (text, detail, group) = {
                let c = &self.cands[i];
                (c.text.clone(), c.detail.clone(), c.group)
            };
            if ordered && !self.spec.groups.is_empty() && last_group != Some(group) {
                // A title above the first visible candidate of each group.
                let first_of_group = pos == 0 || self.cands[self.filtered[pos - 1] as usize].group != group;
                if first_of_group || last_group.is_none() {
                    rows.push(
                        div()
                            .px_3()
                            .pt_1()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(hsla(ui.dimmed))
                            .child(self.spec.groups.get(group).cloned().unwrap_or_default())
                            .into_any_element(),
                    );
                }
                last_group = Some(group);
            }
            let selected = pos == self.selected;
            let label = self.row_text(&text);
            rows.push(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .gap_4()
                    .px_3()
                    .py(px(1.5))
                    .when(selected, |d| d.bg(hsla(ui.selected)))
                    .child(div().truncate().min_w_0().child(label))
                    .when(!detail.is_empty(), |d| d.child(div().flex_none().text_color(hsla(ui.dimmed)).child(detail)))
                    .into_any_element(),
            );
        }
        let input_only = matches!(self.spec.source, Source::Input);
        if n == 0 && !input_only {
            let msg = if self.loading {
                "searching…".to_string()
            } else if matches!(self.spec.source, Source::Grep { .. }) && self.grep_term.trim().chars().count() < 2 {
                "type at least 2 characters to search".to_string()
            } else {
                "no matches".to_string()
            };
            rows.push(div().px_3().py_1().text_color(hsla(ui.dimmed)).child(msg).into_any_element());
        }
        let border = hsla(ui.border);
        let floating = self.spec.floating;
        let list = div().flex().flex_col().py_1().min_w_0().children(rows);
        let body = match &self.pane {
            Some(pane) => div()
                .flex()
                .flex_row()
                .h(px(ROWS as f32 * 23. + 8.))
                .child(list.w(relative(0.42)).flex_none().overflow_hidden())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .border_l_1()
                        .border_color(border)
                        .bg(hsla(self.theme.background))
                        .child(pane.clone()),
                ),
            None => div().when(!input_only, |d| d.child(list)),
        };
        let input_row = div()
            .flex()
            .flex_row()
            .items_center()
            .when(floating && !input_only, |d| d.border_b_1())
            .when(!floating, |d| d.border_t_1())
            .border_color(border)
            .child(
                div()
                    .flex_none()
                    .pl_3()
                    .text_color(hsla(ui.title))
                    .font_weight(FontWeight::BOLD)
                    // A prompt for text has nothing to count or match.
                    .child(if input_only {
                        self.spec.prompt.clone()
                    } else {
                        format!("{} ({count})", self.spec.prompt)
                    }),
            )
            .child(div().flex_1().min_w_0().h(px(34.)).child(self.input.clone()))
            .when_some(self.status.clone(), |d, s| {
                d.child(div().flex_none().px_2().text_color(hsla(ui.warning)).child(s))
            })
            .when(!input_only, |d| d.child(div().flex_none().px_3().text_color(hsla(ui.dimmed)).child(fuzzy_hint)));
        let root = div()
            .key_context("Picker")
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_prev))
            .on_action(cx.listener(Self::page_next))
            .on_action(cx.listener(Self::page_prev))
            .on_action(cx.listener(Self::accept))
            .on_action(cx.listener(Self::accept_input))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::toggle_fuzzy))
            .on_action(cx.listener(Self::preview))
            .flex()
            .flex_col()
            .font_family(self.ui_font.clone())
            .text_size(px(14.))
            .text_color(hsla(ui.panel_text))
            .bg(hsla(ui.panel));
        if floating {
            // VS Code's quick open: input on top, a box with a shadow.
            let w = f32::from(window.viewport_size().width);
            let width = if self.pane.is_some() { (w * 0.9).min(1500.) } else { (w * 0.9).min(760.) };
            root.w(px(width))
                .border_1()
                .border_color(border)
                .rounded_lg()
                .shadow_lg()
                .overflow_hidden()
                .child(input_row)
                .child(body)
        } else {
            root.w_full().border_t_1().border_color(border).child(body).child(input_row)
        }
    }
}

/// consult's split: a leading punctuation character separates the search
/// term from a filter (`#term#filter`); otherwise all of it is the term.
pub fn split_async(input: &str) -> (String, String) {
    let mut chars = input.chars();
    match chars.next() {
        Some(sep) if sep.is_ascii_punctuation() => {
            let rest = chars.as_str();
            match rest.split_once(sep) {
                Some((term, filter)) => (term.to_string(), filter.to_string()),
                None => (rest.to_string(), String::new()),
            }
        }
        _ => (input.to_string(), String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::split_async;

    #[test]
    fn grep_input_split_follows_consult() {
        assert_eq!(split_async("foo bar"), ("foo bar".into(), "".into()));
        assert_eq!(split_async("#foo#bar"), ("foo".into(), "bar".into()));
        assert_eq!(split_async("#foo"), ("foo".into(), "".into()));
    }
}
