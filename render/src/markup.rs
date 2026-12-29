//! Rendered markup: what a Markdown or Org line shows instead of its
//! source, from rules Scheme defines.
//!
//! A rule is a regular expression with an action per capture group: hide
//! the group, replace it with other text, or render the match as a
//! formula or a picture (the group is the source or the path). Rules are
//! tried in order; a match whose ranges overlap an earlier one is dropped,
//! and an opaque rule (code, math) claims its whole match so nothing
//! inside it is touched. Lines are matched on their own; what spans lines
//! (code blocks, multi-line formulas, tables) is found by [`scan`] once per
//! buffer version.

use hubert_core::Rope;
use hubert_core::fill::Syntax;
use regex::Regex;

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Hide,
    Replace(String),
    /// Lays a named face over the group (bold between hidden markers).
    Face(String),
    /// The group is the formula; the whole match shows the rendered math.
    Math {
        display: bool,
        latex: bool,
    },
    /// The group is a picture path; the match is hidden and the picture
    /// shows below the line.
    Image,
}

pub struct Rule {
    re: Regex,
    actions: Vec<Option<Action>>,
    opaque: bool,
}

impl Rule {
    /// `actions[i]` applies to capture group `i + 1`.
    pub fn new(pattern: &str, actions: Vec<Option<Action>>, opaque: bool) -> Result<Rule, String> {
        let re = Regex::new(pattern).map_err(|e| e.to_string())?;
        Ok(Rule { re, actions, opaque })
    }
}

#[derive(Default)]
pub struct Rules {
    pub rules: Vec<Rule>,
}

/// One action on bytes `start..end` of a line; `text` is the group's text
/// for formulas and pictures.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub start: usize,
    pub end: usize,
    pub action: Action,
    pub text: String,
    /// For a picture: the width the match asks for (an HTML `width="N"`
    /// attribute), in pixels.
    pub width: Option<f32>,
}

/// `width="N"` (or `width=N`) in an HTML tag.
fn width_attribute(tag: &str) -> Option<f32> {
    let at = tag.find("width=")? + "width=".len();
    let digits: String = tag[at..].trim_start_matches(['"', '\'']).chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|w: &f32| *w > 0.0)
}

impl Rules {
    /// The actions on `line`, sorted, not overlapping.
    pub fn find(&self, line: &str) -> Vec<Found> {
        let mut claimed: Vec<(usize, usize)> = Vec::new();
        let mut out: Vec<Found> = Vec::new();
        let overlaps = |claimed: &[(usize, usize)], a: usize, b: usize| claimed.iter().any(|&(c, d)| a < d && c < b);
        for rule in &self.rules {
            for caps in rule.re.captures_iter(line) {
                let whole = caps.get(0).expect("group 0");
                let mut items = Vec::new();
                for (i, action) in rule.actions.iter().enumerate() {
                    let (Some(action), Some(m)) = (action, caps.get(i + 1)) else { continue };
                    let (start, end, text) = match action {
                        Action::Hide | Action::Replace(_) | Action::Face(_) => (m.start(), m.end(), String::new()),
                        Action::Math { .. } | Action::Image => (whole.start(), whole.end(), m.as_str().to_string()),
                    };
                    let width = if *action == Action::Image { width_attribute(whole.as_str()) } else { None };
                    if start < end {
                        items.push(Found { start, end, action: action.clone(), text, width });
                    }
                }
                if items.is_empty() {
                    continue;
                }
                // Faces do not claim their text: emphasis may nest.
                let spans: Vec<(usize, usize)> = if rule.opaque {
                    vec![(whole.start(), whole.end())]
                } else {
                    items.iter().filter(|f| !matches!(f.action, Action::Face(_))).map(|f| (f.start, f.end)).collect()
                };
                if spans.iter().any(|&(a, b)| overlaps(&claimed, a, b))
                    || items
                        .iter()
                        .filter(|f| !matches!(f.action, Action::Face(_)))
                        .any(|f| overlaps(&claimed, f.start, f.end))
                {
                    continue;
                }
                claimed.extend(spans);
                out.extend(items);
            }
        }
        out.sort_by_key(|f| f.start);
        out
    }
}

/// A formula over several lines (`$$` or `\[` on a line of its own).
#[derive(Debug, Clone, PartialEq)]
pub struct MathBlock {
    /// Chars of the source, delimiters included.
    pub start: usize,
    pub end: usize,
    /// Chars from the start of its first line to the end of its last line
    /// (a cursor there shows the source).
    pub line_start: usize,
    pub line_end: usize,
    pub source: String,
    pub latex: bool,
}

/// A table: rows of cells as written (inline markup included).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Table {
    /// The rows; an empty row is a rule (Markdown's delimiter row, Org's
    /// `|---+---|`).
    pub rows: Vec<Vec<String>>,
    /// Per column: 'l', 'c' or 'r'.
    pub align: Vec<char>,
    /// Rows before the first rule are the header (0: none).
    pub header: usize,
    /// Org's inline markup in the cells, else Markdown's.
    pub org: bool,
}

/// A table over lines of their own, each starting with `|`.
#[derive(Debug, Clone, PartialEq)]
pub struct TableBlock {
    /// Chars from the start of its first line to the end of its last line
    /// (a cursor there shows the source).
    pub line_start: usize,
    pub line_end: usize,
    /// The start char of each line: row `i` of the table is line `i`.
    pub lines: Vec<usize>,
    pub table: Table,
}

/// What spans lines: code blocks (left alone), multi-line formulas and
/// tables.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Regions {
    /// Char ranges of code blocks, fences included.
    pub code: Vec<(usize, usize)>,
    pub math: Vec<MathBlock>,
    pub tables: Vec<TableBlock>,
}

impl Regions {
    pub fn in_code(&self, start: usize, end: usize) -> bool {
        self.code.iter().any(|&(a, b)| start < b && a < end.max(start + 1))
    }

    pub fn math_at(&self, start: usize, end: usize) -> Option<&MathBlock> {
        self.math.iter().find(|m| m.start < end.max(start + 1) && start < m.end)
    }

    pub fn table_at(&self, start: usize, end: usize) -> Option<&TableBlock> {
        self.tables.iter().find(|t| t.line_start < end.max(start + 1) && start < t.line_end)
    }
}

/// The cells of a table line: split at `|` outside code spans, `\|` kept
/// as a bar.
fn cells(line: &str) -> Vec<String> {
    let body = line.trim();
    let body = body.strip_prefix('|').unwrap_or(body);
    let body = match body.strip_suffix('|') {
        Some(b) if !b.ends_with('\\') => b,
        _ => body,
    };
    let mut out = Vec::new();
    let mut cell = String::new();
    let (mut code, mut escaped) = (false, false);
    for c in body.chars() {
        match c {
            '|' if escaped => {
                cell.pop();
                cell.push('|');
            }
            '|' if !code => out.push(std::mem::take(&mut cell).trim().to_string()),
            '`' => {
                code = !code;
                cell.push(c);
            }
            _ => cell.push(c),
        }
        escaped = c == '\\';
    }
    out.push(cell.trim().to_string());
    out
}

/// Markdown's delimiter row (`|---|:--:|`): the alignment per column.
fn delimiter_row(line: &str) -> Option<Vec<char>> {
    let cells = cells(line);
    cells
        .iter()
        .map(|c| {
            let dashes = c.trim_start_matches(':').trim_end_matches(':');
            if dashes.is_empty() || !dashes.chars().all(|d| d == '-') {
                return None;
            }
            Some(match (c.starts_with(':'), c.ends_with(':')) {
                (true, true) => 'c',
                (false, true) => 'r',
                _ => 'l',
            })
        })
        .collect()
}

fn numeric(cell: &str) -> bool {
    let t = cell.trim_end_matches('%');
    !t.is_empty()
        && t.chars().any(|c| c.is_ascii_digit())
        && t.chars().enumerate().all(|(i, c)| c.is_ascii_digit() || ".,".contains(c) || (i == 0 && "+-".contains(c)))
}

/// A table from its lines, or `None` when they do not make one (Markdown
/// needs a delimiter row as its second line).
fn table(lines: &[&str], syntax: Syntax) -> Option<Table> {
    let org = syntax == Syntax::Org;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut align = Vec::new();
    if org {
        for line in lines {
            if line.trim_start().starts_with("|-") {
                rows.push(Vec::new());
            } else {
                rows.push(cells(line));
            }
        }
    } else {
        align = delimiter_row(lines.get(1)?)?;
        rows.push(cells(lines[0]));
        rows.push(Vec::new());
        rows.extend(lines[2..].iter().map(|l| cells(l)));
    }
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 {
        return None;
    }
    for row in rows.iter_mut().filter(|r| !r.is_empty()) {
        row.resize(columns, String::new());
    }
    let first_rule = rows.iter().position(Vec::is_empty);
    let header = match first_rule {
        Some(i) if i > 0 && rows[i..].iter().any(|r| !r.is_empty()) => i,
        _ => 0,
    };
    if org {
        // As Org aligns them: columns of mostly numbers to the right.
        align = (0..columns)
            .map(|c| {
                let body: Vec<&String> =
                    rows[header..].iter().filter(|r| !r.is_empty() && !r[c].is_empty()).map(|r| &r[c]).collect();
                let numbers = body.iter().filter(|c| numeric(c)).count();
                if !body.is_empty() && numbers * 2 > body.len() { 'r' } else { 'l' }
            })
            .collect();
    }
    align.resize(columns, 'l');
    Some(Table { rows, align, header, org })
}

/// A cell's text as it reads: links show their text, and code and
/// emphasis markers go.
pub fn plain_cell(cell: &str, org: bool) -> String {
    use std::sync::LazyLock;
    static MD: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
        [
            (r"!?\[([^\]]*)\]\([^)]*\)", "$1"),
            (r"`([^`]*)`", "$1"),
            (r"\*\*(.+?)\*\*", "$1"),
            (r"__(.+?)__", "$1"),
            (r"\*([^*\s](?:[^*]*[^*\s])?)\*", "$1"),
            (r"<[^>]+>", ""),
        ]
        .iter()
        .map(|(re, to)| (Regex::new(re).unwrap(), *to))
        .collect()
    });
    static ORG: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
        let mut rules = vec![
            (Regex::new(r"\[\[[^\]]*\]\[([^\]]*)\]\]").unwrap(), "$1"),
            (Regex::new(r"\[\[([^\]]*)\]\]").unwrap(), "$1"),
        ];
        // =verbatim=, ~code~, *bold*, /italic/, +strike+, _under_: the
        // marker after a space or an opening bracket, before a space or
        // punctuation.
        for m in ["=", "~", r"\*", "/", r"\+", "_"] {
            let re = format!(r#"(^|[\s(\['"]){m}([^\s](?:.*?[^\s])?){m}($|[\s.,;:!?)\]'"-])"#);
            rules.push((Regex::new(&re).unwrap(), "$1$2$3"));
        }
        rules
    });
    let mut text = cell.to_string();
    for (re, to) in if org { ORG.iter() } else { MD.iter() } {
        // Twice: neighbours such as `=a= =b=` share the space between.
        text = re.replace_all(&text, *to).into_owned();
        text = re.replace_all(&text, *to).into_owned();
    }
    text
}

/// What goes between two columns of a table set as text (a line is
/// drawn through its middle).
pub const COLUMN_GAP: &str = "   ";

/// A table set as text: for each row, its lines (a rule's is empty); in
/// chars from the left, where the lines between the columns go, and the
/// table's width.
#[derive(Debug, Clone, PartialEq)]
pub struct TableText {
    pub rows: Vec<Vec<String>>,
    pub separators: Vec<f32>,
    pub width: usize,
}

/// A table set as text in `room` columns of a monospace font, as a
/// browser lays out an HTML table: columns as wide as their cells when
/// that fits, else each keeps its longest word and the rest of the room
/// goes to the columns that want more, and cells wrap at spaces within
/// their column.
pub fn lay_out_table(table: &Table, room: usize) -> TableText {
    let columns = table.align.len().max(1);
    let cells: Vec<Vec<String>> =
        table.rows.iter().map(|r| r.iter().map(|c| plain_cell(c, table.org)).collect()).collect();
    let width = |s: &str| s.chars().count();
    let mut natural = vec![1usize; columns];
    let mut least = vec![1usize; columns];
    for row in &cells {
        for (c, cell) in row.iter().enumerate().take(columns) {
            natural[c] = natural[c].max(width(cell));
            least[c] = least[c].max(cell.split_whitespace().map(width).max().unwrap_or(0));
        }
    }
    let gap = width(COLUMN_GAP);
    let avail = room.saturating_sub(gap * (columns - 1)).max(columns);
    let widths: Vec<usize> = if natural.iter().sum::<usize>() <= avail {
        natural.clone()
    } else if least.iter().sum::<usize>() >= avail {
        // Not even the longest words fit: share the room by them, and
        // break the words.
        let total: usize = least.iter().sum();
        let mut w: Vec<usize> = least.iter().map(|&l| (l * avail / total).max(1)).collect();
        let mut left = avail.saturating_sub(w.iter().sum());
        for x in w.iter_mut() {
            if left == 0 {
                break;
            }
            *x += 1;
            left -= 1;
        }
        w
    } else {
        let extra = avail - least.iter().sum::<usize>();
        let want: Vec<usize> = natural.iter().zip(&least).map(|(n, l)| n - l).collect();
        let total: usize = want.iter().sum();
        let mut w: Vec<usize> = least.iter().zip(&want).map(|(l, x)| l + x * extra / total.max(1)).collect();
        let mut left = avail.saturating_sub(w.iter().sum());
        // What the rounding left over goes to the columns still short.
        for c in 0..columns {
            if left > 0 && w[c] < natural[c] {
                w[c] += 1;
                left -= 1;
            }
        }
        w
    };
    let mut separators = Vec::new();
    let mut x = 0;
    for w in &widths[..columns - 1] {
        x += w;
        separators.push(x as f32 + gap as f32 / 2.0);
        x += gap;
    }
    let total = widths.iter().sum::<usize>() + gap * (columns - 1);
    let rows = cells
        .iter()
        .map(|row| {
            if row.is_empty() {
                return vec![String::new()];
            }
            let wrapped: Vec<Vec<String>> =
                (0..columns).map(|c| wrap_cell(row.get(c).map_or("", String::as_str), widths[c])).collect();
            let lines = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);
            (0..lines)
                .map(|i| {
                    let parts: Vec<String> = (0..columns)
                        .map(|c| {
                            let text = wrapped[c].get(i).map_or("", String::as_str);
                            let pad = widths[c].saturating_sub(width(text));
                            match table.align.get(c) {
                                Some('r') => format!("{}{text}", " ".repeat(pad)),
                                Some('c') => format!("{}{text}{}", " ".repeat(pad / 2), " ".repeat(pad - pad / 2)),
                                _ => format!("{text}{}", " ".repeat(pad)),
                            }
                        })
                        .collect();
                    parts.join(COLUMN_GAP).trim_end().to_string()
                })
                .collect()
        })
        .collect();
    TableText { rows, separators, width: total }
}

/// A cell's text in lines of at most `width` chars, broken at spaces (and
/// inside words longer than that).
fn wrap_cell(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let mut word: Vec<char> = word.chars().collect();
        let used = line.chars().count();
        if used > 0 && used + 1 + word.len() <= width {
            line.push(' ');
            line.extend(&word);
            continue;
        }
        if used > 0 {
            lines.push(std::mem::take(&mut line));
        }
        while word.len() > width {
            lines.push(word.drain(..width).collect());
        }
        line.extend(&word);
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

/// Finds code blocks and multi-line formulas.
pub fn scan(rope: &Rope, syntax: Syntax) -> Regions {
    let mut regions = Regions::default();
    let mut code_start: Option<usize> = None;
    // (start char of the delimiter, its line start, closing delimiter, latex)
    let mut math: Option<(usize, usize, &str, bool, String)> = None;
    // Lines of a table so far: (line start, line end, text).
    let mut table_lines: Vec<(usize, usize, String)> = Vec::new();
    let flush = |lines: &mut Vec<(usize, usize, String)>, regions: &mut Regions| {
        if let (Some(first), Some(last)) = (lines.first(), lines.last()) {
            let texts: Vec<&str> = lines.iter().map(|l| l.2.as_str()).collect();
            if let Some(table) = table(&texts, syntax) {
                let lines = lines.iter().map(|l| l.0).collect();
                regions.tables.push(TableBlock { line_start: first.0, line_end: last.1, lines, table });
            }
        }
        lines.clear();
    };
    let mut line_start = 0;
    for line in rope.lines() {
        let text: String = line.chars().collect();
        let len = text.chars().count();
        let body = text.trim_end_matches(['\n', '\r']);
        let trimmed = body.trim_start();
        let indent = body.chars().count() - trimmed.chars().count();
        let lower = trimmed.to_ascii_lowercase();
        let line_end = line_start + body.chars().count();
        if math.is_none() && code_start.is_none() && syntax != Syntax::Text && trimmed.starts_with('|') {
            table_lines.push((line_start, line_end, body.to_string()));
            line_start += len;
            continue;
        }
        flush(&mut table_lines, &mut regions);
        if let Some((start, first_line, close, latex, mut source)) = math.take() {
            if let Some(at) = body.find(close) {
                source.push_str(&body[..at]);
                let end = line_start + body[..at].chars().count() + close.chars().count();
                let latex = latex || source.contains('\\');
                regions.math.push(MathBlock { start, end, line_start: first_line, line_end, source, latex });
            } else {
                source.push_str(body);
                source.push('\n');
                math = Some((start, first_line, close, latex, source));
            }
        } else if let Some(start) = code_start {
            let closes = match syntax {
                Syntax::Markdown => trimmed.starts_with("```") || trimmed.starts_with("~~~"),
                Syntax::Org => lower.starts_with("#+end_"),
                Syntax::Text => false,
            };
            if closes {
                regions.code.push((start, line_end));
                code_start = None;
            }
        } else {
            let opens_code = match syntax {
                Syntax::Markdown => trimmed.starts_with("```") || trimmed.starts_with("~~~"),
                Syntax::Org => {
                    lower.starts_with("#+begin_src")
                        || lower.starts_with("#+begin_example")
                        || lower.starts_with("#+begin_export")
                }
                Syntax::Text => false,
            };
            if opens_code {
                code_start = Some(line_start);
            } else if syntax != Syntax::Text {
                for (open, close, latex) in [("$$", "$$", false), ("\\[", "\\]", true)] {
                    if let Some(rest) = trimmed.strip_prefix(open)
                        && !rest.contains(close)
                    {
                        let mut source = rest.to_string();
                        source.push('\n');
                        math = Some((line_start + indent, line_start, close, latex, source));
                        break;
                    }
                }
            }
        }
        line_start += len;
    }
    flush(&mut table_lines, &mut regions);
    if let Some(start) = code_start {
        regions.code.push((start, rope.len_chars()));
    }
    regions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn markdown() -> Rules {
        let r = |p: &str, a: Vec<Option<Action>>, opaque| Rule::new(p, a, opaque).unwrap();
        Rules {
            rules: vec![
                r(r"(`)[^`]+(`)", vec![Some(Action::Hide), Some(Action::Hide)], true),
                r(r"\$([^$\s][^$]*?)\$", vec![Some(Action::Math { display: false, latex: false })], true),
                r(
                    r"(\*\*)([^*]+)(\*\*)",
                    vec![Some(Action::Hide), Some(Action::Face("markup.bold".into())), Some(Action::Hide)],
                    false,
                ),
                r(r"^\s*(-) ", vec![Some(Action::Replace("•".into()))], false),
                r(r"!\[[^\]]*\]\(([^)]+)\)", vec![Some(Action::Image)], true),
            ],
        }
    }

    #[test]
    fn rules_hide_replace_and_render() {
        let found = markdown().find("- **bold** and $x^2$");
        let got: Vec<_> = found.iter().map(|f| (f.start, f.end, f.action.clone(), f.text.as_str())).collect();
        assert_eq!(
            got,
            vec![
                (0, 1, Action::Replace("•".into()), ""),
                (2, 4, Action::Hide, ""),
                (4, 8, Action::Face("markup.bold".into()), ""),
                (8, 10, Action::Hide, ""),
                (15, 20, Action::Math { display: false, latex: false }, "x^2"),
            ]
        );
    }

    #[test]
    fn opaque_rules_protect_their_content() {
        // Emphasis inside code and math stays as it is.
        let found = markdown().find("`a **b** c` $a **b** c$");
        assert_eq!(found.len(), 3, "{found:?}");
        // Code (two hidden backticks) and math; nothing inside either.
        assert!(found.iter().all(|f| f.action != Action::Hide || f.end - f.start == 1));
        let img = markdown().find("![fig](pics/a.png)");
        assert_eq!(
            img,
            vec![Found { start: 0, end: 18, action: Action::Image, text: "pics/a.png".into(), width: None }]
        );
    }

    #[test]
    fn scan_finds_code_blocks_and_multiline_math() {
        let text = "intro\n```\n$x$\n```\n$$\na + b\n$$\nafter \\[\n\\]\n";
        let rope = Rope::from_str(text);
        let r = scan(&rope, Syntax::Markdown);
        let code_start = text.find("```").unwrap();
        assert_eq!(r.code, vec![(code_start, text.find("$x$\n```").unwrap() + 7)]);
        assert_eq!(r.math.len(), 1);
        let m = &r.math[0];
        assert_eq!(m.source, "\na + b\n");
        assert_eq!(&text[m.start..m.end], "$$\na + b\n$$");
        assert!(!m.latex);
        assert!(r.in_code(code_start + 4, code_start + 5));
        assert!(r.math_at(m.start + 3, m.start + 4).is_some());
    }

    #[test]
    fn scan_finds_markdown_tables() {
        let text =
            "intro\n| Name | Count |\n|:-----|------:|\n| `a|b` | 3 |\n| c \\| d | 12 |\nafter\n| not | a table |\n";
        let r = scan(&Rope::from_str(text), Syntax::Markdown);
        assert_eq!(r.tables.len(), 1, "a Markdown table needs its delimiter row");
        let t = &r.tables[0];
        assert_eq!(
            &text[t.line_start..t.line_end],
            "| Name | Count |\n|:-----|------:|\n| `a|b` | 3 |\n| c \\| d | 12 |"
        );
        assert_eq!(
            t.table.rows,
            vec![
                vec!["Name".to_string(), "Count".into()],
                vec![],
                vec!["`a|b`".into(), "3".into()],
                vec!["c | d".into(), "12".into()],
            ]
        );
        assert_eq!(t.table.align, vec!['l', 'r']);
        assert_eq!(t.table.header, 1);
        assert!(r.table_at(t.line_start + 2, t.line_start + 3).is_some());
        assert!(r.table_at(0, 5).is_none());
    }

    #[test]
    fn scan_finds_org_tables() {
        let text = "* Heading\n| Item | Price |\n|------+-------|\n| tea  | 2.50  |\n| cake | 4     |\n\n#+begin_src\n| code |\n#+end_src\n";
        let r = scan(&Rope::from_str(text), Syntax::Org);
        assert_eq!(r.tables.len(), 1, "not inside a source block");
        let t = &r.tables[0].table;
        assert_eq!(t.rows.len(), 4);
        assert!(t.rows[1].is_empty());
        assert_eq!(t.header, 1);
        assert_eq!(t.align, vec!['l', 'r'], "numbers align right");
        assert!(t.org);
        let plain = scan(&Rope::from_str("| a | b |\n| c | d |\n"), Syntax::Org);
        assert_eq!(plain.tables[0].table.header, 0, "no rule, no header");
        assert!(scan(&Rope::from_str("| a |\n"), Syntax::Text).tables.is_empty());
    }

    fn md_table(text: &str) -> Table {
        scan(&Rope::from_str(text), Syntax::Markdown).tables.remove(0).table
    }

    #[test]
    fn cells_read_without_their_markup() {
        assert_eq!(plain_cell("**Bold** and `code` [site](https://x.y) <br>", false), "Bold and code site ");
        assert_eq!(plain_cell("=a= ~b~ *c* /d/ [[https://x][link]] [[file:z]]", true), "a b c d link file:z");
        assert_eq!(plain_cell("a/b/c and 2*3*4", true), "a/b/c and 2*3*4");
    }

    #[test]
    fn a_table_that_fits_keeps_its_natural_widths() {
        let t = md_table("| Name | Count |\n|:-----|------:|\n| `tea` | 3 |\n| cake | 12 |\n");
        let TableText { rows, separators, width } = lay_out_table(&t, 80);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0], vec!["Name   Count"]);
        assert_eq!(rows[1], vec![""]);
        assert_eq!(rows[2], vec!["tea        3"]);
        assert_eq!(rows[3], vec!["cake      12"]);
        assert_eq!((separators, width), (vec![5.5], 12));
    }

    #[test]
    fn a_wide_table_wraps_its_cells_within_the_room() {
        let long = "words ".repeat(30);
        let t = md_table(&format!("| Key | Text |\n|---|---|\n| a | {long} |\n"));
        let rows = lay_out_table(&t, 40).rows;
        assert!(rows[2].len() > 1, "the long cell wraps: {rows:?}");
        for line in rows.iter().flatten() {
            assert!(line.chars().count() <= 40, "{line:?}");
        }
        // The short column stays as wide as its header.
        assert!(rows[2].iter().all(|l| l.starts_with("a     ") || l.starts_with("      ")), "{rows:?}");
    }

    #[test]
    fn words_longer_than_the_room_break() {
        let t = md_table(&format!("| A | B |\n|---|---|\n| {} | {} |\n", "x".repeat(50), "y".repeat(50)));
        for line in lay_out_table(&t, 30).rows.iter().flatten() {
            assert!(line.chars().count() <= 30, "{line:?}");
        }
    }

    #[test]
    fn table_rows_know_their_lines() {
        let text = "intro\n| a | b |\n|---|---|\n| c | d |\n";
        let r = scan(&Rope::from_str(text), Syntax::Markdown);
        let starts: Vec<usize> =
            text.match_indices('|').filter(|(i, _)| *i == 0 || &text[i - 1..*i] == "\n").map(|m| m.0).collect();
        assert_eq!(r.tables[0].lines, starts);
    }
}
