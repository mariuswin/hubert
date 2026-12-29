//! Unsaved text survives a crash: every few seconds each modified buffer is
//! copied to `$XDG_STATE_HOME/hubert/recover/`, a plain folder.
//!
//! A copy is named after the buffer's file, slashes as `!`
//! (`!home!me!notes.md`, `untitled` for a buffer without one), behind
//! `PID-WINDOW-N~` while Hubert runs. It goes when the buffer is saved or
//! closed and when its window closes. After a crash the copies stay; the
//! next start drops the prefix, says how many there are, and
//! `recover-files` opens the folder.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::EntityId;
use hubert_core::Rope;

/// How often modified buffers are copied.
pub const EVERY: std::time::Duration = std::time::Duration::from_secs(5);

pub fn dir() -> PathBuf {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|h| h.join(".local/state")))
        .unwrap_or_else(std::env::temp_dir);
    state.join("hubert/recover")
}

/// `!home!me!notes.md` for `/home/me/notes.md`.
fn escaped(path: Option<&Path>) -> String {
    path.map_or_else(|| "untitled".into(), |p| p.to_string_lossy().replace('/', "!"))
}

/// The prefix of every copy window `window` of this process makes.
fn prefix(window: u64) -> String {
    format!("{}-{window}-", std::process::id())
}

/// One modified buffer as the sweep sees it.
pub struct Modified {
    pub id: EntityId,
    pub revision: usize,
    pub path: Option<PathBuf>,
    pub text: Rope,
}

/// The copies of one window.
#[derive(Default)]
pub struct Recovery {
    /// Per buffer: the revision copied and the copy's file.
    written: HashMap<EntityId, (usize, PathBuf)>,
}

impl Recovery {
    /// Copies what changed since the last sweep and deletes the copies of
    /// buffers no longer modified. `modified` lists every modified buffer
    /// of the window. Writes on the calling thread: the texts are small and
    /// the folder is local; returns quietly on errors.
    pub fn sweep(&mut self, window: u64, modified: Vec<Modified>) {
        let dir = dir();
        let live: HashSet<EntityId> = modified.iter().map(|m| m.id).collect();
        self.written.retain(|id, (_, file)| {
            let keep = live.contains(id);
            if !keep {
                let _ = std::fs::remove_file(file);
            }
            keep
        });
        for m in modified {
            if self.written.get(&m.id).is_some_and(|(rev, _)| *rev == m.revision) {
                continue;
            }
            if std::fs::create_dir_all(&dir).is_err() {
                return;
            }
            let file = dir.join(format!("{}{}~{}", prefix(window), m.id.as_u64(), escaped(m.path.as_deref())));
            let tmp = file.with_extension("tmp~");
            let ok = std::fs::File::create(&tmp)
                .and_then(|f| m.text.write_to(std::io::BufWriter::new(f)))
                .and_then(|_| std::fs::rename(&tmp, &file));
            if ok.is_ok() {
                self.written.insert(m.id, (m.revision, file));
            }
        }
    }
}

/// Deletes the copies of `window` (closed, its changes kept or discarded).
pub fn forget_window(window: u64) {
    let prefix = prefix(window);
    for e in std::fs::read_dir(dir()).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Copies left by a Hubert that ended without closing its windows get their
/// plain name; returns how many recovered copies the folder holds.
pub fn collect_leftovers() -> usize {
    collect_in(&dir(), |pid| Path::new(&format!("/proc/{pid}")).exists())
}

fn collect_in(dir: &Path, alive: impl Fn(u32) -> bool) -> usize {
    let mut count = 0;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".tmp~") {
            let _ = std::fs::remove_file(e.path());
            continue;
        }
        let owner = name.split_once('-').and_then(|(pid, _)| pid.parse::<u32>().ok());
        match (owner, name.split_once('~')) {
            (Some(pid), _) if alive(pid) => {}
            (Some(_), Some((_, plain))) => {
                let mut target = dir.join(plain);
                let mut n = 1;
                while target.exists() {
                    target = dir.join(format!("{plain}.{n}"));
                    n += 1;
                }
                if std::fs::rename(e.path(), &target).is_ok() {
                    count += 1;
                }
            }
            _ => count += 1,
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leftovers_get_plain_names_and_live_copies_stay() {
        let d = std::env::temp_dir().join(format!("hubert-recover-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("1-1-5~!home!me!notes.md"), "a").unwrap();
        std::fs::write(d.join("2-1-6~!home!me!notes.md"), "b").unwrap();
        std::fs::write(d.join("3-1-7~untitled"), "c").unwrap();
        std::fs::write(d.join("9-1-8~untitled.tmp~"), "half").unwrap();
        // Process 3 still runs.
        assert_eq!(collect_in(&d, |pid| pid == 3), 2);
        let mut names: Vec<String> =
            std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["!home!me!notes.md", "!home!me!notes.md.1", "3-1-7~untitled"]);
        // Plain names count again at the next start.
        assert_eq!(collect_in(&d, |pid| pid == 3), 2);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_sweep_copies_changes_and_drops_saved_buffers() {
        let d = std::env::temp_dir().join(format!("hubert-sweep-{}", std::process::id()));
        // SAFETY: test-only; no other test reads XDG_STATE_HOME.
        unsafe { std::env::set_var("XDG_STATE_HOME", &d) };
        let id = EntityId::from(7u64);
        let mut r = Recovery::default();
        let m = |rev, text: &str| Modified { id, revision: rev, path: Some("/x/a.txt".into()), text: Rope::from(text) };
        r.sweep(4, vec![m(1, "one")]);
        let file = dir().join(format!("{}{}~!x!a.txt", prefix(4), id.as_u64()));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "one");
        r.sweep(4, vec![m(2, "two")]);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "two");
        r.sweep(4, vec![]);
        assert!(!file.exists());
        r.sweep(4, vec![m(3, "three")]);
        forget_window(4);
        assert!(!file.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
