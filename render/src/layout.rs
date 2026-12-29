//! Line layout: proportional text, mixed font sizes, pixel tab stops and
//! pixel soft wrap.
//!
//! Nothing here assumes a character grid. A line arrives as text plus style
//! runs; it is cut into segments of one font size (and at tabs), each
//! shaped by a [`TextShaper`] into clusters with x-offsets. Tabs advance to
//! the next multiple of the tab width in pixels; soft wrap breaks rows by
//! pixel width. Each row is as tall as its tallest piece, and all pieces in
//! a row share one baseline. Cursor placement and hit-testing work on
//! x-positions.
//!
//! The shaper is a trait so the layout logic is testable without a window
//! and the GPUI dependency stays in one adapter (`gpui_shaper`).

/// Index of a resolved style (font, size, colours) known to the shaper.
pub type StyleId = u32;

/// A shaped piece of text without tabs or line breaks.
pub struct Shaped<L> {
    /// Backend representation used for painting.
    pub line: L,
    /// Cluster start positions as (byte offset, x), ascending by byte.
    /// Must start at byte 0 unless the text is empty.
    pub clusters: Vec<(usize, f32)>,
    /// Total advance width.
    pub width: f32,
}

/// Vertical metrics of one font size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub ascent: f32,
    pub descent: f32,
    /// Row height for text of this size alone (line spacing included).
    pub row_height: f32,
}

/// What a byte range of a line shows instead of its text (hidden markup,
/// a bullet, a rendered formula). The range is one unit: no cursor
/// position inside it.
#[derive(Debug, Clone, PartialEq)]
pub enum DisplayKind {
    /// Nothing, zero width.
    Hide,
    /// Other text in a style.
    Text { text: String, style: StyleId },
    /// An inline object of a known size; `ascent` is its baseline from the
    /// top. `centre` centres it in the text width (display math).
    Object { id: u64, width: f32, height: f32, ascent: f32, centre: bool },
}

/// A display over bytes `start..end` of a line (char boundaries).
#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    pub start: usize,
    pub end: usize,
    pub kind: DisplayKind,
}

/// A block object below a line (an image), at its natural size, scaled
/// down to the text width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Block {
    pub id: u64,
    pub width: f32,
    pub height: f32,
}

/// A line of text shown below a line that is not in the buffer (the old
/// text of a proposal, a rendered table's row). No cursor goes into it.
#[derive(Debug, Clone, PartialEq, Hash)]
pub struct Note {
    /// No tab and no line break.
    pub text: String,
    pub style: StyleId,
    /// Where it starts, in whole px from the text's left edge.
    pub x: u32,
    /// It sits on the row of the note before (a table's next cell).
    pub joins: bool,
}

impl Note {
    /// A note on a row of its own at the left edge.
    pub fn line(text: String, style: StyleId) -> Self {
        Self { text, style, x: 0, joins: false }
    }
}

/// A note laid out below the rows: `top` is the top of its glyphs relative
/// to the line top.
#[derive(Debug, Clone)]
pub struct PlacedNote<L> {
    pub top: f32,
    pub x: f32,
    pub line: L,
}

/// The styles of one line: runs of (byte length, style) covering the text,
/// displays and blocks, and a hash of all of them for the layout cache.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LineStyle {
    pub runs: Vec<(usize, StyleId)>,
    pub key: u64,
    /// Sorted by start, not overlapping.
    pub displays: Vec<Display>,
    pub blocks: Vec<Block>,
    /// Lines of text shown below the line, above its blocks.
    pub notes: Vec<Note>,
    /// The line's text takes no height (all of it is hidden, for example
    /// inside a rendered multi-line formula); its blocks still show.
    pub collapse: bool,
    /// Lines drawn over the line (a table's borders).
    pub strokes: Vec<Stroke>,
    /// The line does not wrap (a table's source: wrapped, its pipes would
    /// not line up), as Org truncates lines.
    pub unwrapped: bool,
}

/// A line drawn over a text line, x in px from the text's left edge, in
/// a colour (RGBA). A vertical one runs the line's whole height, so those
/// of lines one under the other join; a horizontal one runs through the
/// middle of the line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stroke {
    Vertical { x: f32, color: u32 },
    Horizontal { x: f32, width: f32, color: u32 },
}

/// Space above and below a block object.
pub const BLOCK_GAP: f32 = 8.0;

/// Shapes text for the layout engine. Implemented over GPUI's text system
/// for the app and by fake shapers in tests.
pub trait TextShaper {
    type Line: Clone;
    /// Shapes `text`, which contains no tab and no line break, as runs of
    /// styles that all have the same font size.
    fn shape(&mut self, text: &str, runs: &[(usize, StyleId)]) -> Shaped<Self::Line>;
    /// Cuts the byte range `from..to` out of a shaped line, rebased to x = 0.
    fn slice(&mut self, line: &Self::Line, from: usize, to: usize) -> Self::Line;
    /// Font size of a style: segments break where it changes.
    fn font_size(&mut self, style: StyleId) -> f32;
    /// Metrics of a style's font.
    fn metrics(&mut self, style: StyleId) -> Metrics;
    /// Width of one tab stop in pixels.
    fn tab_width(&self) -> f32;
    /// Style runs for a line starting at char `char_start`. The default is
    /// one run of style 0.
    fn style_line(&mut self, _char_start: usize, text: &str) -> LineStyle {
        LineStyle { runs: vec![(text.len(), 0)], ..Default::default() }
    }
}

/// One visual row of a wrapped line: bytes `start..end`, whose first
/// cluster sits at `x_start` in unwrapped line coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    pub start: usize,
    pub end: usize,
    pub x_start: f32,
    /// Top of the row relative to the line top.
    pub y: f32,
    pub height: f32,
    /// Baseline relative to the row top.
    pub baseline: f32,
}

impl Row {
    fn span(start: usize, end: usize, x_start: f32) -> Self {
        Row { start, end, x_start, y: 0.0, height: 0.0, baseline: 0.0 }
    }
}

/// What a piece paints.
#[derive(Debug, Clone)]
pub enum PieceKind<L> {
    Text(L),
    /// An inline object, `height` tall, its top `ascent` above the baseline.
    Object {
        id: u64,
        width: f32,
        height: f32,
    },
}

/// A piece of shaped text (or an object) to paint at `x` within row `row`.
#[derive(Debug, Clone)]
pub struct Piece<L> {
    pub row: usize,
    pub x: f32,
    pub kind: PieceKind<L>,
    pub ascent: f32,
    pub descent: f32,
}

impl<L> Piece<L> {
    pub fn text(&self) -> Option<&L> {
        match &self.kind {
            PieceKind::Text(l) => Some(l),
            PieceKind::Object { .. } => None,
        }
    }
}

/// A block object placed below a line's rows, relative to the line top.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacedBlock {
    pub id: u64,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The layout of one logical line (without its line ending).
#[derive(Debug, Clone)]
pub struct LineLayout<L> {
    pub len: usize,
    pub rows: Vec<Row>,
    /// Cluster boundaries (byte, unwrapped x), ascending, ending with
    /// (len, width).
    pub boundaries: Vec<(usize, f32)>,
    pub pieces: Vec<Piece<L>>,
    pub blocks: Vec<PlacedBlock>,
    pub notes: Vec<PlacedNote<L>>,
    pub strokes: Vec<Stroke>,
    pub width: f32,
    height: f32,
}

/// A run of text shaped as one unit: bytes `start..start + len` at
/// unwrapped x `x`.
struct Segment<L> {
    start: usize,
    len: usize,
    x: f32,
    shaped: Shaped<L>,
    metrics: Metrics,
}

/// A display laid out at unwrapped x `x` (bytes `start..` of the line).
struct Special<L> {
    start: usize,
    x: f32,
    kind: PieceKind<L>,
    metrics: Metrics,
    centre: bool,
}

/// Style runs restricted to `from..to`, rebased to `from`.
fn runs_in(runs: &[(usize, StyleId)], from: usize, to: usize) -> Vec<(usize, StyleId)> {
    let mut out = Vec::new();
    let mut pos = 0;
    for &(len, style) in runs {
        let (a, b) = (pos.max(from), (pos + len).min(to));
        if a < b {
            out.push((b - a, style));
        }
        pos += len;
        if pos >= to {
            break;
        }
    }
    out
}

/// The style at byte `at` (the last run if past the end).
fn style_at(runs: &[(usize, StyleId)], at: usize) -> StyleId {
    let mut pos = 0;
    for &(len, style) in runs {
        if at < pos + len {
            return style;
        }
        pos += len;
    }
    runs.last().map_or(0, |r| r.1)
}

impl<L: Clone> LineLayout<L> {
    pub fn build<S: TextShaper<Line = L>>(
        text: &str,
        style: &LineStyle,
        shaper: &mut S,
        wrap_width: Option<f32>,
    ) -> Self {
        let runs: &[(usize, StyleId)] = if style.runs.is_empty() { &[(text.len(), 0)] } else { &style.runs };
        // Segment boundaries: tabs, and run edges where the font size changes.
        let tab = shaper.tab_width().max(1.0);
        let mut cuts: Vec<usize> = Vec::new();
        let mut pos = 0;
        let mut prev_size: Option<f32> = None;
        for &(len, st) in runs {
            let size = shaper.font_size(st);
            if prev_size.is_some_and(|p| p != size) {
                cuts.push(pos);
            }
            prev_size = Some(size);
            pos += len;
        }
        let mut boundaries: Vec<(usize, f32)> = Vec::with_capacity(text.len() + 1);
        let mut segments: Vec<Segment<L>> = Vec::new();
        let mut specials: Vec<Special<L>> = Vec::new();
        let mut displays = style.displays.iter().filter(|d| d.start < d.end && d.end <= text.len()).peekable();
        let mut x = 0.0f32;
        let mut seg_start = 0;
        let mut cut_iter = cuts.into_iter().peekable();
        let bytes = text.as_bytes();
        let mut i = 0;
        while i <= text.len() {
            while cut_iter.peek().is_some_and(|&c| c < i) {
                cut_iter.next(); // inside a display
            }
            while displays.peek().is_some_and(|d| d.start < seg_start) {
                displays.next(); // overlaps the previous one
            }
            let display = displays.peek().filter(|d| d.start == i).copied();
            let at_tab = i < text.len() && bytes[i] == b'\t';
            let at_cut = cut_iter.peek() == Some(&i);
            if i == text.len() || at_tab || at_cut || display.is_some() {
                if at_cut {
                    cut_iter.next();
                }
                if i > seg_start {
                    let seg_runs = runs_in(runs, seg_start, i);
                    let shaped = shaper.shape(&text[seg_start..i], &seg_runs);
                    let metrics = shaper.metrics(style_at(runs, seg_start));
                    boundaries.extend(shaped.clusters.iter().map(|&(b, cx)| (seg_start + b, x + cx)));
                    let w = shaped.width;
                    segments.push(Segment { start: seg_start, len: i - seg_start, x, shaped, metrics });
                    x += w;
                }
                if let Some(d) = display {
                    displays.next();
                    boundaries.push((i, x));
                    let w = match &d.kind {
                        DisplayKind::Hide => 0.0,
                        DisplayKind::Text { text: t, style: st } => {
                            let shaped = shaper.shape(t, &[(t.len(), *st)]);
                            let metrics = shaper.metrics(*st);
                            let w = shaped.width;
                            if !t.is_empty() {
                                specials.push(Special {
                                    start: i,
                                    x,
                                    kind: PieceKind::Text(shaped.line),
                                    metrics,
                                    centre: false,
                                });
                            }
                            w
                        }
                        &DisplayKind::Object { id, width, height, ascent, centre } => {
                            let metrics = Metrics { ascent, descent: height - ascent, row_height: height };
                            specials.push(Special {
                                start: i,
                                x,
                                kind: PieceKind::Object { id, width, height },
                                metrics,
                                centre,
                            });
                            width
                        }
                    };
                    x += w;
                    boundaries.push((d.end, x));
                    seg_start = d.end;
                    i = d.end;
                    continue;
                }
                if at_tab {
                    boundaries.push((i, x));
                    x = ((x / tab).floor() + 1.0) * tab;
                    seg_start = i + 1;
                } else {
                    seg_start = i;
                }
            }
            if i == text.len() {
                break;
            }
            // Advance by one char (cuts and tabs sit on char boundaries).
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
        boundaries.push((text.len(), x));
        // A display's end and the next piece's start share a boundary.
        boundaries.dedup_by_key(|b| b.0);
        let width = x;

        let mut rows = wrap_rows(text, &boundaries, wrap_width);
        let mut layout = LineLayout {
            len: text.len(),
            rows: Vec::new(),
            boundaries,
            pieces: Vec::new(),
            blocks: Vec::new(),
            notes: Vec::new(),
            strokes: style.strokes.clone(),
            width,
            height: 0.0,
        };
        if style.collapse {
            rows = vec![Row { start: 0, end: text.len(), x_start: 0.0, y: 0.0, height: 0.0, baseline: 0.0 }];
            layout.rows = rows;
            layout.place_notes(&style.notes, shaper);
            layout.place_blocks(&style.blocks, wrap_width);
            return layout;
        }

        // Cut segments into per-row pieces for painting.
        let mut pieces = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            for seg in &segments {
                let seg_end = seg.start + seg.len;
                let from = row.start.max(seg.start);
                let to = row.end.min(seg_end);
                if from >= to {
                    continue;
                }
                let (local_from, local_to) = (from - seg.start, to - seg.start);
                let line = if local_from == 0 && local_to == seg.len {
                    seg.shaped.line.clone()
                } else {
                    shaper.slice(&seg.shaped.line, local_from, local_to)
                };
                let x_local = layout.x_of_byte(from) - seg.x;
                pieces.push((
                    Piece {
                        row: r,
                        x: seg.x + x_local - row.x_start,
                        kind: PieceKind::Text(line),
                        ascent: seg.metrics.ascent,
                        descent: seg.metrics.descent,
                    },
                    seg.metrics.row_height,
                ));
            }
        }
        for sp in specials {
            let r = rows.partition_point(|row| row.start <= sp.start).saturating_sub(1);
            let mut x = sp.x - rows[r].x_start;
            if let (true, Some(w), PieceKind::Object { width, .. }) = (sp.centre, wrap_width, &sp.kind) {
                x = ((w - width) / 2.0).max(0.0);
            }
            pieces.push((
                Piece { row: r, x, kind: sp.kind, ascent: sp.metrics.ascent, descent: sp.metrics.descent },
                sp.metrics.row_height,
            ));
        }

        // Row metrics: the tallest piece sets the height, one baseline.
        let mut y = 0.0;
        for (r, row) in rows.iter_mut().enumerate() {
            let mut asc: f32 = 0.0;
            let mut desc: f32 = 0.0;
            let mut h: f32 = 0.0;
            for (p, rh) in pieces.iter().filter(|(p, _)| p.row == r) {
                asc = asc.max(p.ascent);
                desc = desc.max(p.descent);
                h = h.max(*rh);
            }
            if h == 0.0 {
                // Empty row (or only tabs): the style at its start.
                let m = shaper.metrics(style_at(runs, row.start));
                (asc, desc, h) = (m.ascent, m.descent, m.row_height);
            }
            let h = h.max(asc + desc).round();
            row.y = y;
            row.height = h;
            row.baseline = ((h - asc - desc) / 2.0 + asc).round();
            y += h;
        }
        layout.height = y;
        layout.rows = rows;
        layout.pieces = pieces.into_iter().map(|(p, _)| p).collect();
        layout.place_notes(&style.notes, shaper);
        layout.place_blocks(&style.blocks, wrap_width);
        layout
    }

    /// Puts notes below the rows, one row each unless they join the row
    /// before.
    fn place_notes<S: TextShaper<Line = L>>(&mut self, notes: &[Note], shaper: &mut S) {
        let mut row_h = 0.0f32;
        for (i, n) in notes.iter().enumerate() {
            let text = if n.text.is_empty() { " " } else { n.text.as_str() };
            let shaped = shaper.shape(text, &[(text.len(), n.style)]);
            let m = shaper.metrics(n.style);
            let h = m.row_height.max(m.ascent + m.descent).round();
            if i > 0 && !n.joins {
                self.height += row_h;
                row_h = 0.0;
            }
            row_h = row_h.max(h);
            let top = self.height + ((h - m.ascent - m.descent) / 2.0).round();
            self.notes.push(PlacedNote { top, x: n.x as f32, line: shaped.line });
        }
        self.height += row_h;
    }

    /// Puts block objects below the rows, centred in the text width and
    /// scaled down to fit it.
    fn place_blocks(&mut self, blocks: &[Block], wrap_width: Option<f32>) {
        let mut y = self.height;
        for b in blocks {
            let scale = match wrap_width {
                Some(w) if b.width > w && b.width > 0.0 => w / b.width,
                _ => 1.0,
            };
            let (width, height) = (b.width * scale, b.height * scale);
            let x = wrap_width.map_or(0.0, |w| ((w - width) / 2.0).max(0.0));
            y += BLOCK_GAP;
            self.blocks.push(PlacedBlock { id: b.id, x, y, width, height });
            y += height + BLOCK_GAP;
        }
        self.height = y;
    }

    pub fn height(&self) -> f32 {
        self.height
    }

    /// The row containing y (relative to the line top), clamped.
    pub fn row_at_y(&self, y: f32) -> usize {
        let i = self.rows.partition_point(|r| r.y + r.height <= y);
        i.min(self.rows.len() - 1)
    }

    /// Unwrapped x of the cluster boundary at or after `byte`.
    pub fn x_of_byte(&self, byte: usize) -> f32 {
        let i = self.boundaries.partition_point(|&(b, _)| b < byte);
        self.boundaries.get(i).map_or(self.width, |&(_, x)| x)
    }

    /// The row a cursor at `byte` is drawn on. A cursor at a wrap point
    /// belongs to the following row.
    pub fn row_of_byte(&self, byte: usize) -> usize {
        let i = self.rows.partition_point(|r| r.start <= byte);
        i.saturating_sub(1)
    }

    /// (row, x within row) for a cursor at `byte`.
    pub fn position_of_byte(&self, byte: usize) -> (usize, f32) {
        let row = self.row_of_byte(byte);
        (row, self.x_of_byte(byte) - self.rows[row].x_start)
    }

    /// The cursor position in `row` closest to x (x within the row).
    pub fn byte_at_x(&self, row: usize, x: f32) -> usize {
        let row_idx = row.min(self.rows.len() - 1);
        let r = self.rows[row_idx];
        let last_row = row_idx + 1 == self.rows.len();
        let target = r.x_start + x;
        let lo = self.boundaries.partition_point(|&(b, _)| b < r.start);
        let hi = self.boundaries.partition_point(|&(b, _)| b <= r.end);
        let mut best = r.start;
        let mut best_d = f32::INFINITY;
        for &(b, bx) in &self.boundaries[lo..hi] {
            // On a wrapped row the end position belongs to the next row.
            if b == r.end && !last_row && r.end > r.start {
                continue;
            }
            let d = (bx - target).abs();
            if d < best_d {
                best = b;
                best_d = d;
            }
        }
        best
    }

    /// The cursor position for a point relative to the line's top-left.
    pub fn byte_at_point(&self, x: f32, y: f32) -> usize {
        self.byte_at_x(self.row_at_y(y.max(0.0)), x)
    }
}

/// Breaks a line into rows no wider than `wrap_width` pixels.
///
/// Rows break before a non-whitespace cluster that follows whitespace;
/// whitespace may hang past the edge. A word wider than the row breaks
/// between clusters. Every row holds at least one cluster.
pub fn wrap_rows(text: &str, boundaries: &[(usize, f32)], wrap_width: Option<f32>) -> Vec<Row> {
    let len = text.len();
    let Some(w) = wrap_width.filter(|w| *w > 0.0) else {
        return vec![Row::span(0, len, 0.0)];
    };
    let is_space = |from: usize, to: usize| text[from..to].chars().all(char::is_whitespace);
    let mut rows = Vec::new();
    let mut row_start = 0usize; // index into boundaries
    let mut last_break: Option<usize> = None; // boundary index where a row may start
    let mut i = 0;
    while i + 1 < boundaries.len() {
        let (b, _) = boundaries[i];
        let (b_next, x_next) = boundaries[i + 1];
        let space = is_space(b, b_next);
        if i > row_start && !space && i > 0 {
            let (pb, _) = boundaries[i - 1];
            if is_space(pb, b) {
                last_break = Some(i);
            }
        }
        let x0 = boundaries[row_start].1;
        if !space && x_next - x0 > w && i > row_start {
            let brk = match last_break {
                Some(k) if k > row_start => k,
                _ => i,
            };
            rows.push(Row::span(boundaries[row_start].0, boundaries[brk].0, x0));
            row_start = brk;
            last_break = None;
            i = brk;
            continue;
        }
        i += 1;
    }
    rows.push(Row::span(boundaries[row_start].0, len, boundaries[row_start].1));
    rows
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Fake proportional shaper: 'i' and 'l' are narrow, 'm' and 'w' wide,
    /// everything else 10 px; one cluster per char. Style `n` has font size
    /// `10 * (n + 1)` and scales widths alike. Rows of size 10 are 20 px.
    /// Lines paint as Strings.
    pub struct FakeShaper;

    pub fn char_width(c: char) -> f32 {
        match c {
            'i' | 'l' | '.' => 4.0,
            'm' | 'w' => 16.0,
            _ => 10.0,
        }
    }

    fn scale(style: StyleId) -> f32 {
        (style + 1) as f32
    }

    impl TextShaper for FakeShaper {
        type Line = String;
        fn shape(&mut self, text: &str, runs: &[(usize, StyleId)]) -> Shaped<String> {
            let mut x = 0.0;
            let mut clusters = Vec::new();
            for (b, c) in text.char_indices() {
                clusters.push((b, x));
                x += char_width(c) * scale(style_at(runs, b));
            }
            Shaped { line: text.to_string(), clusters, width: x }
        }
        fn slice(&mut self, line: &String, from: usize, to: usize) -> String {
            line[from..to].to_string()
        }
        fn font_size(&mut self, style: StyleId) -> f32 {
            10.0 * scale(style)
        }
        fn metrics(&mut self, style: StyleId) -> Metrics {
            let s = 10.0 * scale(style);
            Metrics { ascent: 0.8 * s, descent: 0.2 * s, row_height: 2.0 * s }
        }
        fn tab_width(&self) -> f32 {
            40.0
        }
    }

    /// Builds a line in style 0.
    pub fn plain(text: &str, wrap: Option<f32>) -> LineLayout<String> {
        LineLayout::build(text, &LineStyle { runs: vec![(text.len(), 0)], ..Default::default() }, &mut FakeShaper, wrap)
    }

    fn rows_text(text: &str, l: &LineLayout<String>) -> Vec<String> {
        l.rows.iter().map(|r| text[r.start..r.end].to_string()).collect()
    }

    #[test]
    fn notes_go_below_the_rows_and_add_their_height() {
        let style = LineStyle {
            runs: vec![(3, 0)],
            notes: vec![Note::line("old one".into(), 0), Note::line(String::new(), 0)],
            ..Default::default()
        };
        let l = LineLayout::build("new", &style, &mut FakeShaper, None);
        assert_eq!(l.rows.len(), 1);
        assert_eq!(l.notes.len(), 2);
        assert_eq!(l.notes[0].line, "old one");
        assert!(l.notes[0].top >= 20.0 && l.notes[1].top >= 40.0);
        assert_eq!(l.height(), 60.0);
    }

    #[test]
    fn proportional_x_positions() {
        let l = plain("ilm", None);
        assert_eq!(l.boundaries, vec![(0, 0.0), (1, 4.0), (2, 8.0), (3, 24.0)]);
        assert_eq!(l.width, 24.0);
        assert_eq!(l.rows.len(), 1);
        assert_eq!(l.height(), 20.0);
    }

    #[test]
    fn tabs_advance_to_pixel_stops() {
        let l = plain("ab\tc\t\td", None);
        // "ab" = 20px, tab -> 40, "c" 40..50, tab -> 80, tab -> 120, "d" at 120.
        assert_eq!(l.x_of_byte(3), 40.0);
        assert_eq!(l.x_of_byte(5), 80.0);
        assert_eq!(l.x_of_byte(6), 120.0);
        assert_eq!(l.width, 130.0);
        let xs: Vec<_> = l.pieces.iter().map(|p| (p.text().unwrap().as_str(), p.x)).collect();
        assert_eq!(xs, vec![("ab", 0.0), ("c", 40.0), ("d", 120.0)]);
    }

    #[test]
    fn wraps_at_word_boundaries_by_pixels() {
        let text = "aaa bbb ccc";
        // Each word is 30px, space 10px. Width 75: "aaa bbb " (70 + hanging) then "ccc".
        let l = plain(text, Some(75.0));
        assert_eq!(rows_text(text, &l), vec!["aaa bbb ", "ccc"]);
        let l = plain(text, Some(45.0));
        assert_eq!(rows_text(text, &l), vec!["aaa ", "bbb ", "ccc"]);
        assert_eq!(l.height(), 60.0);
        // Pieces are rebased per row.
        assert!(l.pieces.iter().all(|p| p.x == 0.0));
        assert_eq!(l.pieces.iter().map(|p| p.row).collect::<Vec<_>>(), vec![0, 1, 2]);
    }

    #[test]
    fn narrow_glyphs_fit_more_per_row() {
        // Same char count, different pixel widths: wrap depends on pixels.
        let narrow = "iiiiiiiiii iiiiiiiiii"; // 40 + 10 + 40
        let wide = "mmmmmmmmmm mmmmmmmmmm"; // 160 + 10 + 160
        assert_eq!(plain(narrow, Some(100.0)).rows.len(), 1);
        assert_eq!(plain(wide, Some(100.0)).rows.len(), 4);
    }

    #[test]
    fn long_word_breaks_between_clusters() {
        let text = "abcdefghij";
        let l = plain(text, Some(35.0));
        // 'i' is narrow (4 px), so "ghij" is 34 px and still fits in 35.
        assert_eq!(rows_text(text, &l), vec!["abc", "def", "ghij"]);
        // Rows always make progress even if one cluster is wider than the row.
        let l = plain("mm", Some(5.0));
        assert_eq!(l.rows.len(), 2);
    }

    #[test]
    fn empty_line_has_one_row() {
        let l = plain("", Some(100.0));
        assert_eq!(l.rows, vec![Row { start: 0, end: 0, x_start: 0.0, y: 0.0, height: 20.0, baseline: 13.0 }]);
        assert_eq!(l.position_of_byte(0), (0, 0.0));
        assert_eq!(l.byte_at_point(50.0, 5.0), 0);
    }

    #[test]
    fn cursor_positions_and_hit_testing() {
        let text = "aaa bbb ccc";
        let l = plain(text, Some(45.0));
        // Byte 4 is the start of row 1 (wrap point belongs to next row).
        assert_eq!(l.position_of_byte(4), (1, 0.0));
        assert_eq!(l.position_of_byte(6), (1, 20.0));
        assert_eq!(l.position_of_byte(11), (2, 30.0));
        // Hit-test: closest boundary by x.
        assert_eq!(l.byte_at_x(1, 14.0), 5);
        assert_eq!(l.byte_at_x(1, 16.0), 6);
        // Far right on a wrapped row stays on that row.
        assert_eq!(l.byte_at_x(0, 500.0), 3);
        // Far right on the last row is the line end.
        assert_eq!(l.byte_at_x(2, 500.0), 11);
        assert_eq!(l.byte_at_point(1.0, 45.0), 8);
    }

    #[test]
    fn mixed_sizes_share_a_baseline_and_set_the_row_height() {
        // "ab" in size 10, "CD" in size 20 (style 1), "ef" in size 10.
        let style = LineStyle { runs: vec![(2, 0), (2, 1), (2, 0)], key: 1, ..Default::default() };
        let l = LineLayout::build("abCDef", &style, &mut FakeShaper, None);
        assert_eq!(l.rows.len(), 1);
        // Row height from the big run: 2 * 20.
        assert_eq!(l.rows[0].height, 40.0);
        assert_eq!(l.height(), 40.0);
        // Baseline: centred ascent + descent of the big run (16 + 4) in 40.
        assert_eq!(l.rows[0].baseline, 26.0);
        // Three pieces, x continues across sizes.
        let xs: Vec<_> = l.pieces.iter().map(|p| (p.text().unwrap().as_str(), p.x, p.ascent)).collect();
        assert_eq!(xs, vec![("ab", 0.0, 8.0), ("CD", 20.0, 16.0), ("ef", 60.0, 8.0)]);
        assert_eq!(l.width, 80.0);
    }

    #[test]
    fn wrapped_rows_get_their_own_heights() {
        // A big word, then small words that wrap onto a second row.
        let text = "BIG aa bb";
        let style = LineStyle { runs: vec![(4, 1), (5, 0)], key: 2, ..Default::default() };
        // "BIG " = 80px at size 20; "aa " 30, "bb" 20.
        let l = LineLayout::build(text, &style, &mut FakeShaper, Some(115.0));
        let rows: Vec<_> = l.rows.iter().map(|r| (&text[r.start..r.end], r.y, r.height)).collect();
        assert_eq!(rows, vec![("BIG aa ", 0.0, 40.0), ("bb", 40.0, 20.0)]);
        assert_eq!(l.height(), 60.0);
        assert_eq!(l.row_at_y(39.0), 0);
        assert_eq!(l.row_at_y(41.0), 1);
        assert_eq!(l.byte_at_point(1.0, 45.0), 7);
    }

    fn with_displays(text: &str, displays: Vec<Display>, wrap: Option<f32>) -> LineLayout<String> {
        let style = LineStyle { runs: vec![(text.len(), 0)], displays, ..Default::default() };
        LineLayout::build(text, &style, &mut FakeShaper, wrap)
    }

    #[test]
    fn hidden_ranges_take_no_space_and_hold_no_cursor_positions() {
        // "**bold** x": both markers hidden.
        let text = "**bold** x";
        let hide = |start, end| Display { start, end, kind: DisplayKind::Hide };
        let l = with_displays(text, vec![hide(0, 2), hide(6, 8)], None);
        // b o l d = 10 + 10 + 4 + 10, space 10, x 10.
        assert_eq!(l.width, 54.0);
        let bytes: Vec<usize> = l.boundaries.iter().map(|b| b.0).collect();
        assert_eq!(bytes, vec![0, 2, 3, 4, 5, 6, 8, 9, 10]);
        assert_eq!(l.x_of_byte(1), 0.0, "inside a hidden range: its end");
        assert_eq!(l.x_of_byte(8), 34.0);
        let texts: Vec<_> = l.pieces.iter().filter_map(|p| p.text().cloned()).collect();
        assert_eq!(texts, vec!["bold", " x"]);
    }

    #[test]
    fn replacements_and_objects_are_laid_out_as_units() {
        // "- item": the "-" shows as "*" in style 1 (20 px wide); then an
        // object 30 x 50 replacing "$x$".
        let text = "- item $x$";
        let l = with_displays(
            text,
            vec![
                Display { start: 0, end: 1, kind: DisplayKind::Text { text: "*".into(), style: 1 } },
                Display {
                    start: 7,
                    end: 10,
                    kind: DisplayKind::Object { id: 7, width: 30.0, height: 50.0, ascent: 40.0, centre: false },
                },
            ],
            None,
        );
        // "*" 20, " item " = 10+4+10+10+16+10 = 60, object 30.
        assert_eq!(l.width, 110.0);
        let obj = l.pieces.iter().find(|p| matches!(p.kind, PieceKind::Object { .. })).unwrap();
        assert_eq!(obj.x, 80.0);
        // The object sets the row: ascent 40 + descent 10.
        assert_eq!(l.rows[0].height, 50.0);
        assert_eq!(l.rows[0].baseline, 40.0);
    }

    #[test]
    fn collapsed_lines_and_blocks() {
        let style = LineStyle {
            runs: vec![(3, 0)],
            collapse: true,
            blocks: vec![Block { id: 1, width: 400.0, height: 100.0 }],
            ..Default::default()
        };
        let l = LineLayout::build("abc", &style, &mut FakeShaper, Some(200.0));
        assert_eq!(l.rows.len(), 1);
        assert_eq!(l.rows[0].height, 0.0);
        // Scaled to the text width, centred, with a gap above and below.
        assert_eq!(l.blocks, vec![PlacedBlock { id: 1, x: 0.0, y: BLOCK_GAP, width: 200.0, height: 50.0 }]);
        assert_eq!(l.height(), 50.0 + 2.0 * BLOCK_GAP);
        assert_eq!(l.byte_at_point(10.0, 30.0), 1);
    }

    #[test]
    fn multibyte_text() {
        let text = "héllo wörld";
        let l = plain(text, Some(60.0));
        assert_eq!(rows_text(text, &l), vec!["héllo ", "wörld"]);
        let b = text.find('w').unwrap();
        assert_eq!(l.position_of_byte(b), (1, 0.0));
    }
}
