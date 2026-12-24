//! Tree-sitter highlighting on a worker thread.
//!
//! The worker owns the parse tree and helix-core's language loader. The
//! editor sends it the opened text, every applied change set and requests
//! for "highlights of chars a..b at version v"; it answers with batches of
//! spans. Nothing on the render path ever waits for it: the editor keeps
//! the previous spans (moved through edits) until a new batch arrives.
//!
//! Grammars and queries come from helix's runtime directory
//! (`HELIX_RUNTIME`); without them the worker reports no language.

use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;

use helix_core::syntax::{HighlightEvent, Loader, Syntax};
use helix_core::{ChangeSet, Rope};

/// Spans of highlight scopes for chars `start..end` at `version`. Scope
/// indices refer to the list given to [`SyntaxWorker::spawn`].
#[derive(Debug, Clone)]
pub struct HighlightBatch {
    pub version: u64,
    pub start: usize,
    pub end: usize,
    pub spans: Vec<(usize, usize, u32)>,
}

#[derive(Debug)]
pub enum SyntaxEvent {
    /// The language picked for the opened text (`None`: no grammar).
    Language(Option<String>),
    Highlights(HighlightBatch),
}

enum Request {
    Open { version: u64, text: Rope, path: Option<PathBuf> },
    Edit { version: u64, changes: ChangeSet },
    Highlight { version: u64, start: usize, end: usize },
}

/// Handle to one buffer's syntax worker; dropping it stops the thread.
pub struct SyntaxWorker {
    tx: mpsc::Sender<Request>,
}

impl SyntaxWorker {
    /// Starts the worker. `scopes` are the highlight names the theme knows
    /// (`keyword`, `markup.heading.1`, …); captures map to the longest
    /// matching prefix. `emit` is called on the worker thread.
    pub fn spawn(scopes: Vec<String>, emit: impl Fn(SyntaxEvent) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("hubert-syntax".into())
            .spawn(move || run(rx, scopes, emit))
            .expect("spawn syntax worker");
        Self { tx }
    }

    pub fn open(&self, version: u64, text: Rope, path: Option<PathBuf>) {
        let _ = self.tx.send(Request::Open { version, text, path });
    }

    /// One applied change set; `version` is the buffer version after it.
    pub fn edit(&self, version: u64, changes: ChangeSet) {
        let _ = self.tx.send(Request::Edit { version, changes });
    }

    pub fn highlight(&self, version: u64, start: usize, end: usize) {
        let _ = self.tx.send(Request::Highlight { version, start, end });
    }
}

struct State {
    loader: Option<Loader>,
    scopes: Vec<String>,
    text: Rope,
    version: u64,
    syntax: Option<Syntax>,
}

fn run(rx: mpsc::Receiver<Request>, scopes: Vec<String>, emit: impl Fn(SyntaxEvent)) {
    let mut st = State { loader: None, scopes, text: Rope::new(), version: 0, syntax: None };
    while let Ok(first) = rx.recv() {
        // Take everything queued: edits are composed into one reparse and
        // only the newest highlight request is answered.
        let mut queue = vec![first];
        queue.extend(rx.try_iter());
        let mut highlight = None;
        let mut pending: Option<(Rope, ChangeSet)> = None;
        for req in queue {
            match req {
                Request::Open { version, text, path } => {
                    pending = None;
                    st.open(version, text, path, &emit);
                }
                Request::Edit { version, changes } => {
                    let old = st.text.clone();
                    changes.apply(&mut st.text);
                    st.version = version;
                    pending = Some(match pending.take() {
                        Some((first_old, acc)) => (first_old, acc.compose(changes)),
                        None => (old, changes),
                    });
                }
                Request::Highlight { version, start, end } => highlight = Some((version, start, end)),
            }
        }
        if let Some((old, changes)) = pending {
            st.reparse(&old, &changes);
        }
        if let Some((version, start, end)) = highlight
            && version == st.version
            && let Some(batch) = st.highlights(start, end)
        {
            emit(SyntaxEvent::Highlights(batch));
        }
    }
}

impl State {
    fn open(&mut self, version: u64, text: Rope, path: Option<PathBuf>, emit: &impl Fn(SyntaxEvent)) {
        self.text = text;
        self.version = version;
        self.syntax = None;
        let loader = self.loader.get_or_insert_with(|| {
            let loader = helix_core::config::default_lang_loader();
            loader.set_scopes(self.scopes.clone());
            loader
        });
        let lang = path
            .as_deref()
            .and_then(|p| loader.language_for_filename(p))
            .or_else(|| loader.language_for_shebang(self.text.slice(..)));
        let Some(lang) = lang else {
            emit(SyntaxEvent::Language(None));
            return;
        };
        match Syntax::new(self.text.slice(..), lang, loader) {
            Ok(s) => {
                self.syntax = Some(s);
                emit(SyntaxEvent::Language(Some(loader.language(lang).config().language_id.clone())));
            }
            Err(_) => emit(SyntaxEvent::Language(None)),
        }
    }

    fn reparse(&mut self, old: &Rope, changes: &ChangeSet) {
        let (Some(syntax), Some(loader)) = (self.syntax.as_mut(), self.loader.as_ref()) else { return };
        if syntax.update(old.slice(..), self.text.slice(..), changes, loader).is_err() {
            // A failed incremental parse leaves the tree unusable; start over.
            let lang = syntax.root_language();
            self.syntax = Syntax::new(self.text.slice(..), lang, loader).ok();
        }
    }

    fn highlights(&self, start: usize, end: usize) -> Option<HighlightBatch> {
        let (syntax, loader) = (self.syntax.as_ref()?, self.loader.as_ref()?);
        let text = &self.text;
        let end = end.min(text.len_chars());
        let start = start.min(end);
        let (b0, b1) = (text.char_to_byte(start) as u32, text.char_to_byte(end) as u32);
        let mut hl = syntax.highlighter(text.slice(..), loader, b0..b1);
        let mut stack: Vec<u32> = Vec::new();
        let mut pos = b0;
        let mut spans = Vec::new();
        let mut push = |from: u32, to: u32, scope: Option<&u32>| {
            if let Some(&s) = scope
                && to > from
            {
                let (a, b) = (text.byte_to_char(from as usize), text.byte_to_char(to as usize));
                match spans.last_mut() {
                    Some((_, last_end, last_scope)) if *last_end == a && *last_scope == s => *last_end = b,
                    _ => spans.push((a, b, s)),
                }
            }
        };
        loop {
            let next = hl.next_event_offset();
            if next == u32::MAX || next >= b1 {
                push(pos.max(b0), b1, stack.last());
                break;
            }
            if next > pos {
                push(pos.max(b0), next, stack.last());
                pos = next;
            }
            let (event, highlights) = hl.advance();
            if event == HighlightEvent::Refresh {
                stack.clear();
            }
            stack.extend(highlights.map(|h| h.get()));
            if hl.next_event_offset() < next {
                break; // the highlighter went backwards: stop rather than loop
            }
        }
        Some(HighlightBatch { version: self.version, start, end, spans })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Runs only where helix's runtime (grammars) is installed.
    fn runtime_available() -> bool {
        std::env::var_os("HELIX_RUNTIME")
            .map(PathBuf::from)
            .is_some_and(|p| p.join("grammars").join("rust.so").exists())
    }

    #[test]
    fn highlights_rust_and_follows_edits() {
        if !runtime_available() {
            eprintln!("skipped: HELIX_RUNTIME with grammars not set");
            return;
        }
        let scopes = vec!["keyword".to_string(), "string".to_string(), "comment".to_string()];
        let (tx, rx) = mpsc::channel();
        let w = SyntaxWorker::spawn(scopes, move |e| {
            let _ = tx.send(e);
        });
        let text = Rope::from_str("fn main() {\n    let s = \"hi\"; // note\n}\n");
        w.open(1, text.clone(), Some(PathBuf::from("main.rs")));
        match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            SyntaxEvent::Language(Some(l)) => assert_eq!(l, "rust"),
            e => panic!("unexpected {e:?}"),
        }
        w.highlight(1, 0, text.len_chars());
        let SyntaxEvent::Highlights(b) = rx.recv_timeout(Duration::from_secs(10)).unwrap() else { panic!() };
        let s = text.to_string();
        let find = |needle: &str| {
            let at = s.find(needle).unwrap();
            let c = text.byte_to_char(at);
            b.spans.iter().find(|(a, e, _)| *a <= c && c < *e).map(|x| x.2)
        };
        assert_eq!(find("fn"), Some(0));
        assert_eq!(find("let"), Some(0));
        assert_eq!(find("\"hi\""), Some(1));
        assert_eq!(find("// note"), Some(2));

        // Insert a line at the top: highlights follow the new positions.
        let tx2 = helix_core::Transaction::change(&text, [(0, 0, Some("// top\n".into()))].into_iter());
        let mut text2 = text.clone();
        tx2.apply(&mut text2);
        w.edit(2, tx2.changes().clone());
        w.highlight(2, 0, text2.len_chars());
        let SyntaxEvent::Highlights(b) = rx.recv_timeout(Duration::from_secs(10)).unwrap() else { panic!() };
        assert_eq!(b.version, 2);
        assert_eq!(b.spans.first().map(|s| (s.0, s.2)), Some((0, 2)));
        let fn_at = text2.to_string().find("fn").unwrap();
        assert!(b.spans.iter().any(|(a, _, sc)| *a == fn_at && *sc == 0));
    }
}
