//! Rendered markup: what a Markdown or Org line shows instead of its
//! source, from rules Scheme defines.
//!
//! A rule is a regular expression with an action per capture group: hide
//! the group, replace it with other text, or render the match as a
//! formula or a picture (the group is the source or the path). Rules are
//! tried in order; a match whose ranges overlap an earlier one is dropped,
//! and an opaque rule (code, math) claims its whole match so nothing
//! inside it is touched. Lines are matched on their own; what spans lines
//! (code blocks, multi-line formulas) is found by [`scan`] once per buffer
//! version.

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
                    if start < end {
                        items.push(Found { start, end, action: action.clone(), text });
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

/// What spans lines: code blocks (left alone) and multi-line formulas.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Regions {
    /// Char ranges of code blocks, fences included.
    pub code: Vec<(usize, usize)>,
    pub math: Vec<MathBlock>,
}

impl Regions {
    pub fn in_code(&self, start: usize, end: usize) -> bool {
        self.code.iter().any(|&(a, b)| start < b && a < end.max(start + 1))
    }

    pub fn math_at(&self, start: usize, end: usize) -> Option<&MathBlock> {
        self.math.iter().find(|m| m.start < end.max(start + 1) && start < m.end)
    }
}

/// Finds code blocks and multi-line formulas.
pub fn scan(rope: &Rope, syntax: Syntax) -> Regions {
    let mut regions = Regions::default();
    let mut code_start: Option<usize> = None;
    // (start char of the delimiter, its line start, closing delimiter, latex)
    let mut math: Option<(usize, usize, &str, bool, String)> = None;
    let mut line_start = 0;
    for line in rope.lines() {
        let text: String = line.chars().collect();
        let len = text.chars().count();
        let body = text.trim_end_matches(['\n', '\r']);
        let trimmed = body.trim_start();
        let indent = body.chars().count() - trimmed.chars().count();
        let lower = trimmed.to_ascii_lowercase();
        let line_end = line_start + body.chars().count();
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
        assert_eq!(img, vec![Found { start: 0, end: 18, action: Action::Image, text: "pics/a.png".into() }]);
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
}
