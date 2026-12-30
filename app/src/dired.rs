//! The file browser's view: a directory listing as a read-only text buffer.
//!
//! This is the fast part in Rust: reading folders on a background thread,
//! drawing the listing with its marks and faces, the cursor, type-to-select
//! (letters, digits, `-` and `_` jump to the best match; keys within 500 ms
//! form one query) and the name editing of a rename. What the keys do (open,
//! go up, history, marks, the file clipboard, copy, move, trash, rename) is
//! Scheme, in `scheme/hubert/files.scm`, through the `dired` requests and
//! the `dired-state` query of the workspace.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable, Task, Window, div, prelude::*};
use hubert_core::style::{OWNER_MODE, StyledRange};
use hubert_core::{Buffer, Rope, Selection};
use hubert_guile::Value;
use hubert_render::editor::{Editor, EditorEvent, EditorStyle};
use hubert_render::theme::Theme;
use std::sync::Arc;

use crate::fsops::{self, Entry, EntryKind};
use crate::search::sources;

pub enum DiredEvent {
    /// Show a message in the status line.
    Message(String),
    /// A folder is shown (for Scheme's `dired-visit` hook).
    Visited(PathBuf),
}

/// One line of the listing.
#[derive(Clone)]
struct Line {
    entry: Entry,
    depth: usize,
}

const TYPEAHEAD_TIMEOUT: Duration = Duration::from_millis(500);
/// Columns before a name: a margin.
const PREFIX: usize = 2;

pub struct FileBrowser {
    pub editor: Entity<Editor>,
    pub dir: PathBuf,
    lines: Vec<Line>,
    pub show_hidden: bool,
    pub show_details: bool,
    expanded: HashSet<PathBuf>,
    query: String,
    query_at: Instant,
    pub renaming: bool,
    /// Entry to put the cursor on after the next listing.
    focus_after_load: Option<PathBuf>,
    _load: Option<Task<()>>,
    _sub: gpui::Subscription,
}

impl EventEmitter<DiredEvent> for FileBrowser {}

fn kind_name(k: EntryKind) -> &'static str {
    match k {
        EntryKind::Dir => "dir",
        EntryKind::File => "file",
        EntryKind::Executable => "executable",
        EntryKind::Symlink => "symlink",
        EntryKind::SymlinkDir => "symlink-dir",
    }
}

fn path_value(p: &Path) -> Value {
    Value::Str(p.display().to_string())
}

impl FileBrowser {
    pub fn new(
        dir: PathBuf,
        theme: Arc<Theme>,
        style: EditorStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            let mut e = Editor::new(Buffer::default(), style, theme, cx);
            e.highlighting = false;
            e.soft_wrap = false;
            e.buffer.set_read_only(true);
            e
        });
        let sub = cx.subscribe_in(&editor, window, |b: &mut FileBrowser, _, ev: &EditorEvent, _, cx| {
            if let EditorEvent::TypedReadOnly(text) = ev {
                b.typed(text, cx);
            }
        });
        FileBrowser {
            editor,
            dir,
            lines: Vec::new(),
            show_hidden: false,
            show_details: false,
            expanded: HashSet::new(),
            query: String::new(),
            query_at: Instant::now(),
            renaming: false,
            focus_after_load: None,
            _load: None,
            _sub: sub,
        }
    }

    pub fn title(&self) -> String {
        sources::abbreviate(&self.dir)
    }

    /// Shows `dir`, optionally with the cursor on `focus`.
    pub fn visit(&mut self, dir: PathBuf, focus: Option<PathBuf>, cx: &mut Context<Self>) {
        let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
        self.dir = dir.clone();
        self.expanded.clear();
        self.query.clear();
        self.renaming = false;
        self.editor.update(cx, |e, _| e.buffer.set_read_only(true));
        self.focus_after_load = focus;
        self.load(cx);
        cx.emit(DiredEvent::Visited(dir));
    }

    /// Reads the folder again, cursor on `focus` (else where it was).
    pub fn reload(&mut self, focus: Option<PathBuf>, cx: &mut Context<Self>) {
        self.focus_after_load = focus.or_else(|| self.current_path(cx));
        self.load(cx);
    }

    /// Lists the directory (and open subtrees) in the background.
    fn load(&mut self, cx: &mut Context<Self>) {
        let dir = self.dir.clone();
        let hidden = self.show_hidden;
        let expanded = self.expanded.clone();
        let job = cx.background_spawn(async move {
            fn walk(dir: &Path, depth: usize, hidden: bool, expanded: &HashSet<PathBuf>, out: &mut Vec<Line>) {
                let Ok(entries) = fsops::list_dir(dir, hidden) else { return };
                for e in entries {
                    let open = e.kind.is_dir() && expanded.contains(&e.path);
                    let path = e.path.clone();
                    out.push(Line { entry: e, depth });
                    if open {
                        walk(&path, depth + 1, hidden, expanded, out);
                    }
                }
            }
            let top = fsops::list_dir(&dir, hidden);
            top.map(|_| {
                let mut out = Vec::new();
                walk(&dir, 0, hidden, &expanded, &mut out);
                out
            })
        });
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |b, cx| match result {
                Ok(lines) => {
                    b.lines = lines;
                    let focus = b.focus_after_load.take();
                    b.render_listing(focus, cx);
                }
                Err(e) => {
                    b.lines.clear();
                    b.render_listing(None, cx);
                    cx.emit(DiredEvent::Message(format!("Cannot read {}: {e}", b.dir.display())));
                }
            });
        }));
    }

    /// Index into `lines` of the cursor's line (line 0 is the header).
    fn current(&self, cx: &App) -> Option<usize> {
        let ed = self.editor.read(cx);
        let line = ed.buffer.text().char_to_line(ed.buffer.selection().primary().head);
        line.checked_sub(1).filter(|&i| i < self.lines.len())
    }

    fn current_path(&self, cx: &App) -> Option<PathBuf> {
        self.current(cx).map(|i| self.lines[i].entry.path.clone())
    }

    /// Everything Scheme needs to decide what a key does (`dired-state`).
    pub fn state(&self, cx: &App) -> Value {
        let current = self.current(cx).map(|i| &self.lines[i]);
        let chosen: Vec<Value> = self.chosen(cx).iter().map(|p| path_value(p)).collect();
        let pair = |k: &str, v: Value| Value::List(vec![Value::sym(k), v]);
        Value::List(vec![
            pair("dir", path_value(&self.dir)),
            pair("current", current.map_or(Value::Bool(false), |l| path_value(&l.entry.path))),
            pair("current-kind", current.map_or(Value::Bool(false), |l| Value::sym(kind_name(l.entry.kind)))),
            pair("current-expanded", Value::Bool(current.is_some_and(|l| self.expanded.contains(&l.entry.path)))),
            pair("chosen", Value::List(chosen)),
            pair("count", Value::Int(self.lines.len() as i64)),
            pair("hidden", Value::Bool(self.show_hidden)),
            pair("details", Value::Bool(self.show_details)),
            pair("renaming", Value::Bool(self.renaming)),
            pair("typeahead", Value::Bool(self.query_active())),
        ])
    }

    /// The listed paths in order (subtrees included).
    pub fn entries(&self) -> Value {
        Value::List(
            self.lines
                .iter()
                .map(|l| Value::List(vec![path_value(&l.entry.path), Value::sym(kind_name(l.entry.kind))]))
                .collect(),
        )
    }

    /// The entries on every line a cursor or selection is on, in order:
    /// what the file commands act on (no marks of its own).
    pub fn chosen(&self, cx: &App) -> Vec<PathBuf> {
        let ed = self.editor.read(cx);
        let text = ed.buffer.text();
        let mut lines: Vec<usize> = Vec::new();
        for r in ed.buffer.selection().iter() {
            let first = text.char_to_line(r.from());
            let last = text.char_to_line(r.to());
            let last = if last > first && r.to() == text.line_to_char(last) { last - 1 } else { last };
            lines.extend(first..=last);
        }
        lines.sort_unstable();
        lines.dedup();
        lines
            .into_iter()
            .filter_map(|l| l.checked_sub(1))
            .filter_map(|i| self.lines.get(i))
            .map(|l| l.entry.path.clone())
            .collect()
    }

    /// The listed files in order, as the image viewer goes through them.
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        self.lines.iter().filter(|l| !l.entry.kind.is_dir()).map(|l| l.entry.path.as_path())
    }

    pub fn entry_count(&self) -> usize {
        self.lines.len()
    }

    /// Writes the listing into the buffer with its styles. The cursor goes
    /// to `focus` if listed, else stays on the same line.
    fn render_listing(&mut self, focus: Option<PathBuf>, cx: &mut Context<Self>) {
        let prev_line = self.current(cx);
        let mut text = format!("  {}:\n", sources::abbreviate(&self.dir));
        let theme_faces = self.editor.read(cx).theme.clone();
        let faces = &theme_faces.faces;
        let face = |n: &str| faces.id(n).unwrap_or(0);
        let mut ranges = vec![StyledRange {
            start: 0,
            end: text.chars().count() - 1,
            face: face("header"),
            priority: 1,
            owner: OWNER_MODE,
        }];
        let mut name_starts = Vec::new();
        let renaming = self.renaming;
        for l in &self.lines {
            let line_start = text.chars().count();
            let indent = "  ".repeat(l.depth);
            text.push_str("  ");
            text.push_str(&indent);
            let name_start = line_start + PREFIX + indent.chars().count();
            text.push_str(&l.entry.name);
            if l.entry.kind.is_dir() && !renaming {
                text.push('/');
            }
            let name_end = text.chars().count();
            name_starts.push(name_start);
            let kind_face = match l.entry.kind {
                EntryKind::Dir => Some("directory"),
                EntryKind::SymlinkDir | EntryKind::Symlink => Some("symlink"),
                EntryKind::Executable => Some("executable"),
                EntryKind::File => None,
            };
            if let Some(f) = kind_face {
                ranges.push(StyledRange {
                    start: name_start,
                    end: name_end,
                    face: face(f),
                    priority: 1,
                    owner: OWNER_MODE,
                });
            }
            if self.show_details && !renaming {
                let size = if l.entry.kind.is_dir() { String::from("-") } else { fsops::human_size(l.entry.size) };
                let time = l.entry.modified.map(fsops::format_time).unwrap_or_default();
                let details = format!("    {size:>6}  {time}");
                let a = text.chars().count();
                text.push_str(&details);
                ranges.push(StyledRange {
                    start: a,
                    end: text.chars().count(),
                    face: face("dimmed"),
                    priority: 1,
                    owner: OWNER_MODE,
                });
            }
            text.push('\n');
        }
        if self.lines.is_empty() {
            let a = text.chars().count();
            text.push_str("  (empty)\n");
            ranges.push(StyledRange {
                start: a,
                end: text.chars().count() - 1,
                face: face("dimmed"),
                priority: 1,
                owner: OWNER_MODE,
            });
        }
        let target_line = focus
            .and_then(|f| self.lines.iter().position(|l| l.entry.path == f))
            .or(prev_line)
            .unwrap_or(0)
            .min(self.lines.len().saturating_sub(1));
        let cursor = name_starts.get(target_line).copied().unwrap_or(0);
        self.editor.update(cx, |e, cx| {
            let ro = e.buffer.is_read_only();
            e.buffer.set_read_only(false);
            e.buffer.replace_all(Rope::from_str(&text), cursor);
            e.buffer.set_read_only(ro);
            e.buffer.styles.add(ranges);
            e.text_replaced(cx);
        });
        cx.notify();
    }

    fn set_cursor_line(&mut self, i: usize, cx: &mut Context<Self>) {
        let indent = self.lines.get(i).map_or(0, |l| l.depth * 2);
        self.editor.update(cx, |e, cx| {
            let rope = e.buffer.text();
            let line = (i + 1).min(rope.len_lines().saturating_sub(1));
            let pos = (rope.line_to_char(line) + PREFIX + indent).min(rope.len_chars());
            e.buffer.set_selection(Selection::point(pos));
            e.moved(cx);
        });
    }

    // ----- changes asked for by Scheme -------------------------------------------

    pub fn set_hidden(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.show_hidden != on {
            self.show_hidden = on;
            self.reload(None, cx);
        }
    }

    pub fn set_details(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.show_details != on {
            self.show_details = on;
            let f = self.current_path(cx);
            self.render_listing(f, cx);
        }
    }

    /// Opens or closes the subtree of folder `path` in place.
    pub fn set_expanded(&mut self, path: PathBuf, open: bool, cx: &mut Context<Self>) {
        if open {
            self.expanded.insert(path.clone());
        } else {
            self.expanded.retain(|p| !p.starts_with(&path));
        }
        self.reload(Some(path), cx);
    }

    /// Selects the lines of `paths` (each a range over its line), the
    /// way several cursors choose files.
    pub fn select(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let lines: Vec<usize> =
            self.lines.iter().enumerate().filter(|(_, l)| paths.contains(&l.entry.path)).map(|(i, _)| i + 1).collect();
        if lines.is_empty() {
            return;
        }
        self.editor.update(cx, |e, cx| {
            let text = e.buffer.text();
            let ranges = lines
                .iter()
                .map(|&l| hubert_core::Range::new(text.line_to_char(l), hubert_core::buffer_line_end(text, l)))
                .collect();
            e.buffer.set_selection(hubert_core::Selection::new(ranges, 0));
            e.moved(cx);
        });
    }

    /// Moves the cursor `delta` entries (clamped).
    pub fn move_cursor(&mut self, delta: i64, cx: &mut Context<Self>) {
        if self.lines.is_empty() {
            return;
        }
        let i = self.current(cx).unwrap_or(0) as i64 + delta;
        self.set_cursor_line(i.clamp(0, self.lines.len() as i64 - 1) as usize, cx);
    }

    /// Puts the cursor on `path` if it is listed.
    pub fn goto(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(i) = self.lines.iter().position(|l| l.entry.path == path) {
            self.set_cursor_line(i, cx);
        }
    }

    // ----- type-to-select --------------------------------------------------------

    fn query_active(&self) -> bool {
        !self.query.is_empty() && self.query_at.elapsed() < TYPEAHEAD_TIMEOUT
    }

    fn typed(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.renaming || !text.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
            return;
        }
        if !self.query_active() {
            self.query.clear();
        }
        self.typeahead_push(text, cx);
    }

    /// Extends the type-to-select query and jumps to the best match.
    pub fn typeahead_push(&mut self, text: &str, cx: &mut Context<Self>) {
        self.query.push_str(text);
        self.query_at = Instant::now();
        self.jump_to_query(cx);
    }

    /// Shortens the query.
    pub fn typeahead_pop(&mut self, cx: &mut Context<Self>) {
        self.query.pop();
        self.query_at = Instant::now();
        if self.query.is_empty() {
            cx.emit(DiredEvent::Message("Find: (cleared)".into()));
        } else {
            self.jump_to_query(cx);
        }
    }

    pub fn typeahead_clear(&mut self, cx: &mut Context<Self>) {
        self.query.clear();
        cx.emit(DiredEvent::Message("Find: (cleared)".into()));
    }

    fn jump_to_query(&mut self, cx: &mut Context<Self>) {
        let q = self.query.to_lowercase();
        // Lower is better: match position, then name length, then order.
        let best = self
            .lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| l.entry.name.to_lowercase().find(&q).map(|pos| (pos, l.entry.name.len(), i)))
            .min();
        match best {
            Some((_, _, i)) => {
                self.set_cursor_line(i, cx);
                cx.emit(DiredEvent::Message(format!("Find: {}", self.query)));
            }
            None => cx.emit(DiredEvent::Message(format!("Find: {}  (no match)", self.query))),
        }
    }

    // ----- rename (wdired) ---------------------------------------------------------

    /// Makes the names editable text.
    pub fn rename_start(&mut self, cx: &mut Context<Self>) {
        if self.lines.is_empty() || self.renaming {
            return;
        }
        self.renaming = true;
        let f = self.current_path(cx);
        self.render_listing(f, cx);
        self.editor.update(cx, |e, _| e.buffer.set_read_only(false));
        cx.notify();
    }

    /// Back to the read-only listing (the edits are dropped).
    pub fn rename_end(&mut self, cx: &mut Context<Self>) {
        if !self.renaming {
            return;
        }
        self.renaming = false;
        self.editor.update(cx, |e, _| e.buffer.set_read_only(true));
        let f = self.current_path(cx);
        self.render_listing(f, cx);
    }

    /// The renames the edited names ask for.
    pub fn rename_plan(&self, cx: &App) -> Result<Vec<(PathBuf, PathBuf)>, String> {
        let text = self.editor.read(cx).buffer.text().to_string();
        let edited: Vec<String> = text.lines().skip(1).map(str::to_string).collect();
        rename_plan(&self.lines.iter().map(|l| (l.entry.path.clone(), l.depth)).collect::<Vec<_>>(), &edited)
    }
}

/// Pairs (old path, new path) for the names that changed in a rename
/// edit. `lines` are the listed entries with their depth; `edited` the
/// buffer lines after the header. Names are what follows the mark column
/// and the indent; a name may contain `/` to move into a subfolder.
pub fn rename_plan(lines: &[(PathBuf, usize)], edited: &[String]) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    if edited.len() < lines.len() || edited[lines.len()..].iter().any(|l| !l.trim().is_empty()) {
        return Err("lines were added or removed; only edit the names".into());
    }
    let mut plan = Vec::new();
    for ((path, depth), line) in lines.iter().zip(edited) {
        let skip = PREFIX + depth * 2;
        let name: String = line.chars().skip(skip).collect();
        let name = name.trim_end();
        if name.is_empty() {
            return Err(format!("empty name for {}", path.display()));
        }
        let old = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if name != old {
            let parent = path.parent().unwrap_or(Path::new("/"));
            plan.push((path.clone(), parent.join(name)));
        }
    }
    Ok(plan)
}

impl Focusable for FileBrowser {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.read(cx).focus_handle(cx)
    }
}

impl Render for FileBrowser {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().key_context(if self.renaming { "DiredRename" } else { "Dired" }).size_full().child(self.editor.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_plan_reads_names_after_mark_and_indent() {
        let lines =
            vec![(PathBuf::from("/d/a.txt"), 0), (PathBuf::from("/d/sub"), 0), (PathBuf::from("/d/sub/inner.md"), 1)];
        let edited = vec!["  b.txt".to_string(), "  sub".to_string(), "    renamed.md".to_string()];
        let plan = rename_plan(&lines, &edited).unwrap();
        assert_eq!(
            plan,
            vec![
                (PathBuf::from("/d/a.txt"), PathBuf::from("/d/b.txt")),
                (PathBuf::from("/d/sub/inner.md"), PathBuf::from("/d/sub/renamed.md"))
            ]
        );
        // Deleting a line is refused.
        assert!(rename_plan(&lines, &edited[..2]).is_err());
        // Moving into a folder by name.
        let plan = rename_plan(&lines[..1], &["  sub/a.txt".to_string()]).unwrap();
        assert_eq!(plan[0].1, PathBuf::from("/d/sub/a.txt"));
    }
}
