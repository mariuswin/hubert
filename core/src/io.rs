//! Reading and writing plain-text files.
//!
//! Both functions are blocking and meant to run on a background thread:
//! the UI never waits on disk. Saving is atomic: the text goes into a
//! temporary file in the same directory, which is then renamed over the
//! target.

use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use helix_core::{LineEnding, Rope, line_ending::auto_detect_line_ending};

const UTF8_BOM: &str = "\u{feff}";

/// A file decoded into a rope, ready to become a [`crate::Buffer`].
#[derive(Debug, Clone)]
pub struct LoadedText {
    pub text: Rope,
    pub line_ending: LineEnding,
    pub has_bom: bool,
}

/// Decodes file contents. Only UTF-8 (with or without BOM) is accepted in
/// milestone 1; anything else is refused instead of being silently mangled.
pub fn decode(bytes: &[u8]) -> io::Result<LoadedText> {
    let s = std::str::from_utf8(bytes).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("not valid UTF-8 (byte {}); other encodings are not supported yet", e.valid_up_to()),
        )
    })?;
    let (s, has_bom) = match s.strip_prefix(UTF8_BOM) {
        Some(rest) => (rest, true),
        None => (s, false),
    };
    let text = Rope::from_str(s);
    let line_ending = auto_detect_line_ending(&text).unwrap_or(helix_core::NATIVE_LINE_ENDING);
    Ok(LoadedText { text, line_ending, has_bom })
}

/// Reads and decodes a file. A missing file yields an empty text, so
/// `hubert new.txt` works like in other editors.
pub fn load(path: &Path) -> io::Result<LoadedText> {
    match fs::read(path) {
        Ok(bytes) => decode(&bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            Ok(LoadedText { text: Rope::new(), line_ending: helix_core::NATIVE_LINE_ENDING, has_bom: false })
        }
        Err(e) => Err(e),
    }
}

/// Writes `text` to `path` atomically: temp file in the same directory,
/// fsync, then rename. Keeps the permissions of an existing file.
pub fn save_atomic(path: &Path, text: &Rope, has_bom: bool) -> io::Result<()> {
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let name = path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let tmp = dir.join(format!(".{}.hubert-{}.tmp", name.to_string_lossy(), std::process::id()));

    let result = (|| {
        let file = fs::File::create(&tmp)?;
        if let Ok(meta) = fs::metadata(path) {
            file.set_permissions(meta.permissions())?;
        }
        let mut w = BufWriter::with_capacity(1 << 16, file);
        if has_bom {
            w.write_all(UTF8_BOM.as_bytes())?;
        }
        for chunk in text.chunks() {
            w.write_all(chunk.as_bytes())?;
        }
        let file = w.into_inner().map_err(|e| e.into_error())?;
        file.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_strips_bom_and_detects_crlf() {
        let t = decode(b"\xEF\xBB\xBFa\r\nb\r\n").unwrap();
        assert!(t.has_bom);
        assert_eq!(t.text.to_string(), "a\r\nb\r\n");
        assert_eq!(t.line_ending, LineEnding::Crlf);
    }

    #[test]
    fn decode_rejects_invalid_utf8() {
        assert!(decode(b"ok \xFF\xFE").is_err());
    }

    #[test]
    fn save_round_trip_keeps_bom_and_is_atomic() {
        let dir = std::env::temp_dir().join(format!("hubert-io-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("f.txt");
        fs::write(&path, "old").unwrap();
        save_atomic(&path, &Rope::from_str("new\ntext\n"), true).unwrap();
        let back = load(&path).unwrap();
        assert!(back.has_bom);
        assert_eq!(back.text.to_string(), "new\ntext\n");
        // No temp files left behind.
        let names: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1, "{names:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn load_missing_file_is_empty() {
        let t = load(Path::new("/nonexistent/hubert/x.txt")).unwrap();
        assert_eq!(t.text.len_chars(), 0);
    }
}
