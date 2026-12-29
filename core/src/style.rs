//! The styling layer: named faces and styled ranges over a buffer's text.
//!
//! The text never holds formatting. A [`StyleLayer`] stores ranges
//! (start, end, face, priority, owner) in char positions; edits move them
//! through ChangeSet position mapping, and ranges that shrink to zero width
//! are dropped. Resolving a line merges the faces that cover each piece of
//! it: higher priority wins per attribute, unset attributes fall through to
//! lower layers and finally to the default face.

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

/// Named faces. Face 0 is the default face; its attributes are the base of
/// every merge. Redefining a face keeps its id and bumps the generation, so
/// caches keyed by the generation drop stale layouts.
#[derive(Debug, Clone)]
pub struct Faces {
    faces: Vec<(String, Face)>,
    by_name: HashMap<String, FaceId>,
    generation: u64,
}

pub const DEFAULT_FACE: FaceId = 0;

impl Faces {
    pub fn new(default: Face) -> Self {
        let mut f = Self { faces: Vec::new(), by_name: HashMap::new(), generation: 0 };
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
            let face = active.iter().fold(base.clone(), |acc, r| acc.merged(faces.get(r.face)));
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
