//! The window content: open buffers (text editors and file browsers), the
//! picker for every search, and a status line. Owns the file commands
//! (open, save, save as, close, quit). File IO runs on the background
//! executor, so the window keeps painting while the disk works.
//!
//! Search keys, as in the Emacs setup:
//!
//! | Key           | Search                                              |
//! |---------------|-----------------------------------------------------|
//! | Ctrl+P        | recent files (fzf)                                  |
//! | Ctrl+Shift+O  | folders: zoxide, then recent files' folders, then   |
//! |               | every other folder under ~ (fzf)                     |
//! | Ctrl+F        | lines in this buffer, with live preview             |
//! | Ctrl+O        | files below this folder (like fd)                   |
//! | Ctrl+Shift+F  | file contents in the project (like ripgrep)         |
//! | Ctrl+R        | in the file browser: zoxide folders, then the rest  |
//! | Alt+O B       | open buffers                                        |
//! | Ctrl+Shift+P  | command palette                                     |
//!
//! Alt+Z switches any search between orderless and fzf matching.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use gpui::{
    Action as GpuiAction, App, Context, Entity, FocusHandle, Focusable, PathPromptOptions, PromptLevel, SharedString,
    Subscription, Window, actions, div, prelude::*, px, rgb,
};
use hubert_core::{Buffer, Selection, io};
use hubert_render::editor::{Editor, EditorStyle};
use hubert_render::theme::Theme;

use crate::dired::{DiredEvent, FileBrowser, FileClipboard};
use crate::picker::{Action, Candidate, Picker, PickerEvent, Source, Spec};
use crate::search::matcher::{Mode, Scheme};
use crate::search::sources::{self, Kind, RecentFiles};

actions!(
    hubert,
    [
        OpenDialog,
        Save,
        SaveAs,
        Quit,
        CloseBuffer,
        RecentFilesSearch,
        FindFolder,
        FindFile,
        SearchProject,
        SearchLines,
        SwitchBuffer,
        CommandPalette,
        ZoxideJump,
        DiredJump,
        ToggleWrap,
    ]
);

pub fn bindings() -> Vec<gpui::KeyBinding> {
    use gpui::KeyBinding as K;
    let c = Some("Workspace");
    vec![
        K::new("ctrl-s", Save, c),
        K::new("ctrl-shift-s", SaveAs, c),
        K::new("ctrl-q", Quit, c),
        K::new("ctrl-w", CloseBuffer, c),
        K::new("ctrl-p", RecentFilesSearch, c),
        K::new("ctrl-shift-o", FindFolder, c),
        K::new("ctrl-o", FindFile, c),
        K::new("ctrl-shift-f", SearchProject, c),
        K::new("ctrl-f", SearchLines, c),
        K::new("alt-o b", SwitchBuffer, c),
        K::new("ctrl-shift-p", CommandPalette, c),
        K::new("alt-o alt-j", DiredJump, c),
        // The Emacs M-m leader for files.
        K::new("alt-m f r", RecentFilesSearch, c),
        K::new("alt-m f f", OpenDialog, c),
        K::new("alt-m f g", SearchProject, c),
        K::new("alt-m f l", SearchLines, c),
        K::new("alt-m f d", FindFolder, c),
        K::new("alt-m f z", ZoxideJump, c),
        K::new("ctrl-r", ZoxideJump, Some("Dired > Editor")),
    ]
}

/// Commands listed in the palette: label, key hint, action.
fn palette() -> Vec<(&'static str, &'static str, Box<dyn GpuiAction>)> {
    vec![
        ("Open file (dialog)", "Alt+M F F", Box::new(OpenDialog)),
        ("Save", "Ctrl+S", Box::new(Save)),
        ("Save as", "Ctrl+Shift+S", Box::new(SaveAs)),
        ("Close buffer", "Ctrl+W", Box::new(CloseBuffer)),
        ("Quit", "Ctrl+Q", Box::new(Quit)),
        ("Recent files", "Ctrl+P", Box::new(RecentFilesSearch)),
        ("Find folder (zoxide, recent, all)", "Ctrl+Shift+O", Box::new(FindFolder)),
        ("Find file below this folder", "Ctrl+O", Box::new(FindFile)),
        ("Search project (ripgrep)", "Ctrl+Shift+F", Box::new(SearchProject)),
        ("Search lines in buffer", "Ctrl+F", Box::new(SearchLines)),
        ("Switch buffer", "Alt+O B", Box::new(SwitchBuffer)),
        ("Jump to a zoxide folder", "Alt+M F Z", Box::new(ZoxideJump)),
        ("File browser at this file", "Alt+O Alt+J", Box::new(DiredJump)),
        ("Toggle soft wrap", "", Box::new(ToggleWrap)),
    ]
}

pub enum Item {
    Text(Entity<Editor>),
    Dir(Entity<FileBrowser>),
}

/// Callback run once after the first file finished loading.
pub type OnLoaded = Box<dyn FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

/// What the open picker is for, beyond its candidate actions.
enum PickerPurpose {
    Search,
    /// Ask for a file or folder name to create in a file browser.
    Create(Entity<FileBrowser>),
}

struct OpenPicker {
    picker: Entity<Picker>,
    purpose: PickerPurpose,
    /// What to restore on cancel: active item, its selection and scroll.
    restore: (usize, Option<(Selection, hubert_render::view::ScrollAnchor)>),
    _sub: Subscription,
}

pub struct Workspace {
    items: Vec<Item>,
    active: usize,
    picker: Option<OpenPicker>,
    recent: RecentFiles,
    clipboard: Arc<Mutex<FileClipboard>>,
    theme: Arc<Theme>,
    style: EditorStyle,
    pub soft_wrap: bool,
    message: Option<SharedString>,
    title: String,
    ui_font: SharedString,
    /// Called once after the first file finished loading (benchmark hook).
    pub on_loaded: Option<OnLoaded>,
    _subs: Vec<Subscription>,
}

impl Workspace {
    pub fn new(
        theme: Arc<Theme>,
        style: EditorStyle,
        soft_wrap: bool,
        ui_font: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut ws = Self {
            items: Vec::new(),
            active: 0,
            picker: None,
            recent: RecentFiles::load(),
            clipboard: Arc::new(Mutex::new(FileClipboard::default())),
            theme,
            style,
            soft_wrap,
            message: None,
            title: String::new(),
            ui_font,
            on_loaded: None,
            _subs: Vec::new(),
        };
        let e = ws.new_editor(Buffer::default(), cx);
        ws.items.push(Item::Text(e));
        ws.focus_active(window, cx);
        ws
    }

    fn new_editor(&mut self, buffer: Buffer, cx: &mut Context<Self>) -> Entity<Editor> {
        let (style, theme, wrap) = (self.style.clone(), self.theme.clone(), self.soft_wrap);
        let e = cx.new(|cx| {
            let mut e = Editor::new(Buffer::default(), style, theme, cx);
            e.soft_wrap = wrap;
            e.set_buffer(buffer, cx);
            e
        });
        self._subs.push(cx.observe(&e, |_, _, cx| cx.notify()));
        e
    }

    /// The active text editor, if the active item is one.
    pub fn active_editor(&self) -> Option<&Entity<Editor>> {
        match self.items.get(self.active) {
            Some(Item::Text(e)) => Some(e),
            _ => None,
        }
    }

    /// The editor showing the active item (a file browser's listing too).
    fn active_view_editor(&self, cx: &App) -> Option<Entity<Editor>> {
        match self.items.get(self.active)? {
            Item::Text(e) => Some(e.clone()),
            Item::Dir(b) => Some(b.read(cx).editor.clone()),
        }
    }

    fn item_focus(&self, i: usize, cx: &App) -> Option<FocusHandle> {
        match self.items.get(i)? {
            Item::Text(e) => Some(e.read(cx).focus_handle(cx)),
            Item::Dir(b) => Some(b.read(cx).focus_handle(cx)),
        }
    }

    fn focus_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.item_focus(self.active, cx) {
            window.focus(&f, cx);
        }
    }

    fn activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i < self.items.len() {
            self.active = i;
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    pub fn set_message(&mut self, msg: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.message = Some(msg.into());
        cx.notify();
    }

    /// The folder searches start from: the file browser's folder, the
    /// active file's folder, or the working directory.
    fn current_dir(&self, cx: &App) -> PathBuf {
        match self.items.get(self.active) {
            Some(Item::Dir(b)) => Some(b.read(cx).dir.clone()),
            Some(Item::Text(e)) => e.read(cx).buffer.path().and_then(|p| p.parent()).map(Path::to_path_buf),
            None => None,
        }
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(sources::home)
    }

    /// An unnamed, unmodified, empty buffer that opening a file may replace.
    fn is_scratch(&self, i: usize, cx: &App) -> bool {
        matches!(self.items.get(i), Some(Item::Text(e)) if {
            let b = &e.read(cx).buffer;
            b.path().is_none() && !b.is_modified() && b.text().len_chars() == 0
        })
    }

    // ----- opening -------------------------------------------------------------

    /// Opens a file or folder; `at` puts the cursor on (line, column).
    pub fn open_path(
        &mut self,
        path: PathBuf,
        at: Option<(usize, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if path.is_dir() {
            self.open_dir(path, None, window, cx);
            return;
        }
        let canon = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let existing = self.items.iter().position(|it| match it {
            Item::Text(e) => e.read(cx).buffer.path().is_some_and(|p| p == canon || p == path),
            Item::Dir(_) => false,
        });
        if let Some(i) = existing {
            self.activate(i, window, cx);
            if let Some(at) = at {
                self.goto(at, cx);
            }
            return;
        }
        self.set_message(format!("Opening {}…", sources::abbreviate(&path)), cx);
        let load = cx.background_spawn({
            let path = path.clone();
            async move {
                let t = std::time::Instant::now();
                io::load(&path).map(|text| (text, t.elapsed()))
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = load.await;
            this.update_in(cx, |ws, window, cx| match result {
                Ok((text, took)) => {
                    let lines = text.text.len_lines();
                    let buffer = Buffer::from_loaded(text, Some(canon.clone()));
                    let e = ws.new_editor(buffer, cx);
                    if ws.is_scratch(ws.active, cx) {
                        ws.items[ws.active] = Item::Text(e);
                    } else {
                        ws.items.push(Item::Text(e));
                        ws.active = ws.items.len() - 1;
                    }
                    ws.focus_active(window, cx);
                    if let Some(at) = at {
                        ws.goto(at, cx);
                    }
                    ws.recent.add(&canon);
                    ws.set_message(
                        format!(
                            "Opened {} ({lines} lines, {:.0} ms)",
                            sources::abbreviate(&canon),
                            took.as_secs_f64() * 1e3
                        ),
                        cx,
                    );
                    if let Some(f) = ws.on_loaded.take() {
                        f(ws, window, cx);
                    }
                }
                Err(e) => ws.set_message(format!("Cannot open {}: {e}", path.display()), cx),
            })
            .ok();
        })
        .detach();
    }

    /// Moves the active editor's cursor to (line, column) and scrolls to it.
    fn goto(&mut self, (line, col): (usize, usize), cx: &mut Context<Self>) {
        if let Some(e) = self.active_view_editor(cx) {
            e.update(cx, |e, cx| {
                let rope = e.buffer.text();
                let line = line.min(rope.len_lines().saturating_sub(1));
                let end = hubert_core::helix_core::line_ending::line_end_char_index(&rope.slice(..), line);
                let pos = (rope.line_to_char(line) + col).min(end);
                e.buffer.set_selection(Selection::point(pos));
                e.moved(cx);
            });
        }
    }

    /// Shows `dir` in the file browser (there is one at a time, like the
    /// single-folder-view setup), optionally with the cursor on `focus`.
    pub fn open_dir(&mut self, dir: PathBuf, focus: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.items.iter().position(|it| matches!(it, Item::Dir(_))) {
            if let Item::Dir(b) = &self.items[i] {
                b.update(cx, |b, cx| b.visit(dir, focus, true, cx));
            }
            self.activate(i, window, cx);
            return;
        }
        let (theme, style, clip) = (self.theme.clone(), self.style.clone(), self.clipboard.clone());
        let b = cx.new(|cx| {
            let mut b = FileBrowser::new(dir, theme, style, clip, window, cx);
            if focus.is_some() {
                let d = b.dir.clone();
                b.visit(d, focus, false, cx);
            }
            b
        });
        let editor = b.read(cx).editor.clone();
        self._subs.push(cx.observe(&editor, |_, _, cx| cx.notify()));
        self._subs.push(cx.subscribe_in(&b, window, |ws, b, ev: &DiredEvent, window, cx| match ev {
            DiredEvent::OpenFile(p) => ws.open_path(p.clone(), None, window, cx),
            DiredEvent::Message(m) => ws.set_message(m.clone(), cx),
            DiredEvent::AskCreate(dir) => ws.ask_create(b.clone(), dir.clone(), window, cx),
        }));
        if self.is_scratch(self.active, cx) {
            self.items[self.active] = Item::Dir(b);
        } else {
            self.items.push(Item::Dir(b));
            self.active = self.items.len() - 1;
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    // ----- pickers -------------------------------------------------------------------

    fn open_picker(
        &mut self,
        spec: Spec,
        purpose: PickerPurpose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Picker> {
        self.close_picker(false, window, cx);
        let (theme, style, font) = (self.theme.clone(), self.style.clone(), self.ui_font.clone());
        let picker = cx.new(|cx| Picker::new(spec, theme, style, font, window, cx));
        let sub =
            cx.subscribe_in(&picker, window, |ws, _, ev: &PickerEvent, window, cx| ws.picker_event(ev, window, cx));
        let restore_view = self.active_view_editor(cx).map(|e| {
            let e = e.read(cx);
            (e.buffer.selection().clone(), e.view.scroll)
        });
        self.picker =
            Some(OpenPicker { picker: picker.clone(), purpose, restore: (self.active, restore_view), _sub: sub });
        let f = picker.read(cx).focus_handle(cx);
        window.focus(&f, cx);
        cx.notify();
        picker
    }

    fn close_picker(&mut self, restore: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.picker.take() else { return };
        if restore {
            let (item, view) = p.restore;
            self.active = item.min(self.items.len().saturating_sub(1));
            if let (Some(e), Some((sel, scroll))) = (self.active_view_editor(cx), view) {
                e.update(cx, |e, cx| {
                    e.buffer.set_selection(sel);
                    e.view.scroll = scroll;
                    cx.notify();
                });
            }
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    fn picker_event(&mut self, ev: &PickerEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            PickerEvent::Cancel => self.close_picker(true, window, cx),
            PickerEvent::Input(text) => {
                let purpose = self.picker.as_ref().map(|p| match &p.purpose {
                    PickerPurpose::Create(b) => Some(b.clone()),
                    PickerPurpose::Search => None,
                });
                self.close_picker(false, window, cx);
                if let Some(Some(b)) = purpose
                    && !text.trim().is_empty()
                {
                    let name = text.trim().to_string();
                    b.update(cx, |b, cx| b.create_named(name, cx));
                }
            }
            PickerEvent::Preview(a) => self.perform(a.clone(), true, window, cx),
            PickerEvent::Accept(a) => {
                self.close_picker(false, window, cx);
                self.perform(a.clone(), false, window, cx);
            }
        }
    }

    fn perform(&mut self, a: Action, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        match a {
            Action::OpenFile(p) => self.open_path(p, None, window, cx),
            Action::OpenAt(p, line, col) => self.open_path(p, Some((line, col)), window, cx),
            Action::OpenDir(p) => self.open_dir(p, None, window, cx),
            Action::JumpTo(pos) => {
                if let Some(e) = self.active_view_editor(cx) {
                    e.update(cx, |e, cx| {
                        e.buffer.set_selection(Selection::point(pos.min(e.buffer.text().len_chars())));
                        e.moved(cx);
                    });
                }
            }
            Action::SwitchBuffer(i) => self.activate(i, window, cx),
            Action::Command(i) => {
                if let Some((_, _, action)) = palette().into_iter().nth(i) {
                    self.focus_active(window, cx);
                    window.dispatch_action(action, cx);
                }
            }
        }
        // A preview must not steal the focus from the picker.
        if preview && let Some(p) = &self.picker {
            let f = p.picker.read(cx).focus_handle(cx);
            window.focus(&f, cx);
        }
    }

    /// Streams candidates produced on a background thread into the picker.
    fn feed(
        picker: &Entity<Picker>,
        cx: &mut Context<Self>,
        produce: impl FnOnce(&dyn Fn(Vec<Candidate>) -> bool) + Send + 'static,
    ) {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Vec<Candidate>>();
        std::thread::spawn(move || produce(&|batch| tx.unbounded_send(batch).is_ok()));
        let picker = picker.downgrade();
        cx.spawn(async move |_, cx| {
            while let Some(batch) = rx.next().await {
                if picker.update(cx, |p, cx| p.append(batch, cx)).is_err() {
                    return;
                }
            }
            let _ = picker.update(cx, |p, cx| p.set_loading(false, cx));
        })
        .detach();
    }

    fn recent_files(&mut self, _: &RecentFilesSearch, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.active_editor().and_then(|e| e.read(cx).buffer.path().map(Path::to_path_buf));
        let cands: Vec<Candidate> = self
            .recent
            .files
            .iter()
            .filter(|f| Some(*f) != current.as_ref())
            .map(|f| Candidate {
                text: sources::abbreviate(f),
                detail: String::new(),
                group: 0,
                action: Action::OpenFile(f.clone()),
            })
            .collect();
        let spec = Spec {
            prompt: "Recent file".into(),
            mode: Mode::Fuzzy,
            scheme: Scheme::Path,
            source: Source::List,
            groups: Vec::new(),
            live_preview: false,
            initial: None,
        };
        let p = self.open_picker(spec, PickerPurpose::Search, window, cx);
        p.update(cx, |p, cx| {
            p.append(cands, cx);
            p.set_loading(false, cx);
        });
    }

    /// Folder search: zoxide first, then (with `recent`) the folders of
    /// recent files, then every other folder under ~.
    fn folder_picker(&mut self, prompt: &str, mode: Mode, recent: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut groups = vec!["zoxide".to_string()];
        if recent {
            groups.push("Recent files' folders".to_string());
        }
        groups.push("Other folders".to_string());
        let spec = Spec {
            prompt: prompt.into(),
            mode,
            scheme: Scheme::Path,
            source: Source::List,
            groups,
            live_preview: false,
            initial: None,
        };
        let recent_dirs = if recent { self.recent.dirs() } else { Vec::new() };
        let p = self.open_picker(spec, PickerPurpose::Search, window, cx);
        Self::feed(&p, cx, move |send| {
            let cand = |d: &Path, group: usize| Candidate {
                text: sources::abbreviate(d),
                detail: String::new(),
                group,
                action: Action::OpenDir(d.to_path_buf()),
            };
            let mut seen = std::collections::HashSet::new();
            let z: Vec<Candidate> =
                sources::zoxide_dirs().into_iter().filter(|d| seen.insert(d.clone())).map(|d| cand(&d, 0)).collect();
            if !send(z) {
                return;
            }
            let mut other_group = 1;
            if recent {
                let r: Vec<Candidate> =
                    recent_dirs.into_iter().filter(|d| seen.insert(d.clone())).map(|d| cand(&d, 1)).collect();
                if !send(r) {
                    return;
                }
                other_group = 2;
            }
            let home = sources::home();
            let cancel = std::sync::atomic::AtomicBool::new(false);
            sources::walk(&home, Kind::Dirs, 500_000, &cancel, |batch| {
                let b: Vec<Candidate> = batch
                    .into_iter()
                    .map(|rel| home.join(rel))
                    .filter(|d| !seen.contains(d))
                    .map(|d| cand(&d, other_group))
                    .collect();
                send(b)
            });
        });
    }

    fn find_folder(&mut self, _: &FindFolder, window: &mut Window, cx: &mut Context<Self>) {
        self.folder_picker("Folder", Mode::Fuzzy, true, window, cx)
    }

    fn zoxide_jump(&mut self, _: &ZoxideJump, window: &mut Window, cx: &mut Context<Self>) {
        self.folder_picker("zoxide", Mode::Orderless, false, window, cx)
    }

    fn find_file(&mut self, _: &FindFile, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.current_dir(cx);
        let spec = Spec {
            prompt: format!("File in {}", sources::abbreviate(&root)),
            mode: Mode::Orderless,
            scheme: Scheme::Path,
            source: Source::List,
            groups: Vec::new(),
            live_preview: false,
            initial: None,
        };
        let p = self.open_picker(spec, PickerPurpose::Search, window, cx);
        Self::feed(&p, cx, move |send| {
            let cancel = std::sync::atomic::AtomicBool::new(false);
            sources::walk(&root, Kind::Files, 50_000, &cancel, |batch| {
                send(
                    batch
                        .into_iter()
                        .map(|rel| Candidate {
                            text: rel.display().to_string(),
                            detail: String::new(),
                            group: 0,
                            action: Action::OpenFile(root.join(rel)),
                        })
                        .collect(),
                )
            });
        });
    }

    fn search_project(&mut self, _: &SearchProject, window: &mut Window, cx: &mut Context<Self>) {
        let root = sources::project_root(&self.current_dir(cx));
        let spec = Spec {
            prompt: format!("Search {}", sources::abbreviate(&root)),
            mode: Mode::Orderless,
            scheme: Scheme::Default,
            source: Source::Grep { root },
            groups: Vec::new(),
            live_preview: false,
            initial: None,
        };
        self.open_picker(spec, PickerPurpose::Search, window, cx);
    }

    fn search_lines(&mut self, _: &SearchLines, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.active_view_editor(cx) else { return };
        let (cands, current) = {
            let b = &e.read(cx).buffer;
            let rope = b.text();
            let current = rope.char_to_line(b.selection().primary().head);
            let width = rope.len_lines().to_string().len();
            let cands: Vec<Candidate> = (0..rope.len_lines())
                .filter_map(|i| {
                    let line = rope.line(i).to_string();
                    let line = line.trim_end_matches(['\n', '\r']);
                    (!line.trim().is_empty()).then(|| Candidate {
                        text: line.to_string(),
                        detail: format!("{:>width$}", i + 1),
                        group: 0,
                        action: Action::JumpTo(rope.line_to_char(i)),
                    })
                })
                .collect();
            // consult-line starts at the line nearest the cursor.
            let initial = cands
                .iter()
                .position(|c| matches!(c.action, Action::JumpTo(p) if rope.char_to_line(p) >= current))
                .or(cands.len().checked_sub(1));
            (cands, initial)
        };
        let spec = Spec {
            prompt: "Line".into(),
            mode: Mode::Orderless,
            scheme: Scheme::Default,
            source: Source::List,
            groups: Vec::new(),
            live_preview: true,
            initial: current,
        };
        let p = self.open_picker(spec, PickerPurpose::Search, window, cx);
        p.update(cx, |p, cx| {
            p.append(cands, cx);
            p.set_loading(false, cx);
        });
    }

    fn switch_buffer(&mut self, _: &SwitchBuffer, window: &mut Window, cx: &mut Context<Self>) {
        let cands: Vec<Candidate> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, it)| {
                let (text, detail) = match it {
                    Item::Text(e) => {
                        let b = &e.read(cx).buffer;
                        let name = format!("{}{}", if b.is_modified() { "• " } else { "" }, b.display_name());
                        (name, b.path().map(sources::abbreviate).unwrap_or_default())
                    }
                    Item::Dir(b) => {
                        let d = &b.read(cx).dir;
                        (
                            format!("{}/", d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                            sources::abbreviate(d),
                        )
                    }
                };
                Candidate { text, detail, group: 0, action: Action::SwitchBuffer(i) }
            })
            .collect();
        let spec = Spec {
            prompt: "Buffer".into(),
            mode: Mode::Orderless,
            scheme: Scheme::Default,
            source: Source::List,
            groups: Vec::new(),
            live_preview: false,
            initial: None,
        };
        let p = self.open_picker(spec, PickerPurpose::Search, window, cx);
        p.update(cx, |p, cx| {
            p.append(cands, cx);
            p.set_loading(false, cx);
        });
    }

    fn command_palette(&mut self, _: &CommandPalette, window: &mut Window, cx: &mut Context<Self>) {
        let cands: Vec<Candidate> = palette()
            .into_iter()
            .enumerate()
            .map(|(i, (label, keys, _))| Candidate {
                text: label.into(),
                detail: keys.into(),
                group: 0,
                action: Action::Command(i),
            })
            .collect();
        let spec = Spec {
            prompt: "Command".into(),
            mode: Mode::Orderless,
            scheme: Scheme::Default,
            source: Source::List,
            groups: Vec::new(),
            live_preview: false,
            initial: None,
        };
        let p = self.open_picker(spec, PickerPurpose::Search, window, cx);
        p.update(cx, |p, cx| {
            p.append(cands, cx);
            p.set_loading(false, cx);
        });
    }

    fn ask_create(&mut self, browser: Entity<FileBrowser>, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let spec = Spec {
            prompt: format!("New in {} (end with / for a folder)", sources::abbreviate(&dir)),
            mode: Mode::Orderless,
            scheme: Scheme::Default,
            source: Source::Input,
            groups: Vec::new(),
            live_preview: false,
            initial: None,
        };
        self.open_picker(spec, PickerPurpose::Create(browser), window, cx);
    }

    fn dired_jump(&mut self, _: &DiredJump, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.active_editor().and_then(|e| e.read(cx).buffer.path().map(Path::to_path_buf));
        let dir = self.current_dir(cx);
        self.open_dir(dir, file, window, cx);
    }

    fn toggle_wrap(&mut self, _: &ToggleWrap, _: &mut Window, cx: &mut Context<Self>) {
        self.soft_wrap = !self.soft_wrap;
        let wrap = self.soft_wrap;
        for it in &self.items {
            if let Item::Text(e) = it {
                e.update(cx, |e, cx| {
                    e.soft_wrap = wrap;
                    cx.notify();
                });
            }
        }
    }

    // ----- files -------------------------------------------------------------------

    /// Runs `then` after the user agreed to drop unsaved changes in
    /// `editors` (or immediately if none has any).
    fn confirm_discard(
        &mut self,
        editors: Vec<Entity<Editor>>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) {
        let modified: Vec<String> = editors
            .iter()
            .map(|e| e.read(cx))
            .filter(|e| e.buffer.is_modified())
            .map(|e| e.buffer.display_name())
            .collect();
        if modified.is_empty() {
            then(self, window, cx);
            return;
        }
        let what = if modified.len() == 1 {
            format!("{} has", modified[0])
        } else {
            format!("{} buffers have", modified.len())
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("{what} unsaved changes."),
            Some("Discard them?"),
            &["Discard", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                this.update_in(cx, |ws, window, cx| then(ws, window, cx)).ok();
            }
        })
        .detach();
    }

    fn all_editors(&self) -> Vec<Entity<Editor>> {
        self.items.iter().filter_map(|it| if let Item::Text(e) = it { Some(e.clone()) } else { None }).collect()
    }

    pub fn any_modified(&self, cx: &App) -> bool {
        self.all_editors().iter().any(|e| e.read(cx).buffer.is_modified())
    }

    fn open_dialog(&mut self, _: &OpenDialog, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = paths.await;
            this.update_in(cx, |ws, window, cx| match result {
                Ok(Ok(Some(mut paths))) if !paths.is_empty() => ws.open_path(paths.remove(0), None, window, cx),
                Ok(Err(e)) => ws.set_message(format!("File dialog unavailable: {e}"), cx),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn close_buffer(&mut self, _: &CloseBuffer, window: &mut Window, cx: &mut Context<Self>) {
        let i = self.active;
        let editors = self.active_editor().cloned().into_iter().collect();
        self.confirm_discard(editors, window, cx, move |ws, window, cx| {
            if i >= ws.items.len() {
                return;
            }
            ws.items.remove(i);
            if ws.items.is_empty() {
                let e = ws.new_editor(Buffer::default(), cx);
                ws.items.push(Item::Text(e));
            }
            ws.active = i.min(ws.items.len() - 1);
            ws.focus_active(window, cx);
            cx.notify();
        });
    }

    fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.active_editor().cloned() else { return };
        match e.read(cx).buffer.path().map(|p| p.to_path_buf()) {
            Some(path) => self.save_to(e, path, window, cx),
            None => self.save_as(&SaveAs, window, cx),
        }
    }

    fn save_as(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.active_editor().cloned() else { return };
        let dir = self.current_dir(cx);
        let name = {
            let b = &e.read(cx).buffer;
            b.path().map(|_| b.display_name())
        };
        let rx = cx.prompt_for_new_path(&dir, name.as_deref());
        cx.spawn_in(window, async move |this, cx| {
            let result = rx.await;
            this.update_in(cx, |ws, window, cx| match result {
                Ok(Ok(Some(path))) => ws.save_to(e, path, window, cx),
                Ok(Err(err)) => ws.set_message(format!("File dialog unavailable: {err}"), cx),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn save_to(&mut self, editor: Entity<Editor>, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let (text, bom, revision) = editor.update(cx, |e, _| e.buffer.begin_save());
        let write = cx.background_spawn({
            let path = path.clone();
            async move { io::save_atomic(&path, &text, bom) }
        });
        self.set_message(format!("Saving {}…", sources::abbreviate(&path)), cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = write.await;
            this.update_in(cx, |ws, _, cx| match result {
                Ok(()) => {
                    editor.update(cx, |e, cx| {
                        e.buffer.mark_saved(revision, path.clone());
                        cx.notify();
                    });
                    ws.recent.add(&path);
                    ws.set_message(format!("Saved {}", sources::abbreviate(&path)), cx);
                }
                Err(e) => ws.set_message(format!("Cannot save {}: {e}", path.display()), cx),
            })
            .ok();
        })
        .detach();
    }

    pub fn quit(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        let editors = self.all_editors();
        self.confirm_discard(editors, window, cx, |_, _, cx| cx.quit());
    }

    fn status(&self, cx: &App) -> (String, String, String) {
        match self.items.get(self.active) {
            Some(Item::Text(e)) => {
                let editor = e.read(cx);
                let buffer = &editor.buffer;
                let modified = buffer.is_modified();
                let name = buffer.display_name();
                let title = format!("{}{name} — Hubert", if modified { "• " } else { "" });
                let (line, col) = buffer.cursor_line_col();
                let sel = buffer.selection();
                let right = format!(
                    "Ln {}, Col {}{}   {} lines   {}{}{}   UTF-8{}",
                    line + 1,
                    col + 1,
                    if sel.len() > 1 { format!("   {} cursors", sel.len()) } else { String::new() },
                    buffer.text().len_lines(),
                    editor.language.as_deref().map(|l| format!("{l}   ")).unwrap_or_default(),
                    match buffer.line_ending() {
                        hubert_core::helix_core::LineEnding::Crlf => "CRLF",
                        _ => "LF",
                    },
                    if editor.soft_wrap { "   Wrap" } else { "" },
                    if buffer.has_bom() { " BOM" } else { "" },
                );
                let left =
                    format!("{}{}", if modified { "• " } else { "" }, buffer.path().map_or(name, sources::abbreviate));
                (title, left, right)
            }
            Some(Item::Dir(b)) => {
                let b = b.read(cx);
                let t = b.title();
                (format!("{t} — Hubert"), t, "Files".into())
            }
            None => ("Hubert".into(), String::new(), String::new()),
        }
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.item_focus(self.active, cx).expect("workspace has an item")
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, left, right) = self.status(cx);
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        let main = match self.items.get(self.active) {
            Some(Item::Text(e)) => e.clone().into_any_element(),
            Some(Item::Dir(b)) => b.clone().into_any_element(),
            None => div().into_any_element(),
        };
        div()
            .key_context("Workspace")
            .on_action(cx.listener(Self::open_dialog))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::quit))
            .on_action(cx.listener(Self::close_buffer))
            .on_action(cx.listener(Self::recent_files))
            .on_action(cx.listener(Self::find_folder))
            .on_action(cx.listener(Self::find_file))
            .on_action(cx.listener(Self::search_project))
            .on_action(cx.listener(Self::search_lines))
            .on_action(cx.listener(Self::switch_buffer))
            .on_action(cx.listener(Self::command_palette))
            .on_action(cx.listener(Self::zoxide_jump))
            .on_action(cx.listener(Self::dired_jump))
            .on_action(cx.listener(Self::toggle_wrap))
            .size_full()
            .flex()
            .flex_col()
            .font_family(self.ui_font.clone())
            .child(div().flex_1().min_h_0().child(main))
            .when_some(self.picker.as_ref().map(|p| p.picker.clone()), |d, p| d.child(p))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .gap_4()
                    .px_3()
                    .py_1()
                    .text_size(px(12.5))
                    .bg(rgb(0xeeeeeb))
                    .text_color(rgb(0x444444))
                    .border_t_1()
                    .border_color(rgb(0xdddddd))
                    .child(div().truncate().child(match &self.message {
                        Some(m) => format!("{left}   —   {m}"),
                        None => left,
                    }))
                    .child(div().flex_none().child(right)),
            )
    }
}
