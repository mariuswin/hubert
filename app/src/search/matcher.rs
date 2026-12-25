//! Candidate matching for the pickers, in two modes like the Emacs setup:
//!
//! - Orderless (default for most searches): the query is split at spaces
//!   and every word must match, in any order, as a literal substring or a
//!   regular expression. Case-insensitive unless a word has an upper-case
//!   letter. The source order is kept.
//! - Fuzzy (fzf, toggled with Alt+Z): fzf's syntax and ranking, done in
//!   process with nucleo: `foo bar` (both), `'exact`, `^start`, `end$`,
//!   `!not`, `a | b`. Best score first, then shorter, then source order.

use std::sync::Arc;

use nucleo_matcher::pattern::{Atom, AtomKind, CaseMatching, Normalization};
use nucleo_matcher::{Config, Matcher, Utf32Str, Utf32String};
use regex::{Regex, RegexBuilder};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Orderless,
    Fuzzy,
}

/// fzf's `--scheme`: `Path` gives bonus points after path separators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Default,
    Path,
}

/// A compiled query.
pub enum Query {
    /// Empty query: everything matches, in source order.
    All,
    Orderless(Vec<Word>),
    /// OR-groups of atoms; every group must match.
    Fuzzy(Vec<Vec<FuzzyAtom>>),
}

/// An fzf term. nucleo-matcher 0.3 finds no case-sensitive prefix, suffix
/// or exact matches, so those terms match case-insensitively and are then
/// checked against the original text here.
pub struct FuzzyAtom {
    atom: Atom,
    case_check: Option<(AtomKind, String)>,
}

impl FuzzyAtom {
    fn parse(tok: &str) -> Self {
        let atom = Atom::parse(tok, CaseMatching::Smart, Normalization::Smart);
        let anchored = matches!(atom.kind, AtomKind::Prefix | AtomKind::Postfix | AtomKind::Exact);
        if anchored && tok.chars().any(char::is_uppercase) {
            let needle = tok.trim_start_matches('!').trim_start_matches(['^', '\'']).trim_end_matches('$').to_string();
            let kind = atom.kind;
            let atom = Atom::parse(tok, CaseMatching::Ignore, Normalization::Smart);
            return FuzzyAtom { atom, case_check: Some((kind, needle)) };
        }
        FuzzyAtom { atom, case_check: None }
    }

    fn score(&self, hay: Utf32Str<'_>, text: &str, matcher: &mut Matcher) -> Option<u16> {
        if let Some((kind, needle)) = &self.case_check {
            let found = match kind {
                AtomKind::Prefix => text.starts_with(needle.as_str()),
                AtomKind::Postfix => text.ends_with(needle.as_str()),
                _ => text == needle,
            };
            if self.atom.negative {
                return (!found).then_some(0);
            }
            if !found {
                return None;
            }
        }
        self.atom.score(hay, matcher)
    }
}

pub struct Word {
    literal: String,
    regex: Option<Regex>,
    ignore_case: bool,
}

impl Word {
    fn new(w: &str) -> Self {
        let ignore_case = !w.chars().any(char::is_uppercase);
        // Plain words match as literals only; the regex is for words with
        // regex syntax in them.
        let regex =
            (regex::escape(w) != w).then(|| RegexBuilder::new(w).case_insensitive(ignore_case).build().ok()).flatten();
        Word { literal: if ignore_case { w.to_lowercase() } else { w.to_string() }, regex, ignore_case }
    }

    /// Byte range of the first match in `s` (`lower` is `s` lower-cased).
    fn find(&self, s: &str, lower: &str) -> Option<(usize, usize)> {
        let hay = if self.ignore_case { lower } else { s };
        if lower.len() == s.len()
            && let Some(i) = hay.find(&self.literal)
        {
            return Some((i, i + self.literal.len()));
        }
        self.regex.as_ref()?.find(s).map(|m| (m.start(), m.end()))
    }
}

impl Query {
    pub fn new(text: &str, mode: Mode) -> Query {
        if text.trim().is_empty() {
            return Query::All;
        }
        match mode {
            Mode::Orderless => Query::Orderless(text.split_whitespace().map(Word::new).collect()),
            Mode::Fuzzy => {
                let mut groups: Vec<Vec<FuzzyAtom>> = Vec::new();
                let mut join = false;
                for tok in text.split_whitespace() {
                    if tok == "|" {
                        join = true;
                        continue;
                    }
                    let atom = FuzzyAtom::parse(tok);
                    match groups.last_mut() {
                        Some(g) if join => g.push(atom),
                        _ => groups.push(vec![atom]),
                    }
                    join = false;
                }
                Query::Fuzzy(groups)
            }
        }
    }

    pub fn is_all(&self) -> bool {
        matches!(self, Query::All)
    }
}

/// A searchable string with its UTF-32 form cached for the fuzzy matcher.
/// A searchable string with its lower-case and UTF-32 forms cached.
#[derive(Clone)]
pub struct Haystack {
    pub text: String,
    lower: String,
    utf32: Utf32String,
}

impl Haystack {
    pub fn new(text: String) -> Self {
        let utf32 = Utf32String::from(text.as_str());
        let lower = text.to_lowercase();
        Haystack { text, lower, utf32 }
    }
}

/// Candidates arrive in batches; each batch is one shared chunk, so a
/// filter job on another thread can read them while more arrive.
pub type Chunk = Arc<Vec<Haystack>>;

/// Lists longer than this are filtered on several threads.
const PARALLEL_MIN: usize = 20_000;

pub struct Ranker {
    matcher: Matcher,
}

impl Ranker {
    pub fn new(scheme: Scheme) -> Self {
        let mut config = Config::DEFAULT;
        if scheme == Scheme::Path {
            config = config.match_paths();
        }
        Ranker { matcher: Matcher::new(config) }
    }

    /// Indices of the matching haystacks, in display order (one thread).
    #[cfg(test)]
    pub fn rank(&mut self, query: &Query, items: &[Haystack]) -> Vec<u32> {
        let mut out = Partial::default();
        self.rank_into(query, items, 0, &mut out);
        out.finish(query)
    }

    /// Like [`Ranker::rank`] over chunks (indices count across them), on
    /// several threads for long lists. Safe to call off the UI thread.
    pub fn rank_chunks(query: &Query, chunks: &[Chunk], scheme: Scheme) -> Vec<u32> {
        let total: usize = chunks.iter().map(|c| c.len()).sum();
        if let Query::All = query {
            return (0..total as u32).collect();
        }
        let mut offsets = Vec::with_capacity(chunks.len());
        let mut o = 0;
        for c in chunks {
            offsets.push(o);
            o += c.len();
        }
        let threads =
            if total < PARALLEL_MIN { 1 } else { std::thread::available_parallelism().map_or(4, |n| n.get()).min(8) };
        // Contiguous groups of chunks with about the same number of items.
        let per = total.div_ceil(threads).max(1);
        let mut groups: Vec<Vec<usize>> = vec![Vec::new()];
        let mut filled = 0;
        for (i, c) in chunks.iter().enumerate() {
            if filled >= per {
                groups.push(Vec::new());
                filled = 0;
            }
            groups.last_mut().unwrap().push(i);
            filled += c.len();
        }
        let parts: Vec<Partial> = std::thread::scope(|s| {
            let handles: Vec<_> = groups
                .iter()
                .map(|g| {
                    let offsets = &offsets;
                    s.spawn(move || {
                        let mut r = Ranker::new(scheme);
                        let mut out = Partial::default();
                        for &i in g {
                            r.rank_into(query, &chunks[i], offsets[i], &mut out);
                        }
                        out
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap_or_default()).collect()
        });
        let mut all = Partial::default();
        for p in parts {
            all.ordered.extend(p.ordered);
            all.scored.extend(p.scored);
        }
        all.finish(query)
    }

    fn rank_into(&mut self, query: &Query, items: &[Haystack], offset: usize, out: &mut Partial) {
        match query {
            Query::All => out.ordered.extend((0..items.len()).map(|i| (offset + i) as u32)),
            Query::Orderless(words) => {
                for (i, h) in items.iter().enumerate() {
                    if words.iter().all(|w| w.find(&h.text, &h.lower).is_some()) {
                        out.ordered.push((offset + i) as u32);
                    }
                }
            }
            Query::Fuzzy(groups) => {
                for (i, h) in items.iter().enumerate() {
                    if let Some(score) = self.score(groups, h.utf32.slice(..), &h.text) {
                        out.scored.push((score, h.text.len(), (offset + i) as u32));
                    }
                }
            }
        }
    }

    fn score(&mut self, groups: &[Vec<FuzzyAtom>], hay: Utf32Str<'_>, text: &str) -> Option<u32> {
        let mut total = 0u32;
        for g in groups {
            let best = g.iter().filter_map(|a| a.score(hay, text, &mut self.matcher)).max()?;
            total += best as u32;
        }
        Some(total)
    }

    /// Char indices of `text` to highlight for `query`.
    pub fn highlights(&mut self, query: &Query, text: &str) -> Vec<usize> {
        match query {
            Query::All => Vec::new(),
            Query::Orderless(words) => {
                let lower = text.to_lowercase();
                let mut chars = Vec::new();
                for w in words {
                    if let Some((a, b)) = w.find(text, &lower) {
                        let start = text[..a].chars().count();
                        let n = text[a..b].chars().count();
                        chars.extend(start..start + n);
                    }
                }
                chars.sort_unstable();
                chars.dedup();
                chars
            }
            Query::Fuzzy(groups) => {
                let hay = Utf32String::from(text);
                let mut idx: Vec<u32> = Vec::new();
                for g in groups {
                    for a in g {
                        if !a.atom.negative {
                            a.atom.indices(hay.slice(..), &mut self.matcher, &mut idx);
                        }
                    }
                }
                let mut v: Vec<usize> = idx.into_iter().map(|i| i as usize).collect();
                v.sort_unstable();
                v.dedup();
                v
            }
        }
    }
}

/// Matches found so far: in source order (orderless) or with scores.
#[derive(Default)]
struct Partial {
    ordered: Vec<u32>,
    scored: Vec<(u32, usize, u32)>,
}

impl Partial {
    fn finish(mut self, query: &Query) -> Vec<u32> {
        match query {
            Query::Fuzzy(_) => {
                self.scored.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
                self.scored.into_iter().map(|s| s.2).collect()
            }
            _ => self.ordered,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(v: &[&str]) -> Vec<Haystack> {
        v.iter().map(|s| Haystack::new(s.to_string())).collect()
    }

    fn names<'a>(v: &'a [Haystack], idx: &[u32]) -> Vec<&'a str> {
        idx.iter().map(|&i| v[i as usize].text.as_str()).collect()
    }

    #[test]
    fn orderless_words_match_in_any_order_and_keep_source_order() {
        let v = items(&["src/main.rs", "src/lib.rs", "docs/main.md", "Main.java"]);
        let mut r = Ranker::new(Scheme::Default);
        assert_eq!(names(&v, &r.rank(&Query::new("main src", Mode::Orderless), &v)), vec!["src/main.rs"]);
        assert_eq!(
            names(&v, &r.rank(&Query::new("main", Mode::Orderless), &v)),
            vec!["src/main.rs", "docs/main.md", "Main.java"]
        );
        // Smart case: an upper-case letter makes the word case-sensitive.
        assert_eq!(names(&v, &r.rank(&Query::new("Main", Mode::Orderless), &v)), vec!["Main.java"]);
        // Regular expressions.
        assert_eq!(names(&v, &r.rank(&Query::new(r"\.rs$", Mode::Orderless), &v)), vec!["src/main.rs", "src/lib.rs"]);
        // Empty query: everything.
        assert_eq!(r.rank(&Query::new("  ", Mode::Orderless), &v).len(), 4);
    }

    #[test]
    fn fuzzy_ranks_like_fzf_with_its_syntax() {
        let v = items(&["src/components/button.rs", "src/bin/tool.rs", "README.md", "src/b_u_t.rs"]);
        let mut r = Ranker::new(Scheme::Path);
        let got = names(&v, &r.rank(&Query::new("button", Mode::Fuzzy), &v));
        assert_eq!(got[0], "src/components/button.rs");
        // Negation and exact match.
        assert_eq!(names(&v, &r.rank(&Query::new("src !bin 'rs", Mode::Fuzzy), &v)).len(), 2);
        // Anchors.
        assert_eq!(names(&v, &r.rank(&Query::new("^READ", Mode::Fuzzy), &v)), vec!["README.md"]);
        assert_eq!(names(&v, &r.rank(&Query::new("md$", Mode::Fuzzy), &v)), vec!["README.md"]);
        assert!(r.rank(&Query::new("^read", Mode::Fuzzy), &v).len() == 1);
        assert!(r.rank(&Query::new("^Read", Mode::Fuzzy), &v).is_empty());
        assert_eq!(r.rank(&Query::new("!^READ", Mode::Fuzzy), &v).len(), 3);
        assert_eq!(r.rank(&Query::new("!^Read", Mode::Fuzzy), &v).len(), 4);
        // OR groups.
        let mut got = names(&v, &r.rank(&Query::new("^README | tool", Mode::Fuzzy), &v));
        got.sort();
        assert_eq!(got, vec!["README.md", "src/bin/tool.rs"]);
    }

    #[test]
    fn chunked_parallel_ranking_matches_sequential() {
        let items: Vec<Haystack> = (0..30_000).map(|i| Haystack::new(format!("dir{}/file{i}.txt", i % 7))).collect();
        let chunks: Vec<Chunk> = items.chunks(1000).map(|c| Arc::new(c.to_vec())).collect();
        let mut r = Ranker::new(Scheme::Path);
        for (q, m) in [("dir3 file12", Mode::Orderless), ("d3f12", Mode::Fuzzy), ("", Mode::Fuzzy)] {
            let query = Query::new(q, m);
            assert_eq!(Ranker::rank_chunks(&query, &chunks, Scheme::Path), r.rank(&query, &items), "{q}");
        }
    }

    #[test]
    fn highlight_positions() {
        let mut r = Ranker::new(Scheme::Default);
        assert_eq!(r.highlights(&Query::new("ma", Mode::Orderless), "src/main.rs"), vec![4, 5]);
        let h = r.highlights(&Query::new("smr", Mode::Fuzzy), "src/main.rs");
        assert_eq!(h.len(), 3);
    }
}

#[cfg(test)]
mod timing {
    use super::*;

    /// `cargo test --release -p hubert -- --ignored --nocapture timing`
    #[test]
    #[ignore]
    fn timing() {
        for n in [50_000usize, 500_000] {
            let items: Vec<Haystack> = (0..n)
                .map(|i| {
                    Haystack::new(format!(
                        "~/Projects/area{}/module_{}/src/component{}/file{}.rs",
                        i % 37,
                        i % 101,
                        i % 13,
                        i
                    ))
                })
                .collect();
            let chunks: Vec<Chunk> = items.chunks(2000).map(|c| Arc::new(c.to_vec())).collect();
            for (q, m) in [("comp file1", Mode::Orderless), ("comp file1", Mode::Fuzzy)] {
                let query = Query::new(q, m);
                let t = std::time::Instant::now();
                let hits = Ranker::rank_chunks(&query, &chunks, Scheme::Path).len();
                eprintln!("{n} items, {m:?} {q:?}: {:.1} ms, {hits} hits", t.elapsed().as_secs_f64() * 1e3);
            }
        }
    }
}
