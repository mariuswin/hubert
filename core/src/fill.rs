//! Hard wrap: breaking lines at a column (auto-fill) and refilling
//! paragraphs, by character count, as Emacs's fill commands do.
//!
//! Lines that must not be filled are left alone: headings, tables, code
//! fences and what is between them, Org keywords and fixed-width lines. A
//! list item's continuation lines are indented to its text; a quote's
//! continuation lines repeat its `>` markers.

/// The markup a buffer is written in, for knowing what may be filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syntax {
    Markdown,
    Org,
    Text,
}

/// What a line is, for filling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineKind {
    Blank,
    /// Never filled (heading, table, keyword).
    Fixed,
    /// Opens or closes a code block.
    Fence,
    /// Fillable text. `first`: chars of the line's own prefix (indent,
    /// list marker, quote markers); `cont`: the prefix of the lines that
    /// continue it; `item`: the line starts a list item.
    Text {
        first: usize,
        cont: String,
        item: bool,
    },
}

fn leading_ws(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').count()
}

/// Length in chars of a list marker with its following space at the
/// start of `s` ("- ", "* ", "+ ", "12. ", "3) "), if any.
fn list_marker(s: &str, syntax: Syntax) -> Option<usize> {
    let mut chars = s.chars();
    match chars.next()? {
        '-' | '+' => {}
        // In Org a "* " at the start of a line is a heading.
        '*' if syntax != Syntax::Org => {}
        c if c.is_ascii_digit() => {
            let digits = s.chars().take_while(char::is_ascii_digit).count();
            let rest = &s[digits..];
            return (rest.starts_with(". ") || rest.starts_with(") ")).then_some(digits + 2);
        }
        _ => return None,
    }
    (chars.next()? == ' ').then_some(2)
}

pub fn classify(line: &str, syntax: Syntax) -> LineKind {
    let line = line.trim_end_matches(['\n', '\r']);
    if line.trim().is_empty() {
        return LineKind::Blank;
    }
    let indent = leading_ws(line);
    let body = &line[line.char_indices().nth(indent).map_or(line.len(), |(b, _)| b)..];
    match syntax {
        Syntax::Markdown => {
            if body.starts_with("```") || body.starts_with("~~~") {
                return LineKind::Fence;
            }
            if body.starts_with('#') || body.starts_with('|') {
                return LineKind::Fixed;
            }
            if body.starts_with('>') {
                let markers: String = body.chars().take_while(|c| *c == '>' || *c == ' ').collect();
                let n = markers.chars().count();
                let cont = format!("{}{}", " ".repeat(indent), markers.trim_end().to_string() + " ");
                return LineKind::Text { first: indent + n, cont, item: false };
            }
        }
        Syntax::Org => {
            if indent == 0 && body.starts_with('*') && body.trim_start_matches('*').starts_with(' ') {
                return LineKind::Fixed;
            }
            let lower = body.to_ascii_lowercase();
            if lower.starts_with("#+begin_") || lower.starts_with("#+end_") {
                return LineKind::Fence;
            }
            if body.starts_with("#+") || body.starts_with('|') || body.starts_with(": ") || body == ":" {
                return LineKind::Fixed;
            }
        }
        Syntax::Text => {}
    }
    if let Some(m) = list_marker(body, syntax) {
        return LineKind::Text { first: indent + m, cont: " ".repeat(indent + m), item: true };
    }
    LineKind::Text { first: indent, cont: line.chars().take(indent).collect(), item: false }
}

/// Whether line `n` of `lines` is inside a code block (fences counted
/// from the top).
pub fn in_code_block<'a>(lines: impl IntoIterator<Item = &'a str>, n: usize, syntax: Syntax) -> bool {
    let mut inside = false;
    for (i, l) in lines.into_iter().enumerate() {
        if i >= n {
            break;
        }
        if classify(l, syntax) == LineKind::Fence {
            inside = !inside;
        }
    }
    inside
}

/// Where auto-fill breaks `line` (without its line ending) for `width`:
/// the char range of the whitespace to replace, and the prefix the new
/// line starts with. None if the line fits or cannot be broken.
pub fn break_line(line: &str, width: usize, syntax: Syntax) -> Option<(usize, usize, String)> {
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= width {
        return None;
    }
    let LineKind::Text { first, cont, .. } = classify(line, syntax) else { return None };
    // The last space at or before the width, past the prefix; else the
    // first one after it (one long word on the line).
    let spaces: Vec<usize> = (first..chars.len()).filter(|&i| chars[i] == ' ' || chars[i] == '\t').collect();
    let at = spaces.iter().rev().find(|&&i| i <= width).or_else(|| spaces.first()).copied()?;
    // The whole run of whitespace goes.
    let mut start = at;
    while start > first && (chars[start - 1] == ' ' || chars[start - 1] == '\t') {
        start -= 1;
    }
    let mut end = at + 1;
    while end < chars.len() && (chars[end] == ' ' || chars[end] == '\t') {
        end += 1;
    }
    if start <= first || end >= chars.len() {
        return None; // nothing before the break, or only trailing spaces
    }
    Some((start, end, cont))
}

/// Refills one paragraph: its lines (without line endings) become lines
/// of at most `width` chars where the words allow, keeping the first
/// line's prefix and continuing with the paragraph's continuation prefix.
pub fn fill_lines(lines: &[&str], width: usize, syntax: Syntax) -> Vec<String> {
    let Some(first_line) = lines.first() else { return Vec::new() };
    let LineKind::Text { first, cont, .. } = classify(first_line, syntax) else {
        return lines.iter().map(|l| l.to_string()).collect();
    };
    let head: String = first_line.chars().take(first).collect();
    let mut words: Vec<&str> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let skip = if i == 0 {
            first
        } else {
            match classify(l, syntax) {
                LineKind::Text { first, .. } => first,
                _ => 0,
            }
        };
        let rest = &l[l.char_indices().nth(skip).map_or(l.len(), |(b, _)| b)..];
        words.extend(rest.split_whitespace());
    }
    let mut out = Vec::new();
    let mut cur = head.clone();
    let mut cur_len = head.chars().count();
    let mut empty = true;
    for w in words {
        let wl = w.chars().count();
        if !empty && cur_len + 1 + wl > width {
            out.push(std::mem::replace(&mut cur, cont.clone()));
            cur_len = cont.chars().count();
            empty = true;
        }
        if !empty {
            cur.push(' ');
            cur_len += 1;
        }
        cur.push_str(w);
        cur_len += wl;
        empty = false;
    }
    out.push(cur);
    out
}

/// The paragraph around line `n`: (first line, last line), inclusive, or
/// None if line `n` is not fillable text. A list item starts a paragraph;
/// blank, fixed and fence lines end one.
pub fn paragraph_at(lines: &[&str], n: usize, syntax: Syntax) -> Option<(usize, usize)> {
    let kind = |i: usize| classify(lines[i], syntax);
    if n >= lines.len() || !matches!(kind(n), LineKind::Text { .. }) {
        return None;
    }
    if in_code_block(lines.iter().copied(), n, syntax) {
        return None;
    }
    let mut start = n;
    while !matches!(kind(start), LineKind::Text { item: true, .. })
        && start > 0
        && matches!(kind(start - 1), LineKind::Text { .. })
    {
        start -= 1;
    }
    let mut end = n;
    while end + 1 < lines.len() && matches!(kind(end + 1), LineKind::Text { item: false, .. }) {
        end += 1;
    }
    Some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breaks_at_the_last_space_that_fits() {
        let line = "the quick brown fox jumps";
        assert_eq!(break_line(line, 15, Syntax::Text), Some((15, 16, String::new())));
        assert_eq!(break_line("short", 15, Syntax::Text), None);
        assert_eq!(break_line("averyveryverylongword", 5, Syntax::Text), None);
        // One long word, then a space: break after it.
        assert_eq!(break_line("averyverylongword and", 5, Syntax::Text), Some((17, 18, String::new())));
    }

    #[test]
    fn list_items_and_quotes_continue_with_their_prefix() {
        let (s, e, cont) = break_line("- one two three four", 12, Syntax::Markdown).unwrap();
        assert_eq!((s, e, cont.as_str()), (9, 10, "  "));
        let (_, _, cont) = break_line("> > quoted words here", 12, Syntax::Markdown).unwrap();
        assert_eq!(cont, "> > ");
        let (_, _, cont) = break_line("  12. numbered item text", 15, Syntax::Org).unwrap();
        assert_eq!(cont, "      ");
    }

    #[test]
    fn headings_tables_and_code_are_left_alone() {
        assert_eq!(break_line("# a heading that is long", 10, Syntax::Markdown), None);
        assert_eq!(break_line("* an org heading that is long", 10, Syntax::Org), None);
        assert_eq!(break_line("| a | table | row |", 5, Syntax::Org), None);
        assert_eq!(break_line("#+title: a long title here", 5, Syntax::Org), None);
        let lines = ["text", "```", "code that is long", "```", "after"];
        assert!(in_code_block(lines.iter().copied(), 2, Syntax::Markdown));
        assert!(!in_code_block(lines.iter().copied(), 4, Syntax::Markdown));
        assert_eq!(paragraph_at(&lines, 2, Syntax::Markdown), None);
    }

    #[test]
    fn fills_a_paragraph() {
        let lines = ["- one two", "  three four five six seven"];
        assert_eq!(paragraph_at(&lines, 1, Syntax::Markdown), Some((0, 1)));
        assert_eq!(
            fill_lines(&lines, 14, Syntax::Markdown),
            vec!["- one two", "  three four", "  five six", "  seven"]
        );
        let para = ["a b", "c d e f g"];
        assert_eq!(fill_lines(&para, 80, Syntax::Text), vec!["a b c d e f g"]);
        // A list item starts its own paragraph.
        let items = ["intro text", "- item"];
        assert_eq!(paragraph_at(&items, 0, Syntax::Markdown), Some((0, 0)));
        assert_eq!(paragraph_at(&items, 1, Syntax::Markdown), Some((1, 1)));
    }
}
