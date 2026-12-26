//! Contents for the picker's preview pane. Files and folders are read here,
//! on a background thread; the pane shows the result when it arrives.

use std::path::Path;

use hubert_core::io::{self, LoadedText};

use crate::fsops;

/// Files above this size are not previewed.
const MAX_BYTES: u64 = 4 << 20;
/// Folder entries listed at most.
const MAX_ENTRIES: usize = 2000;

/// What the pane shows for a path: the file's text, or a note why not.
pub enum Content {
    File(LoadedText),
    Listing(String),
    Note(String),
}

/// Reads `path` for the pane (blocks on the disk).
pub fn load(path: &Path) -> Content {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => return Content::Note(format!("{}: {e}", path.display())),
    };
    if meta.is_dir() {
        return match fsops::list_dir(path, false) {
            Ok(entries) => {
                let n = entries.len();
                let mut s: String = entries
                    .iter()
                    .take(MAX_ENTRIES)
                    .map(|e| format!("{}{}\n", e.name, if e.kind.is_dir() { "/" } else { "" }))
                    .collect();
                if n > MAX_ENTRIES {
                    s.push_str(&format!("… and {} more\n", n - MAX_ENTRIES));
                }
                if n == 0 {
                    s.push_str("(empty)\n");
                }
                Content::Listing(s)
            }
            Err(e) => Content::Note(format!("Cannot read {}: {e}", path.display())),
        };
    }
    if meta.len() > MAX_BYTES {
        return Content::Note(format!("{} MB: too large to preview", meta.len() >> 20));
    }
    match std::fs::read(path) {
        Ok(bytes) if bytes.iter().take(8192).any(|&b| b == 0) => Content::Note("Binary file".into()),
        Ok(bytes) => match io::decode(&bytes) {
            Ok(t) => Content::File(t),
            Err(e) => Content::Note(e.to_string()),
        },
        Err(e) => Content::Note(format!("Cannot read {}: {e}", path.display())),
    }
}
