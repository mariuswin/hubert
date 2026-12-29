//! Where picker candidates come from: the recent-files list, zoxide's
//! database, directory walks (gitignore-aware, like fd) and content search
//! (like ripgrep). Everything here may block and runs off the UI thread.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use grep_regex::RegexMatcherBuilder;
use grep_searcher::{BinaryDetection, SearcherBuilder, sinks::UTF8};
use ignore::{WalkBuilder, WalkState};

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// `~/x` for paths under the home directory.
pub fn abbreviate(p: &Path) -> String {
    let home = home();
    match p.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    }
}

fn state_dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/state")).join("hubert")
}

// ----- recent files ------------------------------------------------------

const RECENT_MAX: usize = 300;

/// Recently opened files, newest first, persisted in
/// `$XDG_STATE_HOME/hubert/recent-files`.
pub struct RecentFiles {
    path: PathBuf,
    pub files: Vec<PathBuf>,
}

impl RecentFiles {
    pub fn load() -> Self {
        Self::load_from(state_dir().join("recent-files"))
    }

    pub fn load_from(path: PathBuf) -> Self {
        let files = std::fs::read_to_string(&path)
            .map(|s| s.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect())
            .unwrap_or_default();
        RecentFiles { path, files }
    }

    /// Moves `file` to the front and saves the list (atomically).
    pub fn add(&mut self, file: &Path) {
        let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
        self.files.retain(|f| f != &file);
        self.files.insert(0, file);
        self.files.truncate(RECENT_MAX);
        let _ = self.save();
    }

    fn save(&self) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("tmp");
        let mut f = std::fs::File::create(&tmp)?;
        for p in &self.files {
            writeln!(f, "{}", p.display())?;
        }
        f.sync_all()?;
        std::fs::rename(tmp, &self.path)
    }

    /// Directories of the recent files, newest first, without duplicates.
    pub fn dirs(&self) -> Vec<PathBuf> {
        let mut seen = HashSet::new();
        self.files
            .iter()
            .filter_map(|f| if f.is_dir() { Some(f.clone()) } else { f.parent().map(Path::to_path_buf) })
            .filter(|d| seen.insert(d.clone()))
            .collect()
    }
}

// ----- zoxide -------------------------------------------------------------

/// Directories in zoxide's database, highest score first (empty when
/// zoxide is not installed).
pub fn zoxide_dirs() -> Vec<PathBuf> {
    Command::new("zoxide")
        .args(["query", "--list"])
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().map(PathBuf::from).collect())
        .unwrap_or_default()
}

/// Records a visit to `dir` in zoxide (fire and forget).
pub fn zoxide_add(dir: &Path) {
    if let Ok(mut child) = Command::new("zoxide")
        .arg("add")
        .arg("--")
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

// ----- directory walks -----------------------------------------------------

/// What a walk lists.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Files,
    Dirs,
}

/// Walks `root` like fd: hidden entries and git-ignored ones are skipped.
/// Sends batches of paths (relative to `root`) to `sink` until `limit` or
/// `cancel`. Returns the number found.
pub fn walk(
    root: &Path,
    kind: Kind,
    limit: usize,
    cancel: &AtomicBool,
    mut sink: impl FnMut(Vec<PathBuf>) -> bool,
) -> usize {
    let (tx, rx) = std::sync::mpsc::sync_channel::<PathBuf>(4096);
    let walker =
        WalkBuilder::new(root).hidden(true).git_ignore(true).require_git(false).follow_links(false).build_parallel();
    let root_buf = root.to_path_buf();
    let done = Arc::new(AtomicBool::new(false));
    let done2 = done.clone();
    let handle = std::thread::spawn(move || {
        walker.run(|| {
            let tx = tx.clone();
            let root = root_buf.clone();
            let done = done2.clone();
            Box::new(move |entry| {
                if done.load(Ordering::Relaxed) {
                    return WalkState::Quit;
                }
                let Ok(e) = entry else { return WalkState::Continue };
                if e.depth() == 0 {
                    return WalkState::Continue;
                }
                let is_dir = e.file_type().is_some_and(|t| t.is_dir());
                if (kind == Kind::Dirs) == is_dir
                    && let Ok(rel) = e.path().strip_prefix(&root)
                    && tx.send(rel.to_path_buf()).is_err()
                {
                    return WalkState::Quit;
                }
                WalkState::Continue
            })
        });
    });
    let mut count = 0;
    let mut batch = Vec::new();
    let mut last = std::time::Instant::now();
    for p in rx.iter() {
        if cancel.load(Ordering::Relaxed) || count >= limit {
            break;
        }
        batch.push(p);
        count += 1;
        if batch.len() >= 2000 || last.elapsed().as_millis() > 50 {
            if !sink(std::mem::take(&mut batch)) {
                break;
            }
            last = std::time::Instant::now();
        }
    }
    done.store(true, Ordering::Relaxed);
    drop(rx);
    if !batch.is_empty() {
        sink(batch);
    }
    let _ = handle.join();
    count
}

// ----- content search --------------------------------------------------------

/// One line found by [`grep`].
#[derive(Debug, Clone, PartialEq)]
pub struct GrepHit {
    /// Relative to the search root.
    pub path: PathBuf,
    /// 1-based line number.
    pub line: u64,
    /// Char column of the first match, 0-based.
    pub col: usize,
    pub text: String,
}

/// Lines under `root` matching every word of `query` (each a regular
/// expression, smart case, any order), like consult-ripgrep with ripgrep's
/// defaults: hidden and git-ignored files skipped, binary files skipped.
/// `literal`: all of `query`, spaces included, is one fixed string, as with
/// `rg -F`. Results go to `sink` in batches; stops at `limit` hits or on
/// `cancel`.
pub fn grep(
    root: &Path,
    query: &str,
    literal: bool,
    limit: usize,
    cancel: &AtomicBool,
    mut sink: impl FnMut(Vec<GrepHit>) -> bool,
) -> Result<usize, String> {
    let escaped;
    let words: Vec<&str> = if literal {
        if query.trim().is_empty() {
            return Ok(0);
        }
        escaped = regex::escape(query);
        vec![&escaped]
    } else {
        query.split_whitespace().collect()
    };
    if words.is_empty() {
        return Ok(0);
    }
    let build = |w: &str| {
        RegexMatcherBuilder::new()
            .case_smart(true)
            .build(w)
            .or_else(|_| RegexMatcherBuilder::new().case_smart(true).build(&regex::escape(w)))
            .map_err(|e| e.to_string())
    };
    let first = build(words[0])?;
    let rest: Vec<regex::Regex> = words[1..]
        .iter()
        .map(|w| {
            let ci = !w.chars().any(char::is_uppercase);
            regex::RegexBuilder::new(w)
                .case_insensitive(ci)
                .build()
                .or_else(|_| regex::RegexBuilder::new(&regex::escape(w)).case_insensitive(ci).build())
                .map_err(|e| e.to_string())
        })
        .collect::<Result<_, _>>()?;
    let first_re = {
        let ci = !words[0].chars().any(char::is_uppercase);
        regex::RegexBuilder::new(words[0])
            .case_insensitive(ci)
            .build()
            .or_else(|_| regex::RegexBuilder::new(&regex::escape(words[0])).case_insensitive(ci).build())
            .map_err(|e| e.to_string())?
    };

    let (tx, rx) = std::sync::mpsc::sync_channel::<GrepHit>(4096);
    let walker = WalkBuilder::new(root).hidden(true).git_ignore(true).require_git(false).build_parallel();
    let root_buf = root.to_path_buf();
    let done = Arc::new(AtomicBool::new(false));
    let done2 = done.clone();
    let handle = std::thread::spawn(move || {
        walker.run(|| {
            let tx = tx.clone();
            let root = root_buf.clone();
            let done = done2.clone();
            let matcher = first.clone();
            let rest = rest.clone();
            let first_re = first_re.clone();
            let mut searcher =
                SearcherBuilder::new().binary_detection(BinaryDetection::quit(b'\x00')).line_number(true).build();
            Box::new(move |entry| {
                if done.load(Ordering::Relaxed) {
                    return WalkState::Quit;
                }
                let Ok(e) = entry else { return WalkState::Continue };
                if !e.file_type().is_some_and(|t| t.is_file()) {
                    return WalkState::Continue;
                }
                let rel = e.path().strip_prefix(&root).unwrap_or(e.path()).to_path_buf();
                let mut quit = false;
                let _ = searcher.search_path(
                    &matcher,
                    e.path(),
                    UTF8(|line_no, line| {
                        let text = line.trim_end_matches(['\n', '\r']);
                        if !rest.iter().all(|r| r.is_match(text)) {
                            return Ok(true);
                        }
                        let col = first_re.find(text).map_or(0, |m| text[..m.start()].chars().count());
                        let hit = GrepHit { path: rel.clone(), line: line_no, col, text: text.to_string() };
                        if tx.send(hit).is_err() || done.load(Ordering::Relaxed) {
                            quit = true;
                            return Ok(false);
                        }
                        Ok(true)
                    }),
                );
                if quit { WalkState::Quit } else { WalkState::Continue }
            })
        });
    });
    let mut count = 0;
    let mut batch = Vec::new();
    let mut last = std::time::Instant::now();
    for hit in rx.iter() {
        if cancel.load(Ordering::Relaxed) || count >= limit {
            break;
        }
        batch.push(hit);
        count += 1;
        if batch.len() >= 500 || last.elapsed().as_millis() > 50 {
            if !sink(std::mem::take(&mut batch)) {
                break;
            }
            last = std::time::Instant::now();
        }
    }
    done.store(true, Ordering::Relaxed);
    drop(rx);
    if !batch.is_empty() {
        sink(batch);
    }
    let _ = handle.join();
    Ok(count)
}

/// The project root of `dir`: the nearest ancestor with a `.git`, else `dir`.
pub fn project_root(dir: &Path) -> PathBuf {
    dir.ancestors().find(|d| d.join(".git").exists()).unwrap_or(dir).to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> tempdir::Dir {
        let d = tempdir::Dir::new();
        std::fs::create_dir_all(d.0.join("src/deep")).unwrap();
        std::fs::create_dir_all(d.0.join(".hidden")).unwrap();
        std::fs::create_dir_all(d.0.join("target")).unwrap();
        std::fs::write(d.0.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(d.0.join("src/main.rs"), "fn main() {\n    println!(\"Hello world\");\n}\n").unwrap();
        std::fs::write(d.0.join("src/deep/lib.rs"), "pub fn hello() -> &'static str { \"world hello\" }\n").unwrap();
        std::fs::write(d.0.join(".hidden/x.rs"), "hello\n").unwrap();
        std::fs::write(d.0.join("target/out.rs"), "hello\n").unwrap();
        std::fs::write(d.0.join("bin.dat"), b"hello\x00\x01\x02").unwrap();
        d
    }

    mod tempdir {
        pub struct Dir(pub std::path::PathBuf);
        impl Dir {
            pub fn new() -> Self {
                use std::sync::atomic::{AtomicUsize, Ordering};
                static N: AtomicUsize = AtomicUsize::new(0);
                let p = std::env::temp_dir().join(format!(
                    "hubert-src-test-{}-{}",
                    std::process::id(),
                    N.fetch_add(1, Ordering::Relaxed)
                ));
                let _ = std::fs::remove_dir_all(&p);
                std::fs::create_dir_all(&p).unwrap();
                Dir(p)
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    #[test]
    fn walk_skips_hidden_and_ignored() {
        let d = tree();
        let cancel = AtomicBool::new(false);
        let mut files = Vec::new();
        walk(&d.0, Kind::Files, 100, &cancel, |b| {
            files.extend(b);
            true
        });
        files.sort();
        let files: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
        assert_eq!(files, vec!["bin.dat", "src/deep/lib.rs", "src/main.rs"]);
        let mut dirs = Vec::new();
        walk(&d.0, Kind::Dirs, 100, &cancel, |b| {
            dirs.extend(b);
            true
        });
        dirs.sort();
        assert_eq!(dirs, vec![PathBuf::from("src"), PathBuf::from("src/deep")]);
    }

    #[test]
    fn grep_needs_every_word_and_skips_binaries() {
        let d = tree();
        let cancel = AtomicBool::new(false);
        let mut hits = Vec::new();
        grep(&d.0, "world hello", false, 100, &cancel, |b| {
            hits.extend(b);
            true
        })
        .unwrap();
        hits.sort_by(|a, b| a.path.cmp(&b.path));
        let got: Vec<_> = hits.iter().map(|h| (h.path.display().to_string(), h.line, h.col)).collect();
        // Smart case: "hello" also matches "Hello".
        assert_eq!(got, vec![("src/deep/lib.rs".into(), 1, 34), ("src/main.rs".into(), 2, 20)]);
        // An upper-case letter makes the word case-sensitive.
        let mut hits = Vec::new();
        grep(&d.0, "Hello", false, 100, &cancel, |b| {
            hits.extend(b);
            true
        })
        .unwrap();
        assert_eq!(hits.len(), 1);
        // Invalid regex falls back to a literal.
        assert!(grep(&d.0, "fn(", false, 100, &cancel, |_| true).is_ok());
    }

    #[test]
    fn literal_grep_is_one_fixed_string() {
        let d = tree();
        let cancel = AtomicBool::new(false);
        let found = |q: &str| {
            let mut hits = Vec::new();
            grep(&d.0, q, true, 100, &cancel, |b| {
                hits.extend(b);
                true
            })
            .unwrap();
            hits.into_iter().map(|h| (h.path.display().to_string(), h.col)).collect::<Vec<_>>()
        };
        // The space is part of the string, and `(` is no regex.
        assert_eq!(found("world hello"), vec![("src/deep/lib.rs".into(), 34)]);
        assert_eq!(found("hello()"), vec![("src/deep/lib.rs".into(), 7)]);
        // `.` matches only a dot.
        assert!(found("hell.").is_empty());
        // The limit holds.
        let mut n = 0;
        grep(&d.0, "l", true, 1, &cancel, |b| {
            n += b.len();
            true
        })
        .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn recent_files_dedupe_and_persist() {
        let d = tempdir::Dir::new();
        let path = d.0.join("state/recent");
        let mut r = RecentFiles::load_from(path.clone());
        let a = d.0.join("a.txt");
        let b = d.0.join("b.txt");
        std::fs::write(&a, "").unwrap();
        std::fs::write(&b, "").unwrap();
        r.add(&a);
        r.add(&b);
        r.add(&a);
        let r2 = RecentFiles::load_from(path);
        assert_eq!(r2.files.len(), 2);
        assert!(r2.files[0].ends_with("a.txt"));
        assert_eq!(r2.dirs().len(), 1);
    }

    #[test]
    fn abbreviates_home() {
        let h = home();
        assert_eq!(abbreviate(&h.join("x/y")), "~/x/y");
    }
}
