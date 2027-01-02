use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use helix_core::{
    Assoc, Change, ChangeSet, LineEnding, Range, Rope, Selection, SmallVec, Tendril, Transaction,
    chars::{CharCategory, categorize_char},
    graphemes::{next_grapheme_boundary, prev_grapheme_boundary},
    history::{History, State},
};

use crate::io::LoadedText;
use crate::style::StyleLayer;

#[path = "buffer_lines.rs"]
mod lines;

#[path = "buffer_cursors.rs"]
mod cursors;

#[path = "buffer_marks.rs"]
mod marks;
pub use marks::{Mark, Severity, TextEdit};

/// An edit made for you to answer (by the agent): chars `start..end` hold
/// the proposed text, which was `old` before. It is in the text and the
/// undo history already, as one step; accepting only drops the record.
#[derive(Debug, Clone, PartialEq)]
pub struct Proposal {
    pub id: u64,
    pub start: usize,
    pub end: usize,
    pub old: String,
    pub proposed: String,
    /// The history revision the proposal made, and its range right then
    /// (restored when it is redone).
    revision: usize,
    made: (usize, usize),
    /// A cheap rope snapshot only for proposals made on a clean buffer.
    clean_before: Option<Rope>,
    created_version: u64,
}

/// Consecutive edits of the same kind within this window form one undo step.
const UNDO_GROUP_TIMEOUT: Duration = Duration::from_millis(1000);

/// What kind of edit a transaction is. Consecutive `Insert`,
/// `DeleteBackward` or `DeleteForward` edits are grouped into one undo step
/// (typing a word undoes as a whole); `Other` is always its own step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    Insert,
    DeleteBackward,
    DeleteForward,
    Other,
}

/// How one transaction changed the line structure, in the line numbers of
/// the text *before* that transaction: lines `start .. start + old_count`
/// were replaced by `new_count` lines. The layout engine uses this to splice
/// its height index and drop stale line layouts.
///
/// [`Buffer::drain_line_edits`] returns them in application order: apply
/// each one to the result of the previous.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineEdit {
    pub start: usize,
    pub old_count: usize,
    pub new_count: usize,
}

/// An immutable view of a buffer at one version. Cloning a rope is O(1),
/// so snapshots are cheap to publish after every transaction.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub text: Rope,
    pub selection: Selection,
    pub version: u64,
}

struct PendingGroup {
    kind: EditKind,
    original: State,
    transaction: Transaction,
    last_edit: Instant,
}

/// A text buffer: rope, one selection set, undo history and file metadata.
pub struct Buffer {
    text: Rope,
    selection: Selection,
    history: History,
    pending: Option<PendingGroup>,
    path: Option<PathBuf>,
    line_ending: LineEnding,
    has_bom: bool,
    /// History revision that matches the file on disk.
    saved_revision: Option<usize>,
    version: u64,
    line_edits: Vec<LineEdit>,
    /// Styled ranges over the text, moved through every edit.
    pub styles: StyleLayer,
    /// Applied change sets with the text before each, for consumers that
    /// update incrementally (the syntax worker).
    changes: Vec<(Rope, ChangeSet)>,
    read_only: bool,
    /// The name of a buffer without a file (an output buffer such as the
    /// agent's chat).
    name: Option<String>,
    /// Text before this char index is protected: edits that touch it are
    /// ignored. Generated output goes in at this index (see
    /// [`Buffer::append_generated`]).
    protected: Option<usize>,
    /// Edits waiting for an answer, sorted by start, not overlapping.
    proposals: Vec<Proposal>,
    /// Proposals taken back by undo, back again on redo.
    undone_proposals: Vec<Proposal>,
    /// Changes whenever the proposals do (moved, made, answered).
    proposals_version: u64,
    /// Where the agent reads or writes, moved through edits.
    agent_cursor: Option<usize>,
    /// What a language server has something to say about (see
    /// [`Buffer::set_marks`]).
    marks: Vec<Mark>,
}

impl Default for Buffer {
    fn default() -> Self {
        Self::from_text(Rope::new())
    }
}

impl Buffer {
    pub fn from_text(text: Rope) -> Self {
        let line_ending =
            helix_core::line_ending::auto_detect_line_ending(&text).unwrap_or(helix_core::NATIVE_LINE_ENDING);
        Self {
            text,
            selection: Selection::point(0),
            history: History::default(),
            pending: None,
            path: None,
            line_ending,
            has_bom: false,
            saved_revision: Some(0),
            version: 0,
            line_edits: Vec::new(),
            styles: StyleLayer::default(),
            changes: Vec::new(),
            read_only: false,
            name: None,
            protected: None,
            proposals: Vec::new(),
            undone_proposals: Vec::new(),
            proposals_version: 0,
            agent_cursor: None,
            marks: Vec::new(),
        }
    }

    pub fn with_text(s: &str) -> Self {
        Self::from_text(Rope::from_str(s))
    }

    pub fn from_loaded(loaded: LoadedText, path: Option<PathBuf>) -> Self {
        let mut b = Self::from_text(loaded.text);
        b.line_ending = loaded.line_ending;
        b.has_bom = loaded.has_bom;
        b.path = path;
        b
    }

    // ----- accessors -------------------------------------------------------

    pub fn text(&self) -> &Rope {
        &self.text
    }

    /// One-based line number (negative from EOF) and a bounded prefix.
    /// Use the rope index so a read request never flattens the whole document.
    pub fn line_prefix(&self, offset: i64, cap: usize) -> Option<(usize, String)> {
        let text = self.text();
        let len = text.len_chars();
        let lines = if len == 0 { 1 } else { text.char_to_line(len - 1) + 1 };
        let index = if offset < 0 {
            lines.saturating_sub(offset.unsigned_abs() as usize)
        } else {
            offset.max(1) as usize - 1
        };
        if index >= lines {
            return None;
        }
        let start = text.line_to_char(index);
        Some((index + 1, text.slice(start..len.min(start.saturating_add(cap))).to_string()))
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    pub fn has_bom(&self) -> bool {
        self.has_bom
    }

    /// Increments on every change to the text (not on selection changes).
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The history revision of the current text: equal revisions, equal
    /// text.
    pub fn revision(&self) -> usize {
        self.history.current_revision()
    }

    /// Text typed on a page (a command, an answer) is not a change to save.
    pub fn is_modified(&self) -> bool {
        self.protected.is_none() && self.has_changes()
    }

    fn has_changes(&self) -> bool {
        self.pending.is_some() || self.saved_revision != Some(self.history.current_revision())
    }

    pub fn display_name(&self) -> String {
        match &self.path {
            Some(p) => {
                p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
            }
            None => self.name.clone().unwrap_or_else(|| "untitled".into()),
        }
    }

    /// The name of a buffer without a file, if it has one.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn set_name(&mut self, name: Option<String>) {
        self.name = name;
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot { text: self.text.clone(), selection: self.selection.clone(), version: self.version }
    }

    /// Line edits since the last call, in application order.
    pub fn drain_line_edits(&mut self) -> Vec<LineEdit> {
        std::mem::take(&mut self.line_edits)
    }

    /// The kind of the edits still being grouped into one undo step, if
    /// any: an edit of that kind made now joins them.
    pub fn pending_kind(&self) -> Option<EditKind> {
        self.pending.as_ref().map(|p| p.kind)
    }

    /// Change sets applied since the last call, each with the text before
    /// it, in application order.
    pub fn drain_changes(&mut self) -> Vec<(Rope, ChangeSet)> {
        std::mem::take(&mut self.changes)
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// A read-only buffer ignores every edit command, undo and redo.
    /// [`Buffer::replace_all`] still works.
    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    /// Replaces the whole text outside the undo history (generated
    /// buffers such as a directory listing). Styles are cleared and the
    /// cursor goes to `cursor`, clamped.
    pub fn replace_all(&mut self, text: Rope, cursor: usize) {
        let old_lines = self.text.len_lines();
        self.text = text;
        self.history = History::default();
        self.pending = None;
        self.saved_revision = Some(0);
        self.styles = StyleLayer::default();
        self.changes.clear();
        self.version += 1;
        self.drop_proposals();
        self.agent_cursor = None;
        self.marks.clear();
        self.line_edits.push(LineEdit { start: 0, old_count: old_lines, new_count: self.text.len_lines() });
        self.selection = Selection::point(cursor.min(self.text.len_chars()));
    }

    /// The end of the protected text, if part of the buffer is protected.
    pub fn protected(&self) -> Option<usize> {
        self.protected
    }

    /// Protects the text before char index `end` (clamped) from edits, or
    /// nothing with `None`. Clears the undo history, whose steps could
    /// reach into the protected text.
    pub fn set_protected(&mut self, end: Option<usize>) {
        self.commit_pending();
        self.history = History::default();
        self.protected = end.map(|e| e.min(self.text.len_chars()));
    }

    /// Before typing: a cursor in the protected text goes to the end of
    /// what is typed below it, as in a terminal.
    fn leave_protected(&mut self) {
        if !self.read_only && self.protected.is_some_and(|p| self.selection.iter().any(|r| r.from() < p)) {
            self.set_selection(Selection::point(self.text.len_chars()));
        }
    }

    /// Whether `changes` touch the protected text (an insertion exactly at
    /// its end does not).
    fn touches_protected(&self, changes: &ChangeSet) -> bool {
        self.protected.is_some_and(|p| changes.changes_iter().any(|(from, _, _)| from < p))
    }

    /// Adds generated text outside the undo history (output that grows,
    /// such as a streamed answer). It goes at the end, or with a protected
    /// part at the end of that part, which grows by it, so text typed
    /// after it stays below. Cursors at or after that point move along;
    /// cursors before it stay.
    pub fn append_generated(&mut self, s: &str) {
        self.replace_generated(0, s);
    }

    /// Like [`Self::append_generated`], but `s` takes the place of the last
    /// `back` characters there (a program that redraws its last lines).
    pub fn replace_generated(&mut self, back: usize, s: &str) {
        if s.is_empty() && back == 0 {
            return;
        }
        let end = self.protected.unwrap_or(self.text.len_chars());
        self.change_generated(end.saturating_sub(back), end, s);
    }

    /// Drops the first lines of the protected text so that about
    /// `max_lines` stay; how many went. It waits until there is something
    /// worth dropping.
    pub fn trim_generated(&mut self, max_lines: usize) -> usize {
        let Some(end) = self.protected else { return 0 };
        let lines = self.text.char_to_line(end);
        if lines <= max_lines + max_lines / 8 {
            return 0;
        }
        let n = lines - max_lines;
        self.change_generated(0, self.text.line_to_char(n), "");
        n
    }

    /// Replaces chars `from..to` outside the undo history.
    pub fn change_generated(&mut self, from: usize, to: usize, s: &str) {
        self.commit_pending();
        let line = self.text.char_to_line(from);
        let old_count = self.text.char_to_line(to) - line + 1;
        let len = s.chars().count();
        let old = self.text.clone();
        let insert = (!s.is_empty()).then(|| s.into());
        let tx = Transaction::change(&old, std::iter::once((from, to, insert)));
        self.text.remove(from..to);
        self.text.insert(from, s);
        self.styles.map(tx.changes());
        self.history = History::default();
        self.saved_revision = Some(0);
        self.changes.push((old, tx.changes().clone()));
        self.version += 1;
        self.line_edits.push(LineEdit { start: line, old_count, new_count: 1 + count_line_breaks(s) });
        let shift = |p: usize| if p >= to { p - to + from + len } else { p.min(from + len) };
        self.selection = self.selection.clone().transform(|r| Range::new(shift(r.anchor), shift(r.head)));
        self.protected = self.protected.map(shift);
        for p in &mut self.proposals {
            (p.start, p.end) = (shift(p.start), shift(p.end));
        }
        self.undone_proposals.clear();
        self.agent_cursor = self.agent_cursor.map(shift);
        self.proposals_version += 1;
    }

    /// The text after the protected part (typed input) and the cursor in
    /// it, None while the cursor is above. None without a protected part.
    pub fn input(&self) -> Option<(String, Option<usize>)> {
        let p = self.protected?;
        let head = self.selection.primary().head;
        Some((self.text.slice(p..).to_string(), head.checked_sub(p)))
    }

    /// Puts `s` in the place of the typed input, the cursor `at`
    /// characters into it.
    pub fn set_input(&mut self, s: &str, at: usize) {
        if let Some(p) = self.protected {
            self.replace_range(p, self.text.len_chars(), s, EditKind::Other);
            self.set_selection(Selection::point(p + at));
        }
    }

    /// Takes the text after the protected part (typed input) and protects
    /// it too; returns it. Without a protected part, takes nothing.
    pub fn take_input(&mut self) -> String {
        let Some(p) = self.protected else { return String::new() };
        let end = self.text.len_chars();
        let input = self.text.slice(p..end).to_string();
        self.set_protected(Some(end));
        input
    }

    /// The primary cursor as (line, column in chars), both 0-based.
    pub fn cursor_line_col(&self) -> (usize, usize) {
        let head = self.selection.primary().head;
        let line = self.text.char_to_line(head);
        (line, head - self.text.line_to_char(line))
    }

    /// The selected text of every range, joined by the buffer's line ending.
    pub fn selected_text(&self) -> String {
        let slice = self.text.slice(..);
        let parts: Vec<_> = self.selection.iter().filter(|r| !r.is_empty()).map(|r| r.fragment(slice)).collect();
        parts.join(self.line_ending.as_str())
    }

    // ----- saving ----------------------------------------------------------

    /// Ends the current undo group and returns what the background writer
    /// needs. Call [`Self::mark_saved`] with the returned revision once the
    /// write succeeded.
    pub fn begin_save(&mut self) -> (Rope, bool, usize) {
        self.commit_pending();
        (self.text.clone(), self.has_bom, self.history.current_revision())
    }

    pub fn mark_saved(&mut self, revision: usize, path: PathBuf) {
        self.saved_revision = Some(revision);
        self.path = Some(path);
    }

    pub fn set_path(&mut self, path: PathBuf) {
        self.path = Some(path);
    }

    // ----- selection -------------------------------------------------------

    pub fn set_selection(&mut self, selection: Selection) {
        self.commit_pending();
        let max = self.text.len_chars();
        self.selection = selection.transform(|r| Range::new(r.anchor.min(max), r.head.min(max)));
    }

    /// Moves every range's head to the position `f` computes for it.
    /// `extend` keeps the anchor (Shift), otherwise ranges collapse.
    pub fn move_heads(&mut self, extend: bool, mut f: impl FnMut(&Rope, Range) -> usize) {
        self.commit_pending();
        let text = &self.text;
        let max = text.len_chars();
        let ranges: SmallVec<[Range; 1]> = self
            .selection
            .iter()
            .map(|&r| {
                let head = f(text, r).min(max);
                if extend { Range::new(r.anchor, head) } else { Range::point(head) }
            })
            .collect();
        self.selection = Selection::new(ranges, self.selection.primary_index());
    }

    /// Left/Right. Without Shift, a non-empty range collapses to its edge.
    pub fn move_horizontally(&mut self, forward: bool, extend: bool) {
        if !extend && self.selection.iter().any(|r| !r.is_empty()) {
            self.move_heads(false, |_, r| if forward { r.to() } else { r.from() });
            return;
        }
        self.move_heads(extend, |text, r| {
            let s = text.slice(..);
            if forward { next_grapheme_boundary(s, r.head) } else { prev_grapheme_boundary(s, r.head) }
        });
    }

    /// Ctrl+Left/Right: to the previous word start or next word end.
    pub fn move_word(&mut self, forward: bool, extend: bool) {
        self.move_heads(extend, |text, r| word_boundary(text, r.head, forward));
    }

    /// To the start of the line, on a page first to where typing starts.
    pub fn move_line_start(&mut self, extend: bool) {
        let typed = self.protected.unwrap_or(0);
        self.move_heads(extend, |text, r| {
            let start = text.line_to_char(text.char_to_line(r.head));
            if start < typed && typed < r.head { typed } else { start }
        });
    }

    pub fn move_line_end(&mut self, extend: bool) {
        self.move_heads(extend, |text, r| line_end(text, text.char_to_line(r.head)));
    }

    pub fn move_doc_start(&mut self, extend: bool) {
        self.move_heads(extend, |_, _| 0);
    }

    pub fn move_doc_end(&mut self, extend: bool) {
        self.move_heads(extend, |text, _| text.len_chars());
    }

    pub fn select_all(&mut self) {
        self.set_selection(Selection::single(0, self.text.len_chars()));
    }

    // ----- editing ---------------------------------------------------------

    /// Replaces every range with `s` and puts a cursor after each insertion.
    pub fn insert_text(&mut self, s: &str) {
        self.insert_with_kind(s, EditKind::Insert);
    }

    /// Like [`Self::insert_text`] but always its own undo step.
    pub fn paste(&mut self, s: &str) {
        self.insert_with_kind(s, EditKind::Other);
    }

    pub fn insert_newline(&mut self) {
        let le = self.line_ending.as_str();
        self.insert_with_kind(le, EditKind::Insert);
    }

    fn insert_with_kind(&mut self, s: &str, kind: EditKind) {
        self.leave_protected();
        let t = Tendril::from(s);
        let changes = self.selection.iter().map(|r| (r.from(), r.to(), Some(t.clone()))).collect();
        self.edit(changes, kind);
    }

    /// Backspace: deletes each selection, or the grapheme before each cursor.
    pub fn delete_backward(&mut self) {
        let s = self.text.slice(..);
        let changes = self
            .selection
            .iter()
            .map(|r| {
                if r.is_empty() { (prev_grapheme_boundary(s, r.head), r.head, None) } else { (r.from(), r.to(), None) }
            })
            .collect();
        let kind = if self.selection.iter().all(|r| r.is_empty()) { EditKind::DeleteBackward } else { EditKind::Other };
        self.edit(changes, kind);
    }

    /// Delete: deletes each selection, or the grapheme after each cursor.
    pub fn delete_forward(&mut self) {
        let s = self.text.slice(..);
        let changes = self
            .selection
            .iter()
            .map(|r| {
                if r.is_empty() { (r.head, next_grapheme_boundary(s, r.head), None) } else { (r.from(), r.to(), None) }
            })
            .collect();
        let kind = if self.selection.iter().all(|r| r.is_empty()) { EditKind::DeleteForward } else { EditKind::Other };
        self.edit(changes, kind);
    }

    /// Deletes the selected text of every range (used by Cut).
    pub fn delete_selection(&mut self) {
        let changes =
            self.selection.iter().filter(|r| !r.is_empty()).map(|r| (r.from(), r.to(), None)).collect::<Vec<_>>();
        if !changes.is_empty() {
            self.edit(changes, EditKind::Other);
        }
    }

    /// Replaces one char range with `s`, leaving a single cursor after it.
    /// Used by the platform text-input path (IME composition).
    pub fn replace_range(&mut self, from: usize, to: usize, s: &str, kind: EditKind) {
        let max = self.text.len_chars();
        let (from, to) = (from.min(max), to.min(max));
        self.selection = Selection::single(from, to);
        self.edit(vec![(from, to, (!s.is_empty()).then(|| Tendril::from(s)))], kind);
    }

    /// Applies non-overlapping changes sorted by position, one per resulting
    /// cursor, and places a cursor at the end of each change.
    fn edit(&mut self, mut changes: Vec<Change>, kind: EditKind) {
        if self.read_only {
            return;
        }
        // Deleting back over the start of what is typed on a page ends there.
        if let Some(p) = self.protected {
            for (from, to, _) in &mut changes {
                if (*from..*to).contains(&p) {
                    *from = p;
                }
            }
        }
        let mut cursors: SmallVec<[Range; 1]> = SmallVec::with_capacity(changes.len());
        let mut cleaned: Vec<Change> = Vec::with_capacity(changes.len());
        let mut delta: isize = 0;
        let mut last_to = 0;
        for (from, to, ins) in changes {
            let from = from.max(last_to);
            let to = to.max(from);
            let ins_len = ins.as_ref().map_or(0, |t| t.chars().count());
            let pos = (from as isize + delta) as usize + ins_len;
            cursors.push(Range::point(pos));
            delta += ins_len as isize - (to - from) as isize;
            last_to = to;
            cleaned.push((from, to, ins));
        }
        if cleaned.iter().all(|(f, t, i)| f == t && i.as_ref().is_none_or(|s| s.is_empty())) {
            return;
        }
        let primary = self.selection.primary_index().min(cursors.len().saturating_sub(1));
        let transaction = Transaction::change(&self.text, cleaned.into_iter());
        let selection = Selection::new(cursors, primary);
        self.apply(transaction, selection, kind);
    }

    fn apply(&mut self, transaction: Transaction, selection: Selection, kind: EditKind) {
        if self.read_only || self.touches_protected(transaction.changes()) {
            return;
        }
        let now = Instant::now();
        let continues_group = matches!(&self.pending, Some(p)
            if p.kind == kind && kind != EditKind::Other && now.duration_since(p.last_edit) < UNDO_GROUP_TIMEOUT);
        if !continues_group {
            self.commit_pending();
        }

        let original = State { doc: self.text.clone(), selection: self.selection.clone() };
        self.apply_changes(transaction.changes());
        self.selection = selection;

        match &mut self.pending {
            Some(p) if continues_group => {
                let composed = std::mem::replace(&mut p.transaction, Transaction::new(&Rope::new()));
                p.transaction = composed.compose(transaction);
                p.last_edit = now;
            }
            _ => {
                self.pending = Some(PendingGroup { kind, original, transaction, last_edit: now });
            }
        }
        if kind == EditKind::Other {
            self.commit_pending();
        }
    }

    /// Applies a change set to the text, recording line edits.
    fn apply_changes(&mut self, changes: &ChangeSet) {
        let mut edits: Vec<LineEdit> = Vec::new();
        let mut deltas: Vec<isize> = Vec::new();
        for (from, to, ins) in changes.changes_iter() {
            let start = self.text.char_to_line(from);
            let end = self.text.char_to_line(to);
            let inserted_breaks = ins.as_ref().map_or(0, |s| count_line_breaks(s));
            let old_count = end - start + 1;
            let delta = (1 + inserted_breaks) as isize - old_count as isize;
            match edits.last_mut() {
                // Two changes touching the same line merge into one edit.
                Some(last) if start < last.start + last.old_count => {
                    let old_end = (last.start + last.old_count).max(end + 1);
                    last.old_count = old_end - last.start;
                    *deltas.last_mut().unwrap() += delta;
                }
                _ => {
                    edits.push(LineEdit { start, old_count, new_count: 0 });
                    deltas.push(delta);
                }
            }
        }
        for (e, d) in edits.iter_mut().zip(&deltas) {
            e.new_count = (e.old_count as isize + d) as usize;
        }
        let old = self.text.clone();
        changes.apply(&mut self.text);
        self.styles.map(changes);
        self.map_marks(changes);
        if !self.proposals.is_empty() {
            changes.update_positions(self.proposals.iter_mut().flat_map(|p| {
                let Proposal { start, end, .. } = p;
                [(start, Assoc::After), (end, Assoc::Before)]
            }));
            for p in &mut self.proposals {
                p.end = p.end.max(p.start);
            }
            self.proposals_version += 1;
        }
        if let Some(c) = self.agent_cursor {
            self.agent_cursor = Some(changes.map_pos(c, Assoc::Before));
        }
        self.changes.push((old, changes.clone()));
        self.version += 1;
        // Descending order: applying them in turn never shifts a later one.
        self.line_edits.extend(edits.into_iter().rev());
    }

    fn commit_pending(&mut self) {
        if let Some(p) = self.pending.take() {
            let tx = p.transaction.with_selection(self.selection.clone());
            self.history.commit_revision(&tx, &p.original);
        }
    }

    // ----- proposals and the agent's cursor ------------------------------------

    /// Replaces chars `from..to` with `text` as one undo step and keeps it
    /// as a proposal; returns its id. Cursors stay where they are (moved
    /// by the edit). Fails on read-only or protected text, or over another
    /// proposal.
    pub fn propose(&mut self, from: usize, to: usize, text: &str) -> Result<u64, &'static str> {
        let max = self.text.len_chars();
        let (from, to) = (from.min(max), to.min(max).max(from.min(max)));
        if self.read_only {
            return Err("the buffer is read-only");
        }
        if self.protected.is_some_and(|p| from < p) {
            return Err("that text is protected");
        }
        if self.proposals.iter().any(|p| from <= p.end && p.start <= to) {
            return Err("that text holds a proposal that waits for an answer");
        }
        let old = self.text.slice(from..to).to_string();
        if old == text {
            return Err("the new text is the same as the old");
        }
        // All windows share Scheme. Never recycle an id, even after closing
        // a buffer, or let it wrap through the signed Scheme bridge.
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_ID
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| (n <= i64::MAX as u64).then_some(n + 1))
            .map_err(|_| "no proposal ids left")?;
        let clean_before = (!self.has_changes() && self.proposals.is_empty()).then(|| self.text.clone());
        self.commit_pending();
        let tx = Transaction::change(
            &self.text,
            std::iter::once((from, to, (!text.is_empty()).then(|| Tendril::from(text)))),
        );
        let selection = self.selection.clone().map(tx.changes());
        self.apply(tx, selection, EditKind::Other);
        let end = from + text.chars().count();
        let revision = self.history.current_revision();
        self.undone_proposals.clear();
        self.insert_proposal(Proposal {
            id,
            start: from,
            end,
            old,
            proposed: text.to_string(),
            revision,
            made: (from, end),
            clean_before,
            created_version: self.version,
        });
        Ok(id)
    }

    fn insert_proposal(&mut self, p: Proposal) {
        let i = self.proposals.partition_point(|q| q.start < p.start);
        self.proposals.insert(i, p);
        self.proposals_version += 1;
    }

    fn drop_proposals(&mut self) {
        self.proposals.clear();
        self.undone_proposals.clear();
        self.proposals_version += 1;
    }

    pub fn proposals(&self) -> &[Proposal] {
        &self.proposals
    }

    pub fn proposals_version(&self) -> u64 {
        self.proposals_version
    }

    /// The proposal holding char `pos`, else the next one after it, else
    /// the first.
    pub fn proposal_near(&self, pos: usize) -> Option<&Proposal> {
        self.proposals
            .iter()
            .find(|p| p.start <= pos && pos <= p.end)
            .or_else(|| self.proposals.iter().find(|p| p.start > pos))
            .or_else(|| self.proposals.first())
    }

    /// The text a proposal's range holds now (you may have changed it).
    pub fn proposal_text(&self, p: &Proposal) -> String {
        self.text.slice(p.start..p.end.min(self.text.len_chars())).to_string()
    }

    /// Check and answer in one mutable borrow. Unlike a history revision,
    /// the text version also detects edits undone since creation.
    pub fn answer_proposal(
        &mut self,
        id: u64,
        accept: bool,
        expected_before: Option<&str>,
    ) -> Option<(Proposal, String)> {
        if let Some(expected) = expected_before {
            let [p] = self.proposals.as_slice() else { return None };
            if p.id != id || p.created_version != self.version || p.clean_before.as_ref()? != expected {
                return None;
            }
        }
        if accept { self.accept_proposal(id) } else { self.reject_proposal(id) }
    }

    /// Accepts proposal `id`: the text stays, the record goes. Returns it
    /// with the text it holds now.
    pub fn accept_proposal(&mut self, id: u64) -> Option<(Proposal, String)> {
        let i = self.proposals.iter().position(|p| p.id == id)?;
        let now = self.proposal_text(&self.proposals[i]);
        let p = self.proposals.remove(i);
        self.proposals_version += 1;
        Some((p, now))
    }

    /// Rejects proposal `id`: its range gets the old text back, as an undo
    /// step of its own. Returns it with the text it held.
    pub fn reject_proposal(&mut self, id: u64) -> Option<(Proposal, String)> {
        let i = self.proposals.iter().position(|p| p.id == id)?;
        let now = self.proposal_text(&self.proposals[i]);
        let p = self.proposals.remove(i);
        self.proposals_version += 1;
        if now != p.old && !self.read_only {
            self.commit_pending();
            let ins = (!p.old.is_empty()).then(|| Tendril::from(p.old.as_str()));
            let tx = Transaction::change(&self.text, std::iter::once((p.start, p.end, ins)));
            let selection = self.selection.clone().map(tx.changes());
            self.apply(tx, selection, EditKind::Other);
        }
        Some((p, now))
    }

    pub fn agent_cursor(&self) -> Option<usize> {
        self.agent_cursor
    }

    /// Shows where the agent reads or writes (clamped), or nothing.
    pub fn set_agent_cursor(&mut self, pos: Option<usize>) {
        self.agent_cursor = pos.map(|p| p.min(self.text.len_chars()));
        self.proposals_version += 1;
    }

    pub fn can_undo(&self) -> bool {
        self.pending.is_some() || !self.history.at_root()
    }

    pub fn undo(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        self.commit_pending();
        let undone = self.history.current_revision();
        let Some(tx) = self.history.undo().cloned() else { return false };
        self.apply_history(tx);
        // A proposal undone is gone until it is redone.
        if let Some(i) = self.proposals.iter().position(|p| p.revision == undone) {
            let p = self.proposals.remove(i);
            self.undone_proposals.push(p);
            self.proposals_version += 1;
        }
        true
    }

    pub fn redo(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        self.commit_pending();
        let Some(tx) = self.history.redo().cloned() else { return false };
        self.apply_history(tx);
        let now = self.history.current_revision();
        if let Some(i) = self.undone_proposals.iter().position(|p| p.revision == now) {
            let mut p = self.undone_proposals.remove(i);
            (p.start, p.end) = p.made;
            self.insert_proposal(p);
        }
        true
    }

    fn apply_history(&mut self, tx: Transaction) {
        if self.touches_protected(tx.changes()) {
            return;
        }
        let mapped = self.selection.clone().map(tx.changes());
        self.apply_changes(tx.changes());
        self.selection = tx.selection().cloned().unwrap_or(mapped);
        let max = self.text.len_chars();
        self.selection = self.selection.clone().transform(|r| Range::new(r.anchor.min(max), r.head.min(max)));
    }
}

/// Char index of the end of `line`, before its line ending.
pub fn line_end(text: &Rope, line: usize) -> usize {
    helix_core::line_ending::line_end_char_index(&text.slice(..), line)
}

fn count_line_breaks(s: &str) -> usize {
    // ropey's notion of a line break, so counts match `Rope::len_lines`.
    helix_core::ropey::str_utils::byte_to_line_idx(s, s.len())
}

/// CUA word motion: Ctrl+Right skips whitespace, then one run of word or
/// punctuation characters; Ctrl+Left does the same backwards.
fn word_boundary(text: &Rope, pos: usize, forward: bool) -> usize {
    let len = text.len_chars();
    let cat = |c: char| match categorize_char(c) {
        CharCategory::Whitespace | CharCategory::Eol => 0,
        CharCategory::Word => 1,
        _ => 2,
    };
    let mut p = pos;
    if forward {
        while p < len && cat(text.char(p)) == 0 {
            p += 1;
        }
        if p < len {
            let k = cat(text.char(p));
            while p < len && cat(text.char(p)) == k {
                p += 1;
            }
        }
    } else {
        while p > 0 && cat(text.char(p - 1)) == 0 {
            p -= 1;
        }
        if p > 0 {
            let k = cat(text.char(p - 1));
            while p > 0 && cat(text.char(p - 1)) == k {
                p -= 1;
            }
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf(s: &str) -> Buffer {
        Buffer::with_text(s)
    }

    fn heads(b: &Buffer) -> Vec<usize> {
        b.selection().iter().map(|r| r.head).collect()
    }

    /// Applies the drained line edits to a vector of line ids, mirroring
    /// what the height index does, and checks the count matches the rope.
    fn check_line_edits(b: &mut Buffer, mut lines: usize) -> usize {
        for e in b.drain_line_edits() {
            assert!(e.start + e.old_count <= lines, "{e:?} beyond {lines}");
            lines = lines - e.old_count + e.new_count;
        }
        assert_eq!(lines, b.text().len_lines());
        lines
    }

    #[test]
    fn line_prefix_is_bounded_and_counts_a_final_newline_once() {
        let b = Buffer::with_text("αβ\nsecond\n");
        assert_eq!(b.line_prefix(1, 1), Some((1, "α".into())));
        assert_eq!(b.line_prefix(-1, 20), Some((2, "second\n".into())));
        assert_eq!(b.line_prefix(3, 10), None);
        assert_eq!(Buffer::with_text("").line_prefix(-1, 1), Some((1, String::new())));
    }

    #[test]
    fn append_generated_follows_a_cursor_at_the_end_only() {
        let mut b = buf("");
        b.set_read_only(true);
        b.append_generated("one\ntw");
        b.append_generated("o\nthree");
        assert_eq!(b.text().to_string(), "one\ntwo\nthree");
        assert_eq!(heads(&b), vec![b.text().len_chars()]);
        assert_eq!(check_line_edits(&mut b, 1), 3);
        assert!(!b.is_modified());
        b.set_selection(Selection::point(2));
        b.append_generated("\nfour");
        assert_eq!(heads(&b), vec![2]);
        assert!(!b.can_undo());
    }

    #[test]
    fn a_protected_part_takes_output_above_what_is_typed() {
        let mut b = buf("Q1\nA1\n");
        b.set_protected(Some(6));
        b.move_doc_end(false);
        b.insert_text("my question");
        assert_eq!(b.text().to_string(), "Q1\nA1\nmy question");
        // Edits inside the protected part are ignored, also line moves.
        b.set_selection(Selection::point(1));
        b.insert_text("x");
        b.delete_backward();
        b.move_lines(false);
        assert_eq!(b.text().to_string(), "Q1\nA1\nmy question");
        // Output goes in above the typed text; the cursor there moves along.
        b.move_doc_end(false);
        b.drain_changes();
        b.append_generated("more\n");
        assert_eq!(b.text().to_string(), "Q1\nA1\nmore\nmy question");
        // The syntax worker hears of it as of any edit.
        let changes = b.drain_changes();
        assert_eq!(changes.len(), 1);
        let (mut old, cs) = changes.into_iter().next().unwrap();
        assert!(cs.apply(&mut old));
        assert_eq!(&old, b.text());
        assert_eq!(heads(&b), vec![b.text().len_chars()]);
        assert_eq!(b.protected(), Some(11));
        // Taking the input protects it.
        assert_eq!(b.take_input(), "my question");
        assert_eq!(b.protected(), Some(b.text().len_chars()));
        b.insert_text("!");
        assert_eq!(b.text().to_string(), "Q1\nA1\nmore\nmy question!");
        b.delete_backward();
        b.delete_backward();
        assert_eq!(b.text().to_string(), "Q1\nA1\nmore\nmy question");
    }

    #[test]
    fn a_proposal_is_one_undo_step_and_accepting_keeps_it() {
        let mut b = buf("one two three\n");
        b.set_selection(Selection::point(14));
        let id = b.propose(4, 7, "2").unwrap();
        assert_eq!(b.text().to_string(), "one 2 three\n");
        // Your cursor stays put (moved by the edit), it is not put after it.
        assert_eq!(heads(&b), vec![12]);
        let p = &b.proposals()[0];
        assert_eq!((p.start, p.end, p.old.as_str()), (4, 5, "two"));
        // Typing elsewhere moves it.
        b.set_selection(Selection::point(0));
        b.insert_text(">> ");
        assert_eq!((b.proposals()[0].start, b.proposals()[0].end), (7, 8));
        let (p, now) = b.accept_proposal(id).unwrap();
        assert_eq!((p.proposed.as_str(), now.as_str()), ("2", "2"));
        assert!(b.proposals().is_empty());
        // One undo for the typing, one for the accepted change.
        b.undo();
        assert_eq!(b.text().to_string(), "one 2 three\n");
        b.undo();
        assert_eq!(b.text().to_string(), "one two three\n");
    }

    #[test]
    fn guarded_answer_checks_the_whole_original_and_preserves_undo() {
        let mut b = buf("α two\n");
        let id = b.propose(2, 5, "2").unwrap();
        assert!(b.answer_proposal(id, true, Some("two")).is_none());
        assert!(b.answer_proposal(id, false, Some("α 2\n")).is_none());
        let (p, now) = b.answer_proposal(id, true, Some("α two\n")).unwrap();
        assert_eq!((p.old.as_str(), now.as_str()), ("two", "2"));
        assert!(b.is_modified());
        assert!(b.answer_proposal(id, false, None).is_none());
        assert!(b.undo());
        assert_eq!(b.text().to_string(), "α two\n");
        assert!(!b.is_modified());
    }

    #[test]
    fn guard_refuses_dirty_and_intervening_edits_even_if_undone() {
        let mut dirty = buf("one");
        dirty.insert_text("!");
        let before = dirty.text().to_string();
        let id = dirty.propose(1, 4, "1").unwrap();
        assert!(dirty.answer_proposal(id, true, Some(&before)).is_none());
        assert!(dirty.answer_proposal(id, false, None).is_some());
        assert_eq!(dirty.text().to_string(), before);

        let mut b = buf("one two");
        let id = b.propose(4, 7, "2").unwrap();
        b.insert_text("!");
        assert!(b.answer_proposal(id, false, Some("one two")).is_none());
        assert!(b.undo());
        assert_eq!(b.text().to_string(), "one 2");
        assert!(b.answer_proposal(id, true, Some("one two")).is_none());
        assert!(b.answer_proposal(id, false, None).is_some());
        assert_eq!(b.text().to_string(), "one two");
    }

    #[test]
    fn exact_answer_never_uses_another_proposal_or_recycles_an_id() {
        let mut b = buf("one two");
        let first = b.propose(0, 3, "1").unwrap();
        let second = b.propose(2, 5, "2").unwrap();
        assert!(b.answer_proposal(first, true, Some("one two")).is_none());
        assert!(b.answer_proposal(second, false, None).is_some());
        assert_eq!(b.text().to_string(), "1 two");
        assert!(b.answer_proposal(second, true, None).is_none());
        assert_eq!(b.proposals()[0].id, first);
        drop(b);
        let mut reopened = buf("one two");
        let fresh = reopened.propose(0, 3, "1").unwrap();
        assert_ne!(first, fresh);
        assert!(reopened.answer_proposal(first, false, None).is_none());
        assert!(reopened.answer_proposal(fresh, false, Some("one two")).is_some());
        assert_eq!(reopened.text().to_string(), "one two");
    }

    #[test]
    fn rejecting_a_proposal_brings_the_old_text_back() {
        let mut b = buf("a\nb\nc\n");
        let id = b.propose(2, 4, "B\nBB\n").unwrap();
        assert_eq!(b.text().to_string(), "a\nB\nBB\nc\n");
        // You change the proposal before answering.
        b.set_selection(Selection::point(3));
        b.insert_text("!");
        assert_eq!(b.proposal_text(&b.proposals()[0]), "B!\nBB\n");
        assert!(b.answer_proposal(id, false, Some("a\nb\nc\n")).is_none());
        let (_, now) = b.answer_proposal(id, false, None).unwrap();
        assert_eq!(now, "B!\nBB\n");
        assert_eq!(b.text().to_string(), "a\nb\nc\n");
        assert!(b.proposals().is_empty());
        assert!(b.propose(0, 0, "").is_err());
    }

    #[test]
    fn undo_takes_a_proposal_back_and_redo_brings_it_again() {
        let mut b = buf("x y\n");
        b.propose(0, 1, "X").unwrap();
        assert!(b.propose(0, 1, "Z").is_err());
        b.undo();
        assert_eq!(b.text().to_string(), "x y\n");
        assert!(b.proposals().is_empty());
        b.redo();
        assert_eq!(b.text().to_string(), "X y\n");
        assert_eq!((b.proposals()[0].start, b.proposals()[0].end), (0, 1));
        assert_eq!(b.proposal_near(3).map(|p| p.start), Some(0));
    }

    #[test]
    fn the_agent_cursor_moves_with_edits() {
        let mut b = buf("hello\n");
        b.set_agent_cursor(Some(3));
        b.set_selection(Selection::point(0));
        b.insert_text("ab");
        assert_eq!(b.agent_cursor(), Some(5));
        b.set_agent_cursor(None);
        assert_eq!(b.agent_cursor(), None);
    }

    #[test]
    fn typing_inserts_and_moves_cursor() {
        let mut b = buf("");
        for c in ["H", "i", "!"] {
            b.insert_text(c);
        }
        assert_eq!(b.text().to_string(), "Hi!");
        assert_eq!(heads(&b), vec![3]);
        assert!(b.is_modified());
    }

    #[test]
    fn typing_replaces_selection() {
        let mut b = buf("hello world");
        b.set_selection(Selection::single(0, 5));
        b.insert_text("bye");
        assert_eq!(b.text().to_string(), "bye world");
        assert_eq!(heads(&b), vec![3]);
    }

    #[test]
    fn undo_groups_typing_and_redo_restores() {
        let mut b = buf("x");
        b.move_doc_end(false);
        for c in "abc".chars() {
            b.insert_text(&c.to_string());
        }
        assert_eq!(b.text().to_string(), "xabc");
        assert!(b.undo());
        assert_eq!(b.text().to_string(), "x");
        assert_eq!(heads(&b), vec![1]);
        assert!(!b.is_modified());
        assert!(b.redo());
        assert_eq!(b.text().to_string(), "xabc");
        assert!(b.is_modified());
    }

    #[test]
    fn cursor_motion_breaks_undo_group() {
        let mut b = buf("");
        b.insert_text("a");
        b.move_horizontally(false, false);
        b.insert_text("b");
        assert_eq!(b.text().to_string(), "ba");
        b.undo();
        assert_eq!(b.text().to_string(), "a");
        b.undo();
        assert_eq!(b.text().to_string(), "");
        assert!(!b.undo());
    }

    #[test]
    fn backspace_and_delete_respect_graphemes_and_crlf() {
        let mut b = buf("a\r\nb");
        b.set_selection(Selection::point(3));
        b.delete_backward();
        assert_eq!(b.text().to_string(), "ab");
        assert_eq!(heads(&b), vec![1]);
        let mut b = buf("e\u{301}x"); // e + combining acute
        b.set_selection(Selection::point(0));
        b.delete_forward();
        assert_eq!(b.text().to_string(), "x");
    }

    #[test]
    fn shift_motion_extends_and_plain_motion_collapses() {
        let mut b = buf("abcdef");
        b.move_horizontally(true, true);
        b.move_horizontally(true, true);
        assert_eq!(b.selected_text(), "ab");
        b.move_horizontally(false, false);
        assert_eq!(heads(&b), vec![0]);
        assert!(b.selection().primary().is_empty());
        b.move_line_end(true);
        assert_eq!(b.selected_text(), "abcdef");
    }

    #[test]
    fn word_motion() {
        let mut b = buf("foo bar.baz  qux");
        b.move_word(true, false);
        assert_eq!(heads(&b), vec![3]);
        b.move_word(true, false);
        assert_eq!(heads(&b), vec![7]);
        b.move_word(true, false);
        assert_eq!(heads(&b), vec![8]);
        b.move_doc_end(false);
        b.move_word(false, false);
        assert_eq!(heads(&b), vec![13]);
    }

    #[test]
    fn home_end_use_logical_line() {
        let mut b = buf("one\ntwo\r\nthree");
        b.set_selection(Selection::point(5));
        b.move_line_end(false);
        assert_eq!(heads(&b), vec![7]);
        b.move_line_start(false);
        assert_eq!(heads(&b), vec![4]);
    }

    #[test]
    fn cut_copy_paste() {
        let mut b = buf("hello world");
        b.set_selection(Selection::single(6, 11));
        let copied = b.selected_text();
        b.delete_selection();
        assert_eq!(b.text().to_string(), "hello ");
        b.move_doc_start(false);
        b.paste(&copied);
        assert_eq!(b.text().to_string(), "worldhello ");
        b.undo();
        assert_eq!(b.text().to_string(), "hello ");
    }

    #[test]
    fn every_command_acts_on_all_selections() {
        let mut b = buf("ab\ncd\nef");
        let ranges = [0, 3, 6].map(Range::point).into_iter().collect();
        b.set_selection(Selection::new(ranges, 0));
        b.insert_text("> ");
        assert_eq!(b.text().to_string(), "> ab\n> cd\n> ef");
        assert_eq!(heads(&b), vec![2, 7, 12]);
        b.delete_backward();
        assert_eq!(b.text().to_string(), "> ab\n> cd\n> ef".replace("> ", ">"));
        b.undo();
        assert_eq!(b.text().to_string(), "> ab\n> cd\n> ef");
    }

    #[test]
    fn line_edits_track_line_count() {
        let mut b = buf("a\nb\nc\n");
        let mut n = b.text().len_lines();
        b.drain_line_edits();
        b.set_selection(Selection::point(2));
        b.insert_text("x\ny\nz");
        n = check_line_edits(&mut b, n);
        b.select_all();
        b.delete_selection();
        n = check_line_edits(&mut b, n);
        assert_eq!(n, 1);
        b.undo();
        n = check_line_edits(&mut b, n);
        b.undo();
        check_line_edits(&mut b, n);
        assert_eq!(b.text().to_string(), "a\nb\nc\n");
    }

    #[test]
    fn line_edits_merge_cursors_on_one_line() {
        let mut b = buf("abc\ndef");
        let ranges = [1, 2].map(Range::point).into_iter().collect();
        b.set_selection(Selection::new(ranges, 0));
        b.insert_newline();
        let edits = b.drain_line_edits();
        assert_eq!(edits, vec![LineEdit { start: 0, old_count: 1, new_count: 3 }]);
        assert_eq!(b.text().len_lines(), 4);
    }

    #[test]
    fn line_edits_randomized() {
        // Small deterministic LCG so the test needs no extra crates.
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut rnd = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        let mut b = buf("line one\nline two\n\nfour\n");
        let mut n = b.text().len_lines();
        let pieces = ["", "x", "\n", "ab\ncd", "\r\n", "\n\n\n", "é"];
        for _ in 0..500 {
            let len = b.text().len_chars();
            let k = 1 + rnd(3);
            let mut points: Vec<usize> = (0..k).map(|_| rnd(len + 1)).collect();
            points.sort();
            let ranges = points.iter().map(|&p| Range::new(p, (p + rnd(4)).min(len))).collect();
            b.set_selection(Selection::new(ranges, 0));
            match rnd(5) {
                0 => b.delete_backward(),
                1 => b.delete_forward(),
                2 => {
                    b.undo();
                }
                _ => b.insert_text(pieces[rnd(pieces.len())]),
            }
            n = check_line_edits(&mut b, n);
        }
    }

    #[test]
    fn snapshot_is_independent() {
        let mut b = buf("abc");
        let snap = b.snapshot();
        b.insert_text("x");
        assert_eq!(snap.text.to_string(), "abc");
        assert_eq!(b.version(), snap.version + 1);
    }

    /// A page: "$ " and what is typed after it.
    fn page(typed: &str) -> Buffer {
        let mut b = Buffer::with_text("old\n$ ");
        b.set_protected(Some(6));
        b.set_selection(Selection::point(6));
        b.insert_text(typed);
        b
    }

    #[test]
    fn output_is_replaced_above_what_is_typed() {
        let mut b = page("ls");
        b.replace_generated(2, "new\n$ ");
        assert_eq!(b.text().to_string(), "old\nnew\n$ ls");
        assert_eq!(b.input(), Some(("ls".into(), Some(2))));
        assert_eq!(b.cursor_line_col(), (2, 4));
        assert_eq!(b.drain_line_edits().last(), Some(&LineEdit { start: 1, old_count: 1, new_count: 2 }));
        b.set_input("cd /", 1);
        assert_eq!((b.text().to_string().as_str(), b.cursor_line_col()), ("old\nnew\n$ cd /", (2, 3)));
    }

    #[test]
    fn typing_in_the_output_goes_to_the_end() {
        let mut b = page("ls");
        b.set_selection(Selection::single(0, 3));
        b.insert_text("!");
        assert_eq!(b.text().to_string(), "old\n$ ls!");
        b.delete_to_line_edge(false);
        assert_eq!(b.text().to_string(), "old\n$ ");
        b.delete_backward();
        assert_eq!(b.text().to_string(), "old\n$ ");
        b.insert_text("ab");
        b.move_line_start(false);
        assert_eq!(b.input(), Some(("ab".into(), Some(0))));
        assert!(!b.is_modified());
    }

    #[test]
    fn a_page_keeps_its_last_lines() {
        let mut b = Buffer::default();
        b.set_protected(Some(0));
        b.append_generated(&(0..120).map(|i| format!("{i}\n")).collect::<String>());
        b.insert_text("ls");
        assert_eq!(b.trim_generated(110), 0);
        assert_eq!(b.trim_generated(100), 20);
        assert_eq!(b.text().line(0).to_string(), "20\n");
        assert_eq!(b.input(), Some(("ls".into(), Some(2))));
    }
}
