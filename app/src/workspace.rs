//! The window content: one editor and a status line. Owns file commands
//! (open, save, save as, quit). File IO runs on the background executor,
//! so the window keeps painting while the disk works.

use std::path::PathBuf;

use gpui::{
    App, Context, Entity, FocusHandle, Focusable, PathPromptOptions, PromptLevel, SharedString, Window, actions, div,
    prelude::*, px, rgb,
};
use hubert_core::{Buffer, io};
use hubert_render::editor::Editor;

actions!(hubert, [Open, Save, SaveAs, Quit]);

pub fn bindings() -> Vec<gpui::KeyBinding> {
    use gpui::KeyBinding as K;
    let c = Some("Workspace");
    vec![
        K::new("ctrl-o", Open, c),
        K::new("ctrl-s", Save, c),
        K::new("ctrl-shift-s", SaveAs, c),
        K::new("ctrl-q", Quit, c),
    ]
}

/// Callback run once after the first file finished loading.
pub type OnLoaded = Box<dyn FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

pub struct Workspace {
    pub editor: Entity<Editor>,
    message: Option<SharedString>,
    title: String,
    ui_font: SharedString,
    /// Called once after the first file finished loading (benchmark hook).
    pub on_loaded: Option<OnLoaded>,
}

impl Workspace {
    pub fn new(editor: Entity<Editor>, ui_font: SharedString, cx: &mut Context<Self>) -> Self {
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        Self { editor, message: None, title: String::new(), ui_font, on_loaded: None }
    }

    fn set_message(&mut self, msg: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.message = Some(msg.into());
        cx.notify();
    }

    pub fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.set_message(format!("Opening {}…", path.display()), cx);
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
                    ws.editor.update(cx, |e, cx| e.set_buffer(Buffer::from_loaded(text, Some(path.clone())), cx));
                    ws.set_message(
                        format!("Opened {} ({lines} lines, {:.0} ms)", path.display(), took.as_secs_f64() * 1e3),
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

    /// Runs `then` after the user agreed to drop unsaved changes (or
    /// immediately if there are none).
    fn confirm_discard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) {
        if !self.editor.read(cx).buffer.is_modified() {
            then(self, window, cx);
            return;
        }
        let name = self.editor.read(cx).buffer.display_name();
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("{name} has unsaved changes."),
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

    fn open(&mut self, _: &Open, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_discard(window, cx, |_, window, cx| {
            let paths = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Open".into()),
            });
            cx.spawn_in(window, async move |this, cx| {
                let result = paths.await;
                this.update_in(cx, |ws, window, cx| match result {
                    Ok(Ok(Some(mut paths))) if !paths.is_empty() => ws.open_path(paths.remove(0), window, cx),
                    Ok(Err(e)) => ws.set_message(format!("File dialog unavailable: {e}"), cx),
                    _ => {}
                })
                .ok();
            })
            .detach();
        });
    }

    fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        match self.editor.read(cx).buffer.path().map(|p| p.to_path_buf()) {
            Some(path) => self.save_to(path, window, cx),
            None => self.save_as(&SaveAs, window, cx),
        }
    }

    fn save_as(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        let buffer = &self.editor.read(cx).buffer;
        let dir = buffer
            .path()
            .and_then(|p| p.parent())
            .map(|p| p.to_path_buf())
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let name = buffer.path().map(|_| buffer.display_name());
        let rx = cx.prompt_for_new_path(&dir, name.as_deref());
        cx.spawn_in(window, async move |this, cx| {
            let result = rx.await;
            this.update_in(cx, |ws, window, cx| match result {
                Ok(Ok(Some(path))) => ws.save_to(path, window, cx),
                Ok(Err(e)) => ws.set_message(format!("File dialog unavailable: {e}"), cx),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn save_to(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let (text, bom, revision) = self.editor.update(cx, |e, _| e.buffer.begin_save());
        let write = cx.background_spawn({
            let path = path.clone();
            async move { io::save_atomic(&path, &text, bom) }
        });
        self.set_message(format!("Saving {}…", path.display()), cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = write.await;
            this.update_in(cx, |ws, _, cx| match result {
                Ok(()) => {
                    ws.editor.update(cx, |e, cx| {
                        e.buffer.mark_saved(revision, path.clone());
                        cx.notify();
                    });
                    ws.set_message(format!("Saved {}", path.display()), cx);
                }
                Err(e) => ws.set_message(format!("Cannot save {}: {e}", path.display()), cx),
            })
            .ok();
        })
        .detach();
    }

    pub fn quit(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_discard(window, cx, |_, _, cx| cx.quit());
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.read(cx).focus_handle(cx)
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = self.editor.read(cx);
        let buffer = &editor.buffer;
        let modified = buffer.is_modified();
        let name = buffer.display_name();
        let title = format!("{}{name} — Hubert", if modified { "• " } else { "" });
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        let (line, col) = buffer.cursor_line_col();
        let sel = buffer.selection();
        let right = format!(
            "Ln {}, Col {}{}   {} lines   {}{}   UTF-8{}",
            line + 1,
            col + 1,
            if sel.len() > 1 { format!("   {} cursors", sel.len()) } else { String::new() },
            buffer.text().len_lines(),
            match buffer.line_ending() {
                hubert_core::helix_core::LineEnding::Crlf => "CRLF",
                _ => "LF",
            },
            if editor.soft_wrap { "   Wrap" } else { "" },
            if buffer.has_bom() { " BOM" } else { "" },
        );
        let left =
            format!("{}{}", if modified { "• " } else { "" }, buffer.path().map_or(name, |p| p.display().to_string()));

        div()
            .key_context("Workspace")
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::quit))
            .size_full()
            .flex()
            .flex_col()
            .font_family(self.ui_font.clone())
            .child(div().flex_1().min_h_0().child(self.editor.clone()))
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
