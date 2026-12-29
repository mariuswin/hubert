//! Aligning Org and Markdown tables in the text, as Emacs's org-mode and
//! markdown-mode do: every cell padded to its column's width so the pipes
//! line up, rules drawn to the full width.

use crate::fill::Syntax;

/// Char positions of the pipes that separate cells (not escaped ones,
/// nor ones inside Markdown code spans).
fn pipes(line: &str, syntax: Syntax) -> Vec<usize> {
    let mut out = Vec::new();
    let (mut code, mut escaped) = (false, false);
    for (i, c) in line.chars().enumerate() {
        match c {
            '|' if !escaped && !code => out.push(i),
            '`' if syntax == Syntax::Markdown => code = !code,
            _ => {}
        }
        escaped = c == '\\' && !escaped;
    }
    out
}

/// The cells of a table line as written, trimmed (escapes kept).
fn cells(line: &str, syntax: Syntax) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let p = pipes(line, syntax);
    let mut out: Vec<String> = p.windows(2).map(|w| chars[w[0] + 1..w[1]].iter().collect::<String>()).collect();
    // A last cell without its closing pipe.
    if let Some(&last) = p.last() {
        let rest: String = chars[last + 1..].iter().collect();
        if !rest.trim().is_empty() {
            out.push(rest);
        }
    }
    out.iter().map(|c| c.trim().to_string()).collect()
}

fn is_rule(line: &str, syntax: Syntax) -> bool {
    let t = line.trim_start();
    match syntax {
        Syntax::Org => t.starts_with("|-"),
        _ => false,
    }
}

/// Markdown's delimiter row: per column whether it has a colon on the
/// left and on the right.
fn delimiter(line: &str) -> Option<Vec<(bool, bool)>> {
    let cells = cells(line, Syntax::Markdown);
    if cells.is_empty() {
        return None;
    }
    cells
        .iter()
        .map(|c| {
            let dashes = c.trim_start_matches(':').trim_end_matches(':');
            (!dashes.is_empty() && dashes.chars().all(|d| d == '-')).then(|| (c.starts_with(':'), c.ends_with(':')))
        })
        .collect()
}

fn numeric(cell: &str) -> bool {
    let t = cell.trim_end_matches('%');
    !t.is_empty()
        && t.chars().any(|c| c.is_ascii_digit())
        && t.chars().enumerate().all(|(i, c)| c.is_ascii_digit() || ".,".contains(c) || (i == 0 && "+-".contains(c)))
}

/// The lines of a table (each starting with `|` after the first line's
/// indent) aligned, or None if they are not a table (Markdown needs its
/// delimiter row second).
pub fn align_table(lines: &[&str], syntax: Syntax) -> Option<Vec<String>> {
    let first = lines.first()?;
    let indent: String = first.chars().take_while(|c| c.is_whitespace()).collect();
    let md = syntax == Syntax::Markdown;
    let marks = if md { Some(delimiter(lines.get(1)?)?) } else { None };
    // None: a rule.
    let rows: Vec<Option<Vec<String>>> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| if is_rule(l, syntax) || (md && i == 1) { None } else { Some(cells(l, syntax)) })
        .collect();
    let columns = rows.iter().flatten().map(Vec::len).chain(marks.iter().map(Vec::len)).max()?;
    if columns == 0 {
        return None;
    }
    let width = |s: &str| s.chars().count();
    let mut widths = vec![if md { 3 } else { 1 }; columns];
    for row in rows.iter().flatten() {
        for (c, cell) in row.iter().enumerate() {
            widths[c] = widths[c].max(width(cell));
        }
    }
    // Where the text goes in a cell: Markdown's colons say; in Org,
    // columns of mostly numbers go right.
    let align: Vec<char> = (0..columns)
        .map(|c| match &marks {
            Some(m) => match m.get(c) {
                Some((true, true)) => 'c',
                Some((false, true)) => 'r',
                _ => 'l',
            },
            None => {
                let body: Vec<&String> =
                    rows.iter().skip(1).flatten().filter_map(|r| r.get(c)).filter(|s| !s.is_empty()).collect();
                let numbers = body.iter().filter(|s| numeric(s)).count();
                if !body.is_empty() && numbers * 2 > body.len() { 'r' } else { 'l' }
            }
        })
        .collect();
    let out = rows
        .iter()
        .map(|row| match row {
            None if md => {
                let m = marks.as_deref().unwrap_or(&[]);
                let parts: Vec<String> = (0..columns)
                    .map(|c| {
                        let (l, r) = m.get(c).copied().unwrap_or((false, false));
                        let mut s = String::new();
                        s.push(if l { ':' } else { '-' });
                        s.push_str(&"-".repeat(widths[c]));
                        s.push(if r { ':' } else { '-' });
                        s
                    })
                    .collect();
                format!("{indent}|{}|", parts.join("|"))
            }
            None => {
                let parts: Vec<String> = widths.iter().map(|w| "-".repeat(w + 2)).collect();
                format!("{indent}|{}|", parts.join("+"))
            }
            Some(cells) => {
                let parts: Vec<String> = (0..columns)
                    .map(|c| {
                        let text = cells.get(c).map_or("", String::as_str);
                        let pad = widths[c] - width(text);
                        match align[c] {
                            'r' => format!(" {}{text} ", " ".repeat(pad)),
                            'c' => format!(" {}{text}{} ", " ".repeat(pad / 2), " ".repeat(pad - pad / 2)),
                            _ => format!(" {text}{} ", " ".repeat(pad)),
                        }
                    })
                    .collect();
                format!("{indent}|{}|", parts.join("|"))
            }
        })
        .collect();
    Some(out)
}

/// The bytes of each cell's text in a table line, trimmed: what shows of
/// it when the pipes and padding are hidden. A last cell without its
/// closing pipe counts if it holds text.
pub fn cell_ranges(line: &str, syntax: Syntax) -> Vec<(usize, usize)> {
    let byte: Vec<usize> = line.char_indices().map(|(b, _)| b).chain(std::iter::once(line.len())).collect();
    let mut p = pipes(line, syntax);
    let chars = byte.len() - 1;
    if p.last().is_some_and(|&l| !line[byte[l + 1]..].trim().is_empty()) {
        p.push(chars);
    }
    p.windows(2)
        .map(|w| {
            let (a, b) = (byte[w[0] + 1], byte[w[1]]);
            let cell = &line[a..b];
            let start = a + (cell.len() - cell.trim_start().len());
            let end = (b - (cell.len() - cell.trim_end().len())).max(start);
            (start, end)
        })
        .collect()
}

/// Where the cursor at char `col` of a table line is: its cell, and its
/// offset from the start of the cell's text (0 in the space before it).
pub fn cursor_in_cell(line: &str, col: usize, syntax: Syntax) -> (usize, usize) {
    let chars: Vec<char> = line.chars().collect();
    let p = pipes(line, syntax);
    let Some(k) = p.iter().rposition(|&x| x < col) else { return (0, 0) };
    let mut start = p[k] + 1;
    while start < col && chars.get(start).is_some_and(|c| *c == ' ') {
        start += 1;
    }
    (k, col - start)
}

/// The char of an aligned table line for a cell and offset from
/// [`cursor_in_cell`]: as far into the cell, but not past its closing pipe.
pub fn cell_column(line: &str, cell: usize, offset: usize, syntax: Syntax) -> usize {
    let p = pipes(line, syntax);
    let len = line.chars().count();
    match p.get(cell) {
        Some(&at) => (at + 2 + offset).min(p.get(cell + 1).copied().unwrap_or(len)),
        None => len,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_tables_line_up_and_keep_their_colons() {
        let lines = ["| Name | Count |", "|:---|--:|", "| `a|b` | 3 |", "| tea | 12"];
        let out = align_table(&lines, Syntax::Markdown).unwrap();
        assert_eq!(out, vec!["| Name  | Count |", "|:------|------:|", "| `a|b` |     3 |", "| tea   |    12 |"]);
        assert_eq!(align_table(&["| a | b |", "| c | d |"], Syntax::Markdown), None, "no delimiter row");
    }

    #[test]
    fn org_tables_line_up_with_numbers_right() {
        let lines = ["  | Item | Price |", "|-", "| tea | 2.50 |", "| cake | 4 |"];
        let out = align_table(&lines, Syntax::Org).unwrap();
        assert_eq!(out, vec!["  | Item | Price |", "  |------+-------|", "  | tea  |  2.50 |", "  | cake |     4 |"]);
    }

    #[test]
    fn cell_ranges_are_the_trimmed_texts() {
        let line = "| a  | `x|y` | é |";
        let r = cell_ranges(line, Syntax::Markdown);
        let texts: Vec<&str> = r.iter().map(|&(a, b)| &line[a..b]).collect();
        assert_eq!(texts, vec!["a", "`x|y`", "é"]);
        let open = "| a | b";
        let texts: Vec<&str> = cell_ranges(open, Syntax::Org).iter().map(|&(a, b)| &open[a..b]).collect();
        assert_eq!(texts, vec!["a", "b"]);
        assert_eq!(cell_ranges("|  |", Syntax::Org), vec![(3, 3)]);
    }

    #[test]
    fn the_cursor_stays_in_its_cell() {
        // After "a " in the second cell: typing goes on after the space.
        let line = "| x | a  |";
        let (cell, offset) = cursor_in_cell(line, 8, Syntax::Org);
        assert_eq!((cell, offset), (1, 2));
        let aligned = "| x | a |";
        assert_eq!(cell_column(aligned, cell, offset, Syntax::Org), 8, "before the closing pipe");
        let wide = "| x | a     |";
        assert_eq!(cell_column(wide, cell, offset, Syntax::Org), 8);
        assert_eq!(cursor_in_cell("|a|", 2, Syntax::Org), (0, 1));
        assert_eq!(cell_column("| a |", 0, 1, Syntax::Org), 3);
    }
}
