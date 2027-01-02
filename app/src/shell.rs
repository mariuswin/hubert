//! The shell pages' side of the window: puts what a [`Pty`] says on its
//! page, and sends keys to a program that reads them one by one. What the
//! pages do is in `scheme/hubert/shell.scm`.
//!
//! Requests from Scheme: `(shell-start ID PAGE FOLDER LINES PROGRAM ARG
//! ...)`, `(shell-command ID LINE RECORD ...)`, `(shell-send ID TEXT)`,
//! `(shell-signal ID NAME)`, `(shell-attach ID TERMINAL)` (the terminal
//! program to show the held program in, or #f: end it), `(shell-stop ID)`.
//! Hooks: `shell-event ID NAME DATA` and `process-exit ID CODE`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt;
use gpui::{Context, Entity, Keystroke, Task};
use hubert_core::Selection;
use hubert_core::style::{OWNER_OUTPUT, StyledRange};
use hubert_guile::Value;
use hubert_render::editor::Editor;

use crate::keys::{Focus, Lookup};
use crate::pty::{Input, News, Pty};
use crate::workspace::Workspace;

pub struct Shell {
    page: String,
    pty: Pty,
    input: Input,
    /// How many lines the page keeps.
    lines: usize,
    /// Where the output of the last command starts on the page.
    output_from: usize,
    /// How far the program's cursor is from the end of the output.
    cursor_back: usize,
    _task: Task<()>,
}

/// Output reaches the page at most this often.
const FRAME: Duration = Duration::from_millis(12);

/// The size before the page was drawn once.
const FIRST_SIZE: (usize, usize) = (30, 100);

/// The file Bash reads at its start (`scheme/hubert/shell.bash`), written
/// where only you can.
pub fn script() -> std::io::Result<PathBuf> {
    let text = include_str!("../../scheme/hubert/shell.bash");
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let path = dir.join("hubert-shell.bash");
    if std::fs::read_to_string(&path).ok().as_deref() != Some(text) {
        std::fs::write(&path, text)?;
    }
    Ok(path)
}

/// What a terminal sends for `ks`; None if the key stays Hubert's. Text
/// comes through the input method instead.
fn key_bytes(ks: &Keystroke, application: bool) -> Option<String> {
    let m = &ks.modifiers;
    if m.alt || m.platform {
        return None;
    }
    if m.control {
        let c = ks.key.chars().next().filter(|c| ks.key.len() == 1 && c.is_ascii_lowercase())?;
        // Paste, save, open and quit stay Hubert's; so does Ctrl+Shift.
        return (!m.shift && !"vsoq".contains(c)).then(|| ((c as u8 - b'a' + 1) as char).to_string());
    }
    let arrow = |c: char| Some(format!("\x1b{}{c}", if application { 'O' } else { '[' }));
    match (ks.key.as_str(), m.shift) {
        ("tab", true) => Some("\x1b[Z".into()),
        ("enter", _) => Some("\r".into()),
        ("backspace", _) => Some("\x7f".into()),
        (_, true) => None,
        ("tab", _) => Some("\t".into()),
        ("escape", _) => Some("\x1b".into()),
        ("delete", _) => Some("\x1b[3~".into()),
        ("up", _) => arrow('A'),
        ("down", _) => arrow('B'),
        ("right", _) => arrow('C'),
        ("left", _) => arrow('D'),
        ("home", _) => arrow('H'),
        ("end", _) => arrow('F'),
        _ => None,
    }
}

impl Workspace {
    /// The shell of the page `e` shows.
    fn shell_of(&self, e: &Entity<Editor>, cx: &Context<Self>) -> Option<i64> {
        let b = &e.read(cx).buffer;
        let name = b.name().filter(|_| b.path().is_none())?;
        self.shells.iter().find(|(_, s)| s.page == name).map(|(id, _)| *id)
    }

    /// The shell of the page you look at, if its program gets the keys.
    fn shell_with_keys(&self, cx: &Context<Self>) -> Option<(i64, Entity<Editor>)> {
        let e = self.active_editor()?.clone();
        let id = self.shell_of(&e, cx)?;
        (self.shells[&id].input != Input::Line).then_some((id, e))
    }

    /// Sends a key to the program on the page, if it takes keys. True if
    /// it did.
    pub(crate) fn shell_key(&mut self, ks: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some((id, e)) = self.shell_with_keys(cx) else { return false };
        let shell = &self.shells[&id];
        let m = &ks.modifiers;
        let paste = (m.control && !m.shift && !m.alt && ks.key == "v") || (m.shift && ks.key == "insert");
        if paste {
            if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                shell.pty.paste(&text);
            }
            return true;
        }
        // Ctrl+C with a selection copies, as everywhere.
        if m.control && ks.key == "c" && !e.read(cx).buffer.selection().primary().is_empty() {
            return false;
        }
        let Some(bytes) = key_bytes(ks, shell.pty.application_keys()) else { return false };
        shell.pty.send(bytes);
        self.to_program_cursor(id, &e, cx);
        true
    }

    /// Text typed on a page that cannot be edited now: for the program, if
    /// it takes keys.
    pub(crate) fn shell_typed(&mut self, e: &Entity<Editor>, text: &str, cx: &mut Context<Self>) {
        if let Some(id) = self.shell_of(e, cx).filter(|id| self.shells[id].input != Input::Line) {
            self.shells[&id].pty.send(text);
            self.to_program_cursor(id, e, cx);
        }
    }

    /// Typing goes where the program's cursor is, so the page's goes there.
    fn to_program_cursor(&self, id: i64, e: &Entity<Editor>, cx: &mut Context<Self>) {
        let back = self.shells[&id].cursor_back;
        e.update(cx, |e, cx| {
            let at = e.buffer.protected().unwrap_or(0).saturating_sub(back);
            if e.buffer.selection().primary().head != at {
                e.buffer.set_selection(Selection::point(at));
                e.moved(cx);
            }
        });
    }

    pub(crate) fn shell_resized(&mut self, e: &Entity<Editor>, cx: &mut Context<Self>) {
        if let Some(id) = self.shell_of(e, cx) {
            self.shells[&id].pty.resize(e.read(cx).grid());
        }
    }

    /// The page is closed: so is its terminal.
    pub(crate) fn shell_closed(&mut self, e: &Entity<Editor>, cx: &mut Context<Self>) {
        if let Some(id) = self.shell_of(e, cx) {
            self.stop_shell(id, None, cx);
        }
    }

    /// Before text that is not the shell's goes on page `name`: what the
    /// shell wrote so far is on it, and what it writes next comes after.
    pub(crate) fn settle_shell(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(id) = self.shells.iter().find(|(_, s)| s.page == name).map(|(id, _)| *id) else { return };
        self.take_output(id, cx);
        if let Some(s) = self.shells.get(&id) {
            s.pty.restart();
        }
    }

    /// What the last command wrote.
    pub(crate) fn shell_output(&self, id: i64, cx: &gpui::App) -> Option<String> {
        let s = self.shells.get(&id)?;
        let e = self.page_editor(&s.page, cx)?;
        let b = &e.read(cx).buffer;
        let end = b.protected()?;
        Some(b.text().slice(s.output_from.min(end)..end).to_string())
    }

    /// Puts what the shell `id` wrote on its page, and passes its news on.
    fn take_output(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(shell) = self.shells.get_mut(&id) else { return };
        let (update, news) = shell.pty.take();
        let page = shell.page.clone();
        let i = self.output_buffer(&page, cx);
        let Some(crate::workspace::Item::Text(e)) = self.items.get(i) else { return };
        let e = e.clone();
        let Some(shell) = self.shells.get_mut(&id) else { return };
        let keys = shell.input != Input::Line;
        if update.clear || update.back > 0 || !update.text.is_empty() || update.cursor_back != shell.cursor_back {
            e.update(cx, |e, cx| {
                // The page's cursor stays with the program's while keys go
                // there, unless you are looking at something above.
                let b = &e.buffer;
                let at = b.protected().unwrap_or(0).saturating_sub(shell.cursor_back);
                let with_program = keys && b.selection().primary().is_empty() && b.selection().primary().head >= at;
                e.change_output(cx, |b| {
                    if update.clear {
                        let to = b.protected().unwrap_or(0).saturating_sub(update.back);
                        b.change_generated(0, to, "");
                        shell.output_from = 0;
                    }
                    b.replace_generated(update.back, &update.text);
                    let end = b.protected().unwrap_or(0);
                    let start = end - update.text.chars().count();
                    if !update.styles.is_empty() {
                        b.styles.add(update.styles.iter().map(|&(from, to, face)| StyledRange {
                            start: start + from,
                            end: start + to,
                            face,
                            priority: 0,
                            owner: OWNER_OUTPUT,
                        }));
                    }
                    shell.output_from = shell.output_from.min(start);
                    let dropped = b.trim_generated(shell.lines);
                    shell.output_from = shell.output_from.saturating_sub(end - b.protected().unwrap_or(0));
                    if with_program {
                        let at = b.protected().unwrap_or(0).saturating_sub(update.cursor_back);
                        b.set_selection(Selection::point(at));
                    }
                    dropped
                });
            });
            shell.cursor_back = update.cursor_back;
        }
        for n in news {
            self.shell_news(id, n, &e, cx);
        }
    }

    fn shell_news(&mut self, id: i64, news: News, e: &Entity<Editor>, cx: &mut Context<Self>) {
        let tell = |name: &str, data: String| {
            self.hook("shell-event", vec![Value::Int(id), Value::sym(name), Value::Str(data)]);
        };
        match news {
            News::Shell(name, data) => {
                if name != "ready" {
                    tell(&name, data);
                }
            }
            News::FullScreen(program) => tell("full-screen", program),
            News::FullScreenEnd => tell("full-screen-end", String::new()),
            News::Input(input, program) => {
                tell(
                    match input {
                        Input::Line => "line",
                        Input::Keys => "keys",
                        Input::Secret => "secret",
                    },
                    program,
                );
                let Some(shell) = self.shells.get_mut(&id) else { return };
                shell.input = input;
                let typed = e.update(cx, |e, cx| {
                    let mut typed = String::new();
                    // Typed ahead: a program that reads keys gets it. A
                    // question for a password does not (nor in a terminal).
                    if input == Input::Keys {
                        typed = e.buffer.input().map_or_else(String::new, |(t, _)| t);
                        if !typed.is_empty() {
                            e.change_input("", 0, cx);
                        }
                    }
                    // Not on the page, whatever way it is typed: see
                    // `shell_typed`.
                    e.buffer.set_read_only(input != Input::Line);
                    cx.notify();
                    typed
                });
                if !typed.is_empty() {
                    shell.pty.send(typed);
                }
                if input != Input::Line {
                    self.to_program_cursor(id, e, cx);
                }
            }
            News::Exit(code) => self.stop_shell(id, code, cx),
        }
    }

    fn stop_shell(&mut self, id: i64, code: Option<i32>, cx: &mut Context<Self>) {
        let Some(shell) = self.shells.remove(&id) else { return };
        if let Some(e) = self.page_editor(&shell.page, cx) {
            e.update(cx, |e, _| e.buffer.set_read_only(false));
        }
        self.hook("process-exit", vec![Value::Int(id), code.map_or(Value::Bool(false), |c| Value::Int(c.into()))]);
    }

    /// Runs what Enter runs on the page (Ctrl+click), if it is not text.
    pub(crate) fn follow(&mut self, e: &Entity<Editor>, cx: &mut Context<Self>) {
        let b = &e.read(cx).buffer;
        let Some(name) = b.name().filter(|_| b.path().is_none()).map(str::to_string) else { return };
        if let Lookup::Bound(b) = self.link.keymaps().lookup(Focus::Text, Some(&name), &["Enter".into()])
            && !b.builtin
        {
            self.send_waited(Value::List(vec![Value::sym("command"), Value::sym(b.command)]), cx);
        }
    }

    pub(crate) fn shell_request(&mut self, items: &[Value], cx: &mut Context<Self>) {
        let str_arg = |i: usize| items.get(i).and_then(Value::as_str).map(str::to_string);
        let strings =
            |i: usize| -> Vec<String> { items.iter().skip(i).filter_map(Value::as_str).map(str::to_string).collect() };
        let (Some(kind), Some(id)) = (str_arg(0), items.get(1).and_then(Value::as_int)) else { return };
        if kind == "shell-start" {
            let (Some(page), Some(folder)) = (str_arg(2), str_arg(3)) else { return };
            let lines = items.get(4).and_then(Value::as_int).map_or(100_000, |n| n.max(100) as usize);
            self.start_shell(id, page, Path::new(&folder), lines, &strings(5), cx);
            return;
        }
        let Some(shell) = self.shells.get(&id) else { return };
        match kind.as_str() {
            "shell-command" => shell.pty.command(str_arg(2).as_deref(), &strings(3)),
            "shell-send" => shell.pty.send(str_arg(2).unwrap_or_default()),
            "shell-signal" => shell.pty.signal(match str_arg(2).as_deref() {
                Some("KILL") => libc::SIGKILL,
                Some("TERM") => libc::SIGTERM,
                Some("HUP") => libc::SIGHUP,
                _ => libc::SIGINT,
            }),
            "shell-attach" => match str_arg(2) {
                Some(terminal) => {
                    if let Err(e) = attach(&shell.pty, &terminal) {
                        self.set_message(format!("{terminal}: {e}"), cx);
                    }
                }
                None => shell.pty.let_go(),
            },
            "shell-stop" => self.stop_shell(id, None, cx),
            _ => self.set_message(format!("Unknown request {kind}"), cx),
        }
    }

    fn start_shell(
        &mut self,
        id: i64,
        page: String,
        folder: &Path,
        lines: usize,
        argv: &[String],
        cx: &mut Context<Self>,
    ) {
        self.shell_page = Some(page.clone());
        let i = self.output_buffer(&page, cx);
        let Some(crate::workspace::Item::Text(e)) = self.items.get(i) else { return };
        let e = e.clone();
        let (size, output_from) = e.update(cx, |e, cx| {
            e.set_terminal(cx);
            let end = e.buffer.text().len_chars();
            e.buffer.set_read_only(false);
            e.buffer.set_protected(Some(end));
            (if e.grid().0 > 1 { e.grid() } else { FIRST_SIZE }, end)
        });
        match Pty::start(argv, folder, size, lines) {
            Ok((pty, mut told)) => {
                let task = cx.spawn(async move |this, cx| {
                    while told.next().await.is_some() {
                        if this.update(cx, |ws, cx| ws.take_output(id, cx)).is_err() {
                            break;
                        }
                        cx.background_executor().timer(FRAME).await;
                    }
                });
                let shell = Shell { page, pty, input: Input::Line, lines, output_from, cursor_back: 0, _task: task };
                self.shells.insert(id, shell);
            }
            Err(e) => {
                self.set_message(e, cx);
                self.hook("process-exit", vec![Value::Int(id), Value::Bool(false)]);
            }
        }
    }

    /// The output of a command begins at the end of what is on the page.
    pub(crate) fn shell_output_starts(&mut self, name: &str, cx: &mut Context<Self>) {
        let end = self.page_editor(name, cx).and_then(|e| e.read(cx).buffer.protected());
        if let (Some(end), Some(s)) = (end, self.shells.values_mut().find(|s| s.page == name)) {
            s.output_from = end;
        }
    }
}

/// Opens `terminal` (a shell command that takes `-e PROGRAM ARG ...`) with
/// the program that waits for a whole screen.
fn attach(pty: &Pty, terminal: &str) -> std::io::Result<()> {
    let socket = pty.attach()?;
    let mut child = std::process::Command::new("sh")
        .args(["-c", &format!("exec {terminal} -e \"$@\""), "sh"])
        .arg(std::env::current_exe()?)
        .arg("--terminal")
        .arg(socket)
        .stdin(std::process::Stdio::null())
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_as_a_terminal_sends_them() {
        let key = |s: &'static str, app| key_bytes(&Keystroke::parse(s).unwrap(), app);
        assert_eq!(key("up", false).as_deref(), Some("\x1b[A"));
        assert_eq!(key("up", true).as_deref(), Some("\x1bOA"));
        assert_eq!(key("ctrl-r", false).as_deref(), Some("\x12"));
        assert_eq!(key("enter", false).as_deref(), Some("\r"));
        assert_eq!(key("shift-tab", false).as_deref(), Some("\x1b[Z"));
        // Hubert's own, and text.
        for k in ["alt-s", "ctrl-shift-p", "ctrl-v", "pageup", "shift-up", "a", "f8"] {
            assert_eq!(key(k, false), None, "{k}");
        }
    }
}
