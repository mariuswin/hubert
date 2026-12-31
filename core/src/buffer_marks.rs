//! Edits and marks that come from a tool that knows the text (a language
//! server): many places changed as one undo step, and the ranges it has
//! something to say about.

use helix_core::{Assoc, Rope, Selection, Tendril, Transaction};

use super::{Buffer, EditKind, line_end};

/// How bad what a mark says is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

/// Chars `start..end`, shown underlined, moved through every edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    pub start: usize,
    pub end: usize,
    pub severity: Severity,
}

/// Lines and columns (0-based, in chars) and the text that goes there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub from: (usize, usize),
    pub to: (usize, usize),
    pub text: String,
}

/// The char index of a place, clamped to its line and the text.
fn char_at(text: &Rope, (line, col): (usize, usize)) -> usize {
    if line >= text.len_lines() {
        return text.len_chars();
    }
    (text.line_to_char(line).saturating_add(col)).min(line_end(text, line))
}

impl Buffer {
    /// Makes all `edits`, whose places are in the text as it is now, as
    /// one undo step. Cursors stay where they are (moved by the edits), or
    /// with `follow` one goes to the end of the first edit in the list.
    pub fn apply_edits(&mut self, edits: &[TextEdit], follow: bool) -> Result<(), &'static str> {
        if self.read_only {
            return Err("the text is read-only");
        }
        let mut changes: Vec<(usize, usize, &str)> = edits
            .iter()
            .map(|e| {
                let from = char_at(&self.text, e.from);
                (from, char_at(&self.text, e.to).max(from), e.text.as_str())
            })
            .collect();
        let first = changes.first().copied();
        // Stable: several insertions at one place keep their order.
        changes.sort_by_key(|&(from, to, _)| (from, to));
        if changes.windows(2).any(|w| w[1].0 < w[0].1) {
            return Err("the edits overlap");
        }
        if self.protected.is_some_and(|p| changes.first().is_some_and(|c| c.0 < p)) {
            return Err("that text is protected");
        }
        changes.retain(|&(from, to, s)| self.text.slice(from..to) != s);
        if changes.is_empty() {
            return Ok(());
        }
        let tx = Transaction::change(
            &self.text,
            changes.iter().map(|&(from, to, s)| (from, to, (!s.is_empty()).then(|| Tendril::from(s)))),
        );
        let selection = match first {
            Some((_, to, _)) if follow => Selection::point(tx.changes().map_pos(to, Assoc::After)),
            _ => self.selection.clone().map(tx.changes()),
        };
        self.commit_pending();
        self.apply(tx, selection, EditKind::Other);
        Ok(())
    }

    /// Replaces the marks. An empty range gets the char after it, or at a
    /// line's end the one before.
    pub fn set_marks(&mut self, marks: impl IntoIterator<Item = ((usize, usize), (usize, usize), Severity)>) {
        let text = &self.text;
        self.marks = marks
            .into_iter()
            .map(|(from, to, severity)| {
                let mut start = char_at(text, from);
                let mut end = char_at(text, to).max(start);
                if start == end {
                    let line = text.char_to_line(start);
                    if start < line_end(text, line) {
                        end += 1;
                    } else if start > text.line_to_char(line) {
                        start -= 1;
                    }
                }
                Mark { start, end, severity }
            })
            .filter(|m| m.start < m.end)
            .collect();
        // Worst last: drawn over the others.
        self.marks.sort_by(|a, b| b.severity.cmp(&a.severity).then(a.start.cmp(&b.start)));
    }

    pub fn marks(&self) -> &[Mark] {
        &self.marks
    }

    /// Moves the marks through `changes`; one whose text is gone goes too.
    pub(super) fn map_marks(&mut self, changes: &helix_core::ChangeSet) {
        if self.marks.is_empty() {
            return;
        }
        self.marks.sort_by_key(|m| m.start);
        changes.update_positions(self.marks.iter_mut().map(|m| (&mut m.start, Assoc::After)));
        self.marks.sort_by_key(|m| m.end);
        changes.update_positions(self.marks.iter_mut().map(|m| (&mut m.end, Assoc::Before)));
        self.marks.retain(|m| m.start < m.end);
        self.marks.sort_by(|a, b| b.severity.cmp(&a.severity).then(a.start.cmp(&b.start)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(from: (usize, usize), to: (usize, usize), text: &str) -> TextEdit {
        TextEdit { from, to, text: text.into() }
    }

    #[test]
    fn many_places_change_as_one_undo_step_and_the_cursor_stays() {
        let mut b = Buffer::with_text("foo(1);\nbar();\nfoo(2);\n");
        b.set_selection(Selection::point(12));
        // In any order.
        b.apply_edits(&[edit((2, 0), (2, 3), "longer"), edit((0, 0), (0, 3), "longer")], false).unwrap();
        assert_eq!(b.text().to_string(), "longer(1);\nbar();\nlonger(2);\n");
        assert_eq!(b.selection().primary().head, 15);
        assert!(b.undo());
        assert_eq!(b.text().to_string(), "foo(1);\nbar();\nfoo(2);\n");
        assert!(!b.undo());
    }

    #[test]
    fn a_completion_takes_the_cursor_to_its_end() {
        let mut b = Buffer::with_text("use a;\nx.pus\n");
        b.set_selection(Selection::point(12));
        b.apply_edits(&[edit((1, 2), (1, 5), "push_str"), edit((0, 0), (0, 0), "use b;\n")], true).unwrap();
        assert_eq!(b.text().to_string(), "use b;\nuse a;\nx.push_str\n");
        assert_eq!(b.selection().primary().head, "use b;\nuse a;\nx.push_str".len());
    }

    #[test]
    fn edits_that_overlap_or_change_nothing_do_nothing() {
        let mut b = Buffer::with_text("abcdef\n");
        assert!(b.apply_edits(&[edit((0, 0), (0, 3), "x"), edit((0, 2), (0, 4), "y")], false).is_err());
        b.apply_edits(&[edit((0, 0), (0, 3), "abc")], false).unwrap();
        assert!(!b.is_modified());
        b.set_read_only(true);
        assert!(b.apply_edits(&[edit((0, 0), (0, 1), "x")], false).is_err());
    }

    #[test]
    fn marks_follow_the_text_and_go_with_it() {
        let mut b = Buffer::with_text("let x = y;\nend\n");
        b.set_marks([
            ((0, 8), (0, 9), Severity::Error),
            ((0, 0), (0, 10), Severity::Hint),
            ((1, 3), (1, 3), Severity::Warning),
        ]);
        // Hints first, errors over them; at a line's end the char before.
        let at = |b: &Buffer| b.marks().iter().map(|m| (m.start, m.end)).collect::<Vec<_>>();
        assert_eq!(at(&b), [(0, 10), (13, 14), (8, 9)]);
        b.set_selection(Selection::point(4));
        b.insert_text("mut ");
        assert_eq!(at(&b), [(0, 14), (17, 18), (12, 13)]);
        b.replace_range(12, 13, "", EditKind::Other);
        assert_eq!(b.marks().len(), 2);
    }
}
