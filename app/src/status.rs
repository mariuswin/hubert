//! The status line's layout, set from Scheme (`set-status-line!` in
//! `scheme/hubert/ui.scm`).
//!
//! A layout is two lists of segments, left and right, per context (`text`
//! for an editor, `dired` for the file browser, `image` for a picture). A segment is the name of
//! a built-in segment (filled in by Rust every frame, so drawing never
//! waits for Scheme), a literal string, a segment Scheme computes
//! (`define-status-segment`; Scheme sends its text when it changes), or a
//! list of segments joined by single spaces. Empty segments are dropped.

use std::collections::HashMap;

use hubert_guile::Value;

#[derive(Debug, Clone, PartialEq)]
pub enum Segment {
    /// A built-in segment, or one computed in Scheme.
    Named(String),
    Text(String),
    /// Segments joined by one space.
    Group(Vec<Segment>),
}

impl Segment {
    fn from_value(v: &Value) -> Segment {
        match v {
            Value::Str(s) => Segment::Text(s.clone()),
            Value::List(items) => Segment::Group(items.iter().map(Segment::from_value).collect()),
            other => Segment::Named(other.as_str().unwrap_or("").to_string()),
        }
    }

    fn render(&self, named: &dyn Fn(&str) -> Option<String>) -> String {
        match self {
            Segment::Text(t) => t.clone(),
            Segment::Named(n) => named(n).unwrap_or_default(),
            Segment::Group(g) => join(g, " ", named),
        }
    }
}

fn join(segs: &[Segment], sep: &str, named: &dyn Fn(&str) -> Option<String>) -> String {
    segs.iter().map(|s| s.render(named)).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(sep)
}

fn names(list: &[&str]) -> Vec<Segment> {
    list.iter().map(|n| Segment::Named((*n).into())).collect()
}

#[derive(Clone)]
pub struct StatusLine {
    /// context -> (left, right)
    layouts: HashMap<String, (Vec<Segment>, Vec<Segment>)>,
    pub separator: String,
    /// Texts of the segments computed in Scheme.
    custom: HashMap<String, String>,
}

impl Default for StatusLine {
    /// The same layout `ui.scm` sets, for the moment before Scheme loaded.
    fn default() -> Self {
        let mut layouts = HashMap::new();
        layouts.insert(
            "text".into(),
            (
                vec![Segment::Group(names(&["modified", "path"])), Segment::Named("message".into())],
                names(&["position", "cursors", "lines", "language", "line-ending", "wrap", "encoding"]),
            ),
        );
        layouts.insert("dired".into(), (names(&["path", "message"]), names(&["chosen", "mode-name"])));
        layouts.insert("image".into(), (names(&["path", "message"]), names(&["position", "size", "zoom"])));
        // Running heads (`set-running-head!`): only the left list is used.
        layouts.insert("head:text".into(), (vec![Segment::Group(names(&["name", "modified"]))], vec![]));
        layouts.insert("head:dired".into(), (names(&["path"]), vec![]));
        layouts.insert("head:image".into(), (names(&["name", "position"]), vec![]));
        StatusLine { layouts, separator: "   ".into(), custom: HashMap::new() }
    }
}

impl StatusLine {
    /// `(status-line CONTEXT (LEFT ...) (RIGHT ...) [SEPARATOR])`.
    pub fn set_layout(&mut self, args: &[Value]) {
        let Some(ctx) = args.first().and_then(Value::as_str) else { return };
        let side =
            |i: usize| args.get(i).map(|v| v.items().iter().map(Segment::from_value).collect()).unwrap_or_default();
        self.layouts.insert(ctx.to_string(), (side(1), side(2)));
        if let Some(sep) = args.get(3).and_then(Value::as_str) {
            self.separator = sep.to_string();
        }
    }

    /// `(status-segments ((NAME TEXT) ...))`: the Scheme-computed texts.
    pub fn set_custom(&mut self, v: &Value) {
        self.custom = v
            .items()
            .iter()
            .filter_map(|p| {
                let f = p.items();
                Some((f.first()?.as_str()?.to_string(), f.get(1)?.as_str().unwrap_or("").to_string()))
            })
            .collect();
    }

    /// The left and right texts for `context`; `builtin` fills built-in
    /// segments (None: not a built-in name, try Scheme's).
    pub fn render(&self, context: &str, builtin: &dyn Fn(&str) -> Option<String>) -> (String, String) {
        let named = |n: &str| builtin(n).or_else(|| self.custom.get(n).cloned());
        match self.layouts.get(context) {
            Some((l, r)) => (join(l, &self.separator, &named), join(r, &self.separator, &named)),
            None => (String::new(), String::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_render_and_drop_empties() {
        let mut s = StatusLine::default();
        let named = |n: &str| match n {
            "modified" => Some(String::new()),
            "path" => Some("~/a.txt".into()),
            "message" => Some("Saved".into()),
            "position" => Some("Ln 1, Col 1".into()),
            "git" => None,
            _ => Some(String::new()),
        };
        assert_eq!(s.render("text", &named), ("~/a.txt   Saved".into(), "Ln 1, Col 1".into()));
        s.set_layout(&[
            Value::sym("text"),
            Value::List(vec![
                Value::List(vec![Value::str("["), Value::sym("git"), Value::str("]")]),
                Value::sym("path"),
            ]),
            Value::List(vec![]),
            Value::str(" | "),
        ]);
        s.set_custom(&Value::List(vec![Value::List(vec![Value::sym("git"), Value::str("main")])]));
        assert_eq!(s.render("text", &named), ("[ main ] | ~/a.txt".into(), String::new()));
    }
}
