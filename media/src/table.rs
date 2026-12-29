//! Tables: Markdown and Org tables typeset by Typst like a table in a
//! paper (booktabs): a heavy rule above and below, a light one under the
//! header and wherever the source has a rule, no vertical lines. Cells
//! keep their inline markup: emphasis, code, links (as their text) and
//! formulas (Typst, or LaTeX converted by mitex).

use crate::Pixels;
use crate::math::{render, typst_string};

/// A table as the editor found it; an empty row is a rule.
pub struct Table<'a> {
    pub rows: &'a [Vec<String>],
    /// Per column: 'l', 'c' or 'r'.
    pub align: &'a [char],
    /// Rows before the first rule are the header (0: none).
    pub header: usize,
    /// Org's inline markup in the cells, else Markdown's.
    pub org: bool,
}

/// Typst's name for the editor's text family: the faces compiled in are
/// New Computer Modern, Libertinus and DejaVu Sans Mono.
fn family(name: &str) -> &'static str {
    let n = name.to_ascii_lowercase().replace([' ', '-'], "");
    if n.contains("computermodern") {
        "New Computer Modern"
    } else if n.contains("mono") || n.contains("code") {
        "DejaVu Sans Mono"
    } else {
        "Libertinus Serif"
    }
}

/// Typst markup for `text`'s inline markup.
fn inline(text: &str, org: bool) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut plain = String::new();
    let flush = |plain: &mut String, out: &mut String| {
        if !plain.is_empty() {
            out.push('#');
            out.push_str(&typst_string(plain));
            plain.clear();
        }
    };
    // The end of a span opened by `open` at `i`, closed by `close`; spans
    // hold something and do not start or end with a space.
    let span = |i: usize, open: &str, close: &str| -> Option<(usize, usize)> {
        let o: Vec<char> = open.chars().collect();
        let c: Vec<char> = close.chars().collect();
        if chars.len() < i + o.len() || chars[i..i + o.len()] != o[..] {
            return None;
        }
        let start = i + o.len();
        let mut j = start;
        while j + c.len() <= chars.len() {
            if chars[j..j + c.len()] == c[..] && j > start {
                let inner = &chars[start..j];
                if inner[0].is_whitespace() || inner[inner.len() - 1].is_whitespace() {
                    return None;
                }
                return Some((start, j));
            }
            j += 1;
        }
        None
    };
    let word_before = |i: usize| i > 0 && chars[i - 1].is_alphanumeric();
    let mut i = 0;
    while i < chars.len() {
        let s = |a: usize, b: usize| chars[a..b].iter().collect::<String>();
        let code = if org { ["=", "~"].as_slice() } else { ["`"].as_slice() };
        if let Some((a, b, d)) = code.iter().find_map(|d| span(i, d, d).map(|(a, b)| (a, b, d.len()))) {
            flush(&mut plain, &mut out);
            out.push_str(&format!("#raw({})", typst_string(&s(a, b))));
            i = b + d;
            continue;
        }
        if let Some((a, b)) = span(i, "$", "$") {
            flush(&mut plain, &mut out);
            let source = s(a, b);
            if source.contains('\\') {
                match mitex::convert_math(&source, None) {
                    Ok(t) => out.push_str(&format!(
                        "#math.equation(block: false, eval(\"$\" + {} + \"$\", scope: latex-std.scope))",
                        typst_string(&t)
                    )),
                    Err(_) => plain.push_str(&format!("${source}$")),
                }
            } else {
                out.push_str(&format!("${source}$"));
            }
            i = b + 1;
            continue;
        }
        let link = if org {
            span(i, "[[", "]]").map(|(a, b)| {
                let inner = s(a, b);
                (inner.split_once("][").map_or(inner.clone(), |(_, t)| t.to_string()), b + 2)
            })
        } else if chars[i] == '[' {
            span(i, "[", "]").and_then(|(a, b)| {
                (chars.get(b + 1) == Some(&'('))
                    .then(|| chars[b..].iter().position(|&c| c == ')').map(|p| (s(a, b), b + p + 1)))
                    .flatten()
            })
        } else {
            None
        };
        if let Some((label, next)) = link {
            flush(&mut plain, &mut out);
            out.push_str(&format!("#underline({})", typst_string(&label)));
            i = next;
            continue;
        }
        let emphasis: &[(&str, &str)] = if org {
            &[("*", "strong"), ("/", "emph"), ("+", "strike"), ("_", "underline")]
        } else {
            &[("**", "strong"), ("__", "strong"), ("~~", "strike"), ("*", "emph"), ("_", "emph")]
        };
        if !word_before(i)
            && let Some((a, b, d, f)) =
                emphasis.iter().find_map(|(d, f)| span(i, d, d).map(|(a, b)| (a, b, d.len(), f)))
            && !chars.get(b + d).is_some_and(|c| c.is_alphanumeric())
        {
            flush(&mut plain, &mut out);
            out.push_str(&format!("#{f}[{}]", inline(&s(a, b), org)));
            i = b + d;
            continue;
        }
        plain.push(chars[i]);
        i += 1;
    }
    flush(&mut plain, &mut out);
    out
}

/// The Typst document for a table at most `max_width` wide (1 pt is one
/// pixel here): like an HTML table, it keeps its natural width when that
/// fits, else its columns share `max_width` and their cells wrap.
fn document(t: &Table, size: f32, color: u32, family_name: &str, max_width: f32) -> String {
    let (r, g, b) = (color >> 24, (color >> 16) & 0xff, (color >> 8) & 0xff);
    let columns = t.align.len().max(1);
    let align: Vec<&str> = t
        .align
        .iter()
        .map(|a| match a {
            'r' => "right",
            'c' => "center",
            _ => "left",
        })
        .collect();
    let mut doc = format!(
        "#import \"/mitex/specs/latex/standard.typ\": package as latex-std\n\
         #set page(width: auto, height: auto, margin: (x: 1pt, y: 2pt), fill: none)\n\
         #let ink = rgb({r}, {g}, {b})\n\
         #set text(size: {size}pt, fill: ink, font: {})\n\
         #let t = table(columns: {columns}, align: ({},), stroke: none, inset: (x: 0.6em, y: 0.38em),\n\
         table.hline(stroke: 0.07em + ink),\n",
        typst_string(family(family_name)),
        align.join(", "),
    );
    // Rules at the very start or end are the heavy ones; doubled rules
    // count once.
    let first = t.rows.iter().position(|r| !r.is_empty()).unwrap_or(t.rows.len());
    let last = t.rows.iter().rposition(|r| !r.is_empty()).map_or(0, |i| i + 1);
    let mut rule = false;
    for (i, row) in t.rows.iter().enumerate().take(last).skip(first) {
        if row.is_empty() {
            rule = true;
            continue;
        }
        if rule {
            doc.push_str("table.hline(stroke: 0.04em + ink),\n");
            rule = false;
        }
        for cell in row {
            let body = inline(cell, t.org);
            if i < t.header {
                doc.push_str(&format!("[#strong[{body}]], "));
            } else {
                doc.push_str(&format!("[{body}], "));
            }
        }
        doc.push('\n');
    }
    doc.push_str("table.hline(stroke: 0.07em + ink),\n)\n");
    // Less the page's margin of 1pt on each side.
    let room = (max_width - 2.0).max(40.0);
    doc.push_str(&format!(
        "#context {{ if measure(t).width > {room}pt {{ block(width: {room}pt, t) }} else {{ t }} }}\n"
    ));
    doc
}

/// Renders a table in text `size` pixels, `color` (0xRRGGBBAA) and the
/// editor's text family, at `scale` device pixels per pixel, at most
/// `max_width` pixels wide (its cells wrap to fit).
pub fn table(
    t: &Table,
    size: f32,
    color: u32,
    family_name: &str,
    scale: f32,
    max_width: f32,
) -> Result<Pixels, String> {
    let mut p = render(document(t, size, color, family_name, max_width), scale)?;
    p.baseline = None;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_markup_becomes_typst() {
        assert_eq!(inline("plain", false), "#\"plain\"");
        assert_eq!(inline("a **b** `c`", false), "#\"a \"#strong[#\"b\"]#\" \"#raw(\"c\")");
        assert_eq!(inline("snake_case_name", false), "#\"snake_case_name\"", "no emphasis inside words");
        assert_eq!(inline("[site](https://x.org) $x^2$", false), "#underline(\"site\")#\" \"$x^2$");
        assert_eq!(
            inline("*b* /i/ =c= [[u][t]]", true),
            "#strong[#\"b\"]#\" \"#emph[#\"i\"]#\" \"#raw(\"c\")#\" \"#underline(\"t\")"
        );
        assert_eq!(inline("2 * 3 * 4", false), "#\"2 * 3 * 4\"", "a spaced star is no emphasis");
    }

    #[test]
    fn renders_a_table() {
        let rows = vec![
            vec!["Name".to_string(), "Count".into()],
            vec![],
            vec!["**tea**".into(), "3".into()],
            vec!["$x^2$".into(), r"$\frac{1}{2}$".into()],
        ];
        let t = Table { rows: &rows, align: &['l', 'r'], header: 1, org: false };
        let p = table(&t, 20.0, 0x151515ff, "NewComputerModern", 1.0, 2000.0).unwrap();
        assert!(p.width > 100 && p.height > 60, "{}x{}", p.width, p.height);
        assert!(p.rgba.chunks(4).any(|px| px[3] > 0), "some ink");
        let bad = vec![vec!["$x^$".to_string()]];
        assert!(table(&Table { rows: &bad, align: &['l'], header: 0, org: false }, 20.0, 0, "", 1.0, 2000.0).is_err());
    }

    #[test]
    fn a_wide_table_wraps_to_the_room_it_has() {
        let long = "words that make a long cell ".repeat(12);
        let rows = vec![vec!["File".to_string(), "Does".into()], vec![], vec!["`a.scm`".into(), long]];
        let t = Table { rows: &rows, align: &['l', 'l'], header: 1, org: false };
        let natural = table(&t, 16.0, 0x151515ff, "NewComputerModern", 1.0, 100_000.0).unwrap();
        let narrow = table(&t, 16.0, 0x151515ff, "NewComputerModern", 1.0, 600.0).unwrap();
        assert!(natural.width > 600, "{}", natural.width);
        assert!(narrow.width <= 600 && narrow.height > natural.height, "{}x{}", narrow.width, narrow.height);
        let small = vec![vec!["a".to_string(), "b".into()]];
        let t = Table { rows: &small, align: &['l', 'l'], header: 0, org: false };
        assert!(table(&t, 16.0, 0x151515ff, "NewComputerModern", 1.0, 600.0).unwrap().width < 200, "natural width");
    }
}
