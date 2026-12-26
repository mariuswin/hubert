//! Word and line editing for [`Buffer`]: deleting by word or to the line
//! edge, deleting, moving and duplicating whole lines, opening a line,
//! indenting and outdenting, selecting lines. A child module of `buffer`,
//! so it uses the buffer's private editing primitives.

use helix_core::{Range, Rope, Selection, SmallVec, Tendril, Transaction};

use super::{Buffer, EditKind, line_end, word_boundary};
use helix_core::graphemes::{next_grapheme_boundary, prev_grapheme_boundary};

/// Columns one outdent removes when a line starts with spaces.
const OUTDENT_SPACES: usize = 4;

impl Buffer {
    /// Ctrl+Backspace / Ctrl+Delete: deletes each selection, or from each
    /// cursor to the previous word start / next word end.
    pub fn delete_word(&mut self, forward: bool) {
        self.delete_to(forward, |text, head| word_boundary(text, head, forward));
    }

    /// Ctrl+Shift+Backspace / Ctrl+Shift+Delete: deletes each selection, or
    /// from each cursor to the start / end of its line. At the edge itself
    /// it deletes the line break, joining the lines.
    pub fn delete_to_line_edge(&mut self, forward: bool) {
        self.delete_to(forward, |text, head| {
            let line = text.char_to_line(head);
            let s = text.slice(..);
            if forward {
                let end = line_end(text, line);
                if head == end { next_grapheme_boundary(s, head) } else { end }
            } else {
                let start = text.line_to_char(line);
                if head == start { prev_grapheme_boundary(s, head) } else { start }
            }
        });
    }

    fn delete_to(&mut self, forward: bool, target: impl Fn(&Rope, usize) -> usize) {
        let text = &self.text;
        let changes = self
            .selection
            .iter()
            .map(|r| {
                if !r.is_empty() {
                    (r.from(), r.to(), None)
                } else if forward {
                    (r.head, target(text, r.head).max(r.head), None)
                } else {
                    (target(text, r.head).min(r.head), r.head, None)
                }
            })
            .collect();
        let kind = match (self.selection.iter().all(|r| r.is_empty()), forward) {
            (true, false) => EditKind::DeleteBackward,
            (true, true) => EditKind::DeleteForward,
            _ => EditKind::Other,
        };
        self.edit(changes, kind);
    }

    /// The lines the selections cover, as merged inclusive blocks in order.
    /// A multi-line range that ends at the start of a line does not cover
    /// that line (selecting lines by Shift+Down ends there).
    pub(super) fn line_blocks(&self) -> Vec<(usize, usize)> {
        let text = &self.text;
        let mut blocks: Vec<(usize, usize)> = Vec::new();
        for r in self.selection.iter() {
            let first = text.char_to_line(r.from());
            let mut last = text.char_to_line(r.to());
            if last > first && text.line_to_char(last) == r.to() {
                last -= 1;
            }
            match blocks.last_mut() {
                Some(b) if first <= b.1 + 1 && first >= b.0 => b.1 = b.1.max(last),
                _ => blocks.push((first, last)),
            }
        }
        blocks.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (a, b) in blocks {
            match merged.last_mut() {
                Some(m) if a <= m.1 + 1 => m.1 = m.1.max(b),
                _ => merged.push((a, b)),
            }
        }
        merged
    }

    fn line_count(&self) -> usize {
        self.text.len_lines()
    }

    /// Char index where `line` starts; the text's end past the last line.
    fn line_start(&self, line: usize) -> usize {
        if line >= self.line_count() { self.text.len_chars() } else { self.text.line_to_char(line) }
    }

    /// Ctrl+Shift+K: deletes every line a selection touches. The cursor goes
    /// to the start of the line that moved up.
    pub fn delete_lines(&mut self) {
        let last_line = self.line_count() - 1;
        let changes: Vec<_> = self
            .line_blocks()
            .into_iter()
            .map(|(a, b)| {
                if b < last_line {
                    (self.line_start(a), self.line_start(b + 1), None)
                } else if a > 0 {
                    // The last line: take the line break before the block.
                    (line_end(&self.text, a - 1), self.text.len_chars(), None)
                } else {
                    (0, self.text.len_chars(), None)
                }
            })
            .collect();
        self.edit(changes, EditKind::Other);
        // A deleted last line leaves the cursor at the end of the line above;
        // put it at that line's start, like the others.
        let text = &self.text;
        let ranges: SmallVec<[Range; 1]> =
            self.selection.iter().map(|r| Range::point(text.line_to_char(text.char_to_line(r.head)))).collect();
        self.selection = Selection::new(ranges, self.selection.primary_index());
    }

    /// Ctrl+Enter / Ctrl+Shift+Enter: a new empty line below / above each
    /// cursor's line, with the cursor in it.
    pub fn open_line(&mut self, below: bool) {
        let le = self.line_ending.as_str();
        let text = &self.text;
        let mut lines: Vec<usize> = self.selection.iter().map(|r| text.char_to_line(r.head)).collect();
        lines.dedup();
        let t = Tendril::from(le);
        let changes = lines
            .iter()
            .map(|&l| {
                let at = if below { line_end(text, l) } else { text.line_to_char(l) };
                (at, at, Some(t.clone()))
            })
            .collect();
        self.edit(changes, EditKind::Other);
        if !below {
            // Each cursor sits after the inserted break; the new line is before it.
            let n = le.chars().count();
            let ranges: SmallVec<[Range; 1]> = self.selection.iter().map(|r| Range::point(r.head - n)).collect();
            self.selection = Selection::new(ranges, self.selection.primary_index());
        }
    }

    /// Tab with a selection over several lines, and Shift+Tab: adds or
    /// removes one level of indentation (a tab; or up to four spaces) at
    /// the start of every covered line. Selections keep covering the lines.
    pub fn indent_lines(&mut self, outdent: bool) {
        let text = &self.text;
        let mut changes = Vec::new();
        for (a, b) in self.line_blocks() {
            for line in a..=b {
                let start = text.line_to_char(line);
                let end = line_end(text, line);
                if outdent {
                    let n = match text.get_char(start) {
                        Some('\t') => 1,
                        _ => (start..end).take(OUTDENT_SPACES).take_while(|&i| text.char(i) == ' ').count(),
                    };
                    if n > 0 {
                        changes.push((start, start + n, None));
                    }
                } else if end > start {
                    changes.push((start, start, Some(Tendril::from("\t"))));
                }
            }
        }
        if changes.is_empty() {
            return;
        }
        let transaction = Transaction::change(&self.text, changes.into_iter());
        let selection = self.selection.clone().map(transaction.changes());
        self.apply(transaction, selection, EditKind::Other);
    }

    /// Whether any selection spans more than one line (Tab then indents).
    pub fn selection_spans_lines(&self) -> bool {
        let text = &self.text;
        self.selection.iter().any(|r| text.char_to_line(r.from()) != text.char_to_line(r.to()))
    }

    /// The text of lines `a..=b` with every line ending its line break, and
    /// whether the last one had none (the end of the text).
    fn block_text(&self, a: usize, b: usize) -> (String, bool) {
        let mut s = self.text.slice(self.line_start(a)..self.line_start(b + 1)).to_string();
        if s.ends_with(['\n', '\r']) {
            return (s, false);
        }
        s.push_str(self.line_ending.as_str());
        (s, true)
    }

    /// Alt+Up / Alt+Down: moves the lines of every selection one line up /
    /// down, past the neighbouring line, keeping the selections on them.
    pub fn move_lines(&mut self, up: bool) {
        let blocks = self.line_blocks();
        let last_line = self.last_text_line();
        if blocks.is_empty() || (up && blocks[0].0 == 0) || (!up && blocks.last().unwrap().1 >= last_line) {
            return;
        }
        let mut changes = Vec::new();
        let mut shifts: Vec<(usize, usize, isize)> = Vec::new(); // block char range, shift
        for (a, b) in blocks {
            let (lo, hi) = if up { (a - 1, b) } else { (a, b + 1) };
            let (region, unterminated) = self.block_text(lo, hi);
            let (block, neighbour) = if up {
                (self.block_text(a, b).0, self.block_text(lo, lo).0)
            } else {
                (self.block_text(a, b).0, self.block_text(hi, hi).0)
            };
            debug_assert_eq!(region.chars().count(), block.chars().count() + neighbour.chars().count());
            let mut new = if up { block.clone() + neighbour.as_str() } else { neighbour.clone() + block.as_str() };
            if unterminated {
                new.truncate(new.len() - self.line_ending.as_str().len());
            }
            let start = self.line_start(lo);
            let old_end = start + region.chars().count() - usize::from(unterminated) * self.line_ending.len_chars();
            let block_start = self.line_start(a);
            let new_block_start = if up { start } else { start + neighbour.chars().count() };
            shifts.push((block_start, self.line_start(b + 1), new_block_start as isize - block_start as isize));
            changes.push((start, old_end, Some(Tendril::from(new.as_str()))));
        }
        let ranges: SmallVec<[Range; 1]> = self
            .selection
            .iter()
            .map(|r| {
                let shift = |p: usize| {
                    shifts
                        .iter()
                        .find(|&&(s, e, _)| p >= s && (p < e || p == e && r.from() < e && p == r.to()))
                        .map_or(p, |&(_, _, d)| (p as isize + d) as usize)
                };
                Range::new(shift(r.anchor), shift(r.head))
            })
            .collect();
        let selection = Selection::new(ranges, self.selection.primary_index());
        let transaction = Transaction::change(&self.text, changes.into_iter());
        self.apply(transaction, selection, EditKind::Other);
        let max = self.text.len_chars();
        self.selection = self.selection.clone().transform(|r| Range::new(r.anchor.min(max), r.head.min(max)));
    }

    /// The last line holding text: a text ending in a line break has an
    /// empty line after it, which does not count.
    fn last_text_line(&self) -> usize {
        let n = self.line_count();
        if n > 1 && self.line_start(n - 1) == self.text.len_chars() { n - 2 } else { n - 1 }
    }

    /// Alt+Shift+Down / Alt+Shift+Up: copies the lines of every selection
    /// below them; the selections move to the lower copy (down) or stay on
    /// the upper one (up).
    pub fn duplicate_lines(&mut self, down: bool) {
        let le = self.line_ending.as_str();
        let mut changes = Vec::new();
        let mut shifts: Vec<(usize, usize, usize)> = Vec::new();
        for (a, b) in self.line_blocks() {
            let (block, unterminated) = self.block_text(a, b);
            let len = block.chars().count();
            if unterminated {
                let end = self.text.len_chars();
                let copy = le.to_string() + &block[..block.len() - le.len()];
                changes.push((end, end, Some(Tendril::from(copy.as_str()))));
            } else {
                let at = self.line_start(b + 1);
                changes.push((at, at, Some(Tendril::from(block.as_str()))));
            }
            shifts.push((self.line_start(a), self.line_start(a) + len, len));
        }
        let ranges: SmallVec<[Range; 1]> = self
            .selection
            .iter()
            .map(|r| {
                if !down {
                    return *r;
                }
                let d = shifts.iter().find(|&&(s, e, _)| r.from() >= s && r.from() < e.max(s + 1)).map_or(0, |s| s.2);
                Range::new(r.anchor + d, r.head + d)
            })
            .collect();
        let selection = Selection::new(ranges, self.selection.primary_index());
        let transaction = Transaction::change(&self.text, changes.into_iter());
        self.apply(transaction, selection, EditKind::Other);
    }

    /// Ctrl+L: selects the whole lines of every selection, line break
    /// included; again, it adds the next line.
    pub fn select_lines(&mut self) {
        self.commit_pending();
        let text = &self.text;
        let max = text.len_chars();
        let ranges: SmallVec<[Range; 1]> = self
            .selection
            .iter()
            .map(|r| {
                let first = text.char_to_line(r.from());
                let start = text.line_to_char(first);
                let whole =
                    !r.is_empty() && r.from() == start && r.to() == text.line_to_char(text.char_to_line(r.to()));
                let last = text.char_to_line(r.to()) - usize::from(whole && r.to() > start);
                let next = last + 1 + usize::from(whole);
                let end = if next >= text.len_lines() { max } else { text.line_to_char(next) };
                Range::new(start, end)
            })
            .collect();
        self.selection = Selection::new(ranges, self.selection.primary_index());
    }

    /// Escape: several cursors become the primary one; one selection
    /// collapses to its cursor.
    pub fn collapse_selection(&mut self) {
        self.commit_pending();
        let primary = self.selection.primary();
        self.selection = if self.selection.len() > 1 {
            Selection::new(SmallVec::from_buf([primary]), 0)
        } else {
            Selection::point(primary.head)
        };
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

    fn text(b: &Buffer) -> String {
        b.text().to_string()
    }

    fn ranges(b: &Buffer) -> Vec<(usize, usize)> {
        b.selection().iter().map(|r| (r.anchor, r.head)).collect()
    }

    #[test]
    fn delete_word_both_ways_and_undo_as_one() {
        let mut b = buf("foo bar.baz qux", Selection::point(11));
        b.delete_word(false);
        assert_eq!(text(&b), "foo bar. qux");
        b.delete_word(false);
        assert_eq!(text(&b), "foo bar qux");
        b.undo();
        assert_eq!(text(&b), "foo bar.baz qux", "consecutive word deletes undo together");
        let mut b = buf("foo   bar baz", Selection::point(3));
        b.delete_word(true);
        assert_eq!(text(&b), "foo baz");
        // A selection is deleted as it is.
        let mut b = buf("foo bar", Selection::single(1, 5));
        b.delete_word(false);
        assert_eq!(text(&b), "far");
    }

    #[test]
    fn delete_to_line_edge_joins_at_the_edge() {
        let mut b = buf("one two\nthree four", Selection::point(14));
        b.delete_to_line_edge(false);
        assert_eq!(text(&b), "one two\nfour");
        b.delete_to_line_edge(false);
        assert_eq!(text(&b), "one twofour");
        let mut b = buf("one two\nthree", Selection::point(3));
        b.delete_to_line_edge(true);
        assert_eq!(text(&b), "one\nthree");
        b.delete_to_line_edge(true);
        assert_eq!(text(&b), "onethree");
    }

    #[test]
    fn delete_lines_middle_last_and_only() {
        let mut b = buf("a\nb\nc\n", Selection::point(2));
        b.delete_lines();
        assert_eq!(text(&b), "a\nc\n");
        assert_eq!(ranges(&b), vec![(2, 2)]);
        let mut b = buf("a\nb\nc", Selection::point(5));
        b.delete_lines();
        assert_eq!(text(&b), "a\nb");
        assert_eq!(ranges(&b), vec![(2, 2)]);
        let mut b = buf("only", Selection::point(2));
        b.delete_lines();
        assert_eq!(text(&b), "");
        // Two cursors on two lines, one selection over two lines.
        let mut b =
            buf("1\n2\n3\n4\n5\n", Selection::new(SmallVec::from_vec(vec![Range::point(0), Range::new(4, 7)]), 0));
        b.delete_lines();
        assert_eq!(text(&b), "2\n5\n");
    }

    #[test]
    fn open_line_below_and_above() {
        let mut b = buf("ab\ncd", Selection::point(1));
        b.open_line(true);
        assert_eq!(text(&b), "ab\n\ncd");
        assert_eq!(ranges(&b), vec![(3, 3)]);
        let mut b = buf("ab\ncd", Selection::point(4));
        b.open_line(false);
        assert_eq!(text(&b), "ab\n\ncd");
        assert_eq!(ranges(&b), vec![(3, 3)]);
    }

    #[test]
    fn indent_and_outdent_keep_the_selection_on_the_lines() {
        let mut b = buf("a\n\nb\nc", Selection::single(0, 4));
        assert!(b.selection_spans_lines());
        b.indent_lines(false);
        assert_eq!(text(&b), "\ta\n\n\tb\nc", "empty lines stay empty");
        b.indent_lines(true);
        assert_eq!(text(&b), "a\n\nb\nc");
        let mut b = buf("      x\n  y", Selection::single(0, 10));
        b.indent_lines(true);
        assert_eq!(text(&b), "  x\ny");
    }

    #[test]
    fn move_lines_up_and_down() {
        let mut b = buf("1\n2\n3\n", Selection::point(2));
        b.move_lines(true);
        assert_eq!(text(&b), "2\n1\n3\n");
        assert_eq!(ranges(&b), vec![(0, 0)]);
        b.move_lines(true);
        assert_eq!(text(&b), "2\n1\n3\n", "the first line cannot go up");
        b.move_lines(false);
        b.move_lines(false);
        assert_eq!(text(&b), "1\n3\n2\n");
        assert_eq!(ranges(&b), vec![(4, 4)]);
        b.move_lines(false);
        assert_eq!(text(&b), "1\n3\n2\n", "the last line cannot go down");
        // Without a final line break.
        let mut b = buf("1\n2\n3", Selection::point(4));
        b.move_lines(true);
        assert_eq!(text(&b), "1\n3\n2");
        assert_eq!(ranges(&b), vec![(2, 2)]);
        b.move_lines(false);
        assert_eq!(text(&b), "1\n2\n3");
        assert_eq!(ranges(&b), vec![(4, 4)]);
        // A two-line selection moves as a block.
        let mut b = buf("a\nb\nc\nd\n", Selection::single(2, 5));
        b.move_lines(false);
        assert_eq!(text(&b), "a\nd\nb\nc\n");
        assert_eq!(ranges(&b), vec![(4, 7)]);
    }

    #[test]
    fn duplicate_lines_down_and_up() {
        let mut b = buf("ab\ncd\n", Selection::point(1));
        b.duplicate_lines(true);
        assert_eq!(text(&b), "ab\nab\ncd\n");
        assert_eq!(ranges(&b), vec![(4, 4)]);
        let mut b = buf("ab\ncd", Selection::point(4));
        b.duplicate_lines(false);
        assert_eq!(text(&b), "ab\ncd\ncd");
        assert_eq!(ranges(&b), vec![(4, 4)]);
        let mut b = buf("ab\ncd", Selection::point(4));
        b.duplicate_lines(true);
        assert_eq!(ranges(&b), vec![(7, 7)]);
    }

    #[test]
    fn select_lines_grows_by_lines() {
        let mut b = buf("ab\ncd\nef", Selection::point(1));
        b.select_lines();
        assert_eq!(ranges(&b), vec![(0, 3)]);
        b.select_lines();
        assert_eq!(ranges(&b), vec![(0, 6)]);
        b.select_lines();
        assert_eq!(ranges(&b), vec![(0, 8)]);
    }

    #[test]
    fn escape_drops_extra_cursors_then_the_selection() {
        let mut b = buf("abcdef", Selection::new(SmallVec::from_vec(vec![Range::new(0, 2), Range::new(3, 5)]), 1));
        b.collapse_selection();
        assert_eq!(ranges(&b), vec![(3, 5)]);
        b.collapse_selection();
        assert_eq!(ranges(&b), vec![(5, 5)]);
    }
}
