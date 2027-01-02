//! The window content: open buffers (text editors and file browsers), the
//! picker for every search, and a status line. Owns the file commands
//! (open, save, save as, close, quit). File IO runs on the background
//! executor, so the window keeps painting while the disk works.
//!
//! Keys and commands come from Scheme. Every keystroke is looked up here in
//! the keymaps Scheme published ([`crate::keys`]): a built-in command runs
//! at once, a Scheme command is sent to the Scheme thread. While a Scheme
//! command runs, later keys wait in a queue, so they keep their order, but
//! for [`KEY_WAIT`] at most: a longer command runs on in the background,
//! typing and built-in keys work again, and Escape stops it. The
//! searches are Scheme commands (`scheme/hubert/search.scm`) that open
//! pickers with candidate sources from [`crate::search`].

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::StreamExt;
use gpui::{
    AnyWindowHandle, App, Context, Entity, FocusHandle, Focusable, Keystroke, KeystrokeEvent, PathPromptOptions,
    PromptLevel, SharedString, Subscription, WeakEntity, Window, actions, div, prelude::*, px,
};
use hubert_core::fill::Syntax;
use hubert_core::io::LoadedText;
use hubert_core::{Buffer, Selection, Severity, TextEdit, io};
use hubert_guile::Value;
use hubert_media::viewer::is_picture;
use hubert_render::editor::{Editor, EditorEvent, EditorStyle, InsertText};
use hubert_render::gpui_shaper::hsla;
use hubert_render::markup::{Action as MarkupAction, Rule, Rules};
use hubert_render::objects::ObjectStore;
use hubert_render::theme::{Theme, parse_color};
use hubert_render::view::ScrollAnchor;

use crate::builtins;
use crate::dired::{DiredEvent, FileBrowser};
use crate::fsops;
use crate::keys::{self, Binding, Focus, Lookup};
use crate::picker::{Action, Candidate, Picker, PickerEvent, Source, Spec};
use crate::preview::{self, Content};
use crate::script::{Link, Request, WindowId};
use crate::search::matcher::{Mode, Scheme};
use crate::search::sources::{self, Kind, RecentFiles};
use crate::status::StatusLine;
use crate::viewer::{Viewer, ViewerEvent};
use crate::windows;

actions!(hubert, [OpenDialog, Save, SaveAs, Quit, CloseBuffer, ToggleWrap, JumpBack, JumpForward]);

/// A place in the jump list: a buffer and a cursor position in it.
struct Jump {
    editor: WeakEntity<Editor>,
    pos: usize,
}

/// Places remembered for Alt+Left.
const MAX_JUMPS: usize = 100;

pub enum Item {
    Text(Entity<Editor>),
    Dir(Entity<FileBrowser>),
    Image(Entity<Viewer>),
}

/// Callback run once after the first file finished loading.
pub type OnLoaded = Box<dyn FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

struct OpenPicker {
    picker: Entity<Picker>,
    /// The Scheme `pick` call waiting for this picker's result.
    id: i64,
    /// What to restore on cancel: active item, its selection and scroll.
    restore: (usize, Option<(Selection, ScrollAnchor)>),
    /// What the preview pane shows ("file:/path", "buffer:3"), and a
    /// counter that drops reads finished after the selection moved on.
    pane_key: Option<String>,
    pane_gen: u64,
    pane_cache: HashMap<PathBuf, LoadedText>,
    _sub: Subscription,
}

/// Key dispatch state.
/// How long keys wait for a Scheme command before it is left to run in
/// the background.
/// A project search keeps at most this many hits unless Scheme says
/// otherwise; past it the status says so. Each hit costs about 300 bytes.
const GREP_LIMIT: usize = 200_000;

const KEY_WAIT: std::time::Duration = std::time::Duration::from_millis(100);

#[derive(Default)]
struct Keys {
    /// Scheme has loaded its keymaps.
    ready: bool,
    /// Events sent to Scheme and not yet finished (or suspended), oldest
    /// first; Scheme finishes them in this order.
    waited: VecDeque<Waited>,
    /// Numbers the waited events.
    next_wait: u64,
    /// Keys waiting for those events, with their physical key codes.
    queue: VecDeque<(Keystroke, Option<u32>)>,
    /// The prefix keys of a sequence typed so far ("Alt+KeyO").
    pending: Vec<String>,
    /// Scheme waits for a key (`read-key`): the next one is its answer, by
    /// this id, instead of running.
    reading: Option<i64>,
}

/// An event Scheme has not finished yet.
struct Waited {
    id: u64,
    /// The command's name, for the status line.
    name: Option<String>,
    /// It took longer than [`KEY_WAIT`]: keys no longer wait for it.
    background: bool,
}

impl Keys {
    /// Keys must wait: Scheme is not ready, or an event that has not gone
    /// to the background is unfinished.
    fn held(&self) -> bool {
        !self.ready || self.waited.iter().any(|w| !w.background)
    }
}

/// One part of a picker's candidate list, produced in order.
enum Step {
    Ready(Vec<Candidate>),
    Zoxide(usize),
    Walk { root: PathBuf, kind: Kind, limit: usize, group: usize },
}

/// Escape while a Scheme command runs: it stops the command.
fn is_interrupt(ks: &Keystroke) -> bool {
    let m = &ks.modifiers;
    ks.key == "escape" && !m.control && !m.alt && !m.shift && !m.platform
}

fn dir_candidate(d: &Path, group: usize) -> Candidate {
    Candidate { text: sources::abbreviate(d), detail: String::new(), group, action: Action::OpenDir(d.to_path_buf()) }
}

/// The path a candidate leads to, for dropping duplicates across sources.
fn target_path(a: &Action) -> Option<&Path> {
    match a {
        Action::OpenFile(p) | Action::OpenAt(p, _, _) | Action::OpenDir(p) => Some(p),
        _ => None,
    }
}

/// A picker result as Scheme sees it (see `pick` in `core.scm`).
fn action_value(a: &Action) -> Value {
    let s = |p: &Path| Value::Str(p.display().to_string());
    Value::List(match a {
        Action::OpenFile(p) => vec![Value::sym("file"), s(p)],
        Action::OpenAt(p, l, c) => vec![Value::sym("file"), s(p), (*l).into(), (*c).into()],
        Action::OpenDir(p) => vec![Value::sym("dir"), s(p)],
        Action::JumpTo(n) => vec![Value::sym("char"), (*n).into()],
        Action::SwitchBuffer(i) => vec![Value::sym("buffer"), (*i).into()],
        Action::Item(i) => vec![Value::sym("item"), (*i).into()],
    })
}

/// The colour scheme in use, for views without a workspace handle (the
/// dialog).
pub struct CurrentTheme(pub Arc<Theme>);
impl gpui::Global for CurrentTheme {}

/// What Scheme set for every window, copied into a new one.
pub struct Settings {
    status_line: StatusLine,
    theme: Arc<Theme>,
    base_theme: Arc<Theme>,
    style: EditorStyle,
    soft_wrap: bool,
    status_style: StatusStyle,
    measure: Option<usize>,
    /// The drawing at the top of pages, and the file extensions that have
    /// it ("/" for folders).
    drawing: Option<(PathBuf, Vec<String>)>,
    auto_fill: Option<(usize, Vec<String>)>,
    markup_rules: HashMap<String, Arc<Rules>>,
    render_markup: Vec<String>,
    objects: ObjectStore,
    last_theme: Option<Vec<Value>>,
    ui_font: SharedString,
    ready: bool,
}

/// Requests that set something for every window, not only the one whose
/// event Scheme was handling.
pub fn is_global(kind: &str) -> bool {
    matches!(
        kind,
        "ready"
            | "theme"
            | "fonts"
            | "measure"
            | "auto-fill"
            | "page-drawing"
            | "markup-rules"
            | "reload-objects"
            | "render-markup"
            | "status-style"
            | "status-line"
            | "status-segments"
    )
}

/// What sits around the text (`status-style` in Scheme).
#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusStyle {
    /// A status bar at the bottom; messages stay in it.
    Bar,
    /// A quiet running head above the text, like a paper's page header;
    /// messages appear in the bottom margin for a few seconds.
    RunningHead,
    /// Nothing but the passing messages.
    None,
}

/// How long a message stays without a status bar.
const MESSAGE_TIME: std::time::Duration = std::time::Duration::from_secs(4);

pub struct Workspace {
    pub(crate) items: Vec<Item>,
    proposal_chat: Option<WeakEntity<Editor>>,
    reviews: Vec<(WindowId, WeakEntity<Editor>)>,
    active: usize,
    /// Where the cursor was before each jump, in this or another buffer
    /// (Alt+Left goes back), and where the jumps back came from (Alt+Right).
    jumps_back: Vec<Jump>,
    jumps_forward: Vec<Jump>,
    /// The text buffer last shown and its cursor: the place a switch to
    /// another buffer jumps from.
    seen: Option<Jump>,
    picker: Option<OpenPicker>,
    recent: RecentFiles,
    status_line: StatusLine,
    theme: Arc<Theme>,
    /// The built-in theme colour schemes are laid over.
    base_theme: Arc<Theme>,
    style: EditorStyle,
    pub soft_wrap: bool,
    message: Option<SharedString>,
    /// `message_gen` of the "… is running" message, while it shows.
    running_message: Option<u64>,
    /// The window, for timers that run keys.
    window: AnyWindowHandle,
    message_gen: u64,
    status_style: StatusStyle,
    /// Text column width in characters for every editor (None: full width).
    measure: Option<usize>,
    drawing: Option<(PathBuf, Vec<String>)>,
    /// Auto-fill from Scheme: fill column and the file extensions it is on for.
    auto_fill: Option<(usize, Vec<String>)>,
    /// Rendered markup: rules per syntax name, and the extensions it is on for.
    markup_rules: HashMap<String, Arc<Rules>>,
    render_markup: Vec<String>,
    /// Rendered formulas and pictures, shared by every editor.
    objects: ObjectStore,
    /// The last `theme` request, laid over the base again when fonts change.
    last_theme: Option<Vec<Value>>,
    title: String,
    ui_font: SharedString,
    /// Called once after the first file finished loading (benchmark hook).
    pub on_loaded: Option<OnLoaded>,
    /// Closing this file's buffer closes the window (`hubert --wait`).
    pub close_window_with: Option<PathBuf>,
    /// The project (folder with `.git`) of each folder a title was asked
    /// for, so a frame does not look at the disk.
    projects: std::cell::RefCell<HashMap<PathBuf, Option<String>>>,
    /// Copies of the modified buffers, for after a crash.
    recovery: crate::recover::Recovery,
    /// The file each buffer's text was last read from or written to, as
    /// (modified time, length), to notice changes made by other programs.
    disk: HashMap<gpui::EntityId, DiskStamp>,
    /// Buffers being written now, which `check_disk` leaves alone.
    saving: HashSet<gpui::EntityId>,
    /// Files whose text changed and Scheme does not know yet, and what
    /// tells it (each edit starts it anew).
    edited: std::collections::HashSet<PathBuf>,
    edited_task: Option<gpui::Task<()>>,
    /// What `current-changed` last told Scheme.
    current: Option<String>,
    pub(crate) link: Link,
    keys: Keys,
    /// Child processes Scheme talks to (the agent's harness).
    processes: crate::process::Processes,
    /// Remains registered after Bash exits: Enter can restart it.
    pub(crate) shell_page: Option<String>,
    /// The shells of the shell pages (see `shell.rs`).
    pub(crate) shells: HashMap<i64, crate::shell::Shell>,
    /// The folder a page is about (a shell's), by the page's name.
    folders: HashMap<String, PathBuf>,
    _subs: Vec<Subscription>,
}

impl Workspace {
    /// A workspace for one window. Requests from Scheme reach it through
    /// [`crate::windows`]; `settings` come from a window already open (the
    /// first one gets Scheme's).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        theme: Arc<Theme>,
        style: EditorStyle,
        soft_wrap: bool,
        ui_font: SharedString,
        link: Link,
        settings: Option<Settings>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut ws = Self {
            items: Vec::new(),
            proposal_chat: None,
            reviews: Vec::new(),
            active: 0,
            jumps_back: Vec::new(),
            jumps_forward: Vec::new(),
            seen: None,
            picker: None,
            recent: RecentFiles::load(),
            status_line: StatusLine::default(),
            base_theme: theme.clone(),
            theme,
            style,
            soft_wrap,
            message: None,
            message_gen: 0,
            edited: Default::default(),
            edited_task: None,
            running_message: None,
            window: window.window_handle(),
            status_style: StatusStyle::Bar,
            measure: None,
            drawing: None,
            auto_fill: None,
            markup_rules: HashMap::new(),
            render_markup: Vec::new(),
            objects: crate::media::store(),
            last_theme: None,
            title: String::new(),
            ui_font,
            on_loaded: None,
            close_window_with: None,
            projects: Default::default(),
            recovery: Default::default(),
            disk: HashMap::new(),
            saving: HashSet::new(),
            current: None,
            link,
            keys: Keys::default(),
            shell_page: None,
            shells: HashMap::new(),
            folders: HashMap::new(),
            processes: Default::default(),
            _subs: Vec::new(),
        };
        let first = settings.is_none();
        if let Some(s) = settings {
            ws.apply_settings(s, cx);
        }
        let e = ws.new_editor(Buffer::default(), cx);
        ws.items.push(Item::Text(e));
        ws.focus_active(window, cx);
        // The process's first window tells about text an earlier one left.
        if first {
            let n = crate::recover::collect_leftovers();
            if n > 0 {
                ws.set_message(
                    format!("Unsaved text from an earlier Hubert: {n} file(s); recover-files shows them"),
                    cx,
                );
            }
        }
        cx.spawn(async move |this, cx| {
            let mut ticks = 0u32;
            loop {
                cx.background_executor().timer(DISK_CHECK).await;
                ticks += 1;
                let recover = ticks.is_multiple_of(RECOVER_TICKS);
                let alive = this.update(cx, |ws, cx| {
                    ws.check_disk(cx);
                    if let Some(v) = ws.viewer() {
                        v.update(cx, |v, cx| v.check_disk(cx));
                    }
                    if recover {
                        ws.save_recovery(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        ws
    }

    /// Reloads buffers whose file another program changed (git, jj, an
    /// agent): an unmodified buffer takes the new text and keeps its cursor
    /// line and scroll; a modified one keeps yours, and the status line
    /// says the file changed (saving overwrites it).
    fn check_disk(&mut self, cx: &mut Context<Self>) {
        for e in self.all_editors() {
            if self.saving.contains(&e.entity_id()) {
                continue;
            }
            let Some(path) = e.read(cx).buffer.path().map(Path::to_path_buf) else { continue };
            let Some(now) = disk_stamp(&path) else { continue };
            match self.disk.get(&e.entity_id()) {
                None => {
                    self.disk.insert(e.entity_id(), now);
                    continue;
                }
                Some(seen) if *seen == now => continue,
                Some(_) => {}
            }
            self.disk.insert(e.entity_id(), now);
            if e.read(cx).buffer.is_modified() {
                self.set_message(format!("{} changed on disk; saving overwrites that", sources::abbreviate(&path)), cx);
                continue;
            }
            let Ok(text) = io::load(&path) else { continue };
            e.update(cx, |e, cx| {
                let (line, col) = e.buffer.cursor_line_col();
                let scroll = e.view.scroll;
                let mut b = Buffer::from_loaded(text, Some(path.clone()));
                let t = b.text();
                let line = line.min(t.len_lines().saturating_sub(1));
                let start = t.line_to_char(line);
                let len = t.line(line).len_chars();
                b.set_selection(Selection::point(start + col.min(len)));
                e.set_buffer(b, cx);
                e.view.scroll = scroll;
            });
        }
    }

    /// Notes the file of a buffer as written by Hubert.
    fn note_disk(&mut self, e: &Entity<Editor>, cx: &App) {
        if let Some(stamp) = e.read(cx).buffer.path().and_then(disk_stamp) {
            self.disk.insert(e.entity_id(), stamp);
        }
    }

    /// Copies the modified buffers for after a crash (see `recover.rs`).
    fn save_recovery(&mut self, cx: &mut Context<Self>) {
        let modified = self
            .all_editors()
            .iter()
            .filter_map(|e| {
                let b = &e.read(cx).buffer;
                b.is_modified().then(|| crate::recover::Modified {
                    id: e.entity_id(),
                    revision: b.revision(),
                    path: b.path().map(Path::to_path_buf),
                    text: b.text().clone(),
                })
            })
            .collect();
        self.recovery.sweep(self.link.id(), modified);
    }

    fn new_editor(&mut self, buffer: Buffer, cx: &mut Context<Self>) -> Entity<Editor> {
        let (style, theme, wrap, measure) = (self.style.clone(), self.theme.clone(), self.soft_wrap, self.measure);
        let e = cx.new(|cx| {
            let mut e = Editor::new(Buffer::default(), style, theme, cx);
            e.soft_wrap = wrap;
            e.measure = measure;
            e.set_buffer(buffer, cx);
            e
        });
        self.note_disk(&e, cx);
        let rule = self.auto_fill.clone();
        let markup = self.markup_for(&e, cx);
        let objects = self.objects.clone();
        let drawing = self.drawing.clone();
        e.update(cx, |e, cx| {
            e.drawing = drawing_for(e, drawing.as_ref());
            apply_auto_fill(e, rule.as_ref());
            e.set_markup(markup, cx);
            e.set_objects(objects, cx);
        });
        self._subs.push(cx.observe(&e, |_, _, cx| cx.notify()));
        self._subs.push(cx.subscribe(&e, |ws, e, ev: &EditorEvent, cx| match ev {
            EditorEvent::Jumped(pos) => ws.push_jump(Jump { editor: e.downgrade(), pos: *pos }),
            EditorEvent::TypedReadOnly(text) => {
                ws.shell_typed(&e, text, cx);
            }
            EditorEvent::Resized => ws.shell_resized(&e, cx),
            EditorEvent::Followed => ws.follow(&e, cx),
            EditorEvent::Edited => ws.tell_edited(&e, cx),
            EditorEvent::Moved => {}
        }));
        e
    }

    /// Runs Scheme's `text-changed` hook with the file's path once its text
    /// has stayed the same for a moment.
    fn tell_edited(&mut self, e: &Entity<Editor>, cx: &mut Context<Self>) {
        let Some(path) = e.read(cx).buffer.path().map(Path::to_path_buf) else { return };
        self.edited.insert(path);
        self.edited_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(EDIT_REST).await;
            this.update(cx, |ws, _| {
                for p in std::mem::take(&mut ws.edited) {
                    ws.link.send(Value::List(vec![Value::sym("hook"), Value::sym("text-changed"), path_value(&p)]));
                }
            })
            .ok();
        }));
    }

    fn push_jump(&mut self, jump: Jump) {
        if self.jumps_back.len() == MAX_JUMPS {
            self.jumps_back.remove(0);
        }
        self.jumps_back.push(jump);
        self.jumps_forward.clear();
    }

    /// After every change: a switch to another text buffer is a jump from
    /// the one shown before. Not while a picker is open (its previews
    /// switch buffers as you go).
    fn note_place(&mut self, cx: &App) {
        if self.picker.is_some() {
            return;
        }
        let Some(e) = self.active_editor() else { return };
        let now = Jump { editor: e.downgrade(), pos: e.read(cx).buffer.selection().primary().head };
        if let Some(seen) = self.seen.take()
            && seen.editor != now.editor
            && seen.editor.upgrade().is_some()
        {
            self.push_jump(seen);
        }
        self.seen = Some(now);
    }

    /// Alt+Left/Right: back to the place before the last jump, in whatever
    /// buffer it is; forward again to where that came from. Places in
    /// closed buffers are skipped.
    fn jump(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let here = self
            .active_editor()
            .map(|e| Jump { editor: e.downgrade(), pos: e.read(cx).buffer.selection().primary().head });
        loop {
            let popped = if back { self.jumps_back.pop() } else { self.jumps_forward.pop() };
            let Some(jump) = popped else { return };
            let Some(editor) = jump.editor.upgrade() else { continue };
            let Some(i) = self.items.iter().position(|it| matches!(it, Item::Text(e) if *e == editor)) else {
                continue;
            };
            if let Some(here) = here {
                if back { self.jumps_forward.push(here) } else { self.jumps_back.push(here) }
            }
            self.activate(i, window, cx);
            editor.update(cx, |e, cx| e.go_to(jump.pos, cx));
            self.seen = Some(Jump { editor: editor.downgrade(), pos: jump.pos });
            return;
        }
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
            Item::Image(_) => None,
        }
    }

    fn item_focus(&self, i: usize, cx: &App) -> Option<FocusHandle> {
        match self.items.get(i)? {
            Item::Text(e) => Some(e.read(cx).focus_handle(cx)),
            Item::Dir(b) => Some(b.read(cx).focus_handle(cx)),
            Item::Image(v) => Some(v.read(cx).focus_handle(cx)),
        }
    }

    /// Focuses the active item, or the picker while one is open (a preview
    /// opening a file must not take the focus from it).
    fn focus_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = &self.picker {
            let f = p.picker.read(cx).focus_handle(cx);
            window.focus(&f, cx);
        } else if let Some(f) = self.item_focus(self.active, cx) {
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
        self.message_gen += 1;
        if self.status_style != StatusStyle::Bar {
            let generation = self.message_gen;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(MESSAGE_TIME).await;
                let _ = this.update(cx, |ws, cx| {
                    if ws.message_gen == generation && ws.status_style != StatusStyle::Bar {
                        ws.message = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub(crate) fn shows_shell(&self, folder: &Path, cx: &App) -> bool {
        self.shell_page.as_ref().is_some_and(|name| {
            self.page(name, cx) == Some(self.active) && self.folders.get(name).is_some_and(|d| d == folder)
        })
    }

    /// The folder searches start from: the file browser's folder, the
    /// active file's folder, or the working directory.
    fn current_dir(&self, cx: &App) -> PathBuf {
        match self.items.get(self.active) {
            Some(Item::Dir(b)) => Some(b.read(cx).dir.clone()),
            Some(Item::Image(v)) => v.read(cx).path().parent().map(Path::to_path_buf),
            Some(Item::Text(e)) => {
                let b = &e.read(cx).buffer;
                let page = b.name().filter(|_| b.path().is_none()).and_then(|n| self.folders.get(n));
                b.path().and_then(|p| p.parent()).map(Path::to_path_buf).or_else(|| page.cloned())
            }
            None => None,
        }
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(sources::home)
    }

    /// An unnamed, unmodified, empty buffer that opening a file may replace.
    fn is_scratch(&self, i: usize, cx: &App) -> bool {
        matches!(self.items.get(i), Some(Item::Text(e)) if {
            let b = &e.read(cx).buffer;
            b.path().is_none() && b.name().is_none() && !b.is_modified() && b.text().len_chars() == 0
        })
    }

    // ----- opening -------------------------------------------------------------

    /// Opens a file or folder; `at` puts the cursor on (line, column). A
    /// picture opens in the viewer, unless a place in its text is asked for.
    pub fn open_path(
        &mut self,
        path: PathBuf,
        at: Option<(usize, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if path.is_dir() {
            self.open_dir(path, None, window, cx);
        } else if at.is_none() && is_picture(&path) && path.is_file() {
            self.open_image(path, window, cx);
        } else {
            self.open_text(path, at, window, cx);
        }
    }

    /// Opens a file as text.
    fn open_text(&mut self, path: PathBuf, at: Option<(usize, usize)>, window: &mut Window, cx: &mut Context<Self>) {
        let canon = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let existing = self.items.iter().position(|it| match it {
            Item::Text(e) => e.read(cx).buffer.path().is_some_and(|p| p == canon || p == path),
            Item::Dir(_) | Item::Image(_) => false,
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

    /// Shows a picture; there is one viewer, as there is one file browser.
    fn open_image(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = std::path::absolute(&path).unwrap_or(path);
        let list = self.pictures_around(&path, cx);
        self.recent.add(&path);
        if let Some(i) = self.items.iter().position(|it| matches!(it, Item::Image(_))) {
            if let Item::Image(v) = &self.items[i] {
                v.update(cx, |v, cx| v.show(path, list, cx));
            }
            self.activate(i, window, cx);
            return;
        }
        let v = cx.new(|cx| Viewer::new(path, list, cx));
        self._subs.push(cx.observe(&v, |_, _, cx| cx.notify()));
        self._subs.push(cx.subscribe(&v, |ws, _, ev: &ViewerEvent, cx| match ev {
            ViewerEvent::Message(m) => ws.set_message(m.clone(), cx),
            ViewerEvent::Shown(p) => {
                ws.recent.add(p);
                // What was said was about the picture before.
                ws.message = None;
            }
        }));
        if self.is_scratch(self.active, cx) {
            self.items[self.active] = Item::Image(v);
        } else {
            self.items.push(Item::Image(v));
            self.active = self.items.len() - 1;
        }
        self.focus_active(window, cx);
        cx.notify();
        if let Some(f) = self.on_loaded.take() {
            f(self, window, cx);
        }
    }

    /// The pictures to go through from `path`: those the file browser
    /// lists, in its order, if it shows `path`, else its folder's.
    fn pictures_around(&self, path: &Path, cx: &App) -> Vec<PathBuf> {
        if let Some(b) = self.browser() {
            let list: Vec<PathBuf> =
                b.read(cx).files().filter(|p| is_picture(p) && p.exists()).map(Path::to_path_buf).collect();
            let near = path.parent().is_some_and(|d| b.read(cx).dir == d);
            if list.iter().any(|p| p == path) || (near && !path.exists() && !list.is_empty()) {
                return list;
            }
        }
        let hidden = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
        path.parent()
            .and_then(|d| crate::fsops::list_dir(d, hidden).ok())
            .map(|entries| {
                entries.into_iter().filter(|e| !e.kind.is_dir() && is_picture(&e.path)).map(|e| e.path).collect()
            })
            .unwrap_or_default()
    }

    fn viewer(&self) -> Option<Entity<Viewer>> {
        self.items.iter().find_map(|it| if let Item::Image(v) = it { Some(v.clone()) } else { None })
    }

    /// The folder changed: another picture if the shown one is gone; the
    /// viewer closes when there is none.
    fn refresh_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.viewer() else { return };
        let list = self.pictures_around(v.read(cx).path(), cx);
        if !v.update(cx, |v, cx| v.refresh(list, cx)) {
            self.leave_viewer(window, cx);
        }
    }

    /// Closes the viewer (its pictures are large) and shows the file
    /// browser, with the cursor on the picture.
    fn leave_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.viewer() else { return };
        let path = v.read(cx).path().to_path_buf();
        let listed = self.browser().filter(|b| b.read(cx).files().any(|p| p == path));
        if let Some(b) = listed {
            b.update(cx, |b, cx| b.goto(&path, cx));
            if let Some(i) = self.items.iter().position(|it| matches!(it, Item::Dir(_))) {
                self.activate(i, window, cx);
            }
        } else if let Some(dir) = path.parent() {
            self.open_dir(dir.to_path_buf(), Some(path.clone()), window, cx);
        }
        if let Some(i) = self.items.iter().position(|it| matches!(it, Item::Image(_))) {
            self.items.remove(i);
            if self.active > i {
                self.active -= 1;
            }
            cx.notify();
        }
    }

    /// `(image OP ARG ...)` from images.scm.
    fn image_request(&mut self, args: &[Value], window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.viewer() else { return };
        let number = |i: usize| match args.get(i) {
            Some(Value::Int(n)) => Some(*n as f32),
            Some(Value::Float(n)) => Some(*n as f32),
            _ => None,
        };
        match args.first().and_then(Value::as_str) {
            Some("step") => v.update(cx, |v, cx| v.step(number(1).unwrap_or(0.) as i64, cx)),
            Some("zoom-by") => v.update(cx, |v, cx| v.zoom_by(number(1).unwrap_or(1.), None, cx)),
            Some("zoom") => v.update(cx, |v, cx| v.zoom_to(number(1), None, cx)),
            Some("toggle-zoom") => v.update(cx, |v, cx| v.toggle_zoom(None, cx)),
            Some("pan") => v.update(cx, |v, cx| v.pan(number(1).unwrap_or(0.), number(2).unwrap_or(0.), cx)),
            Some("refresh") => self.refresh_viewer(window, cx),
            Some("leave") => self.leave_viewer(window, cx),
            _ => self.set_message(format!("{args:?} is not an image request"), cx),
        }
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
                b.update(cx, |b, cx| b.visit(dir, focus, cx));
            }
            self.activate(i, window, cx);
            return;
        }
        let (theme, style) = (self.theme.clone(), self.style.clone());
        let b = cx.new(|cx| FileBrowser::new(dir.clone(), theme, style, window, cx));
        let editor = b.read(cx).editor.clone();
        let measure = self.measure;
        let (drawing, objects) = (folder_drawing(self.drawing.as_ref()), self.objects.clone());
        editor.update(cx, |e, cx| {
            e.measure = measure;
            e.drawing = drawing;
            e.set_objects(objects, cx);
        });
        self._subs.push(cx.observe(&editor, |_, _, cx| cx.notify()));
        self._subs.push(cx.subscribe_in(&b, window, |ws, _, ev: &DiredEvent, _, cx| match ev {
            DiredEvent::Message(m) => ws.set_message(m.clone(), cx),
            DiredEvent::Visited(d) => {
                // Scheme's dired-visit hook (history, zoxide); nothing waits.
                ws.link.send(Value::List(vec![Value::sym("hook"), Value::sym("dired-visit"), path_value(d)]));
            }
        }));
        b.update(cx, |b, cx| b.visit(dir, focus, cx));
        if self.is_scratch(self.active, cx) {
            self.items[self.active] = Item::Dir(b);
        } else {
            self.items.push(Item::Dir(b));
            self.active = self.items.len() - 1;
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The index of the page (a buffer without a file) called `name`.
    pub(crate) fn page(&self, name: &str, cx: &App) -> Option<usize> {
        self.items.iter().position(|it| match it {
            Item::Text(e) => {
                let b = &e.read(cx).buffer;
                b.path().is_none() && b.name() == Some(name)
            }
            Item::Dir(_) | Item::Image(_) => false,
        })
    }

    /// The editor of the page called `name`, if it is open.
    pub(crate) fn page_editor(&self, name: &str, cx: &App) -> Option<Entity<Editor>> {
        match self.items.get(self.page(name, cx)?) {
            Some(Item::Text(e)) => Some(e.clone()),
            _ => None,
        }
    }

    /// The index of the output buffer called `name` (a read-only buffer
    /// without a file that Scheme appends to), created if needed.
    pub(crate) fn output_buffer(&mut self, name: &str, cx: &mut Context<Self>) -> usize {
        self.page(name, cx).unwrap_or_else(|| {
            let mut buffer = Buffer::default();
            buffer.set_name(Some(name.to_string()));
            buffer.set_read_only(true);
            let e = self.new_editor(buffer, cx);
            self.items.push(Item::Text(e));
            cx.notify();
            self.items.len() - 1
        })
    }

    pub(crate) fn file_editor(&self, path: &Path, canon: &Path, cx: &App) -> Option<Entity<Editor>> {
        self.items.iter().find_map(|it| match it {
            Item::Text(e) => e.read(cx).buffer.path().is_some_and(|p| p == canon || p == path).then(|| e.clone()),
            Item::Dir(_) | Item::Image(_) => None,
        })
    }

    fn in_chat(&self) -> bool {
        self.proposal_chat.as_ref().and_then(WeakEntity::upgrade).is_some_and(|e| self.active_editor() == Some(&e))
    }

    /// Reads and edits from chat must agree on the live copy, including unsaved work.
    fn document(&self, path: &Path, cx: &App) -> Option<(WindowId, Entity<Editor>)> {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(e) = self.file_editor(path, &canon, cx) {
            return Some((self.window_id(), e));
        }
        if self.in_chat() {
            return windows::document(self.window_id(), path, &canon, cx);
        }
        None
    }

    /// The editor of the open buffer for `path`; with `load`, a file not
    /// open yet is opened behind the others (a missing one is empty).
    fn editor_for_path(&mut self, path: &Path, load: bool, cx: &mut Context<Self>) -> Option<Entity<Editor>> {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let open = self.file_editor(path, &canon, cx);
        if open.is_some() || !load {
            return open;
        }
        let text = io::load(&canon).ok()?;
        let e = self.new_editor(Buffer::from_loaded(text, Some(canon.clone())), cx);
        self.items.push(Item::Text(e.clone()));
        self.recent.add(&canon);
        cx.notify();
        Some(e)
    }

    /// Makes `edits` in `path`: as one undo step where it is open, else in
    /// the file. Whether it was open.
    fn edit_text(
        &mut self,
        path: &Path,
        edits: &[TextEdit],
        follow: bool,
        cx: &mut Context<Self>,
    ) -> Result<bool, String> {
        let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", sources::abbreviate(path));
        if let Some(e) = self.editor_for_path(path, false, cx) {
            return e.update(cx, |e, cx| {
                e.buffer.apply_edits(edits, follow).map_err(|e| failed(&e))?;
                e.edited_elsewhere(cx);
                if follow {
                    e.moved(cx);
                }
                Ok(true)
            });
        }
        let canon = std::fs::canonicalize(path).map_err(|e| failed(&e))?;
        let mut b = Buffer::from_loaded(io::load(&canon).map_err(|e| failed(&e))?, None);
        b.apply_edits(edits, false).map_err(|e| failed(&e))?;
        io::save_atomic(&canon, b.text(), b.has_bom()).map_err(|e| failed(&e))?;
        Ok(false)
    }

    /// Makes a proposal in `path`: `old` must occur once (or be empty in
    /// an empty buffer). Returns its id; the agent's cursor goes there.
    fn propose(&mut self, path: &Path, old: &str, new: &str, cx: &mut Context<Self>) -> Result<u64, String> {
        let (owner, e) = match self.document(path, cx) {
            Some(found) => found,
            None => {
                let e = self.editor_for_path(path, true, cx).ok_or_else(|| format!("cannot open {}", path.display()))?;
                (self.window_id(), e)
            }
        };
        let result = e.update(cx, |e, cx| {
            let text = e.buffer.text().to_string();
            let from = if old.is_empty() {
                if !text.is_empty() {
                    return Err("old is empty, but the file is not; give the text to replace".to_string());
                }
                0
            } else {
                let mut found = text.match_indices(old);
                let Some((at, _)) = found.next() else {
                    return Err("old does not occur in the file (read it again: it may have changed)".to_string());
                };
                if found.next().is_some() {
                    return Err("old occurs more than once; give more of the text around it".to_string());
                }
                at
            };
            let from = e.buffer.text().byte_to_char(from);
            let to = from + old.chars().count();
            let id = e.buffer.propose(from, to, new).map_err(str::to_string)?;
            e.buffer.set_agent_cursor(Some(from));
            e.edited_elsewhere(cx);
            Ok(id)
        });
        if result.is_ok() && owner != self.window_id() {
            self.remember_review(owner, &e);
        }
        result
    }

    /// Accepts or rejects the proposal at or after the cursor in the
    /// active buffer: (path old proposed now accepted?) or #f.
    fn answer_proposal(&mut self, accept: bool, cx: &mut Context<Self>) -> Value {
        let Some(e) = self.active_editor().cloned() else { return Value::Bool(false) };
        let buffer = &e.read(cx).buffer;
        let head = buffer.selection().primary().head;
        let Some(p) = buffer.proposal_near(head) else { return Value::Bool(false) };
        Self::answer_in(&e, p.id, accept, None, cx)
    }

    fn answer_in(
        editor: &Entity<Editor>,
        id: u64,
        accept: bool,
        expected_before: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Value {
        editor.update(cx, |e, cx| {
            let Some((p, now)) = e.buffer.answer_proposal(id, accept, expected_before) else {
                return Value::Bool(false);
            };
            e.edited_elsewhere(cx);
            let path = e.buffer.path().map(|p| p.display().to_string()).unwrap_or_else(|| e.buffer.display_name());
            Value::List(vec![path.into(), p.old.into(), p.proposed.into(), now.into(), Value::Bool(accept)])
        })
    }

    fn remember_review(&mut self, id: WindowId, e: &Entity<Editor>) {
        self.reviews.retain(|(_, w)| w.upgrade().is_some_and(|other| other != *e));
        self.reviews.push((id, e.downgrade()));
    }

    /// Move the buffer, not the view: subscriptions, focus and jumps belong
    /// to the document window. Never activate the file in the chat window.
    pub(crate) fn take_proposal(
        &mut self,
        chat: Entity<Workspace>,
        editor: Entity<Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let buffer = chat.update(cx, |ws, cx| {
            let i = ws.items.iter().position(|it| matches!(it, Item::Text(e) if *e == editor))?;
            if i == ws.active || ws.saving.contains(&editor.entity_id()) {
                return None;
            }
            ws.items.remove(i);
            if i < ws.active {
                ws.active -= 1;
            }
            ws.disk.remove(&editor.entity_id());
            cx.notify();
            Some(editor.update(cx, |e, _| std::mem::take(&mut e.buffer)))
        });
        let Some(buffer) = buffer else {
            window.remove_window();
            return;
        };
        let e = self.new_editor(buffer, cx);
        self.items[0] = Item::Text(e.clone());
        chat.update(cx, |ws, _| ws.remember_review(self.window_id(), &e));
        self.show_proposal(&e, window, cx);
    }

    fn show_proposal(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.items.iter().position(|it| matches!(it, Item::Text(e) if e == editor)) else { return };
        self.activate(i, window, cx);
        editor.update(cx, |e, cx| {
            if let Some(start) = e.buffer.proposals().first().map(|p| p.start) {
                e.buffer.set_selection(Selection::point(start));
                e.moved(cx);
            }
        });
        window.activate_window();
    }

    /// Moves to the next proposal: after the cursor in this buffer, else
    /// in the next buffer that has one.
    fn next_proposal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.items.len();
        for k in 0..n {
            let i = (self.active + k) % n;
            let Some(Item::Text(e)) = self.items.get(i) else { continue };
            let b = &e.read(cx).buffer;
            let head = b.selection().primary().head;
            let next = b.proposals().iter().find(|p| k > 0 || p.start > head);
            if let Some(start) = next.map(|p| p.start) {
                let e = e.clone();
                if self.in_chat() && b.path().is_some() {
                    let proposal = Some((self.window_id(), e));
                    cx.defer(move |cx| windows::open(windows::Open { proposal, ..Default::default() }, cx));
                    return;
                }
                self.activate(i, window, cx);
                e.update(cx, |e, cx| {
                    e.buffer.set_selection(Selection::point(start));
                    e.moved(cx);
                });
                return;
            }
        }
        if self.in_chat() {
            for (id, weak) in &self.reviews {
                let Some(e) = weak.upgrade() else { continue };
                if !e.read(cx).buffer.proposals().is_empty()
                    && let Some((handle, ws)) = windows::workspace(*id, cx)
                {
                    let _ = handle.update(cx, |_, window, cx| {
                        ws.update(cx, |ws, cx| ws.show_proposal(&e, window, cx));
                    });
                    return;
                }
            }
        }
        // Wrapping around in the active buffer.
        if let Some(e) = self.active_editor().cloned() {
            let first = e.read(cx).buffer.proposals().first().map(|p| p.start);
            if let Some(start) = first {
                e.update(cx, |e, cx| {
                    e.buffer.set_selection(Selection::point(start));
                    e.moved(cx);
                });
                return;
            }
        }
        self.set_message("No proposals", cx);
    }

    /// What the user is looking at, for the agent: the active buffer's file
    /// (or name), the cursor (0-based line and column), the selected text
    /// and its lines (0-based, inclusive), and the open buffers.
    fn editor_context(&self, cx: &App) -> Value {
        let entry = |k: &str, v: Vec<Value>| {
            let mut l = vec![Value::sym(k)];
            l.extend(v);
            Value::List(l)
        };
        let mut out = Vec::new();
        if let Some(e) = self.active_editor() {
            let b = &e.read(cx).buffer;
            out.push(entry("file", vec![b.path().map_or(Value::Bool(false), path_value)]));
            out.push(entry("name", vec![b.display_name().into()]));
            let (line, col) = b.cursor_line_col();
            out.push(entry("cursor", vec![line.into(), col.into()]));
            let text = b.text().line(line).to_string();
            out.push(entry("line-text", vec![text.trim_end_matches(['\n', '\r']).into()]));
            out.push(entry("cursor-lines", cursor_lines(b)));
            let sel = b.selected_text();
            if !sel.is_empty() {
                let r = b.selection().primary();
                let text = b.text();
                let first = text.char_to_line(r.from());
                let last = text.char_to_line(r.to().saturating_sub(1).max(r.from()));
                out.push(entry("selection", vec![sel.into()]));
                out.push(entry("lines", vec![first.into(), last.into()]));
            }
            out.push(entry("modified", vec![b.is_modified().into()]));
        } else if let Some(Item::Dir(b)) = self.items.get(self.active) {
            out.push(entry("folder", vec![path_value(&b.read(cx).dir)]));
        } else if let Some(Item::Image(v)) = self.items.get(self.active) {
            out.push(entry("file", vec![path_value(v.read(cx).path())]));
        }
        out.push(entry(
            "buffers",
            self.items
                .iter()
                .map(|it| match it {
                    Item::Text(e) => {
                        let b = &e.read(cx).buffer;
                        b.path().map_or_else(|| b.display_name().into(), path_value)
                    }
                    Item::Dir(b) => path_value(&b.read(cx).dir),
                    Item::Image(v) => path_value(v.read(cx).path()),
                })
                .collect(),
        ));
        Value::List(out)
    }

    /// The file browser, if one is open.
    fn browser(&self) -> Option<Entity<FileBrowser>> {
        self.items.iter().find_map(|it| match it {
            Item::Dir(b) => Some(b.clone()),
            _ => None,
        })
    }

    // ----- windows ---------------------------------------------------------------

    /// This window's settings, for a new window.
    pub fn settings(&self) -> Settings {
        Settings {
            status_line: self.status_line.clone(),
            theme: self.theme.clone(),
            base_theme: self.base_theme.clone(),
            style: self.style.clone(),
            soft_wrap: self.soft_wrap,
            status_style: self.status_style,
            measure: self.measure,
            drawing: self.drawing.clone(),
            auto_fill: self.auto_fill.clone(),
            markup_rules: self.markup_rules.clone(),
            render_markup: self.render_markup.clone(),
            objects: self.objects.clone(),
            last_theme: self.last_theme.clone(),
            ui_font: self.ui_font.clone(),
            ready: self.keys.ready,
        }
    }

    fn apply_settings(&mut self, s: Settings, cx: &mut Context<Self>) {
        self.status_line = s.status_line;
        self.theme = s.theme;
        self.base_theme = s.base_theme;
        self.style = s.style;
        self.soft_wrap = s.soft_wrap;
        self.status_style = s.status_style;
        self.measure = s.measure;
        self.drawing = s.drawing;
        self.auto_fill = s.auto_fill;
        self.markup_rules = s.markup_rules;
        self.render_markup = s.render_markup;
        self.objects = s.objects;
        self.last_theme = s.last_theme;
        self.ui_font = s.ui_font;
        self.keys.ready = s.ready;
        cx.notify();
    }

    /// The window number Scheme knows this window by.
    pub fn window_id(&self) -> crate::script::WindowId {
        self.link.id()
    }

    /// Runs Scheme's current-changed hook when the buffer or folder you
    /// look at is another one than last time: its path, or the name of a
    /// buffer without a file.
    fn tell_current(&mut self, cx: &App) {
        let now = match self.items.get(self.active) {
            Some(Item::Text(e)) => {
                let b = &e.read(cx).buffer;
                b.path().map_or_else(|| b.display_name(), |p| p.display().to_string())
            }
            Some(Item::Dir(b)) => b.read(cx).dir.display().to_string(),
            Some(Item::Image(v)) => v.read(cx).path().display().to_string(),
            None => return,
        };
        if self.current.as_deref() != Some(now.as_str()) {
            self.link.send(Value::List(vec![Value::sym("hook"), Value::sym("current-changed"), now.clone().into()]));
            self.current = Some(now);
        }
    }

    /// Sends Scheme's tick hook for this window.
    pub fn tick(&self) {
        self.hook("tick", Vec::new());
    }

    /// Runs Scheme's hook NAME with ARGS, for this window.
    pub fn hook(&self, name: &str, args: Vec<Value>) {
        let mut event = vec![Value::sym("hook"), Value::sym(name)];
        event.extend(args);
        self.link.send(Value::List(event));
    }

    // ----- keys ------------------------------------------------------------------

    /// Where the keyboard focus is, from the workspace's own state (for keys
    /// replayed from the queue, whose focus may have changed meanwhile).
    fn focus_kind(&self, cx: &App) -> Focus {
        if self.picker.is_some() {
            return Focus::Picker;
        }
        match self.items.get(self.active) {
            Some(Item::Dir(b)) if b.read(cx).renaming => Focus::DiredRename,
            Some(Item::Dir(_)) => Focus::Dired,
            Some(Item::Image(_)) => Focus::Image,
            _ => Focus::Text,
        }
    }

    /// Called for every keystroke before GPUI handles it; true if Hubert
    /// consumed it. Unbound keys fall through to text input.
    pub fn on_keystroke(&mut self, ev: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if ev.keystroke.is_modifier_key() {
            return false;
        }
        let Some(focus) = Focus::from_contexts(&ev.context_stack) else { return false };
        let physical = crate::physical_key();
        if !self.keys.waited.is_empty() && is_interrupt(&ev.keystroke) {
            self.interrupt_scheme(cx);
            return true;
        }
        if self.keys.held() || !self.keys.queue.is_empty() {
            self.keys.queue.push_back((ev.keystroke.clone(), physical));
            return true;
        }
        self.dispatch_key(&ev.keystroke, focus, physical, false, window, cx)
    }

    /// Looks a key up and runs what it is bound to. `replay`: the key was
    /// queued, so text nobody binds must be typed here.
    fn dispatch_key(
        &mut self,
        ks: &Keystroke,
        focus: Focus,
        physical: Option<u32>,
        replay: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.keys.reading.is_none() && (self.flash_key(ks, focus, cx) || self.seek_key(ks, focus, cx)) {
            return true;
        }
        if focus == Focus::Text && self.shell_key(ks, cx) {
            return true;
        }
        let keymaps = self.link.keymaps();
        let names = keys::names(ks, if keymaps.layout_positions { None } else { physical });
        if crate::debug() {
            eprintln!(
                "hubert: key {:?} {:?} (physical {physical:?}) as {names:?} in {}",
                ks.key,
                ks.key_char,
                focus.name()
            );
        }
        // A buffer without a file may have a keymap of its own.
        let own = match (focus, self.items.get(self.active)) {
            (Focus::Text, Some(Item::Text(e))) => {
                let b = &e.read(cx).buffer;
                b.path().is_none().then(|| b.name().map(str::to_string)).flatten()
            }
            _ => None,
        };
        for name in &names {
            let mut seq = self.keys.pending.clone();
            seq.push(name.clone());
            match keymaps.lookup(focus, own.as_deref(), &seq) {
                Lookup::Bound(b) => {
                    if !self.keys.pending.is_empty() {
                        self.keys.pending.clear();
                        self.message = None;
                        cx.notify();
                    }
                    if !self.answer_key(&seq, focus, own.as_deref(), cx) {
                        self.run_binding(b, window, cx);
                    }
                    return true;
                }
                Lookup::Prefix => {
                    self.keys.pending = seq;
                    self.set_message(format!("{} …", self.keys.pending.join(" ")), cx);
                    return true;
                }
                Lookup::None => {}
            }
        }
        if self.keys.reading.is_some() {
            let mut seq = std::mem::take(&mut self.keys.pending);
            seq.extend(names.first().cloned());
            return self.answer_key(&seq, focus, own.as_deref(), cx);
        }
        if !self.keys.pending.is_empty() {
            let seq = format!("{} {}", self.keys.pending.join(" "), names.first().map(String::as_str).unwrap_or("?"));
            self.keys.pending.clear();
            self.set_message(format!("{seq} is not bound"), cx);
            return true;
        }
        if replay {
            let m = &ks.modifiers;
            if let Some(text) = ks.key_char.clone()
                && !m.control
                && !m.alt
                && !m.platform
            {
                window.dispatch_action(Box::new(InsertText(text)), cx);
            }
            return true;
        }
        false
    }

    /// Gives the key sequence to a command that waits for one (`read-key`),
    /// with where it was pressed; false if none does.
    fn answer_key(&mut self, seq: &[String], focus: Focus, buffer: Option<&str>, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.keys.reading.take() else { return false };
        let at = buffer.map_or(Value::Bool(false), Value::str);
        let key = Value::List(vec![Value::Str(seq.join(" ")), Value::sym(focus.name()), at]);
        self.send_waited(Value::List(vec![Value::sym("resume"), Value::Int(id), key]), cx);
        true
    }

    /// A flash jump takes the typed characters (before any keymap: a page's
    /// letters are commands), Backspace and Escape; other keys run and end
    /// it.
    fn flash_key(&mut self, ks: &Keystroke, focus: Focus, cx: &mut Context<Self>) -> bool {
        if focus != Focus::Text {
            return false;
        }
        let Some(Item::Text(e)) = self.items.get(self.active) else { return false };
        if !e.read(cx).flash_active() {
            return false;
        }
        let m = &ks.modifiers;
        let e = e.clone();
        match ks.key.as_str() {
            "escape" => e.update(cx, |e, cx| e.cancel_flash(cx)),
            "backspace" => e.update(cx, |e, cx| e.flash_backspace(cx)),
            _ => {
                let typed = ks.key_char.as_ref().filter(|_| !m.control && !m.alt && !m.platform);
                let mut chars = typed.map(|t| t.chars()).into_iter().flatten();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => e.update(cx, |e, cx| e.flash_type(c, cx)),
                    _ => return false,
                }
            }
        }
        true
    }

    /// A seek waiting for its character takes the next character key even
    /// with Ctrl or Alt held, so Ctrl+Alt can stay down through a seek and
    /// its repeats (Ctrl+Alt+Right, `,`, Right, Right ...).
    fn seek_key(&mut self, ks: &Keystroke, focus: Focus, cx: &mut Context<Self>) -> bool {
        let m = &ks.modifiers;
        if focus != Focus::Text {
            return false;
        }
        let Some(Item::Text(e)) = self.items.get(self.active) else { return false };
        if !e.read(cx).seek_pending() {
            return false;
        }
        let mut chars = ks.key.chars();
        let c = match (chars.next(), chars.next()) {
            (Some(c), None) if m.shift => c.to_uppercase().next().unwrap_or(c),
            (Some(c), None) => c,
            _ => return false,
        };
        let c = ks.key_char.as_ref().and_then(|t| t.chars().next()).filter(|_| !m.control).unwrap_or(c);
        e.update(cx, |e, cx| e.seek_with(c, cx))
    }

    fn run_binding(&mut self, b: Binding, window: &mut Window, cx: &mut Context<Self>) {
        if b.builtin {
            match builtins::action(&b.command) {
                Some(a) => {
                    window.dispatch_action(a, cx);
                    // For Scheme's after-command hooks; nothing waits for it.
                    self.link.send(Value::List(vec![Value::sym("builtin-ran"), Value::sym(b.command)]));
                }
                None => self.set_message(format!("{} is not a built-in command", b.command), cx),
            }
        } else {
            self.send_waited(Value::List(vec![Value::sym("command"), Value::sym(b.command)]), cx);
        }
    }

    /// Runs the command NAME in this window, which closes when it is done
    /// (`hubert --run`): Scheme's `run-alone` event.
    pub fn run_alone(&mut self, name: String, cx: &mut Context<Self>) {
        self.send_waited(Value::List(vec![Value::sym("run-alone"), Value::sym(name)]), cx);
    }

    /// Sends an event that Scheme finishes with `(done)`; keys typed until
    /// then wait, for [`KEY_WAIT`] at most.
    pub(crate) fn send_waited(&mut self, ev: Value, cx: &mut Context<Self>) {
        let name = match ev.items() {
            [kind, name, ..] if kind == &Value::sym("command") || kind == &Value::sym("run-alone") => {
                name.as_str().map(str::to_string)
            }
            _ => None,
        };
        if !self.link.send(ev) {
            self.set_message("Scheme is not running", cx);
            return;
        }
        self.keys.next_wait += 1;
        let id = self.keys.next_wait;
        self.keys.waited.push_back(Waited { id, name, background: false });
        let handle = self.window;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(KEY_WAIT).await;
            let _ = cx
                .update_window(handle, |_, window, cx| this.update(cx, |ws, cx| ws.move_to_background(id, window, cx)));
        })
        .detach();
    }

    /// The event `id` is still unfinished after [`KEY_WAIT`]: it and
    /// everything sent before it run on without holding the keys.
    fn move_to_background(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.keys.waited.iter().position(|w| w.id == id) else { return };
        for w in self.keys.waited.iter_mut().take(i + 1) {
            w.background = true;
        }
        self.show_running(cx);
        self.drain_keys(window, cx);
    }

    /// Says in the status line which command runs in the background.
    fn show_running(&mut self, cx: &mut Context<Self>) {
        if let Some(w) = self.keys.waited.front().filter(|w| w.background) {
            let what = w.name.as_deref().unwrap_or("Scheme");
            self.set_message(format!("{what} is running … Escape stops it"), cx);
            self.running_message = Some(self.message_gen);
        }
    }

    /// Escape while Scheme is busy: Scheme's handler for the signal stops
    /// the running command at its next safe point (`scheme/hubert/core.scm`).
    fn interrupt_scheme(&mut self, cx: &mut Context<Self>) {
        // SAFETY: sends a signal to this process; Guile's handler only
        // queues it for the Scheme thread.
        unsafe { libc::kill(libc::getpid(), libc::SIGUSR2) };
        self.set_message("Stopping …", cx);
    }

    /// Runs queued keys once nothing holds them.
    fn drain_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while !self.keys.held() {
            let Some((ks, physical)) = self.keys.queue.pop_front() else { break };
            let focus = self.focus_kind(cx);
            self.dispatch_key(&ks, focus, physical, true, window, cx);
        }
    }

    // ----- requests from Scheme ---------------------------------------------------

    pub fn handle_request(&mut self, req: Request, window: &mut Window, cx: &mut Context<Self>) {
        match req {
            Request::Query(_, q, reply) => {
                let _ = reply.send(self.query(&q, cx));
            }
            Request::Do(_, v) => {
                let items = v.items();
                let Some(kind) = items.first().and_then(Value::as_str) else { return };
                let arg = |i: usize| items.get(i);
                let str_arg = |i: usize| arg(i).and_then(Value::as_str).map(str::to_string);
                let int_arg = |i: usize| arg(i).and_then(Value::as_int);
                match kind {
                    "ready" => {
                        self.keys.ready = true;
                        self.drain_keys(window, cx);
                    }
                    "done" => {
                        let finished = self.keys.waited.pop_front();
                        if finished.is_some_and(|w| w.background) {
                            // Clear "… is running" unless something else was
                            // said since; the next background command says so.
                            if self.running_message == Some(self.message_gen) {
                                self.message = None;
                                cx.notify();
                            }
                            self.running_message = None;
                            self.show_running(cx);
                        }
                        self.drain_keys(window, cx);
                    }
                    "builtin" => match str_arg(1).as_deref().and_then(builtins::action) {
                        Some(a) => window.dispatch_action(a, cx),
                        None => self.set_message(format!("{v:?} is not a built-in command"), cx),
                    },
                    "message" => self.set_message(str_arg(1).unwrap_or_default(), cx),
                    "open" => {
                        if let Some(p) = str_arg(1) {
                            let at = int_arg(2).map(|l| (l.max(0) as usize, int_arg(3).unwrap_or(0).max(0) as usize));
                            self.open_path(PathBuf::from(p), at, window, cx);
                        }
                    }
                    "open-text" => {
                        if let Some(p) = str_arg(1) {
                            self.open_text(PathBuf::from(p), None, window, cx);
                        }
                    }
                    "image" => self.image_request(&items[1..], window, cx),
                    "open-dir" => {
                        if let Some(p) = str_arg(1) {
                            self.open_dir(PathBuf::from(p), str_arg(2).map(PathBuf::from), window, cx);
                        }
                    }
                    "goto-char" => {
                        if let (Some(pos), Some(e)) = (int_arg(1), self.active_view_editor(cx)) {
                            e.update(cx, |e, cx| {
                                e.buffer.set_selection(Selection::point(
                                    (pos.max(0) as usize).min(e.buffer.text().len_chars()),
                                ));
                                e.moved(cx);
                            });
                        }
                    }
                    "switch-buffer" => {
                        if let Some(i) = int_arg(1) {
                            self.activate(i.max(0) as usize, window, cx);
                        }
                    }
                    "insert" => {
                        if let Some(t) = str_arg(1) {
                            window.dispatch_action(Box::new(InsertText(t)), cx);
                        }
                    }
                    "picker" => {
                        if let (Some(id), Some(spec)) = (int_arg(1), arg(2)) {
                            self.scheme_picker(id, spec, window, cx);
                        }
                    }
                    "dired" => self.dired_request(&items[1..], cx),
                    "fs-job" => {
                        if let Some(id) = int_arg(1) {
                            self.fs_job(id, &items[2..], cx);
                        }
                    }
                    "confirm" => {
                        if let Some(id) = int_arg(1) {
                            let buttons: Vec<String> = arg(4)
                                .map(|b| b.items().iter().filter_map(Value::as_str).map(str::to_string).collect())
                                .unwrap_or_default();
                            let careful = arg(5).is_some_and(|v| *v != Value::Bool(false));
                            self.confirm(
                                id,
                                (str_arg(2).unwrap_or_default(), str_arg(3)),
                                buttons,
                                careful,
                                window,
                                cx,
                            );
                        }
                    }
                    "set-clipboard" => {
                        if let Some(t) = str_arg(1) {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(t));
                        }
                    }
                    "spawn" => {
                        let argv: Vec<String> =
                            items[1..].iter().filter_map(Value::as_str).map(str::to_string).collect();
                        if let Some((prog, rest)) = argv.split_first() {
                            match std::process::Command::new(prog).args(rest).stdin(std::process::Stdio::null()).spawn()
                            {
                                Ok(mut child) => {
                                    std::thread::spawn(move || {
                                        let _ = child.wait();
                                    });
                                }
                                Err(e) => self.set_message(format!("{prog}: {e}"), cx),
                            }
                        }
                    }
                    "process-start" | "process-start-json" => {
                        let json = kind == "process-start-json";
                        let argv: Vec<String> =
                            items[2..].iter().filter_map(Value::as_str).map(str::to_string).collect();
                        if let Some(id) = int_arg(1)
                            && let Err(e) = {
                                let events = self.link.sender();
                                self.processes.start(id, &argv, json, move |v| events.send(v))
                            }
                        {
                            self.set_message(e, cx);
                            self.link.send(Value::List(vec![
                                Value::sym("hook"),
                                Value::sym("process-exit"),
                                Value::Int(id),
                                Value::Bool(false),
                            ]));
                        }
                    }
                    "shell-close-confirmed" => {
                        if let Some(name) = str_arg(1)
                            && self.shell_page.as_ref() == Some(&name)
                        {
                            if arg(2) == Some(&Value::Bool(true)) {
                                self.quit_confirmed(window, cx);
                            } else if self.page(&name, cx) == Some(self.active) {
                                self.close_confirmed(window, cx);
                            }
                        }
                    }
                    k if k.starts_with("shell-") => self.shell_request(items, cx),
                    "process-send" => {
                        if let (Some(id), Some(t)) = (int_arg(1), str_arg(2))
                            && let Err(e) = self.processes.send(id, &t)
                        {
                            // A missing frame leaves the peer waiting indefinitely.
                            self.processes.stop(id);
                            self.set_message(format!("Process {id}: {e}"), cx);
                        }
                    }
                    "process-send-json" => {
                        if let (Some(id), Some(msg)) = (int_arg(1), arg(2))
                            && let Err(e) = self.processes.send_json(id, msg)
                        {
                            // A missing frame leaves the peer waiting indefinitely.
                            self.processes.stop(id);
                            self.set_message(format!("Process {id}: {e}"), cx);
                        }
                    }
                    "process-stop" => {
                        if let Some(id) = int_arg(1) {
                            self.processes.stop(id);
                        }
                    }
                    "proposal-chat" => {
                        self.proposal_chat =
                            str_arg(1).and_then(|name| self.page_editor(&name, cx)).map(|e| e.downgrade());
                    }
                    "output-buffer" => {
                        if let Some(name) = str_arg(1) {
                            let i = self.output_buffer(&name, cx);
                            if arg(2).is_some_and(|v| *v != Value::Bool(false)) {
                                self.activate(i, window, cx);
                            }
                        }
                    }
                    "output-append" => {
                        if let (Some(name), Some(t)) = (str_arg(1), str_arg(2)) {
                            self.settle_shell(&name, cx);
                            let i = self.output_buffer(&name, cx);
                            if let Some(Item::Text(e)) = self.items.get(i) {
                                e.update(cx, |e, cx| {
                                    e.change_output(cx, |b| {
                                        b.append_generated(&t);
                                        0
                                    })
                                });
                            }
                            self.shell_output_starts(&name, cx);
                        }
                    }
                    "output-type" => {
                        // (output-type name file-name): highlighted, and
                        // its markup rendered, as in a file of that name.
                        if let Some(name) = str_arg(1) {
                            let file = str_arg(2).map(PathBuf::from);
                            let i = self.output_buffer(&name, cx);
                            if let Some(Item::Text(e)) = self.items.get(i) {
                                let e = e.clone();
                                e.update(cx, |e, cx| e.set_page_type(file, cx));
                                let markup = self.markup_for(&e, cx);
                                e.update(cx, |e, cx| e.set_markup(markup, cx));
                            }
                        }
                    }
                    "output-columns" => {
                        // The code font, for a page whose columns line up.
                        if let Some(name) = str_arg(1) {
                            let i = self.output_buffer(&name, cx);
                            if let Some(Item::Text(e)) = self.items.get(i) {
                                e.update(cx, |e, cx| e.set_terminal(cx));
                            }
                        }
                    }
                    "output-clear" => {
                        // Empty again and read-only, as when it was made.
                        if let Some(name) = str_arg(1) {
                            let i = self.output_buffer(&name, cx);
                            if let Some(Item::Text(e)) = self.items.get(i) {
                                e.update(cx, |e, cx| {
                                    e.buffer.set_protected(None);
                                    e.buffer.replace_all(hubert_core::Rope::new(), 0);
                                    e.buffer.set_read_only(true);
                                    e.text_replaced(cx);
                                });
                            }
                        }
                    }
                    "output-edit" => {
                        // The whole buffer editable as text (an editable
                        // page); output-clear makes it read-only again.
                        if let Some(name) = str_arg(1) {
                            let i = self.output_buffer(&name, cx);
                            if let Some(Item::Text(e)) = self.items.get(i) {
                                e.update(cx, |e, cx| {
                                    e.buffer.set_protected(None);
                                    e.buffer.set_read_only(false);
                                    cx.notify();
                                });
                            }
                        }
                    }
                    "output-input" => {
                        // Typing allowed after the output so far; output
                        // goes in above what is typed.
                        if let Some(name) = str_arg(1) {
                            let i = self.output_buffer(&name, cx);
                            if let Some(Item::Text(e)) = self.items.get(i) {
                                e.update(cx, |e, cx| {
                                    let end = e.buffer.text().len_chars();
                                    e.buffer.set_read_only(false);
                                    e.buffer.set_protected(Some(end));
                                    cx.notify();
                                });
                            }
                        }
                    }
                    "read-key" => self.keys.reading = int_arg(1),
                    "output-take-input" => {
                        // With a third argument the text leaves the page.
                        if let (Some(id), Some(name)) = (int_arg(1), str_arg(2)) {
                            let remove = arg(3).is_some_and(|v| *v != Value::Bool(false));
                            if !remove {
                                self.settle_shell(&name, cx);
                            }
                            let i = self.output_buffer(&name, cx);
                            let text = match self.items.get(i) {
                                Some(Item::Text(e)) => e.update(cx, |e, cx| {
                                    if remove {
                                        let t = e.buffer.input().map_or_else(String::new, |(t, _)| t);
                                        e.change_input("", 0, cx);
                                        return t;
                                    }
                                    let t = e.buffer.take_input();
                                    cx.notify();
                                    t
                                }),
                                _ => String::new(),
                            };
                            self.send_waited(Value::List(vec![Value::sym("resume"), Value::Int(id), text.into()]), cx);
                        }
                    }
                    "output-set-input" => {
                        // The text typed on a page, replaced.
                        if let (Some(name), Some(t)) = (str_arg(1), str_arg(2)) {
                            let i = self.output_buffer(&name, cx);
                            if let Some(Item::Text(e)) = self.items.get(i) {
                                let at = int_arg(3).map_or(usize::MAX, |n| n.max(0) as usize).min(t.chars().count());
                                e.update(cx, |e, cx| e.change_input(&t, at, cx));
                            }
                        }
                    }
                    "output-folder" => {
                        // The folder a page is about: where searches from
                        // it start.
                        if let (Some(name), Some(d)) = (str_arg(1), str_arg(2)) {
                            self.folders.insert(name, d.into());
                        }
                    }
                    "propose" => {
                        // (propose id path old new): replace the one place
                        // OLD occurs in PATH's buffer (opened if needed,
                        // in the background) with NEW, as a proposal.
                        if let (Some(id), Some(path), Some(old), Some(new)) =
                            (int_arg(1), str_arg(2), str_arg(3), str_arg(4))
                        {
                            let answer = match self.propose(Path::new(&path), &old, &new, cx) {
                                Ok(n) => Value::Int(n as i64),
                                Err(e) => Value::Str(e),
                            };
                            self.send_waited(Value::List(vec![Value::sym("resume"), Value::Int(id), answer]), cx);
                        }
                    }
                    "answer-proposal" => {
                        // (answer-proposal id accept?): the proposal at or
                        // after your cursor; answers (path old proposed
                        // now accepted?) or #f.
                        if let Some(id) = int_arg(1) {
                            let accept = arg(2).is_some_and(|v| *v != Value::Bool(false));
                            let answer = self.answer_proposal(accept, cx);
                            self.send_waited(Value::List(vec![Value::sym("resume"), Value::Int(id), answer]), cx);
                        }
                    }
                    "answer-proposal-by-id" => {
                        if let Some(waiter) = int_arg(1) {
                            // Do not coerce floats to ids or symbols to guard strings.
                            let answer = (|| {
                                let Value::Int(id) = arg(2)? else { return None };
                                let id = u64::try_from(*id).ok()?;
                                let accept = *arg(3)? != Value::Bool(false);
                                let expected = match arg(4) {
                                    None => None,
                                    Some(Value::Str(s)) if items.len() == 5 => Some(s.as_str()),
                                    _ => return None,
                                };
                                let editor = crate::windows::proposal_editor(self, id, cx)?;
                                Some(Self::answer_in(&editor, id, accept, expected, cx))
                            })()
                            .unwrap_or(Value::Bool(false));
                            self.send_waited(Value::List(vec![Value::sym("resume"), Value::Int(waiter), answer]), cx);
                        }
                    }
                    "edit-text" => {
                        // (edit-text id path ((line col line col text) ...)
                        // follow?): answers open, file or an error's text.
                        if let (Some(id), Some(path), Some(edits)) = (int_arg(1), str_arg(2), arg(3)) {
                            let edits: Vec<TextEdit> = edits
                                .items()
                                .iter()
                                .filter_map(|e| {
                                    let (from, to) = place_range(e)?;
                                    Some(TextEdit { from, to, text: e.items().get(4)?.as_str()?.to_string() })
                                })
                                .collect();
                            let follow = arg(4).is_some_and(|v| *v != Value::Bool(false));
                            let answer = match self.edit_text(Path::new(&path), &edits, follow, cx) {
                                Ok(open) => Value::sym(if open { "open" } else { "file" }),
                                Err(e) => Value::Str(e),
                            };
                            self.send_waited(Value::List(vec![Value::sym("resume"), Value::Int(id), answer]), cx);
                        }
                    }
                    "path-moved" => {
                        // (path-moved from to): a folder is called
                        // otherwise; what is open from it follows.
                        if let (Some(from), Some(to)) = (str_arg(1), str_arg(2)) {
                            self.each_editor(cx, |e, cx| {
                                let below = e.buffer.path().and_then(|p| p.strip_prefix(&from).ok());
                                if let Some(p) = below.map(|p| Path::new(&to).join(p)) {
                                    e.buffer.set_path(p);
                                    cx.notify();
                                }
                            });
                        }
                    }
                    "set-marks" => {
                        // (set-marks path ((line col line col severity) ...)
                        // new?): with NEW? only in a buffer just opened.
                        if let (Some(path), Some(marks)) = (str_arg(1), arg(2))
                            && let Some(e) = self.editor_for_path(Path::new(&path), false, cx)
                        {
                            let only_new = arg(3).is_some_and(|v| *v != Value::Bool(false));
                            let marks: Vec<_> = marks
                                .items()
                                .iter()
                                .filter_map(|m| {
                                    let (from, to) = place_range(m)?;
                                    let severity = match m.items().get(4)?.as_int()? {
                                        1 => Severity::Error,
                                        2 => Severity::Warning,
                                        3 => Severity::Info,
                                        _ => Severity::Hint,
                                    };
                                    Some((from, to, severity))
                                })
                                .collect();
                            e.update(cx, |e, cx| {
                                if !only_new || (e.buffer.marks().is_empty() && !e.buffer.can_undo()) {
                                    e.buffer.set_marks(marks);
                                    cx.notify();
                                }
                            });
                        }
                    }
                    "next-proposal" => self.next_proposal(window, cx),
                    "agent-cursor" => {
                        // (agent-cursor path char) or (agent-cursor #f).
                        let at = str_arg(1).zip(int_arg(2));
                        self.each_editor(cx, |e, cx| {
                            if e.buffer.agent_cursor().is_some() {
                                e.buffer.set_agent_cursor(None);
                                cx.notify();
                            }
                        });
                        if let Some((path, pos)) = at
                            && let Some(e) = self.editor_for_path(Path::new(&path), false, cx)
                        {
                            e.update(cx, |e, cx| {
                                e.buffer.set_agent_cursor(Some(pos.max(0) as usize));
                                cx.notify();
                            });
                        }
                    }
                    "zoxide-add" => {
                        if let Some(d) = str_arg(1) {
                            sources::zoxide_add(Path::new(&d));
                        }
                    }
                    "theme" => {
                        self.last_theme = Some(items[1..].to_vec());
                        self.load_theme(&items[1..], cx)
                    }
                    "measure" => {
                        self.measure = int_arg(1).filter(|&n| n > 0).map(|n| n as usize);
                        let m = self.measure;
                        self.each_editor(cx, |e, cx| {
                            e.measure = m;
                            cx.notify();
                        });
                    }
                    "auto-fill" => {
                        let exts = match arg(2) {
                            Some(Value::List(xs)) => xs.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                            _ => Vec::new(),
                        };
                        self.auto_fill = int_arg(1).filter(|&n| n > 0).map(|n| (n as usize, exts));
                        let rule = self.auto_fill.clone();
                        for it in &self.items {
                            if let Item::Text(e) = it {
                                e.update(cx, |e, _| apply_auto_fill(e, rule.as_ref()));
                            }
                        }
                    }
                    "page-drawing" => {
                        let exts = match arg(2) {
                            Some(Value::List(xs)) => xs.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                            _ => Vec::new(),
                        };
                        self.drawing = str_arg(1).map(|p| (PathBuf::from(p), exts));
                        for it in &self.items {
                            match it {
                                Item::Text(e) => e.update(cx, |e, cx| {
                                    e.drawing = drawing_for(e, self.drawing.as_ref());
                                    cx.notify();
                                }),
                                Item::Dir(b) => {
                                    let drawing = folder_drawing(self.drawing.as_ref());
                                    b.read(cx).editor.clone().update(cx, |e, cx| {
                                        e.drawing = drawing;
                                        cx.notify();
                                    });
                                }
                                Item::Image(_) => {}
                            }
                        }
                    }
                    "markup-rules" => {
                        if let Some(syntax) = str_arg(1) {
                            let (rules, bad) = parse_rules(arg(2));
                            for b in bad {
                                self.set_message(format!("Markup rule for {syntax}: {b}"), cx);
                            }
                            self.markup_rules.insert(syntax, Arc::new(rules));
                            self.refresh_markup(cx);
                        }
                    }
                    "reload-objects" => {
                        self.objects.clear();
                        self.each_editor(cx, |_, cx| cx.notify());
                    }
                    "render-markup" => {
                        self.render_markup = match arg(1) {
                            Some(Value::List(xs)) => {
                                xs.iter().filter_map(Value::as_str).map(str::to_ascii_lowercase).collect()
                            }
                            _ => Vec::new(),
                        };
                        self.refresh_markup(cx);
                    }
                    "status-style" => {
                        self.status_style = match str_arg(1).as_deref() {
                            Some("running-head") => StatusStyle::RunningHead,
                            Some("none") => StatusStyle::None,
                            _ => StatusStyle::Bar,
                        };
                        cx.notify();
                    }
                    "fonts" => self.set_fonts(&items[1..], cx),
                    "status-line" => {
                        self.status_line.set_layout(&items[1..]);
                        cx.notify();
                    }
                    "status-segments" => {
                        if let Some(v) = arg(1) {
                            self.status_line.set_custom(v);
                            cx.notify();
                        }
                    }
                    _ => self.set_message(format!("Unknown request {v:?}"), cx),
                }
            }
        }
    }

    fn query(&self, q: &Value, cx: &App) -> Value {
        let items = q.items();
        let path = |p: &Path| Value::Str(p.display().to_string());
        match items.first().and_then(Value::as_str) {
            Some("current-directory") => path(&self.current_dir(cx)),
            Some("home") => path(&sources::home()),
            Some("project-root") => match items.get(1).and_then(Value::as_str) {
                Some(d) => path(&sources::project_root(Path::new(d))),
                None => Value::Bool(false),
            },
            Some("image-state") => match self.items.get(self.active) {
                Some(Item::Image(v)) => v.read(cx).state(),
                _ => Value::Bool(false),
            },
            Some("current-file") if matches!(self.items.get(self.active), Some(Item::Image(_))) => {
                self.viewer().map_or(Value::Bool(false), |v| path(v.read(cx).path()))
            }
            Some("current-file") => {
                self.active_editor().and_then(|e| e.read(cx).buffer.path().map(path)).unwrap_or(Value::Bool(false))
            }
            Some("dired-directory") => match self.items.get(self.active) {
                Some(Item::Dir(b)) => path(&b.read(cx).dir),
                _ => Value::Bool(false),
            },
            Some("buffers") => Value::List(
                self.buffer_entries(cx)
                    .into_iter()
                    .map(|(name, detail, modified)| Value::List(vec![name.into(), detail.into(), modified.into()]))
                    .collect(),
            ),
            Some("editor-context") => self.editor_context(cx),
            // The whole text of an output buffer, or #f if there is none.
            Some("output-text") => q
                .items()
                .get(1)
                .and_then(Value::as_str)
                .and_then(|name| {
                    self.items.iter().find_map(|it| match it {
                        Item::Text(e) => {
                            let b = &e.read(cx).buffer;
                            (b.path().is_none() && b.name() == Some(name)).then(|| b.text().to_string().into())
                        }
                        Item::Dir(_) | Item::Image(_) => None,
                    })
                })
                .unwrap_or(Value::Bool(false)),
            // What is typed on a page: (text cursor), the cursor #f while it
            // is in the output above.
            Some("output-typed") => {
                let input = items.get(1).and_then(Value::as_str).and_then(|n| self.page_editor(n, cx));
                match input.and_then(|e| e.read(cx).buffer.input()) {
                    Some((text, at)) => {
                        Value::List(vec![text.into(), at.map_or(Value::Bool(false), |n| Value::Int(n as i64))])
                    }
                    None => Value::Bool(false),
                }
            }
            Some("shell-script") => crate::shell::script().map_or(Value::Bool(false), |p| path(&p)),
            // What the last command of a shell page wrote.
            Some("shell-output") => items
                .get(1)
                .and_then(Value::as_int)
                .and_then(|id| self.shell_output(id, cx))
                .map_or(Value::Bool(false), Value::Str),
            // The number of this window (processes belong to their window).
            Some("window-id") => Value::Int(self.window_id() as i64),
            // Whether the cursor is in a proposal (of the active buffer).
            Some("proposal-here") => Value::Bool(self.active_editor().is_some_and(|e| {
                let b = &e.read(cx).buffer;
                let head = b.selection().primary().head;
                b.proposals().iter().any(|p| p.start <= head && head <= p.end)
            })),
            // The text of the open buffer for a path, unsaved changes included.
            Some("buffer-text") => match items.get(1).and_then(Value::as_str) {
                Some(p) => {
                    let p = Path::new(p);
                    self.document(p, cx)
                        .map(|(_, e)| {
                            let buffer = &e.read(cx).buffer;
                            match items.get(2).and_then(Value::as_int) {
                                None => Value::Str(buffer.text().to_string()),
                                Some(offset) => match buffer.line_prefix(offset, 8001) {
                                    Some((line, text)) => Value::List(vec![Value::Int(line as i64), Value::Str(text)]),
                                    None => Value::sym("past-end"),
                                },
                            }
                        })
                        .unwrap_or(Value::Bool(false))
                }
                None => Value::Bool(false),
            },
            Some("theme") => Value::Str(self.theme.name.clone()),
            // The families in use: (text code ui size).
            Some("fonts") => {
                let [text, code] = self.theme.families.clone();
                Value::List(vec![
                    text.into(),
                    code.into(),
                    self.ui_font.to_string().into(),
                    Value::Int(f32::from(self.style.font_size).round() as i64),
                ])
            }
            Some("font-families") => {
                let mut names = cx.text_system().all_font_names();
                names.retain(|n| !n.starts_with('.'));
                names.sort_by_key(|n| n.to_lowercase());
                names.dedup();
                Value::List(names.into_iter().map(Value::Str).collect())
            }
            Some("builtins") => Value::List(builtins::NAMES.iter().map(|n| Value::sym(*n)).collect()),
            Some("builtin-source") => items
                .get(1)
                .and_then(Value::as_str)
                .and_then(crate::script::builtin_source)
                .map_or(Value::Bool(false), Value::str),
            Some("dired-state") => self.browser().map_or(Value::Bool(false), |b| b.read(cx).state(cx)),
            Some("dired-entries") => self.browser().map_or(Value::List(vec![]), |b| b.read(cx).entries()),
            Some("dired-rename-plan") => match self.browser().map(|b| b.read(cx).rename_plan(cx)) {
                Some(Ok(plan)) => Value::List(
                    plan.iter().map(|(from, to)| Value::List(vec![path_value(from), path_value(to)])).collect(),
                ),
                Some(Err(e)) => Value::List(vec![Value::sym("error"), e.into()]),
                None => Value::Bool(false),
            },
            _ => Value::Bool(false),
        }
    }

    /// `(theme NAME ((COLOR "#rrggbb") ...) ((FACE "#rrggbb" bold ...) ...))`:
    /// a colour scheme laid over the built-in theme, for every view.
    fn load_theme(&mut self, args: &[Value], cx: &mut Context<Self>) {
        let name = args.first().and_then(Value::as_str).unwrap_or("theme").to_string();
        let mut bad = Vec::new();
        let colors: Vec<(String, hubert_core::style::Rgba)> = args
            .get(1)
            .map(|v| v.items().to_vec())
            .unwrap_or_default()
            .iter()
            .filter_map(|p| {
                let f = p.items();
                let k = f.first()?.as_str()?.to_string();
                match f.get(1).and_then(Value::as_str).and_then(parse_color) {
                    Some(c) => Some((k, c)),
                    None => {
                        bad.push(k);
                        None
                    }
                }
            })
            .collect();
        let faces: Vec<(String, hubert_core::style::Face)> = args
            .get(2)
            .map(|v| v.items().to_vec())
            .unwrap_or_default()
            .iter()
            .filter_map(|p| {
                let f = p.items();
                let n = f.first()?.as_str()?.to_string();
                let mut face = hubert_core::style::Face::default();
                for a in &f[1..] {
                    match a {
                        Value::Str(c) => match parse_color(c) {
                            Some(c) => face.foreground = Some(c),
                            None => bad.push(format!("{n} {c}")),
                        },
                        Value::List(l) if l.first().and_then(Value::as_str) == Some("bg") => {
                            face.background = l.get(1).and_then(Value::as_str).and_then(parse_color)
                        }
                        Value::List(l) if l.first().and_then(Value::as_str) == Some("scale") => {
                            face.size = match l.get(1) {
                                Some(Value::Float(f)) => Some(hubert_core::style::FaceSize::Scale(*f as f32)),
                                Some(Value::Int(i)) => Some(hubert_core::style::FaceSize::Scale(*i as f32)),
                                _ => None,
                            }
                        }
                        other => match other.as_str() {
                            Some("bold") => face.weight = Some(700),
                            Some("regular") => face.weight = Some(400),
                            Some("italic") => face.slant = Some(hubert_core::style::Slant::Italic),
                            Some("upright") => face.slant = Some(hubert_core::style::Slant::Normal),
                            Some("underline") => face.underline = Some(true),
                            Some("strike") => face.strikethrough = Some(true),
                            _ => bad.push(format!("{n} {other:?}")),
                        },
                    }
                }
                Some((n, face))
            })
            .collect();
        let mut theme = (*self.base_theme).clone();
        bad.extend(theme.apply(&name, &colors, &faces));
        if !bad.is_empty() {
            self.set_message(format!("Theme {name}: not understood: {}", bad.join(", ")), cx);
        }
        self.set_theme(Arc::new(theme), cx);
    }

    /// Runs `f` on every editor: text buffers and the file browser's.
    /// The markup rules for editor `e`'s file, if rendered markup is on
    /// for its extension.
    fn markup_for(&self, e: &Entity<Editor>, cx: &App) -> Option<(Arc<Rules>, Syntax)> {
        let path = e.read(cx).type_path().map(Path::to_path_buf);
        let ext = path.as_deref()?.extension()?.to_str()?.to_ascii_lowercase();
        if !self.render_markup.contains(&ext) {
            return None;
        }
        let (name, syntax) = syntax_name(path.as_deref())?;
        Some((self.markup_rules.get(name)?.clone(), syntax))
    }

    fn refresh_markup(&mut self, cx: &mut Context<Self>) {
        let editors: Vec<Entity<Editor>> = self
            .items
            .iter()
            .filter_map(|it| match it {
                Item::Text(e) => Some(e.clone()),
                Item::Dir(_) | Item::Image(_) => None,
            })
            .collect();
        for e in editors {
            let markup = self.markup_for(&e, cx);
            e.update(cx, |e, cx| e.set_markup(markup, cx));
        }
    }

    fn each_editor(&self, cx: &mut Context<Self>, mut f: impl FnMut(&mut Editor, &mut Context<Editor>)) {
        let editors: Vec<Entity<Editor>> = self
            .items
            .iter()
            .filter_map(|it| match it {
                Item::Text(e) => Some(e.clone()),
                Item::Dir(b) => Some(b.read(cx).editor.clone()),
                Item::Image(_) => None,
            })
            .collect();
        for e in editors {
            e.update(cx, &mut f);
        }
    }

    /// `(fonts TEXT CODE UI SIZE)`: each a list of families (the first
    /// installed one wins) or `default`; SIZE in pixels or #f. Rebuilds the
    /// built-in theme and lays the current colour scheme over it again.
    fn set_fonts(&mut self, args: &[Value], cx: &mut Context<Self>) {
        let names = cx.text_system().all_font_names();
        let mut missing = Vec::new();
        let mut choose = |i: usize, fallback: &[&str]| -> String {
            let wanted: Vec<String> = args
                .get(i)
                .map(|v| v.items().iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            let wanted: Vec<&str> = if wanted.is_empty() || wanted == ["default"] {
                fallback.to_vec()
            } else {
                wanted.iter().map(String::as_str).collect()
            };
            match wanted.iter().find(|w| names.iter().any(|n| n == *w)) {
                Some(w) => w.to_string(),
                None => {
                    missing.push(wanted.join(" / "));
                    crate::pick_font(cx, None, fallback)
                }
            }
        };
        let text = choose(0, crate::FONT_CANDIDATES);
        let code = choose(1, crate::MONO_CANDIDATES);
        let ui = choose(2, &[text.as_str()]);
        let size = args.get(3).and_then(|v| match v {
            Value::Int(i) => Some(*i as f32),
            Value::Float(f) => Some(*f as f32),
            _ => None,
        });
        let size = size.unwrap_or(f32::from(self.style.font_size)).clamp(6.0, 72.0);
        if !missing.is_empty() {
            self.set_message(format!("Fonts not installed: {}", missing.join(", ")), cx);
        }
        self.style.font_size = px(size);
        self.ui_font = ui.into();
        self.base_theme = Arc::new(Theme::light(&text, &code, size));
        let font_size = self.style.font_size;
        self.each_editor(cx, |e, _| e.style.font_size = font_size);
        match self.last_theme.clone() {
            Some(t) => self.load_theme(&t, cx),
            None => self.set_theme(self.base_theme.clone(), cx),
        }
    }

    fn set_theme(&mut self, theme: Arc<Theme>, cx: &mut Context<Self>) {
        self.theme = theme.clone();
        cx.set_global(CurrentTheme(theme.clone()));
        for it in &self.items {
            let e = match it {
                Item::Text(e) => e.clone(),
                Item::Dir(b) => b.read(cx).editor.clone(),
                Item::Image(_) => continue,
            };
            e.update(cx, |e, cx| e.set_theme(theme.clone(), cx));
        }
        if let Some(p) = &self.picker {
            p.picker.update(cx, |p, cx| p.set_theme(theme.clone(), cx));
        }
        cx.notify();
    }

    /// `(dired OP ARGS...)`: changes to the file browser's view.
    fn dired_request(&mut self, args: &[Value], cx: &mut Context<Self>) {
        let Some(b) = self.browser() else { return };
        let op = args.first().and_then(Value::as_str).unwrap_or("");
        let path = |i: usize| args.get(i).and_then(Value::as_str).map(PathBuf::from);
        let flag = |i: usize| args.get(i).is_some_and(Value::truthy);
        b.update(cx, |b, cx| match op {
            "reload" => b.reload(path(1), cx),
            "hidden" => b.set_hidden(flag(1), cx),
            "details" => b.set_details(flag(1), cx),
            "expand" => {
                if let Some(p) = path(1) {
                    b.set_expanded(p, flag(2), cx)
                }
            }
            "select" => {
                let paths: Vec<PathBuf> = args
                    .get(1)
                    .map(|v| v.items().iter().filter_map(Value::as_str).map(PathBuf::from).collect())
                    .unwrap_or_default();
                b.select(&paths, cx)
            }
            "move" => b.move_cursor(args.get(1).and_then(Value::as_int).unwrap_or(0), cx),
            "goto" => {
                if let Some(p) = path(1) {
                    b.goto(&p, cx)
                }
            }
            "rename-start" => b.rename_start(cx),
            "rename-end" => b.rename_end(cx),
            "typeahead-push" => b.typeahead_push(args.get(1).and_then(Value::as_str).unwrap_or(""), cx),
            "typeahead-pop" => b.typeahead_pop(cx),
            "typeahead-clear" => b.typeahead_clear(cx),
            _ => cx.emit(DiredEvent::Message(format!("Unknown dired request {op}"))),
        });
        cx.notify();
    }

    /// `(fs-job ID OP ARGS...)`: file operations on a background thread.
    /// Resumes Scheme with ((done N) (errors (TEXT ...)) (paths (PATH ...))).
    fn fs_job(&mut self, id: i64, args: &[Value], cx: &mut Context<Self>) {
        let op = args.first().and_then(Value::as_str).unwrap_or("").to_string();
        let paths = |i: usize| -> Vec<PathBuf> {
            args.get(i)
                .map(|v| v.items().iter().filter_map(Value::as_str).map(PathBuf::from).collect())
                .unwrap_or_default()
        };
        let pairs: Vec<(PathBuf, PathBuf)> = args
            .get(1)
            .map(|v| {
                v.items()
                    .iter()
                    .filter_map(|p| {
                        let f = p.items();
                        Some((PathBuf::from(f.first()?.as_str()?), PathBuf::from(f.get(1)?.as_str()?)))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let (files, dest) = (paths(1), args.get(2).and_then(Value::as_str).map(PathBuf::from));
        let name = args.get(2).and_then(Value::as_str).unwrap_or("").to_string();
        let dir = args.get(1).and_then(Value::as_str).map(PathBuf::from);
        let job = cx.background_spawn(async move {
            let mut done = Vec::new();
            let mut errors = Vec::new();
            let mut each = |what: &Path, r: std::io::Result<PathBuf>| match r {
                Ok(p) => done.push(p),
                Err(e) => errors.push(format!("{}: {e}", sources::abbreviate(what))),
            };
            match op.as_str() {
                "copy" | "move" => {
                    let Some(dest) = dest else { return (done, vec!["no destination".to_string()]) };
                    for f in &files {
                        let Some(n) = f.file_name() else { continue };
                        let to = dest.join(n);
                        let r = if op == "copy" { fsops::copy_tree(f, &to) } else { fsops::move_path(f, &to) };
                        each(f, r.map(|_| to));
                    }
                }
                "trash" => files.iter().for_each(|f| each(f, fsops::trash(f))),
                "delete" => files.iter().for_each(|f| each(f, fsops::delete(f).map(|_| f.clone()))),
                "rename" => {
                    for (from, to) in &pairs {
                        let r = if to.exists() {
                            Err(std::io::Error::new(
                                std::io::ErrorKind::AlreadyExists,
                                format!("{} exists", to.display()),
                            ))
                        } else {
                            to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::rename(from, to))
                        };
                        each(from, r.map(|_| to.clone()));
                    }
                }
                "create" => match &dir {
                    Some(d) => each(d, fsops::create(d, &name)),
                    None => errors.push("no folder".into()),
                },
                other => errors.push(format!("unknown file operation {other}")),
            }
            (done, errors)
        });
        cx.spawn(async move |this, cx| {
            let (done, errors) = job.await;
            let _ = this.update(cx, |ws, cx| {
                let pair = |k: &str, v: Value| Value::List(vec![Value::sym(k), v]);
                let result = Value::List(vec![
                    pair("done", Value::Int(done.len() as i64)),
                    pair("errors", Value::List(errors.into_iter().map(Value::Str).collect())),
                    pair("paths", Value::List(done.iter().map(|p| path_value(p)).collect())),
                ]);
                ws.send_waited(Value::List(vec![Value::sym("resume"), Value::Int(id), result]), cx);
            });
        })
        .detach();
    }

    /// `(confirm ID MESSAGE DETAIL (BUTTON ...))`: a dialog over the window;
    /// resumes Scheme with the index of the chosen button, #f for the last.
    fn confirm(
        &mut self,
        id: i64,
        (msg, detail): (String, Option<String>),
        mut buttons: Vec<String>,
        careful: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if buttons.is_empty() {
            buttons = vec!["OK".into(), "Cancel".into()];
        }
        let labels: Vec<&str> = buttons.iter().map(String::as_str).collect();
        // The keyboard prompt starts on the last button for this one.
        let level = if careful { PromptLevel::Critical } else { PromptLevel::Warning };
        let answer = window.prompt(level, &msg, detail.as_deref(), &labels, cx);
        let last = buttons.len() - 1;
        cx.spawn_in(window, async move |this, cx| {
            let v = match answer.await {
                Ok(i) if i < last => Value::Int(i as i64),
                _ => Value::Bool(false),
            };
            let _ = this
                .update(cx, |ws, cx| ws.send_waited(Value::List(vec![Value::sym("resume"), Value::Int(id), v]), cx));
        })
        .detach();
    }

    // ----- pickers -------------------------------------------------------------------

    fn open_picker(&mut self, spec: Spec, id: i64, window: &mut Window, cx: &mut Context<Self>) -> Entity<Picker> {
        if let Some(old) = self.picker.as_ref().map(|p| p.id) {
            self.close_picker(false, window, cx);
            self.send_waited(Value::List(vec![Value::sym("resume"), Value::Int(old), Value::Bool(false)]), cx);
        }
        let (theme, style, font) = (self.theme.clone(), self.style.clone(), self.ui_font.clone());
        let picker = cx.new(|cx| Picker::new(spec, theme, style, font, window, cx));
        let sub =
            cx.subscribe_in(&picker, window, |ws, _, ev: &PickerEvent, window, cx| ws.picker_event(ev, window, cx));
        let restore_view = self.active_view_editor(cx).map(|e| {
            let e = e.read(cx);
            (e.buffer.selection().clone(), e.view.scroll)
        });
        self.picker = Some(OpenPicker {
            picker: picker.clone(),
            id,
            restore: (self.active, restore_view),
            pane_key: None,
            pane_gen: 0,
            pane_cache: HashMap::new(),
            _sub: sub,
        });
        self.focus_active(window, cx);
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

    /// Picker results go back to the Scheme `pick` call that opened it.
    #[cfg(test)]
    pub(crate) fn test_cancel_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        assert!(self.picker.is_some());
        self.picker_event(&PickerEvent::Cancel, window, cx);
        assert!(self.picker.is_none());
    }

    fn picker_event(&mut self, ev: &PickerEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.picker.as_ref().map(|p| p.id) else { return };
        let (kind, value) = match ev {
            PickerEvent::Cancel => {
                self.close_picker(true, window, cx);
                ("resume", Value::Bool(false))
            }
            PickerEvent::Input(text) => {
                self.close_picker(false, window, cx);
                ("resume", Value::List(vec![Value::sym("input"), text.trim().into()]))
            }
            PickerEvent::Accept(a) => {
                self.close_picker(false, window, cx);
                ("resume", action_value(a))
            }
            PickerEvent::Preview(a) => ("preview", action_value(a)),
            PickerEvent::Pane(a) => {
                self.show_in_pane(a.clone(), cx);
                return;
            }
        };
        self.send_waited(Value::List(vec![Value::sym(kind), Value::Int(id), value]), cx);
    }

    /// Opens a picker from a Scheme `pick` spec (see `core.scm`).
    fn scheme_picker(&mut self, id: i64, spec: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let mut initial = spec.get_int("initial").map(|i| i.max(0) as usize);
        let dedupe = spec.get("dedupe").is_some_and(|v| v.truthy());
        let mut source = if spec.get("input").is_some_and(|v| v.truthy()) { Source::Input } else { Source::List };
        let mut steps: Vec<Step> = Vec::new();

        if let Some(items) = spec.get_list("items") {
            steps.push(Step::Ready(
                items
                    .iter()
                    .enumerate()
                    .map(|(i, it)| {
                        let f = it.items();
                        Candidate {
                            text: f.first().and_then(Value::as_str).unwrap_or("").to_string(),
                            detail: f.get(1).and_then(Value::as_str).unwrap_or("").to_string(),
                            group: f.get(2).and_then(Value::as_int).unwrap_or(0).max(0) as usize,
                            action: Action::Item(i),
                        }
                    })
                    .collect(),
            ));
        }
        for src in spec.get_list("sources").unwrap_or_default() {
            let f = src.items();
            let int = |i: usize| f.get(i).and_then(Value::as_int);
            let group = |i: usize| int(i).unwrap_or(0).max(0) as usize;
            match f.first().and_then(Value::as_str) {
                Some("recent-files") => {
                    let current = self.active_editor().and_then(|e| e.read(cx).buffer.path().map(Path::to_path_buf));
                    steps.push(Step::Ready(
                        self.recent
                            .files
                            .iter()
                            .filter(|f| Some(*f) != current.as_ref())
                            .map(|f| Candidate {
                                text: sources::abbreviate(f),
                                detail: String::new(),
                                group: 0,
                                action: Action::OpenFile(f.clone()),
                            })
                            .collect(),
                    ));
                }
                Some("recent-dirs") => {
                    let g = group(1);
                    steps.push(Step::Ready(self.recent.dirs().iter().map(|d| dir_candidate(d, g)).collect()));
                }
                Some("zoxide") => steps.push(Step::Zoxide(group(1))),
                Some("dirs") => {
                    // (dirs (PATH ...) [GROUP]): these folders, as given.
                    let g = group(2);
                    let dirs = f.get(1).map(Value::items).unwrap_or_default();
                    steps.push(Step::Ready(
                        dirs.iter().filter_map(Value::as_str).map(|d| dir_candidate(Path::new(d), g)).collect(),
                    ));
                }
                Some("walk") => {
                    let root = PathBuf::from(f.get(1).and_then(Value::as_str).unwrap_or("."));
                    let kind = if f.get(2).and_then(Value::as_str) == Some("dirs") { Kind::Dirs } else { Kind::Files };
                    let limit = int(3).unwrap_or(50_000).max(0) as usize;
                    steps.push(Step::Walk { root, kind, limit, group: group(4) });
                }
                Some("grep") => {
                    // (grep ROOT [literal] [LIMIT])
                    let root = PathBuf::from(f.get(1).and_then(Value::as_str).unwrap_or("."));
                    let rest = f.get(2..).unwrap_or_default();
                    let literal = rest.iter().any(|v| v.as_str() == Some("literal"));
                    let limit = rest.iter().find_map(Value::as_int).map_or(GREP_LIMIT, |n| n.max(1) as usize);
                    source = Source::Grep { root, literal, limit };
                }
                Some("buffer-lines") => {
                    if let Some((cands, near)) = self.buffer_lines(cx) {
                        initial = initial.or(near);
                        steps.push(Step::Ready(cands));
                    }
                }
                Some("buffers") => steps.push(Step::Ready(
                    self.buffer_entries(cx)
                        .into_iter()
                        .enumerate()
                        .map(|(i, (name, detail, modified))| Candidate {
                            text: format!("{}{name}", if modified { "• " } else { "" }),
                            detail,
                            group: 0,
                            action: Action::SwitchBuffer(i),
                        })
                        .collect(),
                )),
                _ => self.set_message(format!("Unknown picker source {src:?}"), cx),
            }
        }

        let spec = Spec {
            prompt: spec.get_str("prompt").unwrap_or_default(),
            mode: if spec.get_str("mode").as_deref() == Some("fuzzy") { Mode::Fuzzy } else { Mode::Orderless },
            scheme: if spec.get_str("scheme").as_deref() == Some("path") { Scheme::Path } else { Scheme::Default },
            source,
            groups: spec
                .get_list("groups")
                .unwrap_or_default()
                .iter()
                .filter_map(|g| g.as_str().map(str::to_string))
                .collect(),
            live_preview: spec.get("live").is_some_and(|v| v.truthy()),
            initial,
            floating: spec.get_str("layout").as_deref() == Some("floating"),
            pane: spec.get_str("preview-style").as_deref() == Some("window"),
            free: spec.get("free").is_some_and(|v| v.truthy()),
            text: spec.get_str("text").unwrap_or_default(),
            go_on: spec.get("go-on").is_some_and(|v| v.truthy()),
        };
        let p = self.open_picker(spec, id, window, cx);
        if steps.iter().all(|s| matches!(s, Step::Ready(_))) {
            // Everything is at hand: fill the list now, no thread.
            p.update(cx, |p, cx| {
                for s in steps {
                    if let Step::Ready(c) = s {
                        p.append(c, cx);
                    }
                }
                p.set_loading(false, cx);
            });
            return;
        }
        Self::feed(&p, cx, move |send| {
            let mut seen = HashSet::new();
            let mut keep =
                |c: &Candidate| !dedupe || target_path(&c.action).is_none_or(|p| seen.insert(p.to_path_buf()));
            for step in steps {
                let ok = match step {
                    Step::Ready(c) => send(c.into_iter().filter(|c| keep(c)).collect()),
                    Step::Zoxide(g) => {
                        send(sources::zoxide_dirs().iter().map(|d| dir_candidate(d, g)).filter(|c| keep(c)).collect())
                    }
                    Step::Walk { root, kind, limit, group } => {
                        let cancel = std::sync::atomic::AtomicBool::new(false);
                        let mut ok = true;
                        sources::walk(&root, kind, limit, &cancel, |batch| {
                            let b: Vec<Candidate> = batch
                                .into_iter()
                                .map(|rel| match kind {
                                    Kind::Dirs => dir_candidate(&root.join(rel), group),
                                    Kind::Files => Candidate {
                                        text: rel.display().to_string(),
                                        detail: String::new(),
                                        group,
                                        action: Action::OpenFile(root.join(rel)),
                                    },
                                })
                                .filter(|c| keep(c))
                                .collect();
                            ok = send(b);
                            ok
                        });
                        ok
                    }
                };
                if !ok {
                    return;
                }
            }
        });
    }

    /// Fills the picker's preview pane with what `action` leads to. Open
    /// buffers are shown from memory; files and folders are read on a
    /// background thread (and kept while the picker is open).
    fn show_in_pane(&mut self, action: Option<Action>, cx: &mut Context<Self>) {
        let Some(op) = self.picker.as_mut() else { return };
        let Some(pane) = op.picker.read(cx).pane.clone() else { return };
        op.pane_gen += 1;
        let generation = op.pane_gen;
        let buffer_of = |e: &Entity<Editor>, cx: &App| {
            let b = &e.read(cx).buffer;
            (b.text().clone(), b.path().map(Path::to_path_buf), b.selection().primary().head)
        };
        let (key, line_or_pos): (String, Target) = match &action {
            None | Some(Action::Item(_)) => {
                op.pane_key = None;
                set_pane(&pane, Buffer::default(), Target::Top, cx);
                return;
            }
            Some(Action::JumpTo(pos)) => (format!("buffer:{}", op.restore.0), Target::Pos(*pos)),
            Some(Action::SwitchBuffer(i)) => (format!("buffer:{i}"), Target::Cursor),
            Some(Action::OpenFile(p)) => (format!("file:{}", p.display()), Target::Top),
            Some(Action::OpenAt(p, l, _)) => (format!("file:{}", p.display()), Target::Line(*l)),
            Some(Action::OpenDir(p)) => (format!("dir:{}", p.display()), Target::Top),
        };
        if op.pane_key.as_deref() == Some(key.as_str()) {
            pane.update(cx, |e, cx| show_target(e, line_or_pos, cx));
            return;
        }
        // An open buffer: from memory, unsaved edits included.
        let open = match &action {
            Some(Action::JumpTo(_)) => self.items.get(op.restore.0),
            Some(Action::SwitchBuffer(i)) => self.items.get(*i),
            Some(Action::OpenFile(p) | Action::OpenAt(p, ..)) => self.items.iter().find(|it| match it {
                Item::Text(e) => e.read(cx).buffer.path() == Some(p.as_path()),
                Item::Dir(_) | Item::Image(_) => false,
            }),
            _ => None,
        };
        let open = open.and_then(|it| match it {
            Item::Text(e) => Some(e.clone()),
            Item::Dir(b) => Some(b.read(cx).editor.clone()),
            Item::Image(_) => None,
        });
        let op = self.picker.as_mut().expect("picker is open");
        if let Some(e) = open {
            let (rope, path, cursor) = buffer_of(&e, cx);
            let target = if matches!(line_or_pos, Target::Cursor) { Target::Pos(cursor) } else { line_or_pos };
            let mut buffer = Buffer::from_text(rope);
            if let Some(p) = path {
                buffer.set_path(p);
            }
            op.pane_key = Some(key);
            set_pane(&pane, buffer, target, cx);
            return;
        }
        let path = match &action {
            Some(Action::OpenFile(p) | Action::OpenAt(p, ..) | Action::OpenDir(p)) => p.clone(),
            _ => return,
        };
        if let Some(t) = op.pane_cache.get(&path) {
            op.pane_key = Some(key);
            set_pane(&pane, Buffer::from_loaded(t.clone(), Some(path)), line_or_pos, cx);
            return;
        }
        let read = cx.background_spawn({
            let path = path.clone();
            async move { preview::load(&path) }
        });
        cx.spawn(async move |this, cx| {
            let content = read.await;
            let _ = this.update(cx, |ws, cx| {
                let Some(op) = ws.picker.as_mut().filter(|op| op.pane_gen == generation) else { return };
                let buffer = match content {
                    Content::File(t) => {
                        if op.pane_cache.len() >= 64 {
                            op.pane_cache.clear();
                        }
                        op.pane_cache.insert(path.clone(), t.clone());
                        Buffer::from_loaded(t, Some(path))
                    }
                    Content::Listing(s) | Content::Note(s) => Buffer::with_text(&s),
                };
                op.pane_key = Some(key);
                set_pane(&pane, buffer, line_or_pos, cx);
            });
        })
        .detach();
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

    /// The non-blank lines of the active buffer, and the entry nearest the
    /// cursor (consult-line starts there).
    fn buffer_lines(&self, cx: &App) -> Option<(Vec<Candidate>, Option<usize>)> {
        let e = self.active_view_editor(cx)?;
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
        let near = cands
            .iter()
            .position(|c| matches!(c.action, Action::JumpTo(p) if rope.char_to_line(p) >= current))
            .or(cands.len().checked_sub(1));
        Some((cands, near))
    }

    /// (name, detail, modified) of every open buffer.
    fn buffer_entries(&self, cx: &App) -> Vec<(String, String, bool)> {
        self.items
            .iter()
            .map(|it| match it {
                Item::Text(e) => {
                    let b = &e.read(cx).buffer;
                    (b.display_name(), b.path().map(sources::abbreviate).unwrap_or_default(), b.is_modified())
                }
                Item::Dir(b) => {
                    let d = &b.read(cx).dir;
                    (
                        format!("{}/", d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                        sources::abbreviate(d),
                        false,
                    )
                }
                Item::Image(v) => {
                    let p = v.read(cx).path();
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    (name, sources::abbreviate(p), false)
                }
            })
            .collect()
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

    pub(crate) fn all_editors(&self) -> Vec<Entity<Editor>> {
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
        if let Some(name) = &self.shell_page
            && self.page(name, cx) == Some(self.active)
        {
            self.hook("shell-confirm-close", vec![name.clone().into(), Value::Bool(false)]);
            return;
        }
        self.close_confirmed(window, cx);
    }

    fn close_confirmed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let i = self.active;
        let editors: Vec<Entity<Editor>> = self.active_editor().cloned().into_iter().collect();
        let same = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let finishes = match (&self.close_window_with, editors.first().and_then(|e| e.read(cx).buffer.path().map(same)))
        {
            (Some(waited), Some(path)) => same(waited) == path,
            _ => false,
        };
        self.confirm_discard(editors, window, cx, move |ws, window, cx| {
            if i >= ws.items.len() {
                return;
            }
            let shell = ws.shell_page.as_ref().is_some_and(|name| ws.page(name, cx) == Some(i));
            // A shell window normally just has the initial scratch and the
            // page. Don't take any other buffers with it on Ctrl+W.
            if finishes || (shell && (0..ws.items.len()).all(|j| i == j || ws.is_scratch(j, cx))) {
                window.remove_window();
                return;
            }
            if shell && let Some(name) = ws.shell_page.take() {
                ws.folders.remove(&name);
                ws.hook("shell-window-closed", vec![Value::Int(ws.window_id() as i64)]);
            }
            if let Item::Text(e) = ws.items.remove(i) {
                ws.shell_closed(&e, cx);
            }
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
        self.saving.insert(editor.entity_id());
        let write = cx.background_spawn({
            let path = path.clone();
            async move { io::save_atomic(&path, &text, bom) }
        });
        self.set_message(format!("Saving {}…", sources::abbreviate(&path)), cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = write.await;
            this.update_in(cx, |ws, _, cx| {
                ws.saving.remove(&editor.entity_id());
                ws.after_save(result, editor, path, revision, cx)
            })
            .ok();
        })
        .detach();
    }

    fn after_save(
        &mut self,
        result: std::io::Result<()>,
        editor: Entity<Editor>,
        path: PathBuf,
        revision: usize,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(()) => {
                editor.update(cx, |e, cx| {
                    e.buffer.mark_saved(revision, path.clone());
                    cx.notify();
                });
                self.note_disk(&editor, cx);
                self.recent.add(&path);
                self.set_message(format!("Saved {}", sources::abbreviate(&path)), cx);
                self.link.send(Value::List(vec![Value::sym("hook"), Value::sym("file-saved"), path_value(&path)]));
            }
            Err(e) => self.set_message(format!("Cannot save {}: {e}", path.display()), cx),
        }
    }

    /// Closes this window (asking about its unsaved changes); Hubert ends
    /// with its last window.
    pub fn quit(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(name) = &self.shell_page {
            self.hook("shell-confirm-close", vec![name.clone().into(), Value::Bool(true)]);
            return;
        }
        self.quit_confirmed(window, cx);
    }

    fn quit_confirmed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editors = self.all_editors();
        self.confirm_discard(editors, window, cx, |_, window, _| window.remove_window());
    }

    /// A built-in status line segment (see `status.rs`); None for names
    /// that are not built in.
    fn segment(&self, name: &str, cx: &App) -> Option<String> {
        let message = || self.message.as_ref().map(|m| m.to_string()).unwrap_or_default();
        match self.items.get(self.active)? {
            Item::Text(e) => {
                let editor = e.read(cx);
                let buffer = &editor.buffer;
                Some(match name {
                    "modified" => if buffer.is_modified() { "•" } else { "" }.into(),
                    "name" => buffer.display_name(),
                    "path" => buffer.path().map_or_else(|| buffer.display_name(), sources::abbreviate),
                    "message" => editor.flash_prompt().unwrap_or_else(message),
                    "position" => {
                        let (line, col) = buffer.cursor_line_col();
                        format!("Ln {}, Col {}", line + 1, col + 1)
                    }
                    "cursors" => {
                        let n = buffer.selection().len();
                        if n > 1 { format!("{n} cursors") } else { String::new() }
                    }
                    "lines" => format!("{} lines", buffer.text().len_lines()),
                    "language" => editor.language.clone().unwrap_or_default(),
                    "line-ending" => match buffer.line_ending() {
                        hubert_core::helix_core::LineEnding::Crlf => "CRLF",
                        _ => "LF",
                    }
                    .into(),
                    "wrap" => if editor.soft_wrap { "Wrap" } else { "" }.into(),
                    "encoding" => if buffer.has_bom() { "UTF-8 BOM" } else { "UTF-8" }.into(),
                    "mode-name" => "Text".into(),
                    "chosen" | "marked" | "entries" | "hidden" => String::new(),
                    _ => return None,
                })
            }
            Item::Dir(b) => {
                let b = b.read(cx);
                Some(match name {
                    "path" => b.title(),
                    "name" => b.dir.file_name().map(|n| format!("{}/", n.to_string_lossy())).unwrap_or("/".into()),
                    "message" => message(),
                    // "marked" is the old name of the segment.
                    "chosen" | "marked" => match b.chosen(cx).len() {
                        0 | 1 => String::new(),
                        n => format!("{n} chosen"),
                    },
                    "entries" => format!("{} entries", b.entry_count()),
                    "hidden" => if b.show_hidden { "dotfiles" } else { "" }.into(),
                    "mode-name" => if b.renaming { "Rename" } else { "Files" }.into(),
                    "modified" | "position" | "cursors" | "lines" | "language" | "line-ending" | "wrap"
                    | "encoding" => String::new(),
                    _ => return None,
                })
            }
            Item::Image(v) => {
                let v = v.read(cx);
                Some(match name {
                    "path" => sources::abbreviate(v.path()),
                    "name" => v.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    "message" => message(),
                    "position" => {
                        let (at, count) = v.place();
                        format!("{}/{count}", at + 1)
                    }
                    "size" => v.dimensions().map(|(w, h)| format!("{w} × {h}")).unwrap_or_default(),
                    "zoom" => v.zoom_percent().map(|z| format!("{z}%")).unwrap_or_default(),
                    "mode-name" => "Image".into(),
                    "modified" | "cursors" | "lines" | "language" | "line-ending" | "wrap" | "encoding" | "chosen"
                    | "marked" | "entries" | "hidden" => String::new(),
                    _ => return None,
                })
            }
        }
    }

    /// `name · project`, or `name` outside a project (and in its top folder).
    fn titled(&self, name: String, folder: Option<&Path>) -> String {
        let Some(folder) = folder else { return name };
        let project = self
            .projects
            .borrow_mut()
            .entry(folder.to_path_buf())
            .or_insert_with(|| {
                let root = folder.ancestors().find(|d| d.join(".git").exists())?;
                Some(root.file_name()?.to_string_lossy().into_owned())
            })
            .clone();
        match project {
            Some(p) if format!("{p}/") != name => format!("{name} · {p}"),
            _ => name,
        }
    }

    /// The window title, the status line's left and right texts, and the
    /// running head.
    fn status(&self, cx: &App) -> (String, String, String, String) {
        // The title names the buffer, then its project: Gliver's tabs are
        // narrow, and the buffer is what tells them apart.
        let (context, title) = match self.items.get(self.active) {
            Some(Item::Text(e)) => {
                let b = &e.read(cx).buffer;
                let name = format!("{}{}", if b.is_modified() { "• " } else { "" }, b.display_name());
                ("text", self.titled(name, b.path().and_then(Path::parent)))
            }
            Some(Item::Dir(b)) => {
                let dir = &b.read(cx).dir;
                let name = dir.file_name().map_or("/".into(), |n| format!("{}/", n.to_string_lossy()));
                let name = if Some(dir.as_path()) == std::env::home_dir().as_deref() { "~".into() } else { name };
                ("dired", self.titled(name, Some(dir)))
            }
            Some(Item::Image(v)) => {
                let p = v.read(cx).path();
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                ("image", self.titled(name, p.parent()))
            }
            None => return ("Hubert".into(), String::new(), String::new(), String::new()),
        };
        let named = |n: &str| self.segment(n, cx);
        let (left, right) = self.status_line.render(context, &named);
        let (head, _) = self.status_line.render(&format!("head:{context}"), &named);
        (title, left, right, head)
    }
}

/// Where the preview pane puts its highlight.
#[derive(Clone, Copy)]
enum Target {
    /// The start, nothing highlighted (a whole file or folder).
    Top,
    Line(usize),
    Pos(usize),
    /// The buffer's own cursor (resolved before reaching the pane).
    Cursor,
}

/// Markup rules from Scheme: `((regex opaque (action ...)) ...)`, where an
/// action is `hide`, a replacement string, `(face name)`, `math`,
/// `display-math`, `latex`, `display-latex`, `image` or `#f`. Returns the
/// rules and the errors of those that did not parse.
pub(crate) fn parse_rules(v: Option<&Value>) -> (Rules, Vec<String>) {
    let mut rules = Rules::default();
    let mut bad = Vec::new();
    for r in v.map(Value::items).unwrap_or_default() {
        let items = r.items();
        let Some(pattern) = items.first().and_then(Value::as_str) else {
            bad.push(format!("{r:?}"));
            continue;
        };
        let opaque = items.get(1).is_some_and(|v| *v != Value::Bool(false));
        let actions = items
            .get(2)
            .map(Value::items)
            .unwrap_or_default()
            .iter()
            .map(|a| match a {
                Value::Str(t) => Some(MarkupAction::Replace(t.clone())),
                Value::List(xs) if xs.first() == Some(&Value::sym("face")) => {
                    xs.get(1).and_then(Value::as_str).map(|n| MarkupAction::Face(n.to_string()))
                }
                Value::Sym(s) => match s.as_str() {
                    "hide" => Some(MarkupAction::Hide),
                    "math" => Some(MarkupAction::Math { display: false, latex: false }),
                    "display-math" => Some(MarkupAction::Math { display: true, latex: false }),
                    "latex" => Some(MarkupAction::Math { display: false, latex: true }),
                    "display-latex" => Some(MarkupAction::Math { display: true, latex: true }),
                    "image" => Some(MarkupAction::Image),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        match Rule::new(pattern, actions, opaque) {
            Ok(rule) => rules.rules.push(rule),
            Err(e) => bad.push(format!("{pattern}: {e}")),
        }
    }
    (rules, bad)
}

/// The syntax name of a file for rendered markup and filling.
fn syntax_name(path: Option<&Path>) -> Option<(&'static str, Syntax)> {
    let ext = path?.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "md" | "markdown" => Some(("markdown", Syntax::Markdown)),
        "org" => Some(("org", Syntax::Org)),
        _ => None,
    }
}

/// Turns auto-fill on for `e` if its file's extension is in the rule.
fn apply_auto_fill(e: &mut Editor, rule: Option<&(usize, Vec<String>)>) {
    let ext = e.buffer.path().and_then(|p| p.extension()).and_then(|x| x.to_str()).map(str::to_ascii_lowercase);
    e.auto_fill = match (rule, ext) {
        (Some((width, exts)), Some(ext)) if exts.iter().any(|x| x.eq_ignore_ascii_case(&ext)) => {
            let syntax = match ext.as_str() {
                "md" | "markdown" => Syntax::Markdown,
                "org" => Syntax::Org,
                _ => Syntax::Text,
            };
            Some((*width, syntax))
        }
        _ => None,
    };
}

/// The drawing at the top of `e`'s page, if its file's extension has one.
/// Buffers without a file (the agent's page, the REPL) have none.
fn drawing_for(e: &Editor, drawing: Option<&(PathBuf, Vec<String>)>) -> Option<PathBuf> {
    let (path, exts) = drawing?;
    let ext = e.buffer.path()?.extension()?.to_str()?;
    exts.iter().any(|x| x.eq_ignore_ascii_case(ext)).then(|| path.clone())
}

/// The drawing at the top of folders ("/" among the extensions).
fn folder_drawing(drawing: Option<&(PathBuf, Vec<String>)>) -> Option<PathBuf> {
    let (path, exts) = drawing?;
    exts.iter().any(|x| x == "/").then(|| path.clone())
}

/// The place from Scheme's (line col line col ...).
fn place_range(v: &Value) -> Option<((usize, usize), (usize, usize))> {
    let at = |i: usize| Some(v.items().get(i)?.as_int()?.max(0) as usize);
    Some(((at(0)?, at(1)?), (at(2)?, at(3)?)))
}

fn path_value(p: &Path) -> Value {
    Value::Str(p.display().to_string())
}

fn set_pane(pane: &Entity<Editor>, buffer: Buffer, target: Target, cx: &mut App) {
    pane.update(cx, |e, cx| {
        let mut buffer = buffer;
        buffer.set_read_only(true);
        e.set_buffer(buffer, cx);
        show_target(e, target, cx);
    });
}

/// Highlights the target's line and scrolls it into the upper third.
fn show_target(e: &mut Editor, target: Target, cx: &mut Context<Editor>) {
    let rope = e.buffer.text().clone();
    let line = match target {
        Target::Top => {
            e.buffer.set_selection(Selection::point(0));
            e.view.scroll = ScrollAnchor::default();
            cx.notify();
            return;
        }
        Target::Line(l) => l.min(rope.len_lines().saturating_sub(1)),
        Target::Pos(p) => rope.char_to_line(p.min(rope.len_chars())),
        Target::Cursor => 0,
    };
    let start = rope.line_to_char(line);
    let end = hubert_core::helix_core::line_ending::line_end_char_index(&rope.slice(..), line);
    e.buffer.set_selection(if end > start { Selection::single(start, end) } else { Selection::point(start) });
    let rows = (e.view.viewport_height() / e.style.row_height()) as usize;
    let back = if rows > 0 { rows / 3 } else { 5 };
    e.view.scroll = ScrollAnchor { line: line.saturating_sub(back), offset: 0.0 };
    cx.notify();
}

impl Focusable for Workspace {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.item_focus(self.active, cx).expect("workspace has an item")
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, left, right, head) = self.status(cx);
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        self.tell_current(cx);
        self.note_place(cx);
        let ui = self.theme.ui;
        let picker = self.picker.as_ref().map(|p| p.picker.clone());
        let is_floating = picker.as_ref().is_some_and(|p| p.read(cx).floating());
        let (docked, floating) = if is_floating { (None, picker) } else { (picker, None) };
        let main = match self.items.get(self.active) {
            Some(Item::Text(e)) => e.clone().into_any_element(),
            Some(Item::Dir(b)) => b.clone().into_any_element(),
            Some(Item::Image(v)) => v.clone().into_any_element(),
            None => div().into_any_element(),
        };
        div()
            .key_context("Workspace")
            .on_action(cx.listener(Self::open_dialog))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::quit))
            .on_action(cx.listener(Self::close_buffer))
            .on_action(cx.listener(Self::toggle_wrap))
            .on_action(cx.listener(|ws, _: &JumpBack, w, cx| ws.jump(true, w, cx)))
            .on_action(cx.listener(|ws, _: &JumpForward, w, cx| ws.jump(false, w, cx)))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .font_family(self.ui_font.clone())
            .bg(hsla(self.theme.background))
            .when(self.status_style == StatusStyle::RunningHead, |d| {
                // Like a paper's page header: small, quiet, centred.
                d.child(
                    div()
                        .flex()
                        .justify_center()
                        .pt_2()
                        .h(px(30.))
                        .text_size(px(12.5))
                        .text_color(hsla(ui.dimmed))
                        .child(div().truncate().child(head)),
                )
            })
            .child(div().flex_1().min_h_0().child(main))
            .when_some(docked, |d, p| d.child(p))
            .when(self.status_style != StatusStyle::Bar, |d| {
                // Messages pass through the bottom margin.
                d.child(
                    div()
                        .flex()
                        .justify_center()
                        .h(px(28.))
                        .text_size(px(12.5))
                        .text_color(hsla(ui.dimmed))
                        .child(div().truncate().child(self.message.clone().unwrap_or_default())),
                )
            })
            .when(self.status_style == StatusStyle::Bar, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .gap_4()
                        .px_3()
                        .py_1()
                        .text_size(px(12.5))
                        .bg(hsla(ui.status))
                        .text_color(hsla(ui.status_text))
                        .border_t_1()
                        .border_color(hsla(ui.status_border))
                        .child(div().truncate().child(left))
                        .child(div().flex_none().child(right)),
                )
            })
            .when_some(floating, |d, p| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .bg(hsla(ui.overlay))
                        .flex()
                        .flex_col()
                        .items_center()
                        .pt(px(56.))
                        .child(p),
                )
            })
    }
}

/// How often buffers are checked against their files.
/// How long a text stays the same before `text-changed` runs.
const EDIT_REST: std::time::Duration = std::time::Duration::from_millis(400);
const DISK_CHECK: std::time::Duration = std::time::Duration::from_secs(1);
/// Every this many checks, modified buffers are copied for recovery.
const RECOVER_TICKS: u32 = (crate::recover::EVERY.as_millis() / DISK_CHECK.as_millis()) as u32;

/// A file as last seen: modified time and length.
type DiskStamp = (std::time::SystemTime, u64);

fn disk_stamp(path: &Path) -> Option<DiskStamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Every line a cursor or selection is on, once and in order, as
/// `(line text)`: what a page's command acts on when several are chosen.
fn cursor_lines(b: &hubert_core::Buffer) -> Vec<Value> {
    let text = b.text();
    let mut lines: Vec<usize> = Vec::new();
    for r in b.selection().iter() {
        let first = text.char_to_line(r.from());
        let last = text.char_to_line(r.to());
        // A selection ending at a line start (Ctrl+L) leaves that line out.
        let last = if last > first && r.to() == text.line_to_char(last) { last - 1 } else { last };
        lines.extend(first..=last);
    }
    lines.sort_unstable();
    lines.dedup();
    lines
        .into_iter()
        .map(|l| {
            let t = text.line(l).to_string();
            Value::List(vec![l.into(), t.trim_end_matches(['\n', '\r']).into()])
        })
        .collect()
}
