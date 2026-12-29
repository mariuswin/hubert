//! Cursors and motions for [`Buffer`] that make or move several cursors
//! at once: a cursor added at a position, the next or every occurrence of
//! the selected text, a selection split into its lines, seeking a
//! character on the line, paragraph motion. A child module of `buffer`.

use helix_core::{Range, Rope, Selection, SmallVec};

use super::{Buffer, line_end};

/// A word character, for picking the word under a bare cursor.
fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The word around (or touching) `pos`, if any.
fn word_at(text: &Rope, pos: usize) -> Option<(usize, usize)> {
    let len = text.len_chars();
    let mut from = pos;
    while from > 0 && word_char(text.char(from - 1)) {
        from -= 1;
    }
    let mut to = pos;
    while to < len && word_char(text.char(to)) {
        to += 1;
    }
    (from < to).then_some((from, to))
}

/// Every start of `needle` in `text`, in order, not overlapping.
fn occurrences(text: &Rope, needle: &str) -> Vec<usize> {
    let hay = text.to_string();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(i) = hay[at..].find(needle) {
        let byte = at + i;
        found.push(text.byte_to_char(byte));
        at = byte + needle.len().max(1);
    }
    found
}

/// Whether line `line` holds only whitespace.
fn blank(text: &Rope, line: usize) -> bool {
    text.line(line).chars().all(char::is_whitespace)
}

impl Buffer {
    /// Adds a cursor at `pos` (from the layout: the row above or below);
    /// it becomes the primary one.
    pub fn add_cursor(&mut self, pos: usize) {
        self.commit_pending();
        let pos = pos.min(self.text.len_chars());
        if self.selection.iter().any(|r| r.head == pos && r.is_empty()) {
            return;
        }
        self.selection = self.selection.clone().push(Range::point(pos));
    }

    /// Ctrl+D: a bare cursor selects its word; a selection adds the next
    /// occurrence of its text after the last range (wrapping around), as
    /// the primary range.
    pub fn select_next_occurrence(&mut self) {
        self.commit_pending();
        let primary = self.selection.primary();
        if primary.is_empty() {
            if let Some((from, to)) = word_at(&self.text, primary.head) {
                let i = self.selection.primary_index();
                self.selection = self.selection.clone().replace(i, Range::new(from, to));
            }
            return;
        }
        let needle: String = primary.fragment(self.text.slice(..)).into();
        let starts = occurrences(&self.text, &needle);
        let last = self.selection.iter().map(|r| r.to()).max().unwrap_or(0);
        let n = needle.chars().count();
        let taken = |s: usize| self.selection.iter().any(|r| r.from() == s && r.to() == s + n);
        let next = starts.iter().copied().find(|&s| s >= last && !taken(s));
        let next = next.or_else(|| starts.iter().copied().find(|&s| !taken(s)));
        if let Some(s) = next {
            self.selection = self.selection.clone().push(Range::new(s, s + n));
        }
    }

    /// Ctrl+Shift+D: every occurrence of the primary selection's text (or
    /// of the word at the cursor) gets a range of its own.
    pub fn select_all_occurrences(&mut self) {
        self.commit_pending();
        let primary = self.selection.primary();
        let (from, to) = if primary.is_empty() {
            match word_at(&self.text, primary.head) {
                Some(w) => w,
                None => return,
            }
        } else {
            (primary.from(), primary.to())
        };
        let needle: String = self.text.slice(from..to).into();
        let n = to - from;
        let starts = occurrences(&self.text, &needle);
        let primary = starts.iter().position(|&s| s == from).unwrap_or(0);
        let ranges: SmallVec<[Range; 1]> = starts.iter().map(|&s| Range::new(s, s + n)).collect();
        if !ranges.is_empty() {
            self.selection = Selection::new(ranges, primary);
        }
    }

    /// Ctrl+Shift+L: every selection that spans lines becomes one range
    /// per line (the part of that line it covers, line break excluded).
    pub fn split_lines(&mut self) {
        self.commit_pending();
        let text = &self.text;
        let mut ranges: SmallVec<[Range; 1]> = SmallVec::new();
        let mut primary = 0;
        for (i, r) in self.selection.iter().enumerate() {
            let first = text.char_to_line(r.from());
            let mut last = text.char_to_line(r.to());
            if last > first && r.to() == text.line_to_char(last) {
                last -= 1;
            }
            if i == self.selection.primary_index() {
                primary = ranges.len();
            }
            for line in first..=last {
                let start = text.line_to_char(line).max(r.from());
                let end = line_end(text, line).min(r.to().max(start));
                ranges.push(Range::new(start, end));
            }
        }
        self.selection = Selection::new(ranges, primary);
    }

    /// Ctrl+Alt+Right/Left then a character: every cursor goes to just
    /// before the next (previous) `c` on its line, so a repeat goes on to
    /// the one after. With `extend` the selection grows to there. A line
    /// without one leaves the cursor where it is.
    pub fn seek_char(&mut self, c: char, forward: bool, extend: bool) {
        self.move_heads(extend, |text, r| {
            let line = text.char_to_line(r.head);
            let (start, end) = (text.line_to_char(line), line_end(text, line));
            if forward {
                (r.head + 1..end).find(|&p| text.char(p) == c).unwrap_or(r.head)
            } else {
                (start..r.head).rev().find(|&p| text.char(p) == c).unwrap_or(r.head)
            }
        });
    }

    /// Ctrl+Down/Up: to the start of the next paragraph (the first line
    /// after a blank one), or back to the start of this or the previous
    /// paragraph; the buffer's ends when there is none.
    pub fn move_paragraph(&mut self, forward: bool, extend: bool) {
        self.move_heads(extend, |text, r| {
            let lines = text.len_lines();
            let mut line = text.char_to_line(r.head);
            if forward {
                while line < lines && !blank(text, line) {
                    line += 1;
                }
                while line < lines && blank(text, line) {
                    line += 1;
                }
                if line >= lines { text.len_chars() } else { text.line_to_char(line) }
            } else {
                // From a paragraph's start or a blank line, the paragraph
                // above.
                if r.head == text.line_to_char(line) || blank(text, line) {
                    line = line.saturating_sub(1);
                    while line > 0 && blank(text, line) {
                        line -= 1;
                    }
                }
                while line > 0 && !blank(text, line - 1) {
                    line -= 1;
                }
                text.line_to_char(line)
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf(s: &str, sel: Selection) -> Buffer {
        let mut b = Buffer::with_text(s);
        b.set_selection(sel);
        b
    }

    fn ranges(b: &Buffer) -> Vec<(usize, usize)> {
        b.selection().iter().map(|r| (r.anchor, r.head)).collect()
    }

    #[test]
    fn next_occurrence_picks_the_word_then_adds_the_next_ones() {
        let mut b = buf("foo bar foo foo", Selection::point(1));
        b.select_next_occurrence();
        assert_eq!(ranges(&b), vec![(0, 3)]);
        b.select_next_occurrence();
        assert_eq!(ranges(&b), vec![(0, 3), (8, 11)]);
        b.select_next_occurrence();
        b.select_next_occurrence();
        assert_eq!(ranges(&b), vec![(0, 3), (8, 11), (12, 15)], "nothing left to add");
        let mut b = buf("foo bar foo", Selection::point(5));
        b.select_all_occurrences();
        assert_eq!(ranges(&b), vec![(4, 7)]);
        let mut b = buf("ab ab ab", Selection::single(3, 5));
        b.select_all_occurrences();
        assert_eq!(ranges(&b), vec![(0, 2), (3, 5), (6, 8)]);
        assert_eq!(b.selection().primary_index(), 1);
    }

    #[test]
    fn split_lines_gives_each_line_its_range() {
        let mut b = buf("one\ntwo\nthree\n", Selection::single(1, 14));
        b.split_lines();
        assert_eq!(ranges(&b), vec![(1, 3), (4, 7), (8, 13)]);
        // Whole lines (Ctrl+L): the line after the last break is not one.
        let mut b = buf("one\ntwo\nthree", Selection::single(0, 8));
        b.split_lines();
        assert_eq!(ranges(&b), vec![(0, 3), (4, 7)]);
    }

    #[test]
    fn seek_stops_before_the_character_and_repeats() {
        let mut b = buf("a,b,c\nd,e", Selection::point(0));
        b.seek_char(',', true, false);
        assert_eq!(ranges(&b), vec![(1, 1)]);
        b.seek_char(',', true, false);
        assert_eq!(ranges(&b), vec![(3, 3)]);
        b.seek_char(',', true, false);
        assert_eq!(ranges(&b), vec![(3, 3)], "not past the line");
        b.seek_char('a', false, true);
        assert_eq!(ranges(&b), vec![(3, 0)]);
    }

    #[test]
    fn paragraphs() {
        let text = "a\nb\n\nc\nd\n\n\ne\n";
        let mut b = buf(text, Selection::point(1));
        b.move_paragraph(true, false);
        assert_eq!(ranges(&b), vec![(5, 5)]);
        b.move_paragraph(true, false);
        assert_eq!(ranges(&b), vec![(11, 11)]);
        b.move_paragraph(true, false);
        assert_eq!(ranges(&b), vec![(13, 13)], "the end");
        let mut b = buf(text, Selection::point(11));
        b.move_paragraph(false, false);
        assert_eq!(ranges(&b), vec![(5, 5)]);
        b.move_paragraph(false, false);
        assert_eq!(ranges(&b), vec![(0, 0)]);
        let mut b = buf(text, Selection::point(8));
        b.move_paragraph(false, false);
        assert_eq!(ranges(&b), vec![(5, 5)], "to this paragraph's start first");
    }
}
