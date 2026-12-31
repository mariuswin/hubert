//! The styling layer: named faces and styled ranges over a buffer's text.
//!
//! The text never holds formatting. A [`StyleLayer`] stores ranges
//! (start, end, face, priority, owner) in char positions; edits move them
//! through ChangeSet position mapping, and ranges that shrink to zero width
//! are dropped. Resolving a line merges the faces that cover each piece of
//! it: higher priority wins per attribute, unset attributes fall through to
//! lower layers and finally to the default face.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use helix_core::{Assoc, ChangeSet};

/// An RGBA colour, 0xRRGGBBAA.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgba(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slant {
    Normal,
    Italic,
}

/// Font size of a face: absolute, or relative to the face below it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FaceSize {
    Px(f32),
    Scale(f32),
}

impl std::hash::Hash for FaceSize {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        match self {
            FaceSize::Px(v) => (0u8, v.to_bits()).hash(h),
            FaceSize::Scale(v) => (1u8, v.to_bits()).hash(h),
        }
    }
}

impl Eq for FaceSize {}

/// A face: every attribute is optional, unset ones fall through.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Face {
    pub family: Option<Arc<str>>,
    pub size: Option<FaceSize>,
    /// CSS weight, 100..900 (400 normal, 700 bold).
    pub weight: Option<u16>,
    pub slant: Option<Slant>,
    pub foreground: Option<Rgba>,
    pub background: Option<Rgba>,
    pub underline: Option<bool>,
    pub strikethrough: Option<bool>,
}

impl Face {
    /// `over` laid on top of `self`: attributes set in `over` win. A
    /// relative size scales the size below it.
    pub fn merged(&self, over: &Face) -> Face {
        let size = match (self.size, over.size) {
            (Some(FaceSize::Px(b)), Some(FaceSize::Scale(s))) => Some(FaceSize::Px(b * s)),
            (Some(FaceSize::Scale(a)), Some(FaceSize::Scale(b))) => Some(FaceSize::Scale(a * b)),
            (b, None) => b,
            (_, o) => o,
        };
        Face {
            family: over.family.clone().or_else(|| self.family.clone()),
            size,
            weight: over.weight.or(self.weight),
            slant: over.slant.or(self.slant),
            foreground: over.foreground.or(self.foreground),
            background: over.background.or(self.background),
            underline: over.underline.or(self.underline),
            strikethrough: over.strikethrough.or(self.strikethrough),
        }
    }
}

/// Index of a face in a [`Faces`] registry.
pub type FaceId = u32;

/// What a program asked for with a terminal's SGR sequences. It is a face
/// without a name: [`Ansi::id`] is a [`FaceId`] that holds all of it, and
/// [`Faces::face`] makes the face, in the theme's colours.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ansi {
    /// Of the 256 colours; the first 16 are the theme's.
    pub fg: Option<u8>,
    pub bg: Option<u8>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub reverse: bool,
    pub strike: bool,
}

/// Marks the ids of [`Ansi`] faces.
const ANSI_ID: FaceId = 1 << 31;

impl Ansi {
    pub fn id(self) -> FaceId {
        if self == Self::default() {
            return DEFAULT_FACE;
        }
        let color = |c: Option<u8>| c.map_or(0, |c| c as u32 + 1);
        let flags = [self.bold, self.dim, self.italic, self.underline, self.reverse, self.strike];
        let flags = flags.iter().enumerate().fold(0, |acc, (i, f)| acc | ((*f as u32) << i));
        ANSI_ID | color(self.fg) | (color(self.bg) << 9) | (flags << 18)
    }

    fn from_id(id: FaceId) -> Option<Self> {
        if id & ANSI_ID == 0 {
            return None;
        }
        let color = |v: u32| (v & 0x1ff).checked_sub(1).map(|c| c as u8);
        let flag = |i: u32| id >> (18 + i) & 1 == 1;
        Some(Self {
            fg: color(id),
            bg: color(id >> 9),
            bold: flag(0),
            dim: flag(1),
            italic: flag(2),
            underline: flag(3),
            reverse: flag(4),
            strike: flag(5),
        })
    }

    /// Applies the parameters of an SGR sequence ("1;31").
    pub fn sgr(&mut self, params: &str) {
        let mut it = params.split(';');
        while let Some(p) = it.next() {
            // 38:5:N and 38:2::R:G:B carry their colour with them.
            let mut sub = p.split(':');
            let code = sub.next().unwrap_or("");
            let number = |s: Option<&str>| s.and_then(|s| s.parse::<u32>().ok()).unwrap_or(0).min(255) as u8;
            match code.parse::<u32>().unwrap_or(0) {
                0 => *self = Self::default(),
                1 => self.bold = true,
                2 => self.dim = true,
                3 => self.italic = true,
                4 => self.underline = sub.next() != Some("0"),
                7 => self.reverse = true,
                9 => self.strike = true,
                21 => self.underline = true,
                22 => (self.bold, self.dim) = (false, false),
                23 => self.italic = false,
                24 => self.underline = false,
                27 => self.reverse = false,
                29 => self.strike = false,
                n @ 30..=37 => self.fg = Some((n - 30) as u8),
                39 => self.fg = None,
                n @ 40..=47 => self.bg = Some((n - 40) as u8),
                49 => self.bg = None,
                n @ 90..=97 => self.fg = Some((n - 82) as u8),
                n @ 100..=107 => self.bg = Some((n - 92) as u8),
                n @ (38 | 48) => {
                    let rest: Vec<&str> = sub.collect();
                    let color = if let Some(kind) = rest.first() {
                        match *kind {
                            "5" => number(rest.get(1).copied()),
                            _ => {
                                let c = &rest[rest.len().saturating_sub(3)..];
                                nearest(
                                    number(c.first().copied()),
                                    number(c.get(1).copied()),
                                    number(c.get(2).copied()),
                                )
                            }
                        }
                    } else {
                        match it.next() {
                            Some("5") => number(it.next()),
                            Some("2") => nearest(number(it.next()), number(it.next()), number(it.next())),
                            _ => return,
                        }
                    };
                    *(if n == 38 { &mut self.fg } else { &mut self.bg }) = Some(color);
                }
                _ => {}
            }
        }
    }
}

const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// The nearest of the 240 fixed colours.
fn nearest(r: u8, g: u8, b: u8) -> u8 {
    let step = |v: u8| (0..6).min_by_key(|&i| CUBE[i].abs_diff(v)).unwrap_or(0);
    let far = |c: [u8; 3]| -> u32 {
        [(c[0], r), (c[1], g), (c[2], b)].iter().map(|(a, b)| (a.abs_diff(*b) as u32).pow(2)).sum()
    };
    let (i, j, k) = (step(r), step(g), step(b));
    let grey = (((r as u32 + g as u32 + b as u32) / 3).saturating_sub(3) / 10).min(23) as u8;
    let level = 8 + 10 * grey;
    if far([level; 3]) < far([CUBE[i], CUBE[j], CUBE[k]]) { 232 + grey } else { (16 + 36 * i + 6 * j + k) as u8 }
}

/// The theme's part of the terminal colours.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub colors: [Rgba; 16],
    pub background: Rgba,
}

impl Default for Palette {
    fn default() -> Self {
        Palette { colors: [Rgba(0x000000ff); 16], background: Rgba(0xffffffff) }
    }
}

impl Palette {
    fn color(&self, n: u8) -> Rgba {
        let rgb = |r: u8, g: u8, b: u8| Rgba(u32::from_be_bytes([r, g, b, 255]));
        match n {
            0..=15 => self.colors[n as usize],
            16..=231 => {
                let n = (n - 16) as usize;
                rgb(CUBE[n / 36], CUBE[n / 6 % 6], CUBE[n % 6])
            }
            _ => {
                let v = 8 + 10 * (n - 232);
                rgb(v, v, v)
            }
        }
    }
}

fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let (a, b) = (a.0.to_be_bytes(), b.0.to_be_bytes());
    let m = |i: usize| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8;
    Rgba(u32::from_be_bytes([m(0), m(1), m(2), 255]))
}

/// The WCAG contrast ratio of two colours.
fn contrast(a: Rgba, b: Rgba) -> f32 {
    let light = |c: Rgba| {
        let c = c.0.to_be_bytes();
        let l = |v: u8| (v as f32 / 255.0).powf(2.2);
        0.2126 * l(c[0]) + 0.7152 * l(c[1]) + 0.0722 * l(c[2]) + 0.05
    };
    let (a, b) = (light(a), light(b));
    if a > b { a / b } else { b / a }
}

/// Programs choose colours for a dark terminal or a light one; below this
/// contrast the text moves towards `ink` until it can be read.
const READABLE: f32 = 3.0;

fn readable(mut fg: Rgba, bg: Rgba, ink: Rgba) -> Rgba {
    for _ in 0..8 {
        if contrast(fg, bg) >= READABLE {
            break;
        }
        fg = mix(fg, ink, 0.3);
    }
    fg
}

/// Named faces. Face 0 is the default face; its attributes are the base of
/// every merge. Redefining a face keeps its id and bumps the generation, so
/// caches keyed by the generation drop stale layouts.
#[derive(Debug, Clone)]
pub struct Faces {
    faces: Vec<(String, Face)>,
    by_name: HashMap<String, FaceId>,
    generation: u64,
    palette: Palette,
}

pub const DEFAULT_FACE: FaceId = 0;

impl Faces {
    pub fn new(default: Face) -> Self {
        let mut f = Self { faces: Vec::new(), by_name: HashMap::new(), generation: 0, palette: Palette::default() };
        f.define("default", default);
        f
    }

    /// Defines or redefines a named face.
    pub fn define(&mut self, name: &str, face: Face) -> FaceId {
        // Unique across registries, so a rebuilt theme never reuses a
        // generation a cache has seen.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.generation = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some(&id) = self.by_name.get(name) {
            self.faces[id as usize].1 = face;
            return id;
        }
        let id = self.faces.len() as FaceId;
        self.faces.push((name.to_string(), face));
        self.by_name.insert(name.to_string(), id);
        id
    }

    pub fn id(&self, name: &str) -> Option<FaceId> {
        self.by_name.get(name).copied()
    }

    pub fn get(&self, id: FaceId) -> &Face {
        &self.faces.get(id as usize).unwrap_or(&self.faces[0]).1
    }

    /// The colours programs in a shell page use.
    pub fn set_palette(&mut self, palette: Palette) {
        self.palette = palette;
        // A new generation: layouts made with the old colours are stale.
        let default = self.faces[0].1.clone();
        self.define("default", default);
    }

    /// The face of any id, also of an [`Ansi`] one.
    pub fn face(&self, id: FaceId) -> Cow<'_, Face> {
        let Some(a) = Ansi::from_id(id) else { return Cow::Borrowed(self.get(id)) };
        let page = self.palette.background;
        let ink = self.default_face().foreground.unwrap_or(Rgba(0x000000ff));
        let mut fg = a.fg.map(|c| self.palette.color(c));
        let mut bg = a.bg.map(|c| self.palette.color(c));
        if a.reverse {
            (fg, bg) = (Some(bg.unwrap_or(page)), Some(fg.unwrap_or(ink)));
        }
        if a.dim {
            fg = Some(mix(fg.unwrap_or(ink), bg.unwrap_or(page), 0.35));
        }
        let fg = match (fg, bg) {
            (Some(fg), None) => Some(readable(fg, page, ink)),
            (fg, Some(bg)) => {
                let best = if contrast(page, bg) > contrast(ink, bg) { page } else { ink };
                Some(readable(fg.unwrap_or(ink), bg, best))
            }
            (None, None) => None,
        };
        Cow::Owned(Face {
            weight: a.bold.then_some(700),
            slant: a.italic.then_some(Slant::Italic),
            foreground: fg,
            background: bg,
            underline: a.underline.then_some(true),
            strikethrough: a.strike.then_some(true),
            ..Default::default()
        })
    }

    pub fn name(&self, id: FaceId) -> &str {
        &self.faces.get(id as usize).unwrap_or(&self.faces[0]).0
    }

    pub fn default_face(&self) -> &Face {
        &self.faces[0].1
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn len(&self) -> usize {
        self.faces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.faces.is_empty()
    }
}

/// Who set a styled range: a mode, a plugin or a built-in source.
pub type Owner = u32;

/// Tree-sitter highlights.
pub const OWNER_SYNTAX: Owner = 1;
/// Ranges set by the buffer's own mode (for example the file browser).
pub const OWNER_MODE: Owner = 2;
/// The marks of proposals waiting for an answer.
pub const OWNER_PROPOSAL: Owner = 3;
/// The colours of a program's output.
pub const OWNER_OUTPUT: Owner = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StyledRange {
    /// Char positions, `start < end`.
    pub start: usize,
    pub end: usize,
    pub face: FaceId,
    pub priority: i16,
    pub owner: Owner,
}

/// Styled ranges of one buffer.
///
/// Ranges are kept sorted by start, with a running maximum of their ends.
/// Because that maximum never decreases, the first range that can reach a
/// position is found by binary search, and an overlap query scans only
/// from there to the query end. Position mapping keeps the order (it is
/// monotonic), so edits never re-sort.
#[derive(Debug, Clone, Default)]
pub struct StyleLayer {
    ranges: Vec<StyledRange>,
    /// `max_end[i]` = max end of `ranges[..=i]`.
    max_end: Vec<usize>,
    /// Bumped whenever ranges change; part of layout cache keys.
    revision: u64,
}

impl StyleLayer {
    pub fn len(&self) -> usize {
        self.ranges.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn iter(&self) -> impl Iterator<Item = &StyledRange> {
        self.ranges.iter()
    }

    fn rebuild_index(&mut self) {
        self.max_end.clear();
        let mut m = 0;
        for r in &self.ranges {
            m = m.max(r.end);
            self.max_end.push(m);
        }
        self.revision += 1;
    }

    /// Adds ranges (any order). Empty ranges are ignored.
    pub fn add(&mut self, ranges: impl IntoIterator<Item = StyledRange>) {
        self.ranges.extend(ranges.into_iter().filter(|r| r.start < r.end));
        self.ranges.sort_by_key(|r| (r.start, r.end));
        self.rebuild_index();
    }

    /// Removes every range of `owner`.
    pub fn clear_owner(&mut self, owner: Owner) {
        self.ranges.retain(|r| r.owner != owner);
        self.rebuild_index();
    }

    /// Replaces the ranges of `owner` that start inside `start..end` with
    /// `new` (a batch computed for that region).
    pub fn replace_owner_in(
        &mut self,
        owner: Owner,
        start: usize,
        end: usize,
        new: impl IntoIterator<Item = StyledRange>,
    ) {
        self.ranges.retain(|r| r.owner != owner || r.start < start || r.start >= end);
        self.add(new);
    }

    /// Ranges overlapping `start..end` (a zero-width query matches ranges
    /// containing the position), in start order.
    pub fn overlapping(&self, start: usize, end: usize) -> impl Iterator<Item = &StyledRange> {
        let first = self.max_end.partition_point(|&m| m <= start);
        let last = self.ranges.partition_point(|r| r.start < end.max(start + 1));
        self.ranges[first.min(last)..last].iter().filter(move |r| r.end > start)
    }

    /// Moves every range through an edit. Ranges grow when text is
    /// inserted inside them, not at their edges; zero-width ones are dropped.
    pub fn map(&mut self, changes: &ChangeSet) {
        if self.ranges.is_empty() || changes.is_empty() {
            return;
        }
        changes.update_positions(self.ranges.iter_mut().flat_map(|r| {
            let StyledRange { start, end, .. } = r;
            [(start, Assoc::After), (end, Assoc::Before)]
        }));
        self.ranges.retain(|r| r.start < r.end);
        // Mapping is monotonic per position, but a start can pass an
        // earlier range's start only when both collapse; re-sort cheaply.
        if !self.ranges.is_sorted_by_key(|r| r.start) {
            self.ranges.sort_by_key(|r| (r.start, r.end));
        }
        self.rebuild_index();
    }

    /// Splits chars `start..end` into runs of constant covering ranges and
    /// returns, per run, (run start, run end, merged face). Merging starts
    /// from `faces`' default face; ranges apply in ascending priority, ties
    /// in start order.
    pub fn resolve(&self, faces: &Faces, start: usize, end: usize) -> Vec<(usize, usize, Face)> {
        let base = faces.default_face().clone();
        if start >= end {
            return Vec::new();
        }
        let covering: Vec<&StyledRange> = self.overlapping(start, end).collect();
        if covering.is_empty() {
            return vec![(start, end, base)];
        }
        let mut points: Vec<usize> = vec![start, end];
        for r in &covering {
            points.push(r.start.max(start));
            points.push(r.end.min(end));
        }
        points.sort_unstable();
        points.dedup();
        let mut out: Vec<(usize, usize, Face)> = Vec::new();
        let mut active: Vec<&StyledRange> = Vec::new();
        for w in points.windows(2) {
            let (a, b) = (w[0], w[1]);
            active.clear();
            active.extend(covering.iter().copied().filter(|r| r.start <= a && r.end >= b));
            active.sort_by_key(|r| r.priority);
            let face = active.iter().fold(base.clone(), |acc, r| acc.merged(&faces.face(r.face)));
            match out.last_mut() {
                Some(last) if last.2 == face => last.1 = b,
                _ => out.push((a, b, face)),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_colours_can_be_read() {
        let mut a = Ansi::default();
        a.sgr("1;38;2;255;135;0;48:5:17");
        assert_eq!(a, Ansi { fg: Some(208), bg: Some(17), bold: true, ..Default::default() });
        assert_eq!(Ansi::from_id(a.id()), Some(a));
        a.sgr("");
        assert_eq!(a.id(), DEFAULT_FACE);

        let ink = Rgba(0x151515ff);
        let mut faces = Faces::new(Face { foreground: Some(ink), ..Default::default() });
        faces.set_palette(Palette { background: Rgba(0xfffff8ff), ..Default::default() });
        // Light grey, bright yellow and dim text on a white page.
        for sgr in ["38;5;252", "38;5;226", "2", "7;38;5;252"] {
            let mut a = Ansi::default();
            a.sgr(sgr);
            let f = faces.face(a.id()).into_owned();
            let on = f.background.unwrap_or(Rgba(0xfffff8ff));
            assert!(contrast(f.foreground.unwrap(), on) >= READABLE, "{sgr}: {f:x?}");
        }
    }
    use helix_core::{Rope, Transaction};

    fn range(start: usize, end: usize, face: FaceId, priority: i16) -> StyledRange {
        StyledRange { start, end, face, priority, owner: 9 }
    }

    fn faces() -> (Faces, FaceId, FaceId, FaceId) {
        let mut f = Faces::new(Face {
            family: Some("Sans".into()),
            size: Some(FaceSize::Px(16.0)),
            foreground: Some(Rgba(0x000000ff)),
            ..Default::default()
        });
        let kw =
            f.define("keyword", Face { foreground: Some(Rgba(0xff0000ff)), weight: Some(700), ..Default::default() });
        let hl = f.define("highlight", Face { background: Some(Rgba(0xffff00ff)), ..Default::default() });
        let big = f.define("heading", Face { size: Some(FaceSize::Scale(1.5)), ..Default::default() });
        (f, kw, hl, big)
    }

    #[test]
    fn merge_falls_through_unset_attributes() {
        let (f, kw, hl, big) = faces();
        let mut s = StyleLayer::default();
        s.add([range(0, 10, kw, 0), range(5, 15, hl, 1), range(12, 20, big, 0)]);
        let runs = s.resolve(&f, 0, 20);
        let spans: Vec<_> = runs.iter().map(|(a, b, _)| (*a, *b)).collect();
        assert_eq!(spans, vec![(0, 5), (5, 10), (10, 12), (12, 15), (15, 20)]);
        // Keyword colour and weight with the highlight's background on top.
        let f1 = &runs[1].2;
        assert_eq!(f1.foreground, Some(Rgba(0xff0000ff)));
        assert_eq!(f1.weight, Some(700));
        assert_eq!(f1.background, Some(Rgba(0xffff00ff)));
        assert_eq!(f1.family.as_deref(), Some("Sans"));
        // Relative size scales the default size.
        assert_eq!(runs[4].2.size, Some(FaceSize::Px(24.0)));
        assert_eq!(runs[4].2.foreground, Some(Rgba(0x000000ff)));
    }

    #[test]
    fn higher_priority_wins_per_attribute() {
        let (mut f, kw, _, _) = faces();
        let blue = f.define("blue", Face { foreground: Some(Rgba(0x0000ffff)), ..Default::default() });
        let mut s = StyleLayer::default();
        s.add([range(0, 4, blue, 5), range(0, 4, kw, 1)]);
        let runs = s.resolve(&f, 0, 4);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].2.foreground, Some(Rgba(0x0000ffff)));
        assert_eq!(runs[0].2.weight, Some(700));
    }

    #[test]
    fn unstyled_text_gets_the_default_face() {
        let (f, ..) = faces();
        let s = StyleLayer::default();
        let runs = s.resolve(&f, 3, 7);
        assert_eq!(runs, vec![(3, 7, f.default_face().clone())]);
    }

    #[test]
    fn overlap_query_finds_long_and_short_ranges() {
        let mut s = StyleLayer::default();
        s.add([range(0, 100, 1, 0), range(10, 12, 2, 0), range(50, 55, 3, 0), range(90, 95, 4, 0)]);
        let ids = |a, b| s.overlapping(a, b).map(|r| r.face).collect::<Vec<_>>();
        assert_eq!(ids(11, 13), vec![1, 2]);
        assert_eq!(ids(12, 50), vec![1]);
        assert_eq!(ids(54, 91), vec![1, 3, 4]);
        assert_eq!(ids(100, 120), Vec::<FaceId>::new());
        assert_eq!(ids(52, 52), vec![1, 3]);
    }

    #[test]
    fn edits_move_ranges_and_drop_empty_ones() {
        let rope = Rope::from_str("hello brave new world");
        let mut s = StyleLayer::default();
        s.add([range(6, 11, 1, 0), range(12, 15, 2, 0), range(16, 21, 3, 0)]);
        // Insert "very " at 6 (start edge of "brave"): the range does not grow.
        let tx = Transaction::change(&rope, [(6, 6, Some("very ".into()))].into_iter());
        s.map(tx.changes());
        let spans: Vec<_> = s.iter().map(|r| (r.start, r.end)).collect();
        assert_eq!(spans, vec![(11, 16), (17, 20), (21, 26)]);
        // Insert inside a range: it grows.
        let mut rope2 = rope.clone();
        tx.apply(&mut rope2);
        let tx = Transaction::change(&rope2, [(18, 18, Some("XX".into()))].into_iter());
        s.map(tx.changes());
        let spans: Vec<_> = s.iter().map(|r| (r.start, r.end)).collect();
        assert_eq!(spans, vec![(11, 16), (17, 22), (23, 28)]);
        // Delete a whole range: dropped.
        tx.apply(&mut rope2);
        let tx = Transaction::change(&rope2, [(17, 22, None)].into_iter());
        s.map(tx.changes());
        let spans: Vec<_> = s.iter().map(|r| (r.start, r.end)).collect();
        assert_eq!(spans, vec![(11, 16), (18, 23)]);
    }

    #[test]
    fn replace_owner_in_keeps_other_owners_and_regions() {
        let mut s = StyleLayer::default();
        s.add([
            StyledRange { start: 0, end: 5, face: 1, priority: 0, owner: OWNER_SYNTAX },
            StyledRange { start: 20, end: 25, face: 1, priority: 0, owner: OWNER_SYNTAX },
            StyledRange { start: 2, end: 30, face: 2, priority: 0, owner: OWNER_MODE },
        ]);
        s.replace_owner_in(
            OWNER_SYNTAX,
            10,
            40,
            [StyledRange { start: 12, end: 14, face: 3, priority: 0, owner: OWNER_SYNTAX }],
        );
        let v: Vec<_> = s.iter().map(|r| (r.start, r.face)).collect();
        assert_eq!(v, vec![(0, 1), (2, 2), (12, 3)]);
    }
}
