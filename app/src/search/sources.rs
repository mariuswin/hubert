//! Where picker candidates come from: the recent-files list, zoxide's
//! database, file lists from `fd` and content search with `rg`. Both are run
//! as programs, as consult does, so their own configuration and ignore files
//! apply. Everything here may block and runs off the UI thread.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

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

/// Lists `root` with `fd`: hidden entries and git-ignored ones are skipped
/// (also outside a git repository). Sends batches of paths (relative to
/// `root`) to `sink` until `limit` or `cancel`. Returns the number found;
/// none when `fd` is missing.
pub fn walk(
    root: &Path,
    kind: Kind,
    limit: usize,
    cancel: &AtomicBool,
    mut sink: impl FnMut(Vec<PathBuf>) -> bool,
) -> usize {
    let types: &[&str] = match kind {
        Kind::Files => &["--type", "file", "--type", "symlink"],
        Kind::Dirs => &["--type", "directory"],
    };
    let Ok(mut child) = Command::new("fd")
        .args(types)
        .args(["--print0", "--color", "never", "--no-require-git"])
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return 0;
    };
    let mut reader = BufReader::new(child.stdout.take().expect("piped"));
    let (mut count, mut batch, mut last) = (0, Vec::new(), std::time::Instant::now());
    let mut record = Vec::new();
    while count < limit && !cancel.load(Ordering::Relaxed) {
        record.clear();
        match reader.read_until(0, &mut record) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if record.last() == Some(&0) {
            record.pop();
        }
        let text = String::from_utf8_lossy(&record);
        let rel = text.strip_prefix("./").unwrap_or(&text).trim_end_matches('/');
        if rel.is_empty() {
            continue;
        }
        batch.push(PathBuf::from(rel));
        count += 1;
        if batch.len() >= 2000 || last.elapsed().as_millis() > 50 {
            if !sink(std::mem::take(&mut batch)) {
                break;
            }
            last = std::time::Instant::now();
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    if !batch.is_empty() {
        sink(batch);
    }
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

/// Case-insensitive unless `word` has an upper-case letter (smart case).
fn word_regex(word: &str, literal: bool) -> Result<regex::Regex, String> {
    let ci = !word.chars().any(char::is_uppercase);
    let build = |p: &str| regex::RegexBuilder::new(p).case_insensitive(ci).build();
    if literal { build(&regex::escape(word)) } else { build(word).or_else(|_| build(&regex::escape(word))) }
        .map_err(|e| e.to_string())
}

/// Lines under `root` matching every word of `query` (each a regular
/// expression, smart case, any order), like consult-ripgrep: `rg` searches
/// for the first word with its defaults (hidden, git-ignored and binary
/// files skipped) and the other words filter its lines. `literal`: all of
/// `query`, spaces included, is one fixed string (`rg -F`). Results go to
/// `sink` in batches; stops at `limit` hits or on `cancel`.
pub fn grep(
    root: &Path,
    query: &str,
    literal: bool,
    limit: usize,
    cancel: &AtomicBool,
    mut sink: impl FnMut(Vec<GrepHit>) -> bool,
) -> Result<usize, String> {
    let words: Vec<&str> = if literal { vec![query] } else { query.split_whitespace().collect() };
    if query.trim().is_empty() || words.is_empty() {
        return Ok(0);
    }
    let first = word_regex(words[0], literal)?;
    let rest: Vec<regex::Regex> = words[1..].iter().map(|w| word_regex(w, false)).collect::<Result<_, _>>()?;
    // A first word that is no valid regex is searched for as it stands.
    let fixed = literal || regex::Regex::new(words[0]).is_err();
    let mut cmd = Command::new("rg");
    cmd.args(["--null", "--line-number", "--no-column", "--no-heading", "--color", "never"])
        .args(["--no-require-git", "--smart-case"]);
    if fixed {
        cmd.arg("--fixed-strings");
    }
    let mut child = cmd
        .arg("--regexp")
        .arg(words[0])
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run rg: {e}"))?;
    let mut reader = BufReader::new(child.stdout.take().expect("piped"));
    let (mut count, mut batch, mut last) = (0, Vec::new(), std::time::Instant::now());
    let mut line = Vec::new();
    while count < limit && !cancel.load(Ordering::Relaxed) {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        // path NUL line-number : text
        let Some(nul) = line.iter().position(|&b| b == 0) else { continue };
        let path = String::from_utf8_lossy(&line[..nul]).into_owned();
        let rest_bytes = String::from_utf8_lossy(&line[nul + 1..]);
        let Some((num, text)) = rest_bytes.split_once(':') else { continue };
        let Ok(line_no) = num.parse::<u64>() else { continue };
        let text = text.trim_end_matches(['\n', '\r']);
        if !rest.iter().all(|r| r.is_match(text)) {
            continue;
        }
        let col = first.find(text).map_or(0, |m| text[..m.start()].chars().count());
        let path = path.strip_prefix("./").unwrap_or(&path);
        batch.push(GrepHit { path: PathBuf::from(path), line: line_no, col, text: text.to_string() });
        count += 1;
        if batch.len() >= 500 || last.elapsed().as_millis() > 50 {
            if !sink(std::mem::take(&mut batch)) {
                break;
            }
            last = std::time::Instant::now();
        }
    }
    let _ = child.kill();
    let status = child.wait();
    if !batch.is_empty() {
        sink(batch);
    }
    // Exit 2 is an error (1 only means no match); say it when nothing came.
    if count == 0 && status.is_ok_and(|s| s.code() == Some(2)) {
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            let _ = e.read_to_string(&mut err);
        }
        return Err(err.lines().next().unwrap_or("rg failed").to_string());
    }
    Ok(count)
}

/// The project root of `dir`: the nearest ancestor with a `.git`, else `dir`.
pub fn project_root(dir: &Path) -> PathBuf {
    // Inside a .vc folder (vc-folder.scm) that is the project.
    dir.ancestors()
        .find(|d| d.join(".git").exists() || (d.file_name().is_some_and(|n| n == ".vc") && d.join(".state").exists()))
        .unwrap_or(dir)
        .to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vc_folder_is_a_project_of_its_own() {
        let d = tempdir::Dir::new();
        std::fs::create_dir_all(d.0.join(".git")).unwrap();
        std::fs::create_dir_all(d.0.join(".vc/log/a")).unwrap();
        assert_eq!(project_root(&d.0.join(".vc/log/a")), d.0);
        std::fs::write(d.0.join(".vc/.state"), "()").unwrap();
        assert_eq!(project_root(&d.0.join(".vc/log/a")), d.0.join(".vc"));
    }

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
