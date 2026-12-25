//! File operations for the file browser: listing, natural sort, the
//! freedesktop trash (on the file's own drive), copy and move.
//!
//! Every function here may block on the disk and runs on a background
//! thread.

use std::cmp::Ordering;
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    File,
    Executable,
    Symlink,
    SymlinkDir,
}

impl EntryKind {
    pub fn is_dir(self) -> bool {
        matches!(self, EntryKind::Dir | EntryKind::SymlinkDir)
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// The entries of `dir`, directories first, then natural name order (like
/// `ls -v --group-directories-first`). Dotfiles only with `hidden`.
pub fn list_dir(dir: &Path, hidden: bool) -> io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir)? {
        let Ok(e) = e else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        if !hidden && name.starts_with('.') {
            continue;
        }
        let path = e.path();
        let Ok(lmeta) = fs::symlink_metadata(&path) else { continue };
        let kind = if lmeta.file_type().is_symlink() {
            if fs::metadata(&path).is_ok_and(|m| m.is_dir()) { EntryKind::SymlinkDir } else { EntryKind::Symlink }
        } else if lmeta.is_dir() {
            EntryKind::Dir
        } else if lmeta.permissions().mode() & 0o111 != 0 {
            EntryKind::Executable
        } else {
            EntryKind::File
        };
        out.push(Entry { path, name, kind, size: lmeta.len(), modified: lmeta.modified().ok() });
    }
    out.sort_by(|a, b| b.kind.is_dir().cmp(&a.kind.is_dir()).then_with(|| natural_cmp(&a.name, &b.name)));
    Ok(out)
}

/// Compares names with digit runs as numbers ("file2" < "file10").
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    // Case only breaks ties between otherwise equal names.
    let mut tie = Ordering::Equal;
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return tie.then_with(|| a.cmp(b)),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let mut n = String::new();
                while let Some(c) = x.peek().copied().filter(char::is_ascii_digit) {
                    n.push(c);
                    x.next();
                }
                let mut m = String::new();
                while let Some(d) = y.peek().copied().filter(char::is_ascii_digit) {
                    m.push(d);
                    y.next();
                }
                let (nt, mt) = (n.trim_start_matches('0'), m.trim_start_matches('0'));
                let o = nt.len().cmp(&mt.len()).then_with(|| nt.cmp(mt));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                if tie == Ordering::Equal {
                    tie = c.cmp(&d);
                }
                x.next();
                y.next();
            }
        }
    }
}

/// `12K`, `3.4M` (like `ls -h`).
pub fn human_size(n: u64) -> String {
    const UNITS: [&str; 6] = ["", "K", "M", "G", "T", "P"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u + 1 < UNITS.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n}")
    } else if v < 10.0 {
        format!("{v:.1}{}", UNITS[u])
    } else {
        format!("{v:.0}{}", UNITS[u])
    }
}

pub fn format_time(t: SystemTime) -> String {
    let dt: chrono::DateTime<chrono::Local> = t.into();
    dt.format("%Y-%m-%d %H:%M").to_string()
}

// ----- trash -------------------------------------------------------------

fn data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::search::sources::home().join(".local/share"))
}

fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// The trash directory for `path`, and the path to record in its info file.
///
/// Files on the home drive go to `$XDG_DATA_HOME/Trash`. Files on another
/// drive (or btrfs subvolume) go to `.Trash-$uid` at the top of their own
/// device, so trashing is a rename instead of a copy to the home drive.
fn trash_dir_for(path: &Path) -> io::Result<(PathBuf, String)> {
    let abs = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir()?.join(path) };
    let parent = abs.parent().ok_or_else(|| io::Error::other("cannot trash /"))?;
    let dev = fs::metadata(parent)?.dev();
    let home_trash = data_home().join("Trash");
    let home_dev = fs::metadata(home_trash.ancestors().find(|p| p.exists()).unwrap_or(Path::new("/")))?.dev();
    if dev == home_dev {
        return Ok((home_trash, abs.to_string_lossy().into_owned()));
    }
    // The highest ancestor on the same device.
    let mut top = parent.to_path_buf();
    while let Some(up) = top.parent() {
        if fs::metadata(up).map(|m| m.dev()).ok() != Some(dev) {
            break;
        }
        top = up.to_path_buf();
    }
    let rel = abs.strip_prefix(&top).unwrap_or(&abs).to_string_lossy().into_owned();
    Ok((top.join(format!(".Trash-{}", uid())), rel))
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Moves `path` to the trash (freedesktop.org trash specification).
pub fn trash(path: &Path) -> io::Result<PathBuf> {
    let (dir, recorded) = trash_dir_for(path)?;
    let files = dir.join("files");
    let info = dir.join("info");
    fs::create_dir_all(&files)?;
    fs::create_dir_all(&info)?;
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    let base = path.file_name().ok_or_else(|| io::Error::other("no file name"))?.to_string_lossy().into_owned();
    let date = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
    for n in 1.. {
        let name = if n == 1 { base.clone() } else { format!("{base}.{n}") };
        let info_path = info.join(format!("{name}.trashinfo"));
        // Creating the info file first reserves the name atomically.
        match fs::OpenOptions::new().write(true).create_new(true).open(&info_path) {
            Ok(mut f) => {
                use std::io::Write;
                write!(f, "[Trash Info]\nPath={}\nDeletionDate={date}\n", percent_encode(&recorded))?;
                let target = files.join(&name);
                if let Err(e) = fs::rename(path, &target) {
                    let _ = fs::remove_file(&info_path);
                    return Err(e);
                }
                return Ok(target);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

/// Deletes `path` permanently (recursively for directories).
pub fn delete(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) }
}

// ----- copy and move ---------------------------------------------------------

/// Copies `from` (file, symlink or directory tree) to `to`, which must not
/// exist.
pub fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    if to.exists() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} exists", to.display())));
    }
    let meta = fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(from)?, to)
    } else if meta.is_dir() {
        fs::create_dir(to)?;
        for e in fs::read_dir(from)? {
            let e = e?;
            copy_tree(&e.path(), &to.join(e.file_name()))?;
        }
        fs::set_permissions(to, meta.permissions())
    } else {
        fs::copy(from, to).map(|_| ())
    }
}

/// Moves `from` to `to` (rename; copy and delete across drives).
pub fn move_path(from: &Path, to: &Path) -> io::Result<()> {
    if to.exists() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} exists", to.display())));
    }
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
            copy_tree(from, to)?;
            delete(from)
        }
        Err(e) => Err(e),
    }
}

/// Creates `name` in `dir`: a directory if it ends with `/`, else an empty
/// file. Missing parents are created.
pub fn create(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let path = dir.join(name.trim_end_matches('/'));
    if path.exists() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} already exists", path.display())));
    }
    if name.ends_with('/') {
        fs::create_dir_all(&path)?;
    } else {
        if let Some(p) = path.parent() {
            fs::create_dir_all(p)?;
        }
        fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
    }
    Ok(path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub struct TempDir(pub PathBuf);
    impl TempDir {
        pub fn new() -> Self {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static N: AtomicUsize = AtomicUsize::new(0);
            let p = std::env::temp_dir().join(format!(
                "hubert-fsops-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["file10", "File2", "file1", "a", "B", "file02b"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, vec!["a", "B", "file1", "File2", "file02b", "file10"]);
    }

    #[test]
    fn listing_groups_dirs_and_hides_dotfiles() {
        let d = TempDir::new();
        fs::create_dir(d.0.join("zdir")).unwrap();
        fs::create_dir(d.0.join(".hid")).unwrap();
        fs::write(d.0.join("a.txt"), "x").unwrap();
        fs::write(d.0.join(".env"), "x").unwrap();
        let names: Vec<_> = list_dir(&d.0, false).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, vec!["zdir", "a.txt"]);
        let names: Vec<_> = list_dir(&d.0, true).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, vec![".hid", "zdir", ".env", "a.txt"]);
    }

    #[test]
    fn trash_writes_info_and_avoids_name_clashes() {
        let d = TempDir::new();
        // Point the home trash into the temp dir (same device as the file).
        let data = d.0.join("data");
        fs::create_dir_all(&data).unwrap();
        // SAFETY: tests touching XDG_DATA_HOME run in this one test only.
        unsafe { std::env::set_var("XDG_DATA_HOME", &data) };
        let f = d.0.join("doc file.txt");
        fs::write(&f, "1").unwrap();
        let t1 = trash(&f).unwrap();
        fs::write(&f, "2").unwrap();
        let t2 = trash(&f).unwrap();
        assert!(!f.exists());
        assert_eq!(fs::read_to_string(&t1).unwrap(), "1");
        assert_eq!(fs::read_to_string(&t2).unwrap(), "2");
        assert!(t2.ends_with("doc file.txt.2"));
        let info = fs::read_to_string(data.join("Trash/info/doc file.txt.trashinfo")).unwrap();
        assert!(info.starts_with("[Trash Info]\nPath=/"));
        assert!(info.contains("doc%20file.txt\nDeletionDate="));
    }

    #[test]
    fn copy_move_create() {
        let d = TempDir::new();
        fs::create_dir_all(d.0.join("src/sub")).unwrap();
        fs::write(d.0.join("src/sub/f"), "hi").unwrap();
        copy_tree(&d.0.join("src"), &d.0.join("dst")).unwrap();
        assert_eq!(fs::read_to_string(d.0.join("dst/sub/f")).unwrap(), "hi");
        assert!(copy_tree(&d.0.join("src"), &d.0.join("dst")).is_err());
        move_path(&d.0.join("dst"), &d.0.join("moved")).unwrap();
        assert!(d.0.join("moved/sub/f").exists() && !d.0.join("dst").exists());
        let p = create(&d.0, "new/dir/").unwrap();
        assert!(p.is_dir());
        let p = create(&d.0, "deep/er/file.txt").unwrap();
        assert!(p.is_file());
        assert!(create(&d.0, "deep/er/file.txt").is_err());
        assert_eq!(human_size(512), "512");
        assert_eq!(human_size(12 * 1024), "12K");
        assert_eq!(human_size(3_500_000), "3.3M");
    }
}
