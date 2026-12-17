//! Generates a deterministic test file for the scroll benchmark.
//!
//! usage: hubert-gen-text OUT [LINES]   (default 100000 lines)
//!
//! The mix: prose paragraphs of varying length (many wrap at typical
//! widths), code-like lines with tab indentation, short lines, blank lines
//! and some non-ASCII text, so shaping, tab stops and soft wrap all work.

use std::io::{BufWriter, Write};

#[rustfmt::skip]
const WORDS: &[&str] = &[
    "the", "editor", "lays", "out", "only", "visible", "lines", "with", "proportional", "text", "and",
    "keeps", "a", "height", "index", "of", "every", "line", "so", "scrolling", "stays", "smooth", "on",
    "large", "files", "rope", "selection", "transaction", "history", "glyph", "shaping", "wrap", "pixel",
    "cursor", "goal", "Hubert", "Guile", "Scheme", "GPUI", "Wayland", "illumination", "minimum", "WWW",
    "lily", "mammoth", "naïve", "café", "Straße", "über", "façade", "jalapeño", "Ελληνικά", "кириллица", "→",
    "—", "“quoted”",
];

const CODE: &[&str] = &[
    "fn layout_line(&mut self, line: usize) -> Arc<LineLayout> {",
    "let (row, x) = layout.position_of_byte(byte);",
    "if self.scroll.offset < layout.height() { break; }",
    "for piece in &layout.pieces { piece.line.paint(origin, rh, window, cx); }",
    "(define-command (delete-line) \"Delete the current line.\" (delete-lines (current-selection)))",
    "return Err(io::Error::new(io::ErrorKind::InvalidData, \"not UTF-8\"));",
    "}",
    "// The height index maps y to line in O(log n).",
];

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(out) = args.next() else {
        eprintln!("usage: hubert-gen-text OUT [LINES]");
        std::process::exit(2);
    };
    let lines: usize = args.next().map_or(100_000, |s| s.parse().expect("LINES must be a number"));
    let mut w = BufWriter::new(std::fs::File::create(&out).expect("cannot create output file"));
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut rnd = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    for i in 0..lines {
        let kind = rnd(10);
        let mut line = String::new();
        match kind {
            0 => {}
            1..=3 => {
                let depth = rnd(4);
                line.push_str(&"\t".repeat(depth));
                line.push_str(CODE[rnd(CODE.len())]);
            }
            4 => line.push_str(&format!("{i:>6}: short line")),
            _ => {
                // Prose: 4 to ~60 words; long ones wrap.
                let n = 4 + rnd(if kind == 9 { 60 } else { 18 });
                for k in 0..n {
                    if k > 0 {
                        line.push(' ');
                    }
                    let word = WORDS[rnd(WORDS.len())];
                    if k == 0 {
                        let mut c = word.chars();
                        if let Some(f) = c.next() {
                            line.extend(f.to_uppercase());
                            line.push_str(c.as_str());
                        }
                    } else {
                        line.push_str(word);
                    }
                }
                line.push('.');
            }
        }
        writeln!(w, "{line}").expect("write failed");
    }
    w.flush().expect("write failed");
    eprintln!("wrote {lines} lines to {out}");
}
