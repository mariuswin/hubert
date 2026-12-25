//! The file browser: a directory listing as a read-only text buffer, with
//! the keys of the Emacs dired/dirvish setup.
//!
//! - Enter or Right opens, Left or Backspace goes up, Alt+Left/Right walk
//!   the history, Alt+Up is the parent.
//! - Typing letters, digits, `-` or `_` jumps to the best match (keys
//!   within 500 ms form one query; Space and `.` extend a running query,
//!   Backspace shortens it, Escape clears it).
//! - `.` toggles dotfiles, `(` toggles details, Tab opens a subtree.
//! - Ctrl+Shift+Down/Up mark and move, Ctrl+Space toggles a mark, Ctrl+A
//!   toggles all marks, Escape unmarks all.
//! - Ctrl+C/Ctrl+X/Ctrl+V copy, cut and paste files; Delete trashes,
//!   Shift+Delete deletes permanently; F2 renames by editing the names as
//!   text (Ctrl+S or Ctrl+Enter applies, Escape aborts); Ctrl+Shift+N
//!   creates a file, or a folder if the name ends with `/`; F5 refreshes;
//!   Shift+Enter opens with the system app; Alt+Shift+C copies the path.
//!
//! Every visited folder is recorded in zoxide.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, PromptLevel, Task, Window, actions, div,
    prelude::*,
};
use hubert_core::style::{OWNER_MODE, StyledRange};
use hubert_core::{Buffer, Rope, Selection};
use hubert_render::editor::{Editor, EditorEvent, EditorStyle};
use hubert_render::theme::Theme;

use crate::fsops::{self, Entry, EntryKind};
use crate::search::sources;

actions!(
    dired,
    [
        Open,
        OpenExternal,
        Up,
        HistoryBack,
        HistoryForward,
        Parent,
        ToggleHidden,
        ToggleDetails,
        ToggleSubtree,
        MarkDown,
        MarkUp,
        ToggleMark,
        ToggleAllMarks,
        Escape,
        Space,
        Dot,
        Backspace,
        CopyFiles,
        CutFiles,
        PasteFiles,
        TrashFiles,
        DeleteFiles,
        Rename,
        RenameApply,
        RenameAbort,
        Refresh,
        CopyPath,
        Create,
    ]
);

pub fn bindings() -> Vec<gpui::KeyBinding> {
    use gpui::KeyBinding as K;
    let c = Some("Dired > Editor");
    let r = Some("DiredRename > Editor");
    vec![
        K::new("enter", Open, c),
        K::new("right", Open, c),
        K::new("shift-enter", OpenExternal, c),
        K::new("left", Up, c),
        K::new("backspace", Backspace, c),
        K::new("alt-left", HistoryBack, c),
        K::new("alt-right", HistoryForward, c),
        K::new("alt-up", Parent, c),
        K::new(".", Dot, c),
        K::new("(", ToggleDetails, c),
        K::new("shift-(", ToggleDetails, c),
        K::new("tab", ToggleSubtree, c),
        K::new("ctrl-shift-down", MarkDown, c),
        K::new("ctrl-shift-up", MarkUp, c),
        K::new("ctrl-space", ToggleMark, c),
        K::new("ctrl-a", ToggleAllMarks, c),
        K::new("escape", Escape, c),
        K::new("space", Space, c),
        K::new("ctrl-c", CopyFiles, c),
        K::new("ctrl-x", CutFiles, c),
        K::new("ctrl-v", PasteFiles, c),
        K::new("delete", TrashFiles, c),
        K::new("shift-delete", DeleteFiles, c),
        K::new("f2", Rename, c),
        K::new("f5", Refresh, c),
        K::new("alt-shift-c", CopyPath, c),
        K::new("ctrl-shift-n", Create, c),
        K::new("ctrl-s", RenameApply, r),
        K::new("ctrl-enter", RenameApply, r),
        K::new("escape", RenameAbort, r),
    ]
}

pub enum DiredEvent {
    /// Open this file in an editor.
    OpenFile(PathBuf),
    /// Show a message in the status line.
    Message(String),
    /// Ask the workspace for a name to create (Ctrl+Shift+N).
    AskCreate(PathBuf),
}

/// One line of the listing.
#[derive(Clone)]
struct Line {
    entry: Entry,
    depth: usize,
}

/// Files on the file clipboard (Ctrl+C / Ctrl+X), shared by all browsers.
#[derive(Default, Clone)]
pub struct FileClipboard {
    pub files: Vec<PathBuf>,
    pub cut: bool,
}

const TYPEAHEAD_TIMEOUT: Duration = Duration::from_millis(500);
/// Columns before a name: mark and space.
const PREFIX: usize = 2;

pub struct FileBrowser {
    pub editor: Entity<Editor>,
    pub dir: PathBuf,
    lines: Vec<Line>,
    show_hidden: bool,
    show_details: bool,
    expanded: HashSet<PathBuf>,
    marks: HashSet<PathBuf>,
    history: Vec<PathBuf>,
    hist_pos: usize,
    query: String,
    query_at: Instant,
    renaming: bool,
    /// Entry to put the cursor on after the next listing.
    focus_after_load: Option<PathBuf>,
    clipboard: Arc<std::sync::Mutex<FileClipboard>>,
    _load: Option<Task<()>>,
    _sub: gpui::Subscription,
}

impl EventEmitter<DiredEvent> for FileBrowser {}

impl FileBrowser {
    pub fn new(
        dir: PathBuf,
        theme: Arc<Theme>,
        style: EditorStyle,
        clipboard: Arc<std::sync::Mutex<FileClipboard>>,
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
        let sub = cx.subscribe_in(&editor, window, |b: &mut FileBrowser, _, ev: &EditorEvent, window, cx| {
            if let EditorEvent::TypedReadOnly(text) = ev {
                b.typed(text, window, cx);
            }
        });
        let mut b = FileBrowser {
            editor,
            dir: dir.clone(),
            lines: Vec::new(),
            show_hidden: false,
            show_details: false,
            expanded: HashSet::new(),
            marks: HashSet::new(),
            history: Vec::new(),
            hist_pos: 0,
            query: String::new(),
            query_at: Instant::now(),
            renaming: false,
            focus_after_load: None,
            clipboard,
            _load: None,
            _sub: sub,
        };
        b.visit(dir, None, true, cx);
        b
    }

    pub fn title(&self) -> String {
        sources::abbreviate(&self.dir)
    }

    /// Goes to `dir`, optionally putting the cursor on `focus`.
    pub fn visit(&mut self, dir: PathBuf, focus: Option<PathBuf>, record: bool, cx: &mut Context<Self>) {
        let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
        if record {
            self.history.truncate(self.hist_pos + usize::from(!self.history.is_empty()));
            if self.history.last() != Some(&dir) {
                self.history.push(dir.clone());
            }
            self.hist_pos = self.history.len() - 1;
        }
        sources::zoxide_add(&dir);
        self.dir = dir;
        self.expanded.clear();
        self.marks.clear();
        self.query.clear();
        self.focus_after_load = focus;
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

    /// The marked entries, or the one at the cursor.
    fn targets(&self, cx: &App) -> Vec<PathBuf> {
        let marked: Vec<PathBuf> =
            self.lines.iter().map(|l| l.entry.path.clone()).filter(|p| self.marks.contains(p)).collect();
        if marked.is_empty() { self.current_path(cx).into_iter().collect() } else { marked }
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
            let marked = self.marks.contains(&l.entry.path);
            let mark = if marked { '*' } else { ' ' };
            let indent = "  ".repeat(l.depth);
            text.push(mark);
            text.push(' ');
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
            if marked {
                ranges.push(StyledRange {
                    start: line_start,
                    end: name_end,
                    face: face("marked"),
                    priority: 2,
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

    // ----- navigation --------------------------------------------------------

    fn open(&mut self, _: &Open, _: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.current(cx) else { return };
        let e = self.lines[i].entry.clone();
        if e.kind.is_dir() {
            self.visit(e.path, None, true, cx);
        } else {
            cx.emit(DiredEvent::OpenFile(e.path));
        }
    }

    fn open_external(&mut self, _: &OpenExternal, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.current_path(cx) {
            match std::process::Command::new("xdg-open").arg(&p).spawn() {
                Ok(mut child) => {
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                }
                Err(e) => cx.emit(DiredEvent::Message(format!("xdg-open: {e}"))),
            }
        }
    }

    fn go_up(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = self.dir.parent().map(Path::to_path_buf) {
            let from = self.dir.clone();
            self.visit(parent, Some(from), true, cx);
        }
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.go_up(cx)
    }

    fn parent(&mut self, _: &Parent, _: &mut Window, cx: &mut Context<Self>) {
        self.go_up(cx)
    }

    fn history_back(&mut self, _: &HistoryBack, _: &mut Window, cx: &mut Context<Self>) {
        if self.hist_pos > 0 {
            let from = self.dir.clone();
            self.hist_pos -= 1;
            let d = self.history[self.hist_pos].clone();
            self.visit(d, Some(from), false, cx);
        }
    }

    fn history_forward(&mut self, _: &HistoryForward, _: &mut Window, cx: &mut Context<Self>) {
        if self.hist_pos + 1 < self.history.len() {
            self.hist_pos += 1;
            let d = self.history[self.hist_pos].clone();
            self.visit(d, None, false, cx);
        }
    }

    fn refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        self.focus_after_load = self.current_path(cx);
        self.load(cx);
    }

    fn toggle_hidden(&mut self, cx: &mut Context<Self>) {
        self.show_hidden = !self.show_hidden;
        self.focus_after_load = self.current_path(cx);
        self.load(cx);
        cx.emit(DiredEvent::Message(if self.show_hidden { "Showing dotfiles" } else { "Hiding dotfiles" }.into()));
    }

    fn toggle_details(&mut self, _: &ToggleDetails, _: &mut Window, cx: &mut Context<Self>) {
        self.show_details = !self.show_details;
        let f = self.current_path(cx);
        self.render_listing(f, cx);
    }

    fn toggle_subtree(&mut self, _: &ToggleSubtree, _: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.current(cx) else { return };
        let e = &self.lines[i].entry;
        if !e.kind.is_dir() {
            return;
        }
        if !self.expanded.remove(&e.path) {
            self.expanded.insert(e.path.clone());
        }
        self.focus_after_load = Some(e.path.clone());
        self.load(cx);
    }

    // ----- type-ahead ------------------------------------------------------------

    fn query_active(&self) -> bool {
        !self.query.is_empty() && self.query_at.elapsed() < TYPEAHEAD_TIMEOUT
    }

    fn typed(&mut self, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if self.renaming {
            return;
        }
        let ok = text.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_');
        if !ok {
            return;
        }
        if !self.query_active() {
            self.query.clear();
        }
        self.query.push_str(text);
        self.query_at = Instant::now();
        self.jump_to_query(cx);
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

    fn space(&mut self, _: &Space, w: &mut Window, cx: &mut Context<Self>) {
        if self.query_active() {
            self.query.push(' ');
            self.query_at = Instant::now();
            self.jump_to_query(cx);
        } else {
            let next = self.current(cx).map_or(0, |i| i + 1).min(self.lines.len().saturating_sub(1));
            self.set_cursor_line(next, cx);
            let _ = w;
        }
    }

    fn dot(&mut self, _: &Dot, _: &mut Window, cx: &mut Context<Self>) {
        if self.query_active() {
            self.query.push('.');
            self.query_at = Instant::now();
            self.jump_to_query(cx);
        } else {
            self.toggle_hidden(cx);
        }
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.query_active() {
            self.query.pop();
            self.query_at = Instant::now();
            if self.query.is_empty() {
                cx.emit(DiredEvent::Message("Find: (cleared)".into()));
            } else {
                self.jump_to_query(cx);
            }
        } else {
            self.go_up(cx);
        }
    }

    fn escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        if self.query_active() {
            self.query.clear();
            cx.emit(DiredEvent::Message("Find: (cleared)".into()));
        } else if !self.marks.is_empty() {
            self.marks.clear();
            let f = self.current_path(cx);
            self.render_listing(f, cx);
        }
    }

    // ----- marks -------------------------------------------------------------------

    fn mark_and_move(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(i) = self.current(cx) else { return };
        self.marks.insert(self.lines[i].entry.path.clone());
        let next = if down { (i + 1).min(self.lines.len() - 1) } else { i.saturating_sub(1) };
        let f = self.lines[next].entry.path.clone();
        self.render_listing(Some(f), cx);
    }

    fn mark_down(&mut self, _: &MarkDown, _: &mut Window, cx: &mut Context<Self>) {
        self.mark_and_move(true, cx)
    }

    fn mark_up(&mut self, _: &MarkUp, _: &mut Window, cx: &mut Context<Self>) {
        self.mark_and_move(false, cx)
    }

    fn toggle_mark(&mut self, _: &ToggleMark, _: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.current_path(cx) else { return };
        if !self.marks.remove(&p) {
            self.marks.insert(p.clone());
        }
        self.render_listing(Some(p), cx);
    }

    fn toggle_all_marks(&mut self, _: &ToggleAllMarks, _: &mut Window, cx: &mut Context<Self>) {
        // dired-toggle-marks: marked become unmarked and the other way round.
        let all: HashSet<PathBuf> = self.lines.iter().map(|l| l.entry.path.clone()).collect();
        self.marks = all.difference(&self.marks).cloned().collect();
        let f = self.current_path(cx);
        self.render_listing(f, cx);
    }

    // ----- file operations ----------------------------------------------------------

    fn copy_files(&mut self, _: &CopyFiles, _: &mut Window, cx: &mut Context<Self>) {
        let files = self.targets(cx);
        let n = files.len();
        *self.clipboard.lock().unwrap() = FileClipboard { files, cut: false };
        cx.emit(DiredEvent::Message(format!("Copied {n} item(s) — paste with Ctrl+V")));
    }

    fn cut_files(&mut self, _: &CutFiles, _: &mut Window, cx: &mut Context<Self>) {
        let files = self.targets(cx);
        let n = files.len();
        *self.clipboard.lock().unwrap() = FileClipboard { files, cut: true };
        cx.emit(DiredEvent::Message(format!("Cut {n} item(s) — paste with Ctrl+V to move")));
    }

    fn paste_files(&mut self, _: &PasteFiles, _: &mut Window, cx: &mut Context<Self>) {
        let clip = self.clipboard.lock().unwrap().clone();
        if clip.files.is_empty() {
            cx.emit(DiredEvent::Message("The file clipboard is empty".into()));
            return;
        }
        if clip.cut {
            self.clipboard.lock().unwrap().files.clear();
        }
        let dir = self.dir.clone();
        let job = cx.background_spawn(async move {
            let mut done = 0;
            let mut errors = Vec::new();
            for f in &clip.files {
                let Some(name) = f.file_name() else { continue };
                let to = dir.join(name);
                let r = if clip.cut { fsops::move_path(f, &to) } else { fsops::copy_tree(f, &to) };
                match r {
                    Ok(()) => done += 1,
                    Err(e) => errors.push(format!("{}: {e}", name.to_string_lossy())),
                }
            }
            (done, errors)
        });
        let verb = if clip.cut { "Moved" } else { "Copied" };
        self.run_job(job, verb, cx);
    }

    fn run_job(&mut self, job: Task<(usize, Vec<String>)>, verb: &'static str, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let (done, errors) = job.await;
            let _ = this.update(cx, |b, cx| {
                let msg = if errors.is_empty() {
                    format!("{verb} {done} item(s)")
                } else {
                    format!("{verb} {done} item(s); failed: {}", errors.join("; "))
                };
                cx.emit(DiredEvent::Message(msg));
                b.focus_after_load = b.current_path(cx);
                b.load(cx);
            });
        })
        .detach();
    }

    fn remove(&mut self, permanent: bool, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.targets(cx);
        if targets.is_empty() {
            return;
        }
        let what = if targets.len() == 1 {
            targets[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        } else {
            format!("{} items", targets.len())
        };
        let (msg, button) = if permanent {
            (format!("Delete {what} permanently?"), "Delete")
        } else {
            (format!("Move {what} to the trash?"), "Trash")
        };
        let answer = window.prompt(PromptLevel::Warning, &msg, None, &[button, "Cancel"], cx);
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let Ok(job) = this.update(cx, |_, cx| {
                cx.background_spawn(async move {
                    let mut done = 0;
                    let mut errors = Vec::new();
                    for t in &targets {
                        let r = if permanent { fsops::delete(t) } else { fsops::trash(t).map(|_| ()) };
                        match r {
                            Ok(()) => done += 1,
                            Err(e) => errors.push(format!("{}: {e}", t.display())),
                        }
                    }
                    (done, errors)
                })
            }) else {
                return;
            };
            let _ = this.update(cx, |b, cx| {
                b.marks.clear();
                b.run_job(job, if permanent { "Deleted" } else { "Trashed" }, cx)
            });
        })
        .detach();
    }

    fn trash_files(&mut self, _: &TrashFiles, w: &mut Window, cx: &mut Context<Self>) {
        self.remove(false, w, cx)
    }

    fn delete_files(&mut self, _: &DeleteFiles, w: &mut Window, cx: &mut Context<Self>) {
        self.remove(true, w, cx)
    }

    fn copy_path(&mut self, _: &CopyPath, _: &mut Window, cx: &mut Context<Self>) {
        let paths: Vec<String> = self.targets(cx).iter().map(|p| p.display().to_string()).collect();
        if !paths.is_empty() {
            let s = paths.join(" ");
            cx.write_to_clipboard(ClipboardItem::new_string(s.clone()));
            cx.emit(DiredEvent::Message(format!("Copied {s}")));
        }
    }

    fn create(&mut self, _: &Create, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DiredEvent::AskCreate(self.dir.clone()));
    }

    /// Creates `name` (from the workspace's prompt) in this directory.
    pub fn create_named(&mut self, name: String, cx: &mut Context<Self>) {
        match fsops::create(&self.dir, &name) {
            Ok(p) => {
                cx.emit(DiredEvent::Message(format!("Created {}", sources::abbreviate(&p))));
                // Put the cursor on the new entry (or its top-level folder).
                let top = p
                    .strip_prefix(&self.dir)
                    .ok()
                    .and_then(|r| r.components().next())
                    .map(|c| self.dir.join(c))
                    .unwrap_or(p);
                self.focus_after_load = Some(top);
                self.load(cx);
            }
            Err(e) => cx.emit(DiredEvent::Message(format!("Cannot create {name}: {e}"))),
        }
    }

    // ----- rename (wdired) ---------------------------------------------------------

    fn rename(&mut self, _: &Rename, window: &mut Window, cx: &mut Context<Self>) {
        if self.lines.is_empty() {
            return;
        }
        self.renaming = true;
        let f = self.current_path(cx);
        self.render_listing(f, cx);
        self.editor.update(cx, |e, _| e.buffer.set_read_only(false));
        cx.emit(DiredEvent::Message("Rename: edit the names, Ctrl+S applies, Escape aborts".into()));
        let _ = window;
        cx.notify();
    }

    fn rename_abort(&mut self, _: &RenameAbort, _: &mut Window, cx: &mut Context<Self>) {
        self.end_rename(cx);
        cx.emit(DiredEvent::Message("Rename aborted".into()));
    }

    fn end_rename(&mut self, cx: &mut Context<Self>) {
        self.renaming = false;
        self.editor.update(cx, |e, _| e.buffer.set_read_only(true));
        let f = self.current_path(cx);
        self.render_listing(f, cx);
    }

    fn rename_apply(&mut self, _: &RenameApply, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).buffer.text().to_string();
        let new_names: Vec<String> = text.lines().skip(1).map(|l| l.to_string()).collect();
        let plan = match rename_plan(
            &self.lines.iter().map(|l| (l.entry.path.clone(), l.depth)).collect::<Vec<_>>(),
            &new_names,
        ) {
            Ok(p) => p,
            Err(e) => {
                cx.emit(DiredEvent::Message(format!("Cannot rename: {e}")));
                return;
            }
        };
        let mut done = 0;
        let mut errors = Vec::new();
        for (from, to) in &plan {
            if to.exists() {
                errors.push(format!("{} exists", to.display()));
                continue;
            }
            if let Some(p) = to.parent() {
                let _ = std::fs::create_dir_all(p);
            }
            match std::fs::rename(from, to) {
                Ok(()) => done += 1,
                Err(e) => errors.push(format!("{}: {e}", from.display())),
            }
        }
        self.renaming = false;
        self.editor.update(cx, |e, _| e.buffer.set_read_only(true));
        let msg = if errors.is_empty() {
            format!("Renamed {done} item(s)")
        } else {
            format!("Renamed {done}; failed: {}", errors.join("; "))
        };
        cx.emit(DiredEvent::Message(msg));
        self.focus_after_load = plan.first().map(|p| p.1.clone()).or_else(|| self.current_path(cx));
        self.load(cx);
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context(if self.renaming { "DiredRename" } else { "Dired" })
            .size_full()
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::open_external))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::parent))
            .on_action(cx.listener(Self::history_back))
            .on_action(cx.listener(Self::history_forward))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(Self::toggle_details))
            .on_action(cx.listener(Self::toggle_subtree))
            .on_action(cx.listener(Self::space))
            .on_action(cx.listener(Self::dot))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::escape))
            .on_action(cx.listener(Self::mark_down))
            .on_action(cx.listener(Self::mark_up))
            .on_action(cx.listener(Self::toggle_mark))
            .on_action(cx.listener(Self::toggle_all_marks))
            .on_action(cx.listener(Self::copy_files))
            .on_action(cx.listener(Self::cut_files))
            .on_action(cx.listener(Self::paste_files))
            .on_action(cx.listener(Self::trash_files))
            .on_action(cx.listener(Self::delete_files))
            .on_action(cx.listener(Self::copy_path))
            .on_action(cx.listener(Self::create))
            .on_action(cx.listener(Self::rename))
            .on_action(cx.listener(Self::rename_apply))
            .on_action(cx.listener(Self::rename_abort))
            .child(self.editor.clone())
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
