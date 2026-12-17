//! Height index: maps line numbers to y-positions and back.
//!
//! A two-level sum tree. Line heights live in chunks of at most
//! [`CHUNK_MAX`] entries, each carrying its height sum and line count; a
//! Fenwick tree over the chunk summaries answers prefix queries and
//! y-to-line lookups in O(log chunks + chunk size). Setting one height is a
//! Fenwick point update. Splicing (an edit that adds or removes lines)
//! touches the affected chunks and rebuilds the Fenwick tree, which is
//! O(lines / CHUNK_MAX): about 10 µs for a million lines.
//!
//! Lines that have not been laid out hold an estimate; the layout engine
//! replaces it with the measured height when the line becomes visible.

use std::ops::Range;

const CHUNK_MAX: usize = 512;
const CHUNK_MIN: usize = CHUNK_MAX / 4;

#[derive(Clone, Debug, Default)]
struct Chunk {
    heights: Vec<f32>,
    sum: f64,
}

impl Chunk {
    fn new(heights: Vec<f32>) -> Self {
        let sum = heights.iter().map(|&h| h as f64).sum();
        Self { heights, sum }
    }
}

#[derive(Clone, Debug)]
pub struct HeightIndex {
    chunks: Vec<Chunk>,
    /// Fenwick trees (1-based) over chunk height sums and chunk line counts.
    fen_h: Vec<f64>,
    fen_n: Vec<usize>,
    len: usize,
}

impl HeightIndex {
    pub fn new(lines: usize, height: f32) -> Self {
        let mut s = Self { chunks: Vec::new(), fen_h: Vec::new(), fen_n: Vec::new(), len: 0 };
        s.reset(lines, height);
        s
    }

    /// Replaces every line with `lines` lines of `height`.
    pub fn reset(&mut self, lines: usize, height: f32) {
        self.chunks.clear();
        let mut left = lines;
        while left > 0 {
            let n = left.min(CHUNK_MAX);
            self.chunks.push(Chunk::new(vec![height; n]));
            left -= n;
        }
        self.len = lines;
        self.rebuild_fenwick();
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn total_height(&self) -> f64 {
        self.prefix(self.chunks.len()).0
    }

    pub fn get(&self, line: usize) -> f32 {
        let (c, i) = self.locate(line);
        self.chunks[c].heights[i]
    }

    pub fn set(&mut self, line: usize, height: f32) {
        let (c, i) = self.locate(line);
        let old = std::mem::replace(&mut self.chunks[c].heights[i], height);
        let d = height as f64 - old as f64;
        if d != 0.0 {
            self.chunks[c].sum += d;
            let mut k = c + 1;
            while k < self.fen_h.len() {
                self.fen_h[k] += d;
                k += k.isolate_lowest_one();
            }
        }
    }

    /// The y-position of the top of `line`. `line == len()` gives the total.
    pub fn y_of_line(&self, line: usize) -> f64 {
        assert!(line <= self.len, "line {line} out of range {}", self.len);
        if line == self.len {
            return self.total_height();
        }
        let (c, i) = self.locate(line);
        let before = self.prefix(c).0;
        before + self.chunks[c].heights[..i].iter().map(|&h| h as f64).sum::<f64>()
    }

    /// The line containing y and the offset of y within it. y beyond the
    /// end gives the last line; negative y gives line 0.
    pub fn line_at_y(&self, y: f64) -> (usize, f64) {
        if self.len == 0 {
            return (0, 0.0);
        }
        let y = y.max(0.0);
        // Fenwick descent: largest chunk prefix whose height sum is <= y.
        let mut pos = 0;
        let mut acc_h = 0.0;
        let mut acc_n = 0;
        let mut step = (self.fen_h.len()).next_power_of_two();
        while step > 0 {
            let next = pos + step;
            if next < self.fen_h.len() && acc_h + self.fen_h[next] <= y {
                pos = next;
                acc_h += self.fen_h[next];
                acc_n += self.fen_n[next];
            }
            step >>= 1;
        }
        if pos >= self.chunks.len() {
            let last = self.len - 1;
            return (last, y - self.y_of_line(last));
        }
        let mut y_in = y - acc_h;
        for (i, &h) in self.chunks[pos].heights.iter().enumerate() {
            if y_in < h as f64 {
                return (acc_n + i, y_in);
            }
            y_in -= h as f64;
        }
        // Rounding put us past this chunk: clamp to its last line.
        let last = acc_n + self.chunks[pos].heights.len() - 1;
        (last, y - self.y_of_line(last))
    }

    /// Replaces lines `range` with `new_count` lines of `height`.
    pub fn splice(&mut self, range: Range<usize>, new_count: usize, height: f32) {
        assert!(range.start <= range.end && range.end <= self.len);
        if self.chunks.is_empty() {
            self.reset(new_count, height);
            return;
        }
        // Collect the affected chunks into one vector, edit it, re-chunk it.
        let (c0, i0) = if range.start == self.len {
            (self.chunks.len() - 1, self.chunks.last().unwrap().heights.len())
        } else {
            self.locate(range.start)
        };
        let (c1, _) = if range.end >= self.len { (self.chunks.len() - 1, 0) } else { self.locate(range.end) };
        let first_line_of_c0 = range.start - i0;
        let mut merged: Vec<f32> = Vec::new();
        for c in &self.chunks[c0..=c1] {
            merged.extend_from_slice(&c.heights);
        }
        let local = range.start - first_line_of_c0..range.end - first_line_of_c0;
        merged.splice(local, std::iter::repeat_n(height, new_count));
        self.len = self.len - range.len() + new_count;

        let mut replacement: Vec<Chunk> = Vec::new();
        if !merged.is_empty() {
            let pieces = merged.len().div_ceil(CHUNK_MAX);
            let per = merged.len().div_ceil(pieces);
            for part in merged.chunks(per) {
                replacement.push(Chunk::new(part.to_vec()));
            }
        }
        self.chunks.splice(c0..=c1, replacement);
        // Keep chunks from becoming tiny after many deletions.
        self.coalesce_small_chunks(c0.saturating_sub(1)..(c0 + 2).min(self.chunks.len()));
        self.rebuild_fenwick();
    }

    fn coalesce_small_chunks(&mut self, around: Range<usize>) {
        let mut c = around.start;
        while c + 1 < self.chunks.len() && c < around.end + 1 {
            let (a, b) = (self.chunks[c].heights.len(), self.chunks[c + 1].heights.len());
            if (a < CHUNK_MIN || b < CHUNK_MIN) && a + b <= CHUNK_MAX {
                let next = self.chunks.remove(c + 1);
                let chunk = &mut self.chunks[c];
                chunk.heights.extend(next.heights);
                chunk.sum += next.sum;
            } else {
                c += 1;
            }
        }
    }

    fn rebuild_fenwick(&mut self) {
        let n = self.chunks.len();
        self.fen_h = vec![0.0; n + 1];
        self.fen_n = vec![0; n + 1];
        for (i, c) in self.chunks.iter().enumerate() {
            self.fen_h[i + 1] = c.sum;
            self.fen_n[i + 1] = c.heights.len();
        }
        for i in 1..=n {
            let parent = i + i.isolate_lowest_one();
            if parent <= n {
                self.fen_h[parent] += self.fen_h[i];
                self.fen_n[parent] += self.fen_n[i];
            }
        }
    }

    /// Sum of heights and line counts of the first `chunks` chunks.
    fn prefix(&self, chunks: usize) -> (f64, usize) {
        let (mut h, mut n) = (0.0, 0);
        let mut k = chunks;
        while k > 0 {
            h += self.fen_h[k];
            n += self.fen_n[k];
            k -= k.isolate_lowest_one();
        }
        (h, n)
    }

    /// (chunk, index within chunk) of `line`.
    fn locate(&self, line: usize) -> (usize, usize) {
        assert!(line < self.len, "line {line} out of range {}", self.len);
        let mut pos = 0;
        let mut acc = 0;
        let mut step = self.fen_n.len().next_power_of_two();
        while step > 0 {
            let next = pos + step;
            if next < self.fen_n.len() && acc + self.fen_n[next] <= line {
                pos = next;
                acc += self.fen_n[next];
            }
            step >>= 1;
        }
        (pos, line - acc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reference model: a plain vector.
    fn check(ix: &HeightIndex, model: &[f32]) {
        assert_eq!(ix.len(), model.len());
        let mut y = 0.0f64;
        for (i, &h) in model.iter().enumerate() {
            assert_eq!(ix.get(i), h, "line {i}");
            assert!((ix.y_of_line(i) - y).abs() < 1e-6, "y_of_line {i}");
            if h > 0.0 {
                let (l, off) = ix.line_at_y(y + h as f64 * 0.5);
                assert_eq!(l, i, "line_at_y in middle of {i}");
                assert!((off - h as f64 * 0.5).abs() < 1e-6);
            }
            y += h as f64;
        }
        assert!((ix.total_height() - y).abs() < 1e-6);
    }

    #[test]
    fn uniform_lookup() {
        let ix = HeightIndex::new(100_000, 20.0);
        assert_eq!(ix.total_height(), 2_000_000.0);
        assert_eq!(ix.line_at_y(0.0), (0, 0.0));
        assert_eq!(ix.line_at_y(19.9).0, 0);
        assert_eq!(ix.line_at_y(20.0), (1, 0.0));
        assert_eq!(ix.line_at_y(1_000_010.0), (50_000, 10.0));
        assert_eq!(ix.line_at_y(1e12).0, 99_999);
        assert_eq!(ix.y_of_line(99_999), 1_999_980.0);
    }

    #[test]
    fn set_updates_prefixes() {
        let mut ix = HeightIndex::new(2000, 10.0);
        let mut model = vec![10.0; 2000];
        for (i, h) in [(0, 30.0), (511, 5.0), (512, 50.0), (1999, 1.0), (700, 0.0)] {
            ix.set(i, h);
            model[i] = h;
        }
        check(&ix, &model);
    }

    #[test]
    fn splice_randomized_against_model() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut rnd = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        let mut model: Vec<f32> = (0..3000).map(|i| (i % 7 + 1) as f32).collect();
        let mut ix = HeightIndex::new(0, 0.0);
        ix.splice(0..0, 3000, 1.0);
        for (i, &h) in model.iter().enumerate() {
            ix.set(i, h);
        }
        check(&ix, &model);
        for round in 0..400 {
            let len = model.len();
            let a = rnd(len + 1);
            let b = (a + rnd(if round % 3 == 0 { 1500 } else { 5 })).min(len);
            let n = rnd(if round % 5 == 0 { 1200 } else { 4 });
            let h = (rnd(30) + 1) as f32;
            model.splice(a..b, std::iter::repeat_n(h, n));
            ix.splice(a..b, n, h);
            if !model.is_empty() {
                let k = rnd(model.len());
                model[k] = 42.0;
                ix.set(k, 42.0);
            }
            if round % 25 == 0 {
                check(&ix, &model);
            }
        }
        check(&ix, &model);
    }

    #[test]
    fn splice_to_empty_and_back() {
        let mut ix = HeightIndex::new(10, 2.0);
        ix.splice(0..10, 0, 2.0);
        assert!(ix.is_empty());
        assert_eq!(ix.total_height(), 0.0);
        ix.splice(0..0, 3, 4.0);
        check(&ix, &[4.0, 4.0, 4.0]);
    }
}
