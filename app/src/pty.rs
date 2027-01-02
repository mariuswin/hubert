//! A shell on a pseudo-terminal, for a shell page.
//!
//! A thread reads what the shell and its programs write into a
//! [`Terminal`] and tells the window, which takes the changes about once a
//! frame; however fast a program writes, the page gets one edit per frame
//! and nothing piles up. Commands go to the shell on a pipe of their own
//! (descriptor 9), so they may be long, have several lines and never reach
//! a program as input; the shell is told to read one by a line on the
//! terminal, which the page does not show.
//!
//! How the terminal is set says what typing means ([`Input`]): normally a
//! line is written on the page and sent with Enter; a program that turned
//! the echo off (a password) or reads single keys gets the keys as they
//! are pressed, and the page never sees them.
//!
//! A program that wants the whole screen is held where it asks for it.
//! [`Pty::attach`] then connects a terminal program (`hubert --terminal
//! SOCKET` in it, [`relay`]) to it until it is done; it is the same
//! running program, not a second one.

use std::collections::VecDeque;
use std::ffi::CStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use hubert_core::terminal::{Event, Terminal, Update};

/// Where the shell reads its commands.
const COMMANDS_FD: RawFd = 9;

/// What typing means to the program that runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// A line, written on the page and sent with Enter.
    Line,
    /// Every key goes to the program as it is pressed.
    Keys,
    /// The same, and the program shows nothing: a password.
    Secret,
}

/// News for the page besides text.
#[derive(Debug, PartialEq)]
pub enum News {
    /// The shell's message NAME with its data.
    Shell(String, String),
    /// The program (its name) wants the whole screen, and waits.
    FullScreen(String),
    /// It is done with the screen, or nothing showed it.
    FullScreenEnd,
    /// Typing means something else now, to this program.
    Input(Input, String),
    /// The shell ended, with its exit code (None after a signal).
    Exit(Option<i32>),
}

struct Shared {
    term: Terminal,
    news: Vec<News>,
    input: Input,
    /// A command runs, so the terminal's settings are a program's.
    busy: bool,
    /// What the program wrote from the point where it asked for the whole
    /// screen.
    held: Option<Vec<u8>>,
    /// The program is on another terminal, which has its own size.
    away: bool,
    /// Asked by the window: the socket a terminal will connect to; let the
    /// held program go; end everything.
    attach: Option<UnixListener>,
    let_go: bool,
    closing: Option<Instant>,
}

enum ToShell {
    Input(Vec<u8>),
    Command(Vec<u8>),
}

pub struct Pty {
    master: OwnedFd,
    shared: Arc<Mutex<Shared>>,
    writer: mpsc::Sender<ToShell>,
    /// Writing here wakes the reading thread.
    wake: File,
    told: Arc<AtomicBool>,
}

fn check(r: libc::c_int) -> io::Result<libc::c_int> {
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
}

/// The two ends of a new terminal.
fn open_pty() -> io::Result<(OwnedFd, OwnedFd)> {
    // SAFETY: plain calls on descriptors this function owns.
    unsafe {
        let master = OwnedFd::from_raw_fd(check(libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC))?);
        check(libc::grantpt(master.as_raw_fd()))?;
        check(libc::unlockpt(master.as_raw_fd()))?;
        let mut name = [0 as libc::c_char; 128];
        if libc::ptsname_r(master.as_raw_fd(), name.as_mut_ptr(), name.len()) != 0 {
            return Err(io::Error::last_os_error());
        }
        let path = CStr::from_ptr(name.as_ptr());
        let slave = check(libc::open(path.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC))?;
        Ok((master, OwnedFd::from_raw_fd(slave)))
    }
}

fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: pipe2 fills the two descriptors, which are ours then.
    unsafe {
        check(libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC))?;
        Ok((OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])))
    }
}

fn settings(fd: RawFd) -> Option<libc::termios> {
    // SAFETY: tcgetattr fills the struct when it returns 0.
    unsafe {
        let mut t = std::mem::zeroed();
        (libc::tcgetattr(fd, &mut t) == 0).then_some(t)
    }
}

fn set_size(fd: RawFd, (rows, cols): (usize, usize)) {
    let size = libc::winsize { ws_row: rows as u16, ws_col: cols as u16, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: the kernel only reads the struct.
    unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &size) };
}

/// The process group in the foreground of the terminal.
fn foreground(fd: RawFd) -> Option<i32> {
    // SAFETY: a plain call.
    let group = unsafe { libc::tcgetpgrp(fd) };
    (group > 0).then_some(group)
}

/// The name of the program in the foreground: the first of its group still
/// there (in `git log | less` git may have ended).
fn program(fd: RawFd) -> String {
    let name = |pid: &str| std::fs::read_to_string(format!("/proc/{pid}/comm")).ok();
    let in_group = |pid: &str, group: i32| {
        // "PID (NAME) STATE PARENT GROUP ..."
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        let after = stat.rsplit_once(')').map_or("", |(_, rest)| rest);
        let mut fields = after.split_whitespace();
        fields.next().is_some_and(|state| state != "Z") && fields.nth(1).is_some_and(|g| g.parse() == Ok(group))
    };
    foreground(fd)
        .and_then(|g| {
            let leader = g.to_string();
            if in_group(&leader, g) {
                return name(&leader);
            }
            let mut all = std::fs::read_dir("/proc").ok()?.flatten().filter_map(|e| e.file_name().into_string().ok());
            name(&all.find(|pid| in_group(pid, g))?)
        })
        .map_or_else(
            || "The program".into(),
            |s| s.trim_end().trim_start_matches('.').trim_end_matches("-wrapped").into(),
        )
}

fn signal_group(group: i32, signal: libc::c_int) {
    // SAFETY: kill(2) on a group of this terminal's session.
    unsafe { libc::kill(-group, signal) };
}

/// Waits until one of `fds` has something (`true`: to read; `false`: only
/// its end counts), or `timeout` passes. What poll(2) says about each.
fn poll(fds: &[(RawFd, bool)], timeout: Option<Duration>) -> Vec<i16> {
    let mut p: Vec<libc::pollfd> = fds
        .iter()
        .map(|&(fd, read)| libc::pollfd { fd, events: if read { libc::POLLIN } else { 0 }, revents: 0 })
        .collect();
    let ms = timeout.map_or(-1, |t| t.as_millis() as libc::c_int);
    // SAFETY: a valid array and its length.
    unsafe { libc::poll(p.as_mut_ptr(), p.len() as libc::nfds_t, ms) };
    p.iter().map(|p| p.revents).collect()
}

fn read(fd: RawFd, buf: &mut [u8]) -> usize {
    loop {
        // SAFETY: the buffer is valid for its length.
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n >= 0 {
            return n as usize;
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return 0; // EIO: every program on the terminal is gone
        }
    }
}

impl Pty {
    /// Starts `argv` in `folder` on a terminal of `size` (rows, columns).
    /// `keep`: how many lines the page keeps. The receiver gets something
    /// whenever [`Self::take`] has something new.
    pub fn start(
        argv: &[String],
        folder: &Path,
        size: (usize, usize),
        keep: usize,
    ) -> Result<(Pty, UnboundedReceiver<()>), String> {
        Self::start_(argv, folder, size, keep).map_err(|e| format!("{}: {e}", argv.first().map_or("", |s| s)))
    }

    fn start_(
        argv: &[String],
        folder: &Path,
        size: (usize, usize),
        keep: usize,
    ) -> io::Result<(Pty, UnboundedReceiver<()>)> {
        let (prog, rest) = argv.split_first().ok_or(io::ErrorKind::InvalidInput)?;
        let (master, slave) = open_pty()?;
        set_size(master.as_raw_fd(), size);
        if let Some(mut t) = settings(slave.as_raw_fd()) {
            t.c_iflag |= libc::IUTF8;
            // SAFETY: a struct tcgetattr filled.
            unsafe { libc::tcsetattr(slave.as_raw_fd(), libc::TCSANOW, &t) };
        }
        let (commands, commands_in) = pipe()?;
        let (woken, wake) = pipe()?;
        let mut token = [0u8; 12];
        File::open("/dev/urandom")?.read_exact(&mut token)?;
        let token: String = token.iter().map(|b| format!("{b:02x}")).collect();

        let mut command = Command::new(prog);
        command
            .args(rest)
            .current_dir(folder)
            .env("TERM", "xterm-256color")
            .env("HUBERT_SHELL_TOKEN", &token)
            .env_remove("COLORTERM")
            .env_remove("COLUMNS")
            .env_remove("LINES")
            .stdin(slave.try_clone()?)
            .stdout(slave.try_clone()?)
            .stderr(slave);
        let fd = commands.as_raw_fd();
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            command.pre_exec(move || {
                // Whoever started Hubert may have it ignore these (a script
                // does with `hubert &`), and Ctrl+C would do nothing.
                for signal in [libc::SIGINT, libc::SIGQUIT, libc::SIGTSTP, libc::SIGHUP] {
                    libc::signal(signal, libc::SIG_DFL);
                }
                check(libc::setsid())?;
                check(libc::ioctl(0, libc::TIOCSCTTY, 0))?;
                if fd == COMMANDS_FD {
                    check(libc::fcntl(fd, libc::F_SETFD, 0))?;
                } else {
                    check(libc::dup2(fd, COMMANDS_FD))?;
                }
                Ok(())
            });
        }
        let child = command.spawn()?;
        drop(command);
        drop(commands);

        let shared = Arc::new(Mutex::new(Shared {
            term: Terminal::new(size.0, size.1, keep, &token),
            news: Vec::new(),
            input: Input::Line,
            busy: true,
            held: None,
            away: false,
            attach: None,
            let_go: false,
            closing: None,
        }));
        let told = Arc::new(AtomicBool::new(false));
        let (tell, told_rx) = unbounded();
        let reader = Reader {
            master: File::from(master.try_clone()?),
            shared: shared.clone(),
            told: told.clone(),
            tell,
            woken: File::from(woken),
            child,
            prompt: format!("\x1b]7133;{token};prompt").into_bytes(),
            left: None,
        };
        std::thread::Builder::new().name("shell".into()).spawn(move || reader.run())?;

        // Writing waits when a program does not read, so not here.
        let (writer, writes) = mpsc::channel();
        let mut to_program = File::from(master.try_clone()?);
        let mut to_shell = File::from(commands_in);
        std::thread::Builder::new().name("shell input".into()).spawn(move || {
            for w in writes {
                let _ = match w {
                    ToShell::Input(b) => to_program.write_all(&b),
                    ToShell::Command(b) => to_shell.write_all(&b),
                };
            }
        })?;
        Ok((Pty { master, shared, writer, wake: File::from(wake), told }, told_rx))
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap()
    }

    fn wake(&self) {
        let _ = (&self.wake).write(b"!");
    }

    /// What changed on the page, and the news, since the last call.
    pub fn take(&self) -> (Update, Vec<News>) {
        self.told.store(false, Ordering::SeqCst);
        let mut s = self.shared();
        (s.term.take(), std::mem::take(&mut s.news))
    }

    /// The page got text that is not the shell's: output goes on after it.
    pub fn restart(&self) {
        self.shared().term.restart();
    }

    /// Writes to the program's input.
    pub fn send(&self, bytes: impl Into<Vec<u8>>) {
        let _ = self.writer.send(ToShell::Input(bytes.into()));
        self.wake(); // it may set the terminal otherwise now
    }

    /// Gives the shell `records` on its own pipe and runs `line` (if any),
    /// which reads them. The page does not show the line.
    pub fn command(&self, line: Option<&str>, records: &[String]) {
        let mut bytes = Vec::new();
        for r in records {
            bytes.extend(r.bytes().filter(|b| *b != 0));
            bytes.push(0);
        }
        // The line first: a pipe holds only so much, and the shell reads
        // it once it has the line.
        if let Some(line) = line {
            self.shared().term.mute();
            let _ = self.writer.send(ToShell::Input(format!("{line}\n").into_bytes()));
        }
        let _ = self.writer.send(ToShell::Command(bytes));
    }

    /// Pasted text, as the program asked to get it.
    pub fn paste(&self, text: &str) {
        let bracketed = self.shared().term.bracketed_paste;
        let text = text.replace("\r\n", "\r").replace('\n', "\r").replace('\x1b', "");
        self.send(if bracketed { format!("\x1b[200~{text}\x1b[201~") } else { text });
    }

    pub fn application_keys(&self) -> bool {
        self.shared().term.application_keys
    }

    pub fn resize(&self, (rows, cols): (usize, usize)) {
        if rows < 2 || cols < 10 {
            return;
        }
        let mut s = self.shared();
        if s.term.size() != (rows, cols) {
            s.term.resize(rows, cols);
            if !s.away {
                set_size(self.master.as_raw_fd(), (rows, cols));
            }
        }
    }

    /// Sends `signal` to the program in the foreground.
    pub fn signal(&self, signal: libc::c_int) {
        if let Some(g) = foreground(self.master.as_raw_fd()) {
            signal_group(g, signal);
        }
    }

    /// The program waiting for the whole screen gets the terminal that
    /// connects to the socket returned here.
    pub fn attach(&self) -> io::Result<PathBuf> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("hubert-terminal-{}-{n}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;
        self.shared().attach = Some(listener);
        self.wake();
        Ok(path)
    }

    /// Ends the program waiting for the whole screen.
    pub fn let_go(&self) {
        self.shared().let_go = true;
        self.wake();
    }
}

impl Drop for Pty {
    /// As when a terminal's window closes: the programs are told, and those
    /// still there three seconds later killed.
    fn drop(&mut self) {
        self.signal(libc::SIGHUP);
        self.signal(libc::SIGCONT);
        self.shared().closing = Some(Instant::now());
        self.wake();
    }
}

/// The reading side, on its own thread.
struct Reader {
    master: File,
    shared: Arc<Mutex<Shared>>,
    told: Arc<AtomicBool>,
    tell: UnboundedSender<()>,
    woken: File,
    child: Child,
    /// How the shell's prompt message begins.
    prompt: Vec<u8>,
    /// When a program last gave the whole screen back.
    left: Option<Instant>,
}

impl Reader {
    fn run(mut self) {
        let fd = self.master.as_raw_fd();
        let mut buf = vec![0u8; 1 << 16];
        let mut active = Instant::now();
        loop {
            let (busy, held, closing) = {
                let s = self.shared.lock().unwrap();
                (s.busy, s.held.is_some(), s.closing)
            };
            // How the terminal is set makes no event: look now and then
            // while a program runs, less often once it is quiet.
            let quiet = active.elapsed() > Duration::from_secs(1);
            let timeout = match (closing.is_some() || (busy && !held), quiet) {
                (true, false) => Some(Duration::from_millis(40)),
                (true, true) => Some(Duration::from_millis(250)),
                _ => None,
            };
            let got = poll(&[(fd, !held), (self.woken.as_raw_fd(), true)], timeout);
            if got[1] != 0 {
                let _ = self.woken.read(&mut buf);
                active = Instant::now();
                self.asked();
            }
            if got[0] & libc::POLLIN != 0 {
                active = Instant::now();
                let n = read(fd, &mut buf);
                if n == 0 {
                    break;
                }
                self.feed(&buf[..n]);
            } else if got[0] != 0 || matches!(self.child.try_wait(), Ok(Some(_))) {
                break;
            }
            self.look();
            if closing.is_some_and(|t| t.elapsed() > Duration::from_secs(3)) {
                if let Some(g) = foreground(fd) {
                    signal_group(g, libc::SIGKILL);
                }
                let _ = self.child.kill();
                break;
            }
        }
        let code = self.ended();
        let mut s = self.shared.lock().unwrap();
        s.news.push(News::Exit(code));
        drop(s);
        self.tell();
    }

    /// The shell's exit code; a shell that lost its terminal ends at once.
    fn ended(&mut self) -> Option<i32> {
        for _ in 0..60 {
            if let Ok(Some(status)) = self.child.try_wait() {
                return status.code();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        self.child.wait().ok().and_then(|s| s.code())
    }

    fn tell(&self) {
        if !self.told.swap(true, Ordering::SeqCst) {
            let _ = self.tell.unbounded_send(());
        }
    }

    fn feed(&self, bytes: &[u8]) {
        let mut s = self.shared.lock().unwrap();
        let n = s.term.feed(bytes);
        for e in s.term.take_events() {
            match e {
                Event::Reply(text) => {
                    let _ = (&self.master).write_all(text.as_bytes());
                }
                Event::Shell(name, data) => {
                    match name.as_str() {
                        "start" => s.busy = true,
                        "prompt" => s.busy = false,
                        _ => {}
                    }
                    s.news.push(News::Shell(name, data));
                }
                Event::FullScreen => {
                    s.held = Some([b"\x1b[?1049h", &bytes[n..]].concat());
                    let name = program(self.master.as_raw_fd());
                    s.news.push(News::FullScreen(name));
                }
                Event::FullScreenEnd => s.news.push(News::FullScreenEnd),
            }
        }
        drop(s);
        self.tell();
    }

    /// Looks at how the program set the terminal.
    fn look(&self) {
        let fd = self.master.as_raw_fd();
        let mut s = self.shared.lock().unwrap();
        let now = match settings(fd) {
            Some(t) if s.busy && s.held.is_none() => {
                if t.c_lflag & libc::ICANON == 0 {
                    Input::Keys
                } else if t.c_lflag & libc::ECHO == 0 {
                    Input::Secret
                } else {
                    Input::Line
                }
            }
            _ => Input::Line,
        };
        // Most end right after they gave the whole screen back; until then
        // they still have the terminal set for it.
        let ending = now == Input::Keys && self.left.is_some_and(|t| t.elapsed() < Duration::from_millis(150));
        if now != s.input && !ending {
            s.input = now;
            s.term.set_wrap(now == Input::Keys);
            let name = program(fd);
            s.news.push(News::Input(now, name));
            drop(s);
            self.tell();
        }
    }

    /// Does what the window asked for with the held program.
    fn asked(&mut self) {
        let (attach, held) = {
            let mut s = self.shared.lock().unwrap();
            let (attach, let_go) = (s.attach.take(), std::mem::take(&mut s.let_go));
            if attach.is_none() && !let_go && s.closing.is_none() {
                return;
            }
            let Some(held) = s.held.take() else { return };
            s.away = attach.is_some();
            (attach, held)
        };
        let Some(listener) = attach else {
            self.abandon();
            return self.feed(&held);
        };
        let path = listener.local_addr().ok().and_then(|a| a.as_pathname().map(Path::to_path_buf));
        let bridged = self.bridge(listener, held);
        if let Some(p) = path {
            let _ = std::fs::remove_file(p);
        }
        {
            let mut s = self.shared.lock().unwrap();
            s.away = false;
            set_size(self.master.as_raw_fd(), s.term.size());
        }
        self.left = Some(Instant::now());
        match bridged {
            Bridged::Done(rest) => {
                let mut s = self.shared.lock().unwrap();
                s.term.leave_full_screen();
                s.news.push(News::FullScreenEnd);
                drop(s);
                self.feed(&rest);
            }
            Bridged::Gone => self.abandon(),
            Bridged::Nobody(held) => {
                let name = program(self.master.as_raw_fd());
                let mut s = self.shared.lock().unwrap();
                s.held = Some(held);
                s.news.push(News::FullScreen(name));
                drop(s);
                self.tell();
            }
        }
    }

    /// Nothing shows the held program: it is told that its terminal is
    /// gone, and what it still writes is dropped.
    fn abandon(&self) {
        let fd = self.master.as_raw_fd();
        if let Some(g) = foreground(fd) {
            signal_group(g, libc::SIGHUP);
            signal_group(g, libc::SIGCONT);
        }
        self.shared.lock().unwrap().term.skip_full_screen();
    }

    /// Connects the held program with the terminal that comes to
    /// `listener`, until it leaves the whole screen or the terminal goes.
    /// What it wrote after that.
    fn bridge(&self, listener: UnixListener, held: Vec<u8>) -> Bridged {
        let fd = self.master.as_raw_fd();
        let got = poll(&[(listener.as_raw_fd(), true), (fd, false)], Some(Duration::from_secs(20)));
        let Some((mut out, _)) = (got[0] != 0).then(|| listener.accept().ok()).flatten() else {
            return Bridged::Nobody(held);
        };
        let ends: [&[u8]; 4] = [b"\x1b[?1049l", b"\x1b[?1047l", b"\x1b[?47l", &self.prompt];
        let mut waiting = held; // written by the program, not passed on yet
        let mut frames: VecDeque<u8> = VecDeque::new();
        let mut buf = vec![0u8; 1 << 16];
        loop {
            let found = ends.iter().filter_map(|e| Some((find(&waiting, e)?, *e))).min_by_key(|(i, _)| *i);
            if let Some((i, end)) = found {
                let own = if end == self.prompt { i } else { i + end.len() };
                let _ = out.write_all(&waiting[..own]);
                return Bridged::Done(waiting[own..].to_vec());
            }
            // The start of such a sequence at the end waits for its rest.
            let keep = ends
                .iter()
                .map(|e| (1..e.len()).rev().find(|&n| waiting.ends_with(&e[..n])).unwrap_or(0))
                .max()
                .unwrap_or(0);
            let pass = waiting.len() - keep;
            if out.write_all(&waiting[..pass]).is_err() {
                return Bridged::Gone;
            }
            waiting.drain(..pass);
            let wait = (!waiting.is_empty()).then_some(Duration::from_millis(30));
            let got = poll(&[(fd, true), (out.as_raw_fd(), true)], wait);
            if got.iter().all(|g| *g == 0) && out.write_all(&std::mem::take(&mut waiting)).is_err() {
                return Bridged::Gone;
            }
            if got[0] != 0 {
                match read(fd, &mut buf) {
                    0 => return Bridged::Done(Vec::new()),
                    n => waiting.extend(&buf[..n]),
                }
            }
            if got[1] != 0 {
                match out.read(&mut buf) {
                    Ok(n) if n > 0 => frames.extend(&buf[..n]),
                    _ => return Bridged::Gone,
                }
                while let Some(f) = next_frame(&mut frames) {
                    match f {
                        Frame::Input(b) => {
                            let _ = (&self.master).write_all(&b);
                        }
                        Frame::Size(size) => set_size(fd, size),
                    }
                }
            }
        }
    }
}

enum Bridged {
    /// The program is done with the screen; what it wrote since.
    Done(Vec<u8>),
    /// The terminal's window was closed.
    Gone,
    /// No terminal came.
    Nobody(Vec<u8>),
}

fn find(text: &[u8], what: &[u8]) -> Option<usize> {
    text.windows(what.len()).position(|w| w == what)
}

// ----- the terminal's side ---------------------------------------------------

/// What `hubert --terminal` sends: keys, or the size of its window.
enum Frame {
    Input(Vec<u8>),
    Size((usize, usize)),
}

/// Frames are a kind (0 input, 1 size), two bytes of length, and the data.
fn next_frame(from: &mut VecDeque<u8>) -> Option<Frame> {
    let n = u16::from_be_bytes([*from.get(1)?, *from.get(2)?]) as usize;
    if from.len() < 3 + n {
        return None;
    }
    let data: Vec<u8> = from.drain(..3 + n).collect();
    Some(match (data[0], &data[3..]) {
        (1, [a, b, c, d]) => {
            Frame::Size((u16::from_be_bytes([*a, *b]) as usize, u16::from_be_bytes([*c, *d]) as usize))
        }
        (_, b) => Frame::Input(b.to_vec()),
    })
}

fn frame(kind: u8, data: &[u8]) -> Vec<u8> {
    let mut f = vec![kind];
    f.extend((data.len() as u16).to_be_bytes());
    f.extend(data);
    f
}

/// `hubert --terminal SOCKET`, run in a terminal: connects that terminal
/// with the program a shell page holds, until the page closes the socket.
pub fn relay(socket: &Path) -> io::Result<()> {
    let mut page = UnixStream::connect(socket)?;
    let old = settings(0).ok_or(io::ErrorKind::Unsupported)?;
    let mut raw = old;
    // SAFETY: structs tcgetattr filled, on our own terminal.
    unsafe {
        libc::cfmakeraw(&mut raw);
        libc::tcsetattr(0, libc::TCSANOW, &raw);
    }
    let r = relay_bytes(&mut page);
    // SAFETY: as above.
    unsafe { libc::tcsetattr(0, libc::TCSANOW, &old) };
    r
}

fn relay_bytes(page: &mut UnixStream) -> io::Result<()> {
    let mut size = [0u8; 4];
    let mut buf = vec![0u8; 1 << 15];
    let mut stdout = io::stdout();
    loop {
        // SAFETY: TIOCGWINSZ fills the struct.
        let now = unsafe {
            let mut w: libc::winsize = std::mem::zeroed();
            libc::ioctl(0, libc::TIOCGWINSZ, &mut w);
            let ([a, b], [c, d]) = (w.ws_row.to_be_bytes(), w.ws_col.to_be_bytes());
            [a, b, c, d]
        };
        if now != size {
            size = now;
            page.write_all(&frame(1, &size))?;
        }
        // Looking for a new size a few times a second needs no signals.
        let got = poll(&[(0, true), (page.as_raw_fd(), true)], Some(Duration::from_millis(100)));
        if got[0] != 0 {
            match read(0, &mut buf) {
                0 => return Ok(()),
                n => page.write_all(&frame(0, &buf[..n]))?,
            }
        }
        if got[1] != 0 {
            match page.read(&mut buf)? {
                0 => return Ok(()),
                n => {
                    stdout.write_all(&buf[..n])?;
                    stdout.flush()?;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Page {
        pty: Pty,
        text: String,
        news: Vec<News>,
    }

    impl Page {
        fn start(script: &str) -> Page {
            let argv = ["bash", "-c", script].map(String::from);
            let (pty, _) = Pty::start(&argv, Path::new("/"), (24, 80), 1000).unwrap();
            Page { pty, text: String::new(), news: Vec::new() }
        }

        /// Takes what comes until `done`, at most ten seconds.
        fn until(&mut self, what: &str, done: impl Fn(&Page) -> bool) -> &mut Page {
            let start = Instant::now();
            while !done(self) {
                assert!(start.elapsed() < Duration::from_secs(10), "no {what}: {:?} {:?}", self.text, self.news);
                std::thread::sleep(Duration::from_millis(10));
                let (u, news) = self.pty.take();
                let keep = self.text.chars().count() - u.back;
                self.text = self.text.chars().take(keep).chain(u.text.chars()).collect();
                self.news.extend(news);
            }
            self
        }

        fn said(&mut self, text: &str) -> &mut Page {
            self.until(text, |p| p.text.contains(text))
        }

        fn input(&mut self, input: Input) -> &mut Page {
            self.until("input", |p| p.news.iter().any(|n| matches!(n, News::Input(i, _) if *i == input)))
        }
    }

    #[test]
    fn a_program_has_a_terminal_and_its_size() {
        let mut p = Page::start("test -t 1 && stty size; read x; stty size; exit 3");
        p.said("24 80\n").pty.resize((30, 100));
        p.pty.send("\n");
        p.said("30 100").until("exit", |p| p.news.contains(&News::Exit(Some(3))));
    }

    #[test]
    fn a_password_is_not_shown() {
        let mut p =
            Page::start("read -p 'Name: ' n; read -s -p 'Password: ' x; echo; echo ${#x}; read -n1 k; echo =$k");
        p.said("Name: ").pty.send("me\n");
        p.said("Name: me\nPassword: ").input(Input::Secret).pty.send("hush\n");
        p.said("4\n").input(Input::Keys).pty.send("y");
        p.said("=y");
        assert!(!p.text.contains("hush"), "{:?}", p.text);
    }

    #[test]
    fn commands_come_on_their_own_pipe() {
        let mut p = Page::start(
            "say() { printf '\\e]7133;%s;%s\\a' $HUBERT_SHELL_TOKEN $1; }; echo ready; read line; \
             read -r -d '' -u 9 c; say start; eval \"$c\"",
        );
        let long = "x".repeat(100_000);
        p.said("ready\n").pty.command(Some("go"), &[format!("echo ${{#v}}; v={long}; echo ${{#v}}")]);
        p.said("0\n100000");
        assert!(!p.text.contains("go"));
    }

    #[test]
    fn a_flood_is_one_edit() {
        let mut p = Page::start("seq 1 200000; sleep 0.2");
        p.until("exit", |p| p.news.contains(&News::Exit(Some(0))));
        assert!(p.text.ends_with("199999\n200000\n"));
    }

    #[test]
    fn the_whole_screen_goes_to_a_terminal() {
        let mut p = Page::start(
            "printf 'before\\n\\e[?1049hinside'; read x; stty size; printf '\\e[?1049lafter '; echo $x; stty size",
        );
        p.until("offer", |p| p.news.iter().any(|n| matches!(n, News::FullScreen(_))));
        assert_eq!(p.text, "before\n");
        let path = p.pty.attach().unwrap();
        let mut terminal = UnixStream::connect(&path).unwrap();
        terminal.write_all(&frame(1, &[0, 40, 0, 120])).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        // The terminal's window made the page smaller: not the program.
        p.pty.resize((30, 90));
        terminal.write_all(&frame(0, b"hi\n")).unwrap();
        let mut seen = String::new();
        terminal.read_to_string(&mut seen).unwrap();
        assert!(seen.starts_with("\x1b[?1049hinside") && seen.contains("40 120"), "{seen:?}");
        assert!(seen.ends_with("\x1b[?1049l"), "{seen:?}");
        p.said("before\nafter hi\n30 90");
        assert!(!path.exists());
    }

    #[test]
    fn a_program_nobody_shows_is_let_go() {
        let mut p = Page::start("printf '\\e[?1049hinside'; exec sleep 60");
        p.until("offer", |p| p.news.iter().any(|n| matches!(n, News::FullScreen(_))));
        p.pty.let_go();
        p.until("end", |p| p.news.iter().any(|n| matches!(n, News::Exit(_))));
        assert!(!p.text.contains("inside"));
    }

    #[test]
    fn closing_ends_the_programs() {
        let mut p = Page::start("echo $$; sleep 100");
        p.said("\n");
        let pid = p.text.trim().to_string();
        drop(p);
        std::thread::sleep(Duration::from_millis(500));
        let state = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        assert!(state.is_empty() || state.contains(") Z"), "{state}");
    }

    /// The Bash of a shell page, as `shell.scm` starts and asks it.
    #[test]
    fn bash_runs_commands_and_completes() {
        const RUN: &str = " IFS= read -r -d '' -u 9 __hubert_vars; IFS= read -r -d '' -u 9 __hubert_command; \
             eval \"$__hubert_vars\"; __hubert_start; eval \"$__hubert_command\" 9<&-";
        let home = std::env::temp_dir().join(format!("hubert-shell-test-{}", std::process::id()));
        std::fs::create_dir_all(home.join("some folder")).unwrap();
        std::fs::write(home.join(".bashrc"), "alias hey='echo hello'\nPROMPT_COMMAND='x=1'\n").unwrap();
        let script = crate::shell::script().unwrap();
        let argv: Vec<String> = [
            "env",
            &format!("HOME={}", home.display()),
            "bash",
            "--noediting",
            "--rcfile",
            &script.display().to_string(),
            "-i",
        ]
        .map(String::from)
        .to_vec();
        let (pty, _) = Pty::start(&argv, &home, (24, 80), 1000).unwrap();
        let mut p = Page { pty, text: String::new(), news: Vec::new() };
        p.pty.command(None, &["export PAGER=cat\n".into()]);
        let run = |p: &mut Page, vars: &str, command: &str| {
            p.news.clear();
            p.pty.command(Some(RUN), &[vars.into(), command.into()]);
            p.until("prompt", |p| p.news.iter().any(|n| matches!(n, News::Shell(s, _) if s == "ready")));
            p.news.iter().find_map(|n| match n {
                News::Shell(s, data) if s == "prompt" => Some(data.clone()),
                _ => None,
            })
        };
        let here = home.canonicalize().unwrap().display().to_string();
        p.said("~ $ ");
        assert_eq!(run(&mut p, "", "hey $PAGER"), Some(format!("0;{here}")));
        assert_eq!(p.text, "~ $ hello cat\n~ $ ");
        assert_eq!(
            run(&mut p, "export T=tools", "declare -A m=([a]=1)\ncd some*\n(exit 3)"),
            Some(format!("3;{here}/some folder"))
        );
        run(&mut p, "", "echo $? $T ${m[a]}; printf open");
        assert!(p.text.ends_with("[exit 3]\n~/some folder $ 3 tools 1\nopen\n~/some folder $ "), "{:?}", p.text);
        // A mistake or Ctrl+C ends the command, not the shell.
        run(&mut p, "", "if");
        assert!(p.text.contains("syntax error"));
        p.pty.command(Some(RUN), &["".into(), "for i in 1 2 3; do echo i$i; sleep 20; done".into()]);
        p.said("i1\n").pty.send("\x03");
        p.said("^C\n~/some folder $ ");

        let complete = |p: &mut Page, words: &[&str]| {
            p.news.clear();
            let before = p.text.clone();
            let mut records = vec![words.join(" "), words.len().to_string()];
            records.extend(words.iter().map(|w| w.to_string()));
            p.pty.command(Some(" __hubert_complete"), &records);
            p.until("ready", |p| p.news.iter().any(|n| matches!(n, News::Shell(s, _) if s == "ready")));
            assert_eq!(p.text, before);
            p.news.iter().find_map(|n| match n {
                News::Shell(s, data) if s == "complete" => Some(data.clone()),
                _ => None,
            })
        };
        assert_eq!(complete(&mut p, &["hey"]).as_deref(), Some("0; hey"));
        assert_eq!(complete(&mut p, &["ls", "../so"]).as_deref(), Some("0;/../some folder/"));
        assert_eq!(complete(&mut p, &["ls", "~/so"]).as_deref(), Some("0;/~/some folder/"));
        // Like bash-completion's _filedir, call compopt with a newline IFS.
        run(
            &mut p,
            "",
            r#"_dirs() { local IFS=$'\n'; compopt -o filenames -o nospace; mapfile -t COMPREPLY < <(compgen -d -- "$2"); }; complete -F _dirs visit"#,
        );
        assert_eq!(complete(&mut p, &["visit", "../so"]).as_deref(), Some("1;/../some folder/"));
        assert_eq!(complete(&mut p, &["visit", "~/so"]).as_deref(), Some("1;/~/some folder/"));
        run(&mut p, "", "complete -W 'start stop' service");
        assert_eq!(complete(&mut p, &["service", "st"]).as_deref(), Some("0; start\x1f stop"));
        p.news.clear();
        p.pty.command(Some(RUN), &["".into(), "exit 4".into()]);
        p.until("exit", |p| p.news.contains(&News::Exit(Some(4))));
        let _ = std::fs::remove_dir_all(home);
    }
}
