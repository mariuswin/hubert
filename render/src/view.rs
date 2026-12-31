//! Viewport model: what is visible, where, and how it scrolls.
//!
//! The scroll position is an anchor (line, pixel offset into that line), so
//! replacing a height estimate above the viewport never makes the text
//! jump. Only lines that are visible, or that a command walks over (cursor
//! motion, autoscroll), are laid out. Everything else is an estimate in the
//! [`HeightIndex`].

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use hubert_core::{LineEdit, Rope};

use crate::height_index::HeightIndex;
use crate::layout::{LineLayout, LineStyle, TextShaper};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ScrollAnchor {
    pub line: usize,
    /// Pixels of `line` scrolled above the viewport top, >= 0.
    pub offset: f32,
}

impl ScrollAnchor {
    fn before(&self, other: &ScrollAnchor) -> bool {
        (self.line, self.offset) < (other.line, other.offset)
    }
}

/// A line laid out for the current frame.
#[derive(Debug, Clone)]
pub struct VisibleLine<L> {
    pub line: usize,
    /// Top of the line relative to the viewport top.
    pub y: f32,
    pub layout: Arc<LineLayout<L>>,
    /// Char index of the line start.
    pub char_start: usize,
    pub text: Arc<str>,
}

struct CacheEntry<L> {
    text: Arc<str>,
    layout: Arc<LineLayout<L>>,
    last_used: u64,
}

/// Shaped-line cache keyed by line content, style and wrap width. Edited
/// lines get new keys, so only edited or restyled lines are reshaped.
pub struct LineCache<L> {
    map: HashMap<u64, CacheEntry<L>>,
    frame: u64,
    capacity: usize,
    pub hits: u64,
    pub misses: u64,
}

impl<L: Clone> LineCache<L> {
    pub fn new(capacity: usize) -> Self {
        Self { map: HashMap::new(), frame: 0, capacity, hits: 0, misses: 0 }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn clear(&mut self) {
        self.map.clear();
    }

    fn key(text: &str, style: u64, wrap: Option<f32>) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut h);
        style.hash(&mut h);
        wrap.map(f32::to_bits).hash(&mut h);
        h.finish()
    }

    pub fn get_or_build(
        &mut self,
        text: &str,
        style: u64,
        wrap: Option<f32>,
        build: impl FnOnce() -> LineLayout<L>,
    ) -> (Arc<LineLayout<L>>, Arc<str>) {
        let key = Self::key(text, style, wrap);
        if let Some(e) = self.map.get_mut(&key)
            && &*e.text == text
        {
            e.last_used = self.frame;
            self.hits += 1;
            return (e.layout.clone(), e.text.clone());
        }
        self.misses += 1;
        let layout = Arc::new(build());
        let text: Arc<str> = text.into();
        self.map.insert(key, CacheEntry { text: text.clone(), layout: layout.clone(), last_used: self.frame });
        (layout, text)
    }

    /// Call once per frame; evicts least recently used entries over capacity.
    pub fn end_frame(&mut self) {
        self.frame += 1;
        if self.map.len() > self.capacity {
            let mut ages: Vec<u64> = self.map.values().map(|e| e.last_used).collect();
            let keep = self.capacity / 2;
            let cut_index = ages.len() - keep;
            let (_, cutoff, _) = ages.select_nth_unstable(cut_index);
            let cutoff = *cutoff;
            self.map.retain(|_, e| e.last_used >= cutoff);
        }
    }
}

/// Layout state of one editor view.
pub struct ViewLayout<L> {
    heights: HeightIndex,
    pub cache: LineCache<L>,
    pub scroll: ScrollAnchor,
    wrap_width: Option<f32>,
    row_height: f32,
    style_key: u64,
    viewport_height: f32,
    /// Empty space above the first line (the page's drawing shows in it).
    /// It counts as part of that line's height, so it scrolls with the text.
    head: f32,
    /// Goal x for Up/Down: kept across vertical moves, reset by others.
    pub goal_x: Option<f32>,
    visible: Vec<VisibleLine<L>>,
}

impl<L: Clone> ViewLayout<L> {
    pub fn new(lines: usize, row_height: f32) -> Self {
        Self {
            heights: HeightIndex::new(lines, row_height),
            cache: LineCache::new(4096),
            scroll: ScrollAnchor::default(),
            wrap_width: None,
            row_height,
            style_key: 0,
            viewport_height: 0.0,
            head: 0.0,
            goal_x: None,
            visible: Vec::new(),
        }
    }

    pub fn heights(&self) -> &HeightIndex {
        &self.heights
    }

    pub fn visible(&self) -> &[VisibleLine<L>] {
        &self.visible
    }

    pub fn viewport_height(&self) -> f32 {
        self.viewport_height
    }

    /// Sets font metrics, wrap width and viewport size. Changing the row
    /// height, style or wrap width turns all heights back into estimates.
    pub fn configure(
        &mut self,
        rope: &Rope,
        row_height: f32,
        wrap_width: Option<f32>,
        style_key: u64,
        viewport_height: f32,
    ) {
        self.viewport_height = viewport_height;
        let lines = rope.len_lines();
        if row_height != self.row_height
            || wrap_width != self.wrap_width
            || style_key != self.style_key
            || self.heights.len() != lines
        {
            self.row_height = row_height;
            self.wrap_width = wrap_width;
            self.style_key = style_key;
            self.heights.reset(lines, row_height);
            self.goal_x = None;
        }
    }

    /// Sets the empty space above the first line.
    pub fn set_head(&mut self, head: f32) {
        if head != self.head {
            if !self.heights.is_empty() {
                self.heights.set(0, (self.heights.get(0) - self.head).max(1.0) + head);
            }
            self.head = head;
            self.clamp_scroll();
        }
    }

    /// The space above `line` that belongs to it.
    fn above(&self, line: usize) -> f32 {
        if line == 0 { self.head } else { 0.0 }
    }

    /// Applies line edits from the buffer to the height index.
    pub fn apply_edits(&mut self, rope: &Rope, edits: &[LineEdit]) {
        for e in edits {
            if e.start + e.old_count > self.heights.len() {
                break;
            }
            self.heights.splice(e.start..e.start + e.old_count, e.new_count, self.row_height);
        }
        let lines = rope.len_lines();
        if self.heights.len() != lines {
            // Should not happen; recover rather than index out of bounds.
            self.heights.reset(lines, self.row_height);
        }
        self.clamp_scroll();
    }

    /// Replaces the whole text (file opened): reset heights and scroll.
    pub fn reset(&mut self, rope: &Rope) {
        self.heights.reset(rope.len_lines(), self.row_height);
        self.scroll = ScrollAnchor::default();
        self.goal_x = None;
        self.visible.clear();
    }

    pub fn line_text(rope: &Rope, line: usize) -> String {
        let s = rope.slice(..);
        helix_line(&s, line)
    }

    /// Lays out one line (cached) and records its measured height.
    pub fn layout_line<S: TextShaper<Line = L>>(
        &mut self,
        rope: &Rope,
        line: usize,
        shaper: &mut S,
    ) -> (Arc<LineLayout<L>>, Arc<str>) {
        let text = Self::line_text(rope, line);
        let style: LineStyle = shaper.style_line(rope.line_to_char(line), &text);
        let wrap = self.wrap_width;
        let key = style.key ^ self.style_key.rotate_left(17);
        let (layout, text) =
            self.cache.get_or_build(&text, key, wrap, || LineLayout::build(&text, &style, shaper, wrap));
        if line < self.heights.len() {
            self.heights.set(line, layout.height() + self.above(line));
        }
        (layout, text)
    }

    /// Lays out the lines in the viewport, starting at the scroll anchor.
    pub fn layout_viewport<S: TextShaper<Line = L>>(&mut self, rope: &Rope, shaper: &mut S) {
        self.visible.clear();
        let lines = rope.len_lines();
        self.clamp_scroll();
        // The anchor line's estimate may have been too tall.
        loop {
            let (layout, _) = self.layout_line(rope, self.scroll.line, shaper);
            let height = layout.height() + self.above(self.scroll.line);
            if self.scroll.offset < height || self.scroll.line + 1 >= lines {
                self.scroll.offset = self.scroll.offset.min((height - 1.0).max(0.0));
                break;
            }
            self.scroll.offset -= height;
            self.scroll.line += 1;
        }
        let mut y = -self.scroll.offset;
        let mut line = self.scroll.line;
        while y < self.viewport_height && line < lines {
            let (layout, text) = self.layout_line(rope, line, shaper);
            y += self.above(line);
            let h = layout.height();
            self.visible.push(VisibleLine { line, y, layout, char_start: rope.line_to_char(line), text });
            y += h;
            line += 1;
        }
        self.cache.end_frame();
    }

    /// Scrolls by `dy` pixels (positive = down) using known or estimated heights.
    pub fn scroll_by(&mut self, dy: f32) {
        let mut a = self.scroll;
        a.offset += dy;
        while a.offset < 0.0 && a.line > 0 {
            a.line -= 1;
            a.offset += self.heights.get(a.line);
        }
        if a.offset < 0.0 {
            a.offset = 0.0;
        }
        while a.line + 1 < self.heights.len() && a.offset >= self.heights.get(a.line) {
            a.offset -= self.heights.get(a.line);
            a.line += 1;
        }
        self.scroll = a;
        self.clamp_scroll();
    }

    /// Scrolls so that y (in document pixels) is at the viewport top.
    pub fn scroll_to_y(&mut self, y: f64) {
        let (line, off) = self.heights.line_at_y(y);
        self.scroll = ScrollAnchor { line, offset: off as f32 };
        self.clamp_scroll();
    }

    /// Document y of the viewport top.
    pub fn scroll_y(&self) -> f64 {
        self.heights.y_of_line(self.scroll.line.min(self.heights.len().saturating_sub(1))) + self.scroll.offset as f64
    }

    /// Height of the scrollable range: the last line may scroll to the top.
    pub fn scroll_range(&self) -> f64 {
        let n = self.heights.len();
        if n == 0 { 0.0 } else { self.heights.y_of_line(n - 1) }
    }

    fn clamp_scroll(&mut self) {
        let n = self.heights.len();
        if n == 0 {
            self.scroll = ScrollAnchor::default();
        } else if self.scroll.line >= n {
            self.scroll = ScrollAnchor { line: n - 1, offset: 0.0 };
        } else if self.scroll.line == n - 1 {
            self.scroll.offset = self.scroll.offset.min(self.above(n - 1));
        }
    }

    /// Finds the line, layout and byte offset of char index `pos`.
    pub fn locate<S: TextShaper<Line = L>>(
        &mut self,
        rope: &Rope,
        pos: usize,
        shaper: &mut S,
    ) -> (usize, Arc<LineLayout<L>>, Arc<str>, usize) {
        let pos = pos.min(rope.len_chars());
        let line = rope.char_to_line(pos);
        let (layout, text) = self.layout_line(rope, line, shaper);
        let col = pos - rope.line_to_char(line);
        let byte = char_to_byte_clamped(&text, col);
        (line, layout, text, byte)
    }

    /// Keeps the cursor at `pos` inside the viewport, scrolling minimally.
    pub fn autoscroll<S: TextShaper<Line = L>>(&mut self, rope: &Rope, pos: usize, shaper: &mut S) {
        let (line, layout, _, byte) = self.locate(rope, pos, shaper);
        let (row, _) = layout.position_of_byte(byte);
        let top = layout.rows[row].y;
        let bottom = top + layout.rows[row].height + self.above(line);
        // The first row brings the space above it into view.
        let top = if top > 0.0 { top + self.above(line) } else { top };
        let cursor_top = ScrollAnchor { line, offset: top };
        if cursor_top.before(&self.scroll) {
            self.scroll = cursor_top;
            return;
        }
        // The anchor that puts the cursor's bottom at the viewport bottom.
        let mut remaining = self.viewport_height - bottom;
        let candidate = if remaining <= 0.0 {
            ScrollAnchor { line, offset: -remaining }
        } else {
            let mut l = line;
            loop {
                if l == 0 {
                    break ScrollAnchor::default();
                }
                l -= 1;
                let (lay, _) = self.layout_line(rope, l, shaper);
                let h = lay.height() + self.above(l);
                if h >= remaining {
                    break ScrollAnchor { line: l, offset: h - remaining };
                }
                remaining -= h;
            }
        };
        if self.scroll.before(&candidate) {
            self.scroll = candidate;
        }
    }

    /// Moves `pos` by `dy` pixels of visual rows (negative = up), keeping
    /// `goal_x`. Returns the new char position. Past the first or last row
    /// the cursor goes to the start or end of the document.
    pub fn move_vertical<S: TextShaper<Line = L>>(
        &mut self,
        rope: &Rope,
        pos: usize,
        dy: f32,
        shaper: &mut S,
    ) -> usize {
        let (mut line, mut layout, mut text, byte) = self.locate(rope, pos, shaper);
        let (mut row, x) = layout.position_of_byte(byte);
        let goal = *self.goal_x.get_or_insert(x);
        let up = dy < 0.0;
        let mut left = dy.abs();
        let lines = rope.len_lines();
        while left > 0.0 {
            let step = layout.rows[row].height.max(1.0);
            // The row beside on screen: in a table row, the cell's next
            // line, else the next line's row nearest the goal.
            if let Some(r) = layout.row_beside(row, goal, !up) {
                row = r;
            } else if up {
                if line > 0 {
                    line -= 1;
                    (layout, text) = self.layout_line(rope, line, shaper);
                    row = layout.edge_row(goal, false);
                } else {
                    return 0;
                }
            } else if line + 1 < lines {
                line += 1;
                (layout, text) = self.layout_line(rope, line, shaper);
                row = layout.edge_row(goal, true);
            } else {
                return rope.len_chars();
            }
            left -= step;
        }
        let byte = layout.byte_at_x(row, goal);
        rope.line_to_char(line) + text[..byte].chars().count()
    }

    /// The char position at a point in viewport coordinates, using this
    /// frame's visible lines.
    pub fn char_at_point(&self, rope: &Rope, x: f32, y: f32) -> usize {
        let Some(first) = self.visible.first() else { return 0 };
        let v =
            self.visible.iter().find(|v| y < v.y + v.layout.height()).unwrap_or_else(|| self.visible.last().unwrap());
        let v = if y < first.y { first } else { v };
        let byte = v.layout.byte_at_point(x, y - v.y);
        (v.char_start + v.text[..byte].chars().count()).min(rope.len_chars())
    }

    /// Viewport position (x, y of the row top, row height) of a cursor at
    /// `pos`, if its line is visible this frame.
    pub fn cursor_point(&self, rope: &Rope, pos: usize) -> Option<(f32, f32, f32)> {
        let line = rope.char_to_line(pos.min(rope.len_chars()));
        let v = self.visible.iter().find(|v| v.line == line)?;
        let byte = char_to_byte_clamped(&v.text, pos - v.char_start);
        let (row, x) = v.layout.position_of_byte(byte);
        let r = v.layout.rows[row];
        Some((x, v.y + r.y, r.height))
    }
}

fn helix_line(s: &hubert_core::RopeSlice, line: usize) -> String {
    hubert_core::helix_core::line_ending::line_without_line_ending(s, line).to_string()
}

/// Byte offset of char `col` in `s`, clamped to the end.
pub fn char_to_byte_clamped(s: &str, col: usize) -> usize {
    s.char_indices().nth(col).map_or(s.len(), |(b, _)| b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::tests::FakeShaper;
    use hubert_core::Buffer;

    fn text_of(lines: usize, f: impl Fn(usize) -> String) -> Rope {
        let mut s = String::new();
        for i in 0..lines {
            s.push_str(&f(i));
            s.push('\n');
        }
        Rope::from_str(&s)
    }

    fn view(rope: &Rope, wrap: Option<f32>, h: f32) -> ViewLayout<String> {
        let mut v = ViewLayout::new(rope.len_lines(), 20.0);
        v.configure(rope, 20.0, wrap, 0, h);
        v
    }

    #[test]
    fn viewport_lays_out_only_visible_lines() {
        let rope = text_of(100_000, |i| format!("line {i}"));
        let mut v = view(&rope, None, 200.0);
        v.layout_viewport(&rope, &mut FakeShaper);
        assert_eq!(v.visible().len(), 10);
        assert_eq!(v.cache.len(), 10);
        v.scroll_by(50_000.0 * 20.0 + 5.0);
        v.layout_viewport(&rope, &mut FakeShaper);
        assert_eq!(v.visible()[0].line, 50_000);
        assert_eq!(v.visible()[0].y, -5.0);
        assert_eq!(v.visible().len(), 11);
        assert!(v.cache.len() <= 21);
    }

    #[test]
    fn the_space_above_the_first_line_scrolls_with_the_text() {
        let rope = text_of(50, |i| format!("line {i}"));
        let mut v = view(&rope, None, 200.0);
        v.set_head(100.0);
        v.layout_viewport(&rope, &mut FakeShaper);
        assert_eq!((v.visible()[0].line, v.visible()[0].y), (0, 100.0));
        assert_eq!(v.cursor_point(&rope, 0).unwrap().1, 100.0);
        // Half of it scrolled away.
        v.scroll_by(60.0);
        v.layout_viewport(&rope, &mut FakeShaper);
        assert_eq!((v.visible()[0].line, v.visible()[0].y), (0, 40.0));
        assert_eq!(v.scroll_y(), 60.0);
        // Past it the next line starts where it would without it.
        v.scroll_by(60.0);
        v.layout_viewport(&rope, &mut FakeShaper);
        assert_eq!((v.visible()[0].line, v.visible()[0].y), (1, 0.0));
        // The cursor on the first line brings all of it back.
        v.autoscroll(&rope, 0, &mut FakeShaper);
        assert_eq!(v.scroll, ScrollAnchor::default());
        // Down again: the cursor's line ends at the viewport's bottom.
        let pos = rope.line_to_char(8);
        v.autoscroll(&rope, pos, &mut FakeShaper);
        v.layout_viewport(&rope, &mut FakeShaper);
        let (_, y, h) = v.cursor_point(&rope, pos).unwrap();
        assert_eq!(y + h, 200.0);
        // Gone again without a drawing.
        v.set_head(0.0);
        v.scroll_to_y(0.0);
        v.layout_viewport(&rope, &mut FakeShaper);
        assert_eq!(v.visible()[0].y, 0.0);
    }

    #[test]
    fn measured_heights_replace_estimates_without_jumps() {
        // Long lines wrap into several rows; estimates were one row each.
        let rope = text_of(1000, |_| "aaa ".repeat(30));
        let mut v = view(&rope, Some(100.0), 400.0);
        v.scroll_to_y(20.0 * 500.0);
        let anchor_line = v.scroll.line;
        v.layout_viewport(&rope, &mut FakeShaper);
        // The anchor line stays the first visible line after measurement.
        assert_eq!(v.visible()[0].line, anchor_line);
        assert!(v.visible()[0].layout.rows.len() > 1);
        let measured = v.heights().get(anchor_line);
        assert_eq!(measured, v.visible()[0].layout.height());
    }

    #[test]
    fn scroll_clamps_at_both_ends() {
        let rope = text_of(10, |i| format!("{i}"));
        let mut v = view(&rope, None, 100.0);
        v.scroll_by(-50.0);
        assert_eq!(v.scroll, ScrollAnchor::default());
        v.scroll_by(1e9);
        assert_eq!(v.scroll.line, rope.len_lines() - 1);
        assert_eq!(v.scroll.offset, 0.0);
    }

    #[test]
    fn autoscroll_reveals_cursor_minimally() {
        let rope = text_of(1000, |i| format!("line {i}"));
        let mut v = view(&rope, None, 200.0);
        // Cursor on line 50: scroll so its bottom is at the viewport bottom.
        let pos = rope.line_to_char(50);
        v.autoscroll(&rope, pos, &mut FakeShaper);
        v.layout_viewport(&rope, &mut FakeShaper);
        let (_, y, _) = v.cursor_point(&rope, pos).unwrap();
        assert_eq!(y + 20.0, 200.0);
        // Moving up within the viewport does not scroll.
        let before = v.scroll;
        v.autoscroll(&rope, rope.line_to_char(45), &mut FakeShaper);
        assert_eq!(v.scroll, before);
        // Above the viewport: the cursor line becomes the top.
        v.autoscroll(&rope, rope.line_to_char(3), &mut FakeShaper);
        assert_eq!(v.scroll, ScrollAnchor { line: 3, offset: 0.0 });
    }

    #[test]
    fn vertical_motion_keeps_goal_x_in_pixels() {
        // Line 1 is narrow 'i's, line 2 wide 'm's: same x, different columns.
        let rope = Rope::from_str("aaaaaaaaaa\niiiiiiiiiiiiiiiiiiii\nmmmmmmmmmm\nab\n");
        let mut v = view(&rope, None, 400.0);
        let start = 5; // x = 50 on line 0
        let p1 = v.move_vertical(&rope, start, 20.0, &mut FakeShaper);
        // Narrow line: x = 50 lies between i 12 (48) and 13 (52) -> col 12 or 13
        let col1 = p1 - rope.line_to_char(1);
        assert!((12..=13).contains(&col1), "{col1}");
        let p2 = v.move_vertical(&rope, p1, 20.0, &mut FakeShaper);
        // Wide line: x = 50 is closest to boundary 3 (48).
        assert_eq!(p2 - rope.line_to_char(2), 3);
        // Short line clamps to its end, the goal survives for the next move.
        let p3 = v.move_vertical(&rope, p2, 20.0, &mut FakeShaper);
        assert_eq!(p3 - rope.line_to_char(3), 2);
        let p4 = v.move_vertical(&rope, p3, -20.0, &mut FakeShaper);
        assert_eq!(p4 - rope.line_to_char(2), 3);
        // Past the first row: document start.
        v.goal_x = None;
        assert_eq!(v.move_vertical(&rope, 3, -20.0, &mut FakeShaper), 0);
    }

    #[test]
    fn vertical_motion_walks_wrapped_rows() {
        let rope = Rope::from_str("aaa bbb ccc\nddd");
        let mut v = view(&rope, Some(45.0), 400.0);
        // From "a|aa" (x=10) down: row "bbb " -> byte 5.
        let p = v.move_vertical(&rope, 1, 20.0, &mut FakeShaper);
        assert_eq!(p, 5);
        let p = v.move_vertical(&rope, p, 20.0, &mut FakeShaper);
        assert_eq!(p, 9);
        let p = v.move_vertical(&rope, p, 20.0, &mut FakeShaper);
        assert_eq!(p, rope.line_to_char(1) + 1);
    }

    #[test]
    fn hit_testing_uses_visible_layout() {
        let rope = Rope::from_str("hello\nwide mmm\n");
        let mut v = view(&rope, None, 400.0);
        v.layout_viewport(&rope, &mut FakeShaper);
        assert_eq!(v.char_at_point(&rope, 21.0, 5.0), 2);
        // "wide " = 16+4+10+10+10 = 50, then m at 50, 66, 82.
        assert_eq!(v.char_at_point(&rope, 60.0, 25.0), 6 + 6);
        assert_eq!(v.char_at_point(&rope, 1000.0, 25.0), 6 + 8);
        // Below the last line: last visible line.
        assert_eq!(v.char_at_point(&rope, 0.0, 300.0), rope.len_chars());
    }

    #[test]
    fn edits_keep_height_index_in_sync() {
        let mut b = Buffer::with_text(&"x\n".repeat(100));
        let mut v = view(b.text(), Some(100.0), 200.0);
        v.layout_viewport(b.text(), &mut FakeShaper);
        b.move_doc_start(false);
        b.insert_text("one\ntwo\nthree ".repeat(20).as_str());
        let edits = b.drain_line_edits();
        v.apply_edits(b.text(), &edits);
        assert_eq!(v.heights().len(), b.text().len_lines());
        v.layout_viewport(b.text(), &mut FakeShaper);
        b.select_all();
        b.delete_selection();
        let edits = b.drain_line_edits();
        v.apply_edits(b.text(), &edits);
        assert_eq!(v.heights().len(), 1);
        v.layout_viewport(b.text(), &mut FakeShaper);
        assert_eq!(v.visible().len(), 1);
    }

    #[test]
    fn cache_evicts_old_entries() {
        let mut c: LineCache<String> = LineCache::new(100);
        for frame in 0..10 {
            for i in 0..50 {
                let t = format!("{frame}-{i}");
                c.get_or_build(&t, 0, None, || crate::layout::tests::plain(&t, None));
            }
            c.end_frame();
        }
        assert!(c.len() <= 100);
        // The most recent frame survives.
        let before = c.misses;
        c.get_or_build("9-3", 0, None, || unreachable!());
        assert_eq!(c.misses, before);
    }
}
