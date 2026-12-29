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

/// A table laid out for drawing: for each row, its lines; for each line,
/// its cells' text and where each starts (px from the left; a rule's one
/// line has none). Also where the lines between the columns go, and the
/// table's width.
#[derive(Debug, Clone, PartialEq)]
pub struct TableText {
    pub rows: Vec<Vec<Vec<(f32, String)>>>,
    pub separators: Vec<f32>,
    pub width: f32,
}

/// Lays out a table in `room` px, as a browser lays out an HTML table:
/// columns as wide as their cells when that fits, else each keeps its
/// longest word and the rest of the room goes to the columns that want
/// more, in proportion; cells wrap at spaces within their column. `gap`
/// is the space between two columns; `measure` gives the width of a text
/// in the body font, or the header's when its flag is set.
pub fn lay_out_table(table: &Table, room: f32, gap: f32, measure: &mut dyn FnMut(&str, bool) -> f32) -> TableText {
    let columns = table.align.len().max(1);
    let cells: Vec<Vec<String>> =
        table.rows.iter().map(|r| r.iter().map(|c| plain_cell(c, table.org)).collect()).collect();
    let mut natural = vec![0.0f32; columns];
    let mut least = vec![0.0f32; columns];
    for (r, row) in cells.iter().enumerate() {
        let header = r < table.header;
        for (c, cell) in row.iter().enumerate().take(columns) {
            natural[c] = natural[c].max(measure(cell, header));
            for word in cell.split_whitespace() {
                least[c] = least[c].max(measure(word, header));
            }
        }
    }
    let avail = (room - gap * (columns - 1) as f32).max(columns as f32);
    let sum = |v: &[f32]| v.iter().sum::<f32>();
    let widths: Vec<f32> = if sum(&natural) <= avail {
        natural.clone()
    } else if sum(&least) >= avail {
        // Not even the longest words fit: share the room by them, and
        // break the words.
        let total = sum(&least).max(1.0);
        least.iter().map(|l| l * avail / total).collect()
    } else {
        let extra = avail - sum(&least);
        let want: Vec<f32> = natural.iter().zip(&least).map(|(n, l)| n - l).collect();
        let total = sum(&want).max(1.0);
        least.iter().zip(&want).map(|(l, w)| l + w * extra / total).collect()
    };
    let mut starts = Vec::with_capacity(columns);
    let mut x = 0.0;
    for w in &widths {
        starts.push(x);
        x += w + gap;
    }
    let separators = starts[1..].iter().map(|s| s - gap / 2.0).collect();
    let width = x - gap;
    let rows = cells
        .iter()
        .enumerate()
        .map(|(r, row)| {
            if row.is_empty() {
                return vec![Vec::new()];
            }
            let header = r < table.header;
            let wrapped: Vec<Vec<String>> = (0..columns)
                .map(|c| wrap_cell(row.get(c).map_or("", String::as_str), widths[c], &mut |t| measure(t, header)))
                .collect();
            let lines = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);
            (0..lines)
                .map(|i| {
                    (0..columns)
                        .filter_map(|c| {
                            let text = wrapped[c].get(i).filter(|t| !t.is_empty())?;
                            let room = (widths[c] - measure(text, header)).max(0.0);
                            let x = match table.align.get(c) {
                                Some('r') => starts[c] + room,
                                Some('c') => starts[c] + room / 2.0,
                                _ => starts[c],
                            };
                            Some((x, text.clone()))
                        })
                        .collect()
                })
                .collect()
        })
        .collect();
    TableText { rows, separators, width }
}

/// A cell's text in lines at most `width` px wide, broken at spaces (and
/// inside words wider than that).
fn wrap_cell(text: &str, width: f32, measure: &mut dyn FnMut(&str) -> f32) -> Vec<String> {
    // Half a pixel of slack: a column as wide as its text fits it.
    let fits = |w: f32| w <= width + 0.5;
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let joined = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
        if fits(measure(&joined)) {
            line = joined;
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        // A word too wide for the column breaks between chars.
        let mut piece = String::new();
        for c in word.chars() {
            piece.push(c);
            if piece.chars().count() > 1 && !fits(measure(&piece)) {
                piece.pop();
                lines.push(std::mem::take(&mut piece));
                piece.push(c);
            }
        }
        line = piece;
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

    /// Width by chars, 1 px each, as a monospace font would measure.
    fn chars(t: &str, _: bool) -> f32 {
        t.chars().count() as f32
    }

    #[test]
    fn a_table_that_fits_keeps_its_natural_widths() {
        let t = md_table("| Name | Count |\n|:-----|------:|\n| `tea` | 3 |\n| cake | 12 |\n");
        let TableText { rows, separators, width } = lay_out_table(&t, 80.0, 3.0, &mut chars);
        let s = |x: f32, t: &str| (x, t.to_string());
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0], vec![vec![s(0.0, "Name"), s(7.0, "Count")]]);
        assert_eq!(rows[1], vec![vec![]], "the rule");
        assert_eq!(rows[2], vec![vec![s(0.0, "tea"), s(11.0, "3")]], "numbers to the right");
        assert_eq!(rows[3], vec![vec![s(0.0, "cake"), s(10.0, "12")]]);
        assert_eq!((separators, width), (vec![5.5], 12.0));
    }

    #[test]
    fn the_header_is_measured_in_its_own_font() {
        let t = md_table("| Name | Count |\n|---|---|\n| a | b |\n");
        let mut bold = |t: &str, header: bool| t.chars().count() as f32 * if header { 2.0 } else { 1.0 };
        let text = lay_out_table(&t, 80.0, 3.0, &mut bold);
        assert_eq!(text.separators, vec![9.5], "after the bold Name");
    }

    #[test]
    fn a_wide_table_wraps_its_cells_within_the_room() {
        let long = "words ".repeat(30);
        let t = md_table(&format!("| Key | Text |\n|---|---|\n| a | {long} |\n"));
        let text = lay_out_table(&t, 40.0, 3.0, &mut chars);
        assert!(text.rows[2].len() > 1, "the long cell wraps: {:?}", text.rows);
        assert!(text.width <= 40.0);
        for line in text.rows.iter().flatten() {
            for (x, t) in line {
                assert!(x + t.chars().count() as f32 <= 40.5, "{line:?}");
            }
        }
        // The short column stays as wide as its header; the text column
        // starts after it.
        assert_eq!(text.separators, vec![4.5]);
    }

    #[test]
    fn words_longer_than_the_room_break() {
        let t = md_table(&format!("| A | B |\n|---|---|\n| {} | {} |\n", "x".repeat(50), "y".repeat(50)));
        let text = lay_out_table(&t, 30.0, 3.0, &mut chars);
        for line in text.rows.iter().flatten() {
            for (x, t) in line {
                assert!(x + t.chars().count() as f32 <= 30.5, "{line:?}");
            }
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
