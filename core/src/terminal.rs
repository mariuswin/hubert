//! What a program writes to a terminal, as text for a page.
//!
//! A shell page is a growing text, not a grid: what scrolled away is
//! ordinary text, and only the last lines (as many as the terminal has
//! rows) can still change. [`Terminal`] reads the bytes and keeps those
//! lines, so a progress bar redraws its line, a program that moves the
//! cursor up rewrites the lines above, and colours become faces.
//! [`Terminal::take`] says how the end of the page changed since the last
//! call; however much was written in between, that is one edit.
//!
//! Programs that want the whole screen (the alternate screen) are not
//! shown: [`Terminal::feed`] stops there, and what follows belongs to a
//! real terminal.

use std::collections::VecDeque;

use helix_core::unicode::width::UnicodeWidthChar;

use crate::style::{Ansi, FaceId};

/// A column of a line. A character that takes several (a wide one, a tab)
/// is followed by [`FILLER`] columns.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cell {
    ch: char,
    face: FaceId,
}

const FILLER: char = '\0';

#[derive(Debug, Default)]
struct Line {
    cells: Vec<Cell>,
    /// Combining marks: the column they belong to, and the mark.
    marks: Vec<(usize, char)>,
    /// It goes on where the page's text ended (after a prompt, or text the
    /// editor wrote) instead of on a line of its own.
    glued: bool,
    /// The characters it has on the page, with its line break; None if it
    /// is not there yet.
    shown: Option<usize>,
    dirty: bool,
}

impl Line {
    /// Makes column `col` the start of a character, ending one it cuts.
    fn split_at(&mut self, col: usize) {
        if self.cells.get(col).is_none_or(|c| c.ch != FILLER) {
            return;
        }
        let head = (0..col).rev().find(|&i| self.cells[i].ch != FILLER).unwrap_or(0);
        let end = (col..self.cells.len()).find(|&i| self.cells[i].ch != FILLER).unwrap_or(self.cells.len());
        for c in &mut self.cells[head..end] {
            c.ch = ' ';
        }
    }

    fn truncate(&mut self, col: usize) {
        if col < self.cells.len() {
            self.split_at(col);
            self.cells.truncate(col);
            self.marks.retain(|(c, _)| *c < col);
            self.dirty = true;
        }
    }

    fn pad_to(&mut self, col: usize) {
        if self.cells.len() < col {
            self.cells.resize(col, Cell { ch: ' ', face: 0 });
        }
    }

    /// Writes its text from column `from` on, and its styled parts, into
    /// `out`; `at` is the number of characters there so far.
    fn render(&self, out: &mut Update, at: &mut usize) {
        for (col, c) in self.cells.iter().enumerate() {
            if c.ch != FILLER {
                out.text.push(c.ch);
                let start = *at;
                *at += 1;
                for (_, m) in self.marks.iter().filter(|(k, _)| *k == col) {
                    out.text.push(*m);
                    *at += 1;
                }
                if c.face != 0 {
                    match out.styles.last_mut() {
                        Some(s) if s.1 == start && s.2 == c.face => s.1 = *at,
                        _ => out.styles.push((start, *at, c.face)),
                    }
                }
            }
        }
    }

    /// The characters before column `col`.
    fn chars_before(&self, col: usize) -> usize {
        self.cells.iter().take(col).filter(|c| c.ch != FILLER).count()
            + self.marks.iter().filter(|(k, _)| *k < col).count()
    }
}

/// How the end of the page changed.
#[derive(Debug, Default, PartialEq)]
pub struct Update {
    /// The output before the last lines is gone (`clear`).
    pub clear: bool,
    /// This many characters at the end of the output go away...
    pub back: usize,
    /// ...and this comes instead.
    pub text: String,
    /// (start, end, face), in characters of `text`.
    pub styles: Vec<(usize, usize, FaceId)>,
    /// How far the program's cursor is from the end of the output.
    pub cursor_back: usize,
}

/// Something the bytes said besides text.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The shell's own message (see `scheme/hubert/shell.scm`): its name
    /// and data.
    Shell(String, String),
    /// Bytes to answer the program with (it asked where the cursor is).
    Reply(String),
    /// The program wants the whole screen; the bytes from here on are for
    /// a real terminal.
    FullScreen,
    /// It is done with the whole screen.
    FullScreenEnd,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Text,
    Escape,
    /// After ESC and a character that takes one more (a character set).
    EscapeOne,
    Csi,
    /// A string up to BEL or ESC \: kept if it is an OSC.
    Str {
        osc: bool,
        escape: bool,
    },
}

/// The longest OSC kept (a shell's list of completions).
const OSC_MAX: usize = 1 << 20;

pub struct Terminal {
    rows: usize,
    cols: usize,
    /// Lines that may still change, after those not taken yet.
    lines: VecDeque<Line>,
    /// The first line of the screen in `lines`.
    top: usize,
    row: usize,
    col: usize,
    saved: (usize, usize),
    pen: Ansi,
    face: FaceId,
    /// Lines wrap at the last column (for programs that draw their own
    /// input line and count on it). Otherwise a long line stays one line.
    wrap: bool,
    /// Text the page never shows: the line that hands the shell a command.
    muted: bool,
    /// Drop everything up to the end of the alternate screen.
    skipping: bool,
    /// The program gave the whole screen back: it knows no longer what is
    /// on this one, only how high it is.
    left_full_screen: bool,
    clear: bool,
    /// Characters on the page of lines deleted since the last take, all
    /// after line `removed_at`.
    removed: usize,
    removed_at: Option<usize>,
    /// Lines kept between two takes; the oldest go first.
    keep: usize,
    token: String,
    events: Vec<Event>,
    /// Arrow keys send application codes; pasted text is bracketed.
    pub application_keys: bool,
    pub bracketed_paste: bool,
    state: State,
    params: String,
    osc: Vec<u8>,
    /// The start of a character cut by the end of the last read.
    partial: Vec<u8>,
    last_char: char,
}

impl Terminal {
    /// `token` marks the shell's own messages: another program that writes
    /// one without it is ignored. `keep`: the lines worth keeping.
    pub fn new(rows: usize, cols: usize, keep: usize, token: &str) -> Self {
        Self {
            rows: rows.max(2),
            cols: cols.max(2),
            lines: VecDeque::from([Line { glued: true, shown: Some(0), ..Default::default() }]),
            top: 0,
            row: 0,
            col: 0,
            saved: (0, 0),
            pen: Ansi::default(),
            face: 0,
            wrap: false,
            muted: false,
            skipping: false,
            left_full_screen: false,
            clear: false,
            removed: 0,
            removed_at: None,
            keep: keep.max(100),
            token: token.to_string(),
            events: Vec::new(),
            application_keys: false,
            bracketed_paste: false,
            state: State::Text,
            params: String::new(),
            osc: Vec::new(),
            partial: Vec::new(),
            last_char: ' ',
        }
    }

    pub fn resize(&mut self, rows: usize, cols: usize) {
        self.rows = rows.max(2);
        self.cols = cols.max(2);
        let over = (self.lines.len() - self.top).saturating_sub(self.rows);
        self.top += over;
        self.row = self.row.saturating_sub(over);
    }

    pub fn size(&self) -> (usize, usize) {
        (self.rows, self.cols)
    }

    pub fn set_wrap(&mut self, wrap: bool) {
        self.wrap = wrap;
    }

    /// Shows nothing until the shell says a command starts or it is ready.
    pub fn mute(&mut self) {
        self.muted = true;
    }

    /// Ignores the output of a full-screen program that no terminal shows,
    /// until it ends.
    pub fn skip_full_screen(&mut self) {
        self.skipping = true;
    }

    /// The program left the whole screen, seen elsewhere.
    pub fn leave_full_screen(&mut self) {
        self.left_full_screen = true;
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Everything so far is settled: what comes goes after it and moves
    /// only in lines of its own.
    pub fn restart(&mut self) {
        self.lines.push_back(Line { glued: true, dirty: true, ..Default::default() });
        self.top = self.lines.len() - 1;
        (self.row, self.col, self.saved) = (0, 0, (0, 0));
        (self.pen, self.face) = (Ansi::default(), 0);
        (self.application_keys, self.bracketed_paste) = (false, false);
        self.left_full_screen = false;
    }

    /// Starts a line of its own unless the cursor is at the start of one.
    fn fresh_line(&mut self) {
        self.row = self.lines.len() - 1 - self.top;
        if self.lines.back().is_some_and(|l| !l.cells.is_empty()) {
            self.col = 0;
            self.line_feed();
        }
        self.col = 0;
    }

    /// Reads `bytes`; returns how many. A program that wants the whole
    /// screen ([`Event::FullScreen`]) ends it: what comes after the
    /// sequence that says so is not read.
    pub fn feed(&mut self, bytes: &[u8]) -> usize {
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            match self.state {
                State::Text => {
                    if b >= 0x20 && b != 0x7f {
                        let end = bytes[i..].iter().position(|&b| b < 0x20 || b == 0x7f).map_or(bytes.len(), |n| i + n);
                        self.text(&bytes[i..end]);
                        i = end;
                        continue;
                    }
                    self.partial.clear();
                    if b == 0x1b {
                        self.state = State::Escape;
                    } else {
                        self.control(b);
                    }
                }
                State::Escape => self.escape(b),
                State::EscapeOne => self.state = State::Text,
                State::Csi => match b {
                    0x40..=0x7e => {
                        self.state = State::Text;
                        let params = std::mem::take(&mut self.params);
                        if !self.csi(&params, b) {
                            self.events.push(Event::FullScreen);
                            return i + 1;
                        }
                    }
                    0x20..=0x3f => {
                        if self.params.len() < 256 {
                            self.params.push(b as char);
                        }
                    }
                    0x1b => self.state = State::Escape,
                    _ => self.control(b),
                },
                State::Str { osc, escape } => {
                    if b == 0x07 || (escape && b == b'\\') {
                        self.state = State::Text;
                        if osc {
                            self.osc();
                        }
                    } else if b == 0x1b {
                        self.state = State::Str { osc, escape: true };
                    } else if escape {
                        self.state = State::Escape;
                        continue;
                    } else if osc && self.osc.len() < OSC_MAX {
                        self.osc.push(b);
                    }
                }
            }
            i += 1;
        }
        bytes.len()
    }

    fn escape(&mut self, b: u8) {
        self.state = State::Text;
        match b {
            b'[' => {
                self.params.clear();
                self.state = State::Csi;
            }
            b']' => {
                self.osc.clear();
                self.state = State::Str { osc: true, escape: false };
            }
            b'P' | b'X' | b'^' | b'_' => self.state = State::Str { osc: false, escape: false },
            b'(' | b')' | b'*' | b'+' | b'#' | b'%' | b' ' => self.state = State::EscapeOne,
            b'7' => self.saved = (self.row, self.col),
            b'8' => self.go(self.saved.0, self.saved.1),
            b'D' => self.line_feed(),
            b'E' => {
                self.col = 0;
                self.line_feed();
            }
            b'M' => self.row = self.row.saturating_sub(1),
            b'c' => {
                self.erase_screen();
                self.erase_past();
                (self.pen, self.face) = (Ansi::default(), 0);
            }
            0x1b => self.state = State::Escape,
            _ => {}
        }
    }

    fn quiet(&self) -> bool {
        self.muted || self.skipping
    }

    fn text(&mut self, bytes: &[u8]) {
        if self.quiet() {
            return;
        }
        let joined;
        let mut rest = if self.partial.is_empty() {
            bytes
        } else {
            self.partial.extend_from_slice(bytes);
            joined = std::mem::take(&mut self.partial);
            &joined[..]
        };
        while !rest.is_empty() {
            let (good, bad) = match std::str::from_utf8(rest) {
                Ok(s) => (s, None),
                Err(e) => (std::str::from_utf8(&rest[..e.valid_up_to()]).unwrap_or(""), Some(e.error_len())),
            };
            for c in good.chars() {
                self.put(c);
            }
            rest = &rest[good.len()..];
            match bad {
                None => break,
                Some(None) => {
                    self.partial = rest.to_vec();
                    break;
                }
                Some(Some(n)) => {
                    self.put('\u{fffd}');
                    rest = &rest[n..];
                }
            }
        }
    }

    fn control(&mut self, b: u8) {
        if self.quiet() {
            return;
        }
        match b {
            b'\n' | 0x0b | 0x0c => self.line_feed(),
            b'\r' => self.col = 0,
            0x08 => self.col = self.col.saturating_sub(1),
            b'\t' => {
                let n = 8 - self.col % 8;
                let (col, face) = (self.col, self.face);
                let line = self.line();
                // Over text a tab only moves.
                if line.cells.len() <= col {
                    line.pad_to(col);
                    line.cells.push(Cell { ch: '\t', face });
                    line.cells.resize(col + n, Cell { ch: FILLER, face });
                    line.dirty = true;
                }
                self.col += n;
            }
            _ => {}
        }
    }

    /// The cursor's line, made if the cursor is below the last one.
    fn line(&mut self) -> &mut Line {
        while self.top + self.row >= self.lines.len() {
            self.push_line();
        }
        &mut self.lines[self.top + self.row]
    }

    fn push_line(&mut self) {
        self.lines.push_back(Line { dirty: true, ..Default::default() });
        if self.lines.len() - self.top > self.rows {
            self.top += 1;
            self.row = self.row.saturating_sub(1);
        }
        // Nobody will read what the page would not keep either.
        while self.lines.len() > self.keep + self.rows {
            self.lines.pop_front();
            self.top = self.top.saturating_sub(1);
            self.removed_at = self.removed_at.map(|i| i.saturating_sub(1));
        }
    }

    fn line_feed(&mut self) {
        self.row += 1;
        self.line();
    }

    fn put(&mut self, c: char) {
        let w = c.width().unwrap_or(0);
        let face = self.face;
        if w == 0 {
            if !c.is_control() && self.col > 0 {
                let col = self.col - 1;
                let line = self.line();
                if col < line.cells.len() && line.marks.iter().filter(|(k, _)| *k == col).count() < 8 {
                    line.marks.push((col, c));
                    line.dirty = true;
                }
            }
            return;
        }
        if self.wrap && self.col + w > self.cols {
            self.col = 0;
            self.line_feed();
        }
        self.last_char = c;
        let col = self.col;
        let line = self.line();
        line.pad_to(col);
        line.split_at(col);
        line.split_at(col + w);
        if !line.marks.is_empty() {
            line.marks.retain(|(k, _)| !(col..col + w).contains(k));
        }
        for i in 0..w {
            let cell = Cell { ch: if i == 0 { c } else { FILLER }, face };
            match line.cells.get_mut(col + i) {
                Some(old) => *old = cell,
                None => line.cells.push(cell),
            }
        }
        line.dirty = true;
        self.col += w;
    }

    fn go(&mut self, row: usize, col: usize) {
        self.row = row.min(self.rows - 1);
        self.col = col.min(self.cols.max(self.col));
    }

    /// To a place on the screen. A program that had the whole screen may go
    /// to the last line to say goodbye (vim does): that is the next line
    /// here, not one below a screen of empty ones.
    fn go_to(&mut self, row: usize, col: usize) {
        if self.left_full_screen && self.top + row >= self.lines.len() {
            self.fresh_line();
            return self.go(self.row, col);
        }
        self.go(row, col);
    }

    /// Deletes `n` lines of the screen from line `row` of it.
    fn remove_lines(&mut self, row: usize, n: usize) {
        for _ in 0..n {
            let i = self.top + row;
            let Some(line) = self.lines.remove(i) else { break };
            if let Some(shown) = line.shown {
                self.removed += shown;
                self.removed_at = Some(self.removed_at.map_or(i, |a| a.min(i)));
            }
        }
        if self.lines.len() == self.top {
            self.lines.push_back(Line { dirty: true, glued: self.top == 0, ..Default::default() });
        }
    }

    fn erase_screen(&mut self) {
        // The first line stays where it is on the page.
        self.remove_lines(1, self.lines.len());
        self.lines[self.top].truncate(0);
        (self.row, self.col) = (0, 0);
    }

    /// Everything above the screen goes.
    fn erase_past(&mut self) {
        self.clear = true;
        self.lines.drain(..self.top);
        self.removed_at = self.removed_at.map(|i| i.saturating_sub(self.top));
        self.top = 0;
        if let Some(l) = self.lines.front_mut() {
            l.glued = true;
            l.dirty = true;
        }
    }

    /// A control sequence; false when it asks for the whole screen.
    fn csi(&mut self, params: &str, end: u8) -> bool {
        let private = params.starts_with(['?', '>', '<', '=']);
        let list = || params.trim_start_matches(['?', '>', '<', '=']).split(';');
        let mut numbers = list().map(|p| p.parse::<usize>().ok());
        if private {
            if params.starts_with('?') && (end == b'h' || end == b'l') {
                for mode in list() {
                    match mode {
                        "1" => self.application_keys = end == b'h',
                        "2004" => self.bracketed_paste = end == b'h',
                        "47" | "1047" | "1049" if end == b'h' && !self.skipping => return false,
                        "47" | "1047" | "1049" if end == b'l' => {
                            self.skipping = false;
                            self.left_full_screen = true;
                            self.events.push(Event::FullScreenEnd);
                        }
                        _ => {}
                    }
                }
            }
            return true;
        }
        if self.quiet() {
            return true;
        }
        let first = numbers.next().flatten();
        let n = first.unwrap_or(1).clamp(1, 10_000);
        let (row, col) = (self.row, self.col);
        match end {
            b'A' => self.row = row.saturating_sub(n),
            b'B' | b'e' => self.go(row + n, col),
            b'C' | b'a' => self.go(row, col + n),
            b'D' => self.col = col.saturating_sub(n),
            b'E' => self.go(row + n, 0),
            b'F' => (self.row, self.col) = (row.saturating_sub(n), 0),
            b'G' | b'`' => self.go(row, n - 1),
            b'd' => self.go_to(n - 1, col),
            b'H' | b'f' => self.go_to(n - 1, numbers.next().flatten().unwrap_or(1).max(1) - 1),
            b'J' => match first.unwrap_or(0) {
                0 => {
                    if self.top + row < self.lines.len() {
                        self.line().truncate(col);
                        self.remove_lines(row + 1, self.lines.len());
                    }
                }
                2 => self.erase_screen(),
                3 => self.erase_past(),
                _ => {}
            },
            b'K' => {
                let what = first.unwrap_or(0);
                let line = self.line();
                match what {
                    0 => line.truncate(col),
                    2 => line.truncate(0),
                    _ => self.blank(0, col + 1),
                }
            }
            b'X' => self.blank(col, col + n),
            b'P' => {
                let line = self.line();
                if col < line.cells.len() {
                    let end = (col + n).min(line.cells.len());
                    line.split_at(col);
                    line.split_at(end);
                    line.cells.drain(col..end);
                    line.marks.clear();
                    line.dirty = true;
                }
            }
            b'@' => {
                let line = self.line();
                if col < line.cells.len() {
                    line.split_at(col);
                    line.cells.splice(col..col, std::iter::repeat_n(Cell { ch: ' ', face: 0 }, n));
                    line.marks.clear();
                    line.dirty = true;
                }
            }
            b'M' => self.remove_lines(row, n),
            b'L' => {
                // The lines below are drawn again, so nothing is shown twice.
                let rest: Vec<Line> = self.lines.drain((self.top + row).min(self.lines.len())..).collect();
                let shown: usize = rest.iter().filter_map(|l| l.shown).sum();
                if shown > 0 {
                    self.removed += shown;
                    let at = self.top + row;
                    self.removed_at = Some(self.removed_at.map_or(at, |a| a.min(at)));
                }
                let glued = rest.first().is_some_and(|l| l.glued);
                for i in 0..n.min(self.rows - row.min(self.rows - 1)) {
                    self.lines.push_back(Line { dirty: true, glued: glued && i == 0, ..Default::default() });
                }
                self.lines.extend(rest.into_iter().map(|l| Line { shown: None, dirty: true, glued: false, ..l }));
                self.lines.truncate(self.top + self.rows);
            }
            b'b' => {
                for _ in 0..n.min(self.cols) {
                    self.put(self.last_char);
                }
            }
            b'm' => {
                self.pen.sgr(params);
                self.face = self.pen.id();
            }
            b's' => self.saved = (row, col),
            b'u' => self.go(self.saved.0, self.saved.1),
            b'n' if first == Some(6) => self.events.push(Event::Reply(format!("\x1b[{};{}R", row + 1, col + 1))),
            b'n' if first == Some(5) => self.events.push(Event::Reply("\x1b[0n".into())),
            b'c' => self.events.push(Event::Reply("\x1b[?6c".into())),
            _ => {}
        }
        true
    }

    /// Blanks columns `from..to` of the cursor's line.
    fn blank(&mut self, from: usize, to: usize) {
        let line = self.line();
        let to = to.min(line.cells.len());
        if from < to {
            line.split_at(from);
            line.split_at(to);
            line.cells[from..to].fill(Cell { ch: ' ', face: 0 });
            line.marks.retain(|(k, _)| !(from..to).contains(k));
            line.dirty = true;
        }
    }

    /// The shell's messages: `7133;TOKEN;NAME;DATA`. Others (titles, links)
    /// say nothing a page shows.
    fn osc(&mut self) {
        let osc = std::mem::take(&mut self.osc);
        let text = String::from_utf8_lossy(&osc);
        let mut parts = text.splitn(4, ';');
        if parts.next() != Some("7133") || parts.next() != Some(self.token.as_str()) {
            return;
        }
        let (name, data) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
        match name.as_str() {
            "start" => {
                self.muted = false;
                self.restart();
            }
            "prompt" => {
                (self.muted, self.skipping) = (false, false);
                self.fresh_line();
                (self.pen, self.face) = (Ansi::default(), 0);
            }
            "ready" => {
                self.muted = false;
                self.restart();
            }
            _ => {}
        }
        self.events.push(Event::Shell(name, data));
    }

    /// What changed on the page since the last call.
    pub fn take(&mut self) -> Update {
        let mut out = Update { clear: std::mem::take(&mut self.clear), ..Default::default() };
        let changed = self.lines.iter().position(|l| l.dirty || l.shown.is_none()).unwrap_or(self.lines.len());
        let from = self.removed_at.take().map_or(changed, |r| r.min(changed)).min(self.lines.len());
        out.back = std::mem::take(&mut self.removed);
        let mut at = 0;
        for l in self.lines.iter_mut().skip(from) {
            out.back += l.shown.unwrap_or(0);
            let start = at;
            if !l.glued {
                out.text.push('\n');
                at += 1;
            }
            l.render(&mut out, &mut at);
            l.shown = Some(at - start);
            l.dirty = false;
        }
        self.lines.drain(..self.top);
        self.top = 0;
        if let Some(l) = self.lines.get(self.row) {
            let after: usize = self.lines.iter().skip(self.row + 1).filter_map(|l| l.shown).sum();
            let own = l.chars_before(usize::MAX);
            out.cursor_back = after + own - l.chars_before(self.col);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page and its terminal: the text as the takes make it.
    struct Page {
        t: Terminal,
        text: String,
    }

    impl Page {
        fn new() -> Self {
            Page { t: Terminal::new(5, 20, 1000, "tok"), text: String::new() }
        }
        fn write(&mut self, s: &str) -> &mut Self {
            self.t.feed(s.as_bytes());
            self
        }
        fn see(&mut self) -> &str {
            let u = self.t.take();
            let keep = self.text.chars().count() - u.back;
            self.text = self.text.chars().take(keep).collect();
            if u.clear {
                self.text.clear();
            }
            self.text.push_str(&u.text);
            &self.text
        }
    }

    #[test]
    fn lines_grow_and_the_last_ones_change() {
        let mut p = Page::new();
        assert_eq!(p.write("one\r\ntwo").see(), "one\ntwo");
        assert_eq!(p.write(" and\r\nthree\r\n").see(), "one\ntwo and\nthree\n");
        assert_eq!(p.write("10%").see(), "one\ntwo and\nthree\n10%");
        assert_eq!(p.write("\r100%\r\n").see(), "one\ntwo and\nthree\n100%\n");
    }

    #[test]
    fn a_progress_bar_is_one_small_edit() {
        let mut p = Page::new();
        for i in 0..200 {
            p.write(&format!("line {i}\r\n"));
        }
        p.see();
        p.write("\r 10%\x1b[K\r 20%\x1b[K");
        assert_eq!(p.t.take(), Update { back: 1, text: "\n 20%".into(), ..Default::default() });
    }

    #[test]
    fn several_lines_are_redrawn() {
        let mut p = Page::new();
        p.write("$ build\r\na: 1\r\nb: 1\r\n");
        p.see();
        assert_eq!(p.write("\x1b[2A\x1b[2Ka: done\r\n\x1b[2Kb: 2\r\n").see(), "$ build\na: done\nb: 2\n");
        assert_eq!(p.write("\x1b[2A\x1b[Jgone").see(), "$ build\ngone");
        assert_eq!(p.write("\r\x1b[2Lnew\r\n").see(), "$ build\nnew\n\ngone");
        assert_eq!(p.write("\x1b[1M").see(), "$ build\nnew\ngone");
    }

    #[test]
    fn scrolled_lines_cannot_change() {
        let mut p = Page::new();
        p.write("1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7");
        assert_eq!(p.write("\x1b[99A\rX").see(), "1\n2\nX\n4\n5\n6\n7");
        // The same with a take in every step.
        let mut p = Page::new();
        for s in ["1\r\n", "2\r\n", "3\r\n", "4\r\n", "5\r\n", "6\r\n", "7"] {
            p.write(s).see();
        }
        assert_eq!(p.write("\x1b[99A\rX").see(), "1\n2\nX\n4\n5\n6\n7");
    }

    #[test]
    fn colours_are_faces() {
        let mut p = Page::new();
        p.write("a\x1b[1;31mred\x1b[0m \x1b[38;5;208mo\x1b[m");
        let u = p.t.take();
        assert_eq!(u.text, "ared o");
        let red = Ansi { fg: Some(1), bold: true, ..Default::default() }.id();
        let orange = Ansi { fg: Some(208), ..Default::default() }.id();
        assert_eq!(u.styles, [(1, 4, red), (5, 6, orange)]);
    }

    #[test]
    fn wide_characters_marks_and_tabs() {
        let mut p = Page::new();
        assert_eq!(p.write("日本\r\n").see(), "日本\n");
        assert_eq!(p.write("日本\x1b[3Dx").see(), "日本\n x本");
        assert_eq!(p.write("\r\ne\u{301}!").see(), "日本\n x本\ne\u{301}!");
        assert_eq!(p.write("\r\na\tb\x1b[5Dx").see().rsplit('\n').next(), Some("a   x   b"));
        // A character cut in two by a read.
        let mut p = Page::new();
        p.t.feed(&"é".as_bytes()[..1]);
        p.t.feed(&"é".as_bytes()[1..]);
        p.t.feed(b"\xffx");
        assert_eq!(p.see(), "é\u{fffd}x");
    }

    #[test]
    fn it_wraps_only_when_told() {
        let mut p = Page::new();
        assert_eq!(p.write("0123456789012345678901234").see(), "0123456789012345678901234");
        let mut p = Page::new();
        p.t.set_wrap(true);
        assert_eq!(p.write("0123456789012345678901234").see(), "01234567890123456789\n01234");
    }

    #[test]
    fn the_whole_screen_is_for_a_terminal() {
        let mut p = Page::new();
        let bytes = b"hi\r\n\x1b[?1049h\x1b[Hfull";
        assert_eq!(p.t.feed(bytes), 12);
        assert_eq!(p.t.take_events(), [Event::FullScreen]);
        p.t.skip_full_screen();
        assert_eq!(p.t.feed(&bytes[4..]), bytes.len() - 4);
        p.write("\x1b[?1049lback");
        assert_eq!(p.see(), "hi\nback");
        assert_eq!(p.t.take_events(), [Event::FullScreenEnd]);
        // The last line of the screen is the next one of the page.
        p.write("\x1b[4;1Hbye");
        assert_eq!(p.see(), "hi\nback\nbye");
    }

    #[test]
    fn the_shell_speaks_with_its_token() {
        let mut p = Page::new();
        p.write("out\x1b]7133;tok;prompt;1;/tmp\x07~ $ \x1b]7133;tok;ready\x07");
        assert_eq!(p.see(), "out\n~ $ ");
        assert_eq!(
            p.t.take_events(),
            [Event::Shell("prompt".into(), "1;/tmp".into()), Event::Shell("ready".into(), String::new())]
        );
        p.write("\x1b]7133;wrong;prompt;0;/\x07\x1b]0;title\x07");
        assert_eq!(p.t.take_events(), []);
        // The line handed to the shell is not shown.
        p.t.mute();
        p.write("eval ...\r\n\x1b]7133;tok;start\x07hello");
        assert_eq!(p.see(), "out\n~ $ hello");
        // After a restart the lines above stay as they are.
        assert_eq!(p.write("\x1b[5A\r\x1b[2Kbye").see(), "out\n~ $ bye");
    }

    #[test]
    fn clear_empties_the_page() {
        let mut p = Page::new();
        p.write("old\r\nolder\r\n").see();
        assert_eq!(p.write("\x1b[H\x1b[2J\x1b[3J").see(), "");
        assert_eq!(p.write("new\r\n").see(), "new\n");
    }

    #[test]
    fn a_flood_keeps_the_last_lines() {
        let mut p = Page::new();
        p.write("first\r\n").see();
        for i in 0..5000 {
            p.write(&format!("{i}\r\n"));
        }
        assert!(p.t.lines.len() <= 1005);
        assert!(p.see().ends_with("4998\n4999\n"));
        assert!(p.t.lines.len() <= 5);
    }

    #[test]
    fn the_cursor_and_questions_about_it() {
        let mut p = Page::new();
        p.write(">>> abc\x1b[2D\x1b[6n\x1b[?1h");
        assert_eq!(p.t.take().cursor_back, 2);
        assert_eq!(p.t.take_events(), [Event::Reply("\x1b[1;6R".into())]);
        assert!(p.t.application_keys);
    }
}
