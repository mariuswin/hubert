//! Line layout: proportional text, pixel tab stops and pixel soft wrap.
//!
//! Nothing here assumes a character grid. A line is shaped by a
//! [`TextShaper`] into clusters with x-offsets; tabs advance to the next
//! multiple of the tab width in pixels; soft wrap breaks rows by pixel
//! width. Cursor placement and hit-testing work on x-positions.
//!
//! The shaper is a trait so the layout logic is testable without a window
//! and the GPUI dependency stays in one adapter (`gpui_shaper`).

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

/// Shapes text for the layout engine. Implemented over GPUI's text system
/// for the app and by fake shapers in tests.
pub trait TextShaper {
    type Line: Clone;
    /// Shapes `text`, which contains no tab and no line break.
    fn shape(&mut self, text: &str) -> Shaped<Self::Line>;
    /// Cuts the byte range `from..to` out of a shaped line, rebased to x = 0.
    fn slice(&mut self, line: &Self::Line, from: usize, to: usize) -> Self::Line;
    /// Height of one visual row.
    fn row_height(&self) -> f32;
    /// Width of one tab stop in pixels.
    fn tab_width(&self) -> f32;
}

/// One visual row of a wrapped line: bytes `start..end`, whose first
/// cluster sits at `x_start` in unwrapped line coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    pub start: usize,
    pub end: usize,
    pub x_start: f32,
}

/// A piece of shaped text to paint at `x` within row `row`.
#[derive(Debug, Clone)]
pub struct Piece<L> {
    pub row: usize,
    pub x: f32,
    pub line: L,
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
    pub row_height: f32,
    pub width: f32,
}

impl<L: Clone> LineLayout<L> {
    pub fn build<S: TextShaper<Line = L>>(text: &str, shaper: &mut S, wrap_width: Option<f32>) -> Self {
        // Shape the tab-separated segments and place them on pixel tab stops.
        let tab = shaper.tab_width().max(1.0);
        let mut boundaries: Vec<(usize, f32)> = Vec::with_capacity(text.len() + 1);
        let mut segments: Vec<(usize, usize, f32, Shaped<L>)> = Vec::new();
        let mut x = 0.0f32;
        let mut offset = 0;
        for (i, seg) in text.split('\t').enumerate() {
            if i > 0 {
                // The tab character itself.
                boundaries.push((offset, x));
                x = ((x / tab).floor() + 1.0) * tab;
                offset += 1;
            }
            if !seg.is_empty() {
                let shaped = shaper.shape(seg);
                boundaries.extend(shaped.clusters.iter().map(|&(b, cx)| (offset + b, x + cx)));
                let w = shaped.width;
                segments.push((offset, seg.len(), x, shaped));
                x += w;
            }
            offset += seg.len();
        }
        boundaries.push((text.len(), x));
        let width = x;

        let rows = wrap_rows(text, &boundaries, wrap_width);

        let mut layout = LineLayout {
            len: text.len(),
            rows,
            boundaries,
            pieces: Vec::new(),
            row_height: shaper.row_height(),
            width,
        };

        // Cut segments into per-row pieces for painting.
        let mut pieces = Vec::new();
        for (r, row) in layout.rows.iter().enumerate() {
            for (seg_start, seg_len, seg_x, shaped) in &segments {
                let seg_end = seg_start + seg_len;
                let from = row.start.max(*seg_start);
                let to = row.end.min(seg_end);
                if from >= to {
                    continue;
                }
                let local_from = from - seg_start;
                let local_to = to - seg_start;
                let line = if local_from == 0 && local_to == seg_end - seg_start {
                    shaped.line.clone()
                } else {
                    shaper.slice(&shaped.line, local_from, local_to)
                };
                let x_local = layout.x_of_byte(from) - seg_x;
                pieces.push(Piece { row: r, x: seg_x + x_local - row.x_start, line });
            }
        }
        layout.pieces = pieces;
        layout
    }

    pub fn height(&self) -> f32 {
        self.rows.len() as f32 * self.row_height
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
        let row = if y <= 0.0 { 0 } else { ((y / self.row_height) as usize).min(self.rows.len() - 1) };
        self.byte_at_x(row, x)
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
        return vec![Row { start: 0, end: len, x_start: 0.0 }];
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
            rows.push(Row { start: boundaries[row_start].0, end: boundaries[brk].0, x_start: x0 });
            row_start = brk;
            last_break = None;
            i = brk;
            continue;
        }
        i += 1;
    }
    rows.push(Row { start: boundaries[row_start].0, end: len, x_start: boundaries[row_start].1 });
    rows
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Fake proportional shaper: 'i' and 'l' are narrow, 'm' and 'w' wide,
    /// everything else 10 px; one cluster per char. Lines paint as Strings.
    pub struct FakeShaper;

    pub fn char_width(c: char) -> f32 {
        match c {
            'i' | 'l' | '.' => 4.0,
            'm' | 'w' => 16.0,
            _ => 10.0,
        }
    }

    impl TextShaper for FakeShaper {
        type Line = String;
        fn shape(&mut self, text: &str) -> Shaped<String> {
            let mut x = 0.0;
            let mut clusters = Vec::new();
            for (b, c) in text.char_indices() {
                clusters.push((b, x));
                x += char_width(c);
            }
            Shaped { line: text.to_string(), clusters, width: x }
        }
        fn slice(&mut self, line: &String, from: usize, to: usize) -> String {
            line[from..to].to_string()
        }
        fn row_height(&self) -> f32 {
            20.0
        }
        fn tab_width(&self) -> f32 {
            40.0
        }
    }

    fn rows_text(text: &str, l: &LineLayout<String>) -> Vec<String> {
        l.rows.iter().map(|r| text[r.start..r.end].to_string()).collect()
    }

    #[test]
    fn proportional_x_positions() {
        let l = LineLayout::build("ilm", &mut FakeShaper, None);
        assert_eq!(l.boundaries, vec![(0, 0.0), (1, 4.0), (2, 8.0), (3, 24.0)]);
        assert_eq!(l.width, 24.0);
        assert_eq!(l.rows.len(), 1);
        assert_eq!(l.height(), 20.0);
    }

    #[test]
    fn tabs_advance_to_pixel_stops() {
        let l = LineLayout::build("ab\tc\t\td", &mut FakeShaper, None);
        // "ab" = 20px, tab -> 40, "c" 40..50, tab -> 80, tab -> 120, "d" at 120.
        assert_eq!(l.x_of_byte(3), 40.0);
        assert_eq!(l.x_of_byte(5), 80.0);
        assert_eq!(l.x_of_byte(6), 120.0);
        assert_eq!(l.width, 130.0);
        let xs: Vec<_> = l.pieces.iter().map(|p| (p.line.as_str(), p.x)).collect();
        assert_eq!(xs, vec![("ab", 0.0), ("c", 40.0), ("d", 120.0)]);
    }

    #[test]
    fn wraps_at_word_boundaries_by_pixels() {
        let text = "aaa bbb ccc";
        // Each word is 30px, space 10px. Width 75: "aaa bbb " (70 + hanging) then "ccc".
        let l = LineLayout::build(text, &mut FakeShaper, Some(75.0));
        assert_eq!(rows_text(text, &l), vec!["aaa bbb ", "ccc"]);
        let l = LineLayout::build(text, &mut FakeShaper, Some(45.0));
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
        assert_eq!(LineLayout::build(narrow, &mut FakeShaper, Some(100.0)).rows.len(), 1);
        assert_eq!(LineLayout::build(wide, &mut FakeShaper, Some(100.0)).rows.len(), 4);
    }

    #[test]
    fn long_word_breaks_between_clusters() {
        let text = "abcdefghij";
        let l = LineLayout::build(text, &mut FakeShaper, Some(35.0));
        // 'i' is narrow (4 px), so "ghij" is 34 px and still fits in 35.
        assert_eq!(rows_text(text, &l), vec!["abc", "def", "ghij"]);
        // Rows always make progress even if one cluster is wider than the row.
        let l = LineLayout::build("mm", &mut FakeShaper, Some(5.0));
        assert_eq!(l.rows.len(), 2);
    }

    #[test]
    fn empty_line_has_one_row() {
        let l = LineLayout::build("", &mut FakeShaper, Some(100.0));
        assert_eq!(l.rows, vec![Row { start: 0, end: 0, x_start: 0.0 }]);
        assert_eq!(l.position_of_byte(0), (0, 0.0));
        assert_eq!(l.byte_at_point(50.0, 5.0), 0);
    }

    #[test]
    fn cursor_positions_and_hit_testing() {
        let text = "aaa bbb ccc";
        let l = LineLayout::build(text, &mut FakeShaper, Some(45.0));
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
    fn multibyte_text() {
        let text = "héllo wörld";
        let l = LineLayout::build(text, &mut FakeShaper, Some(60.0));
        assert_eq!(rows_text(text, &l), vec!["héllo ", "wörld"]);
        let b = text.find('w').unwrap();
        assert_eq!(l.position_of_byte(b), (1, 0.0));
    }
}
