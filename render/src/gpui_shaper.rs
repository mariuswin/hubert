//! The [`TextShaper`] over GPUI's text system (cosmic-text on Linux), the
//! only place where the layout engine touches GPUI's shaping API.
//!
//! Faces merged by the styling layer are interned into a [`StyleTable`] of
//! GPUI fonts and colours; the layout engine sees only their ids.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::Path;

use gpui::{
    Font, FontStyle, FontWeight, Hsla, Pixels, ShapedLine, SharedString, StrikethroughStyle, TextRun, UnderlineStyle,
    WindowTextSystem, font, px, rgba,
};
use hubert_core::Buffer;
use hubert_core::style::{Face, FaceSize, Faces, Rgba, Slant, StyleLayer};

use crate::layout::{
    Align, Block, Cell, Display, DisplayKind, LineStyle, Metrics, Note, Shaped, Stroke, StyleId, TextShaper,
};
use crate::markup::{Action, Found, OldLine, Regions, Rules};
use crate::objects::{ObjectKey, ObjectState, ObjectStore};

/// What rendered markup needs to know while lines are styled.
pub struct MarkupContext<'a> {
    pub rules: &'a Rules,
    pub regions: &'a Regions,
    /// Cursor positions, sorted: their lines show the source.
    pub cursors: &'a [usize],
    pub objects: Option<&'a ObjectStore>,
    /// Directory relative picture paths start from.
    pub base_dir: Option<&'a Path>,
    /// Formula size (px), ink colour and the window's scale factor.
    pub math_size: f32,
    pub math_color: Rgba,
    pub scale: f32,
    /// The text's width (px): tables are set as text within it.
    pub measure: f32,
}

impl MarkupContext<'_> {
    /// The syntax of table `i`.
    fn syntax(&self, i: usize) -> hubert_core::fill::Syntax {
        match self.regions.tables[i].table.org {
            true => hubert_core::fill::Syntax::Org,
            false => hubert_core::fill::Syntax::Markdown,
        }
    }

    fn revealed(&self, start: usize, end: usize) -> bool {
        let i = self.cursors.partition_point(|&c| c < start);
        self.cursors.get(i).is_some_and(|&c| c <= end)
    }

    fn math(&self, source: &str, display: bool, latex: bool) -> Option<(u64, ObjectState)> {
        let key = ObjectKey::Math {
            source: source.trim().to_string(),
            display,
            latex,
            size: (self.math_size * 100.0).round() as u32,
            color: self.math_color.0,
            scale: (self.scale * 100.0).round() as u32,
        };
        Some(self.objects?.get(&key))
    }

    fn image(&self, path: &str) -> Option<(u64, ObjectState)> {
        let path = path.trim().strip_prefix("file:").unwrap_or(path.trim());
        if path.contains("://") {
            return None;
        }
        let path = Path::new(path);
        let full = match self.base_dir {
            Some(d) if path.is_relative() => d.join(path),
            _ => path.to_path_buf(),
        };
        let key = ObjectKey::Image { path: full, scale: (self.scale * 100.0).round() as u32 };
        Some(self.objects?.get(&key))
    }

    /// Displays, blocks and collapse for the line at `char_start`.
    /// `style_at` gives the style of a byte (for replacement text).
    fn line(&self, char_start: usize, text: &str, style_at: impl Fn(usize) -> StyleId) -> LineMarkup {
        let chars = text.chars().count();
        let end = char_start + chars;
        let mut out = LineMarkup::default();
        if self.regions.in_code(char_start, end) {
            // Code keeps the code font under its colours (and no text
            // ligatures such as TeX's `` and --). Its fences go, as in a
            // browser.
            out.faces.push((0, text.len(), "markup.code".into()));
            let fence = text.trim_start();
            let lower = fence.to_ascii_lowercase();
            if (fence.starts_with("```")
                || fence.starts_with("~~~")
                || lower.starts_with("#+begin_")
                || lower.starts_with("#+end_"))
                && !self.revealed(char_start, end)
            {
                out.displays.push(Display { start: 0, end: text.len(), kind: DisplayKind::Hide });
                out.collapse = true;
            }
            return out;
        }
        let revealed = self.revealed(char_start, end);
        let found = self.rules.find(text);
        out.faces = found
            .iter()
            .filter_map(|f| match &f.action {
                Action::Face(name) => Some((f.start, f.end, name.clone())),
                _ => None,
            })
            .collect();
        // A table row: its cells are placed by the style (see
        // `table_line`), its inline markup rendered as on any line.
        if let Some(i) =
            self.regions.tables.iter().position(|t| t.line_start < end.max(char_start + 1) && char_start <= t.line_end)
        {
            let row = self.regions.tables[i].lines.partition_point(|&l| l <= char_start).saturating_sub(1);
            out.table = Some((i, row));
        }
        if revealed {
            // The source shows; its pictures stay below it, so moving
            // through the text does not make it jump.
            for f in found.iter().filter(|f| f.action == Action::Image) {
                if let Some((id, ObjectState::Ready { width, height, .. })) = self.image(&f.text) {
                    out.blocks.push(Block { id, width, height });
                }
            }
            return out;
        }
        let LineMarkup { displays, blocks, collapse, .. } = &mut out;
        let byte_of = |c: usize| crate::view::char_to_byte_clamped(text, c.saturating_sub(char_start));
        // A formula over several lines.
        if let Some(m) = self.regions.math_at(char_start, end) {
            if self.revealed(m.line_start, m.line_end) {
                return out;
            }
            let Some((id, ObjectState::Ready { width, height, ascent })) = self.math(&m.source, true, m.latex) else {
                return out;
            };
            if m.start >= char_start {
                // Its first line: the formula, centred.
                let at = byte_of(m.start);
                displays.push(Display {
                    start: at,
                    end: text.len(),
                    kind: DisplayKind::Object { id, width, height, ascent, centre: true },
                });
                return out;
            }
            if m.end >= end {
                out.collapse = true; // inside it
                return out;
            }
            // Its last line, with text after the closing delimiter.
            displays.push(Display { start: 0, end: byte_of(m.end), kind: DisplayKind::Hide });
        }
        self.inline(text, found, style_at, displays, blocks);
        // A line that only held a picture link takes no height of its own.
        let only_hidden = displays.iter().all(|d| matches!(d.kind, DisplayKind::Hide));
        let mut rest = String::new();
        let mut at = 0;
        for d in displays.iter() {
            rest.push_str(&text[at..d.start]);
            at = d.end;
        }
        rest.push_str(&text[at..]);
        let blank = only_hidden && rest.trim().is_empty();
        // A line that held only hidden markup (a picture link, an HTML
        // wrapper such as <picture>) takes no height either.
        *collapse = !displays.is_empty() && blank;
        out
    }

    /// The displays and blocks of the rules' actions in one line.
    fn inline(
        &self,
        text: &str,
        found: Vec<Found>,
        style_at: impl Fn(usize) -> StyleId,
        displays: &mut Vec<Display>,
        blocks: &mut Vec<Block>,
    ) {
        for f in found {
            if displays.last().is_some_and(|d: &Display| f.start < d.end) {
                continue;
            }
            let kind = match &f.action {
                Action::Face(_) => continue,
                Action::Hide => DisplayKind::Hide,
                Action::Replace(t) => DisplayKind::Text { text: t.clone(), style: style_at(f.start) },
                &Action::Math { display, latex } => {
                    let latex = latex || f.text.contains('\\');
                    match self.math(&f.text, display, latex) {
                        Some((id, ObjectState::Ready { width, height, ascent })) => {
                            let centre =
                                display && text[..f.start].trim().is_empty() && text[f.end..].trim().is_empty();
                            DisplayKind::Object { id, width, height, ascent, centre }
                        }
                        _ => continue, // not ready (or failed): the source shows
                    }
                }
                Action::Image => match self.image(&f.text) {
                    Some((id, ObjectState::Ready { width, height, .. })) => {
                        let (width, height) = match f.width {
                            Some(w) if width > 0.0 => (w, height * w / width),
                            _ => (width, height),
                        };
                        blocks.push(Block { id, width, height });
                        DisplayKind::Hide
                    }
                    _ => continue,
                },
            };
            displays.push(Display { start: f.start, end: f.end, kind });
        }
    }
}

/// Rendered markup of one line: displays, blocks, whether its text takes
/// no height, and faces laid over byte ranges.
#[derive(Default)]
struct LineMarkup {
    displays: Vec<Display>,
    blocks: Vec<Block>,
    collapse: bool,
    faces: Vec<(usize, usize, String)>,
    /// A table row: (index of the table in the regions, row).
    table: Option<(usize, usize)>,
}

#[derive(Clone)]
pub struct ResolvedStyle {
    pub font: Font,
    pub size: Pixels,
    pub color: Hsla,
    pub background: Option<Hsla>,
    pub underline: bool,
    pub strikethrough: bool,
}

pub fn hsla(c: Rgba) -> Hsla {
    rgba(c.0).into()
}

/// Where a table's columns go: each column's x and width, the table's x
/// and width (px from the text's left edge), and the padding above and
/// below its rows.
#[derive(Debug, Default)]
pub struct TableColumns {
    pub starts: Vec<f32>,
    pub widths: Vec<f32>,
    pub x: f32,
    pub width: f32,
    pub pad: f32,
}

/// Interned resolved styles. Style 0 is the default face.
pub struct StyleTable {
    styles: Vec<ResolvedStyle>,
    /// The face each style was made from.
    faces: Vec<Face>,
    by_face: HashMap<Face, StyleId>,
    metrics: Vec<Option<Metrics>>,
    /// Row height as a multiple of the font size.
    pub line_height: f32,
    generation: u64,
    /// Where rendered tables' columns go (see `table_columns`).
    pub tables: HashMap<u64, std::sync::Arc<TableColumns>>,
}

impl StyleTable {
    pub fn new(line_height: f32) -> Self {
        Self {
            styles: Vec::new(),
            faces: Vec::new(),
            by_face: HashMap::new(),
            metrics: Vec::new(),
            line_height,
            generation: u64::MAX,
            tables: HashMap::new(),
        }
    }

    /// Drops everything when the faces changed.
    pub fn sync(&mut self, faces: &Faces) {
        if self.generation != faces.generation() {
            self.styles.clear();
            self.faces.clear();
            self.by_face.clear();
            self.metrics.clear();
            self.tables.clear();
            self.generation = faces.generation();
            let d = faces.default_face().clone();
            self.intern(&d, faces);
        }
    }

    pub fn get(&self, id: StyleId) -> &ResolvedStyle {
        &self.styles[(id as usize).min(self.styles.len() - 1)]
    }

    /// The face style `id` was made from.
    pub fn face(&self, id: StyleId) -> &Face {
        &self.faces[(id as usize).min(self.faces.len() - 1)]
    }

    pub fn intern(&mut self, face: &Face, faces: &Faces) -> StyleId {
        if let Some(&id) = self.by_face.get(face) {
            return id;
        }
        let base = faces.default_face();
        let family = face.family.clone().or_else(|| base.family.clone()).unwrap_or_else(|| ".SystemUIFont".into());
        let base_px = match base.size {
            Some(FaceSize::Px(v)) => v,
            _ => 16.0,
        };
        let size = match face.size {
            Some(FaceSize::Px(v)) => v,
            Some(FaceSize::Scale(s)) => base_px * s,
            None => base_px,
        };
        let mut f = font(SharedString::from(family.to_string()));
        f.weight = FontWeight(face.weight.unwrap_or(400) as f32);
        f.style = if face.slant == Some(Slant::Italic) { FontStyle::Italic } else { FontStyle::Normal };
        let style = ResolvedStyle {
            font: f,
            size: px(size),
            color: hsla(face.foreground.or(base.foreground).unwrap_or(Rgba(0x000000ff))),
            background: face.background.map(hsla),
            underline: face.underline.unwrap_or(false),
            strikethrough: face.strikethrough.unwrap_or(false),
        };
        let id = self.styles.len() as StyleId;
        self.styles.push(style);
        self.faces.push(face.clone());
        self.metrics.push(None);
        self.by_face.insert(face.clone(), id);
        id
    }
}

pub struct GpuiShaper<'a> {
    pub text_system: &'a WindowTextSystem,
    pub table: &'a mut StyleTable,
    pub styles: &'a StyleLayer,
    pub faces: &'a Faces,
    pub tab_width: f32,
    pub markup: Option<MarkupContext<'a>>,
    /// The old lines of each proposal, by the char their line is shown
    /// below (sorted).
    notes: Vec<(usize, Vec<OldLine>)>,
    /// Styling a table line to measure its cells (see `measure_line`).
    measuring: bool,
}

impl<'a> GpuiShaper<'a> {
    pub fn new(
        text_system: &'a WindowTextSystem,
        table: &'a mut StyleTable,
        buffer: &'a Buffer,
        faces: &'a Faces,
        tab_width: f32,
    ) -> Self {
        table.sync(faces);
        // Below the proposal's last line (a proposal ending in a line
        // break ends on the line before).
        let notes = buffer
            .proposals()
            .iter()
            .filter(|p| !p.old.is_empty())
            .map(|p| {
                let at = if p.end > p.start { p.end - 1 } else { p.start };
                (at, crate::markup::old_lines(buffer.text(), p.start, p.end, &p.old))
            })
            .collect();
        Self { text_system, table, styles: &buffer.styles, faces, tab_width, markup: None, notes, measuring: false }
    }

    /// The notes below the line of chars `start..=end`: the old lines of
    /// the proposals ending on it. In a rendered table old rows are set as
    /// rows of it, in its columns; other lines as they were written.
    fn notes_in(&mut self, start: usize, end: usize) -> Vec<Note> {
        let Some(old_face) = self.faces.id("proposal.old") else { return Vec::new() };
        let table = self.markup.as_ref().and_then(|m| {
            let i = m.regions.tables.iter().position(|t| t.line_start <= end && start <= t.line_end)?;
            let block = &m.regions.tables[i];
            let row = block.lines.partition_point(|&l| l <= start).saturating_sub(1);
            Some((i, row, block.cursor_row(m.cursors)))
        });
        let mut out = Vec::new();
        if let Some((i, row, cursor_row)) = table {
            let rows = self.old_rows(i);
            if rows.iter().any(|(r, _)| *r == row) {
                let cols = self.table_columns(i, cursor_row);
                for (_, line) in rows.iter().filter(|(r, _)| *r == row) {
                    out.push(self.old_row(i, line, &cols));
                }
            }
        }
        let face = self.faces.default_face().merged(self.faces.get(old_face));
        let mono = self.faces.id("markup.code").map(|id| face.merged(self.faces.get(id)));
        let plain = self.table.intern(&face, self.faces);
        let mono = mono.map_or(plain, |f| self.table.intern(&f, self.faces));
        let set_as_rows = |lines: &[OldLine]| table.is_some() && lines.iter().any(|l| l.is_row());
        for (_, lines) in self.notes.iter().filter(|(at, _)| (start..=end).contains(at)) {
            let rows_set = set_as_rows(lines);
            for l in lines.iter().filter(|l| !(rows_set && l.in_table())) {
                // The pipes of a table's source line up in the code font.
                let id = if self.markup.is_some() && l.in_table() { mono } else { plain };
                let text = l.old().replace('\t', "    ");
                let style = LineStyle { runs: vec![(text.len(), id)], ..Default::default() };
                out.push(Note { text, style });
            }
        }
        out
    }

    /// The proposals' old rows of table `i`, each with the row it is shown
    /// below: the last one its proposal touches (above a rule, not below).
    fn old_rows(&self, i: usize) -> Vec<(usize, OldLine)> {
        let Some(m) = &self.markup else { return Vec::new() };
        let block = &m.regions.tables[i];
        let mut out = Vec::new();
        for (at, lines) in self.notes.iter().filter(|(at, _)| (block.line_start..=block.line_end).contains(at)) {
            let row = block.lines.partition_point(|l| l <= at).saturating_sub(1);
            let full = |r: &usize| !block.table.rows[*r].is_empty();
            let row = (0..=row).rev().find(full).unwrap_or(row);
            // Old rows above an old rule were the header.
            let rule = lines.iter().position(|l| l.is_rule());
            for (n, l) in lines.iter().enumerate().filter(|(_, l)| l.is_row()) {
                let header = row < block.table.header || rule.is_some_and(|r| n < r);
                out.push((row, OldLine { header, ..l.clone() }));
            }
        }
        out
    }

    /// An old table row as it shows: its markup rendered, `ranges` (its
    /// cells and whether each shows) apart hidden, in the old text's face.
    fn old_row_style(&mut self, line: &OldLine, ranges: &[((usize, usize), bool)]) -> LineStyle {
        let len = line.text.len();
        let shown: Vec<(usize, usize)> = ranges.iter().filter(|(_, s)| *s).map(|(r, _)| *r).collect();
        let hide = between_cells(&shown, len);
        let found = self.markup.as_ref().map(|m| m.rules.find(&line.text)).unwrap_or_default();
        let mut faces: Vec<(usize, usize, String)> = found
            .iter()
            .filter_map(|f| match &f.action {
                Action::Face(name) => Some((f.start, f.end, name.clone())),
                _ => None,
            })
            .collect();
        if line.header {
            faces.push((0, len, "markup.bold".into()));
        }
        faces.push((0, len, "proposal.old".into()));
        let runs = self.lay_faces(&[(len, 0)], &faces);
        let old = runs.first().map_or(0, |r| r.1);
        let (mut displays, mut blocks) = (Vec::new(), Vec::new());
        if let Some(m) = &self.markup {
            m.inline(&line.text, found, |_| old, &mut displays, &mut blocks);
        }
        displays.retain(|d| hide.iter().all(|&(a, b)| d.end <= a || d.start >= b));
        displays.extend(hide.iter().map(|&(start, end)| Display { start, end, kind: DisplayKind::Hide }));
        displays.sort_by_key(|d| d.start);
        LineStyle { runs, displays, ..Default::default() }
    }

    /// An old row of table `i` set in its columns.
    fn old_row(&mut self, i: usize, line: &OldLine, cols: &TableColumns) -> Note {
        let (syntax, align) = match &self.markup {
            Some(m) => (m.syntax(i), m.regions.tables[i].table.align.clone()),
            None => (hubert_core::fill::Syntax::Markdown, Vec::new()),
        };
        let ranges = line.cells(syntax);
        let mut style = self.old_row_style(line, &ranges);
        style.cells = cells_in(&ranges, cols, &align);
        style.pad = (cols.pad, cols.pad);
        Note { text: line.text.clone(), style }
    }
}

/// Widens a table's columns to a row's cells, laid out unwrapped: the
/// whole cell (`natural`) and its longest word (`least`).
fn widen(
    text: &str,
    ranges: &[(usize, usize)],
    layout: &crate::layout::LineLayout<ShapedLine>,
    natural: &mut [f32],
    least: &mut [f32],
) {
    for (c, &(a, b)) in ranges.iter().enumerate().take(natural.len()) {
        natural[c] = natural[c].max(layout.x_of_byte(b) - layout.x_of_byte(a));
        let cell = &text[a..b];
        let mut word = None;
        for (o, ch) in cell.char_indices().chain(std::iter::once((cell.len(), ' '))) {
            match (word, ch.is_whitespace()) {
                (None, false) => word = Some(o),
                (Some(w), true) => {
                    least[c] = least[c].max(layout.x_of_byte(a + o) - layout.x_of_byte(a + w));
                    word = None;
                }
                _ => {}
            }
        }
    }
}

/// Cells (those that show) in a table's columns.
fn cells_in(ranges: &[((usize, usize), bool)], cols: &TableColumns, align: &[char]) -> Vec<Cell> {
    ranges
        .iter()
        .zip(cols.starts.iter().zip(&cols.widths))
        .enumerate()
        .filter(|(_, ((_, shown), _))| *shown)
        .map(|(c, (&((start, end), _), (&x, &width)))| Cell {
            start,
            end,
            x,
            width,
            align: match align.get(c) {
                Some('r') => Align::Right,
                Some('c') => Align::Centre,
                _ => Align::Left,
            },
        })
        .collect()
}

impl TextShaper for GpuiShaper<'_> {
    type Line = ShapedLine;

    fn shape(&mut self, text: &str, runs: &[(usize, StyleId)]) -> Shaped<ShapedLine> {
        let size = runs.first().map_or(self.table.get(0).size, |r| self.table.get(r.1).size);
        let text_runs: Vec<TextRun> = runs
            .iter()
            .map(|&(len, id)| {
                let s = self.table.get(id);
                TextRun {
                    len,
                    font: s.font.clone(),
                    color: s.color,
                    background_color: s.background,
                    underline: s.underline.then(|| UnderlineStyle {
                        thickness: px(1.0),
                        color: Some(s.color),
                        wavy: false,
                    }),
                    strikethrough: s
                        .strikethrough
                        .then(|| StrikethroughStyle { thickness: px(1.0), color: Some(s.color) }),
                }
            })
            .collect();
        let line = self.text_system.shape_line(SharedString::from(text.to_string()), size, &text_runs, None);
        let mut clusters: Vec<(usize, f32)> =
            line.runs.iter().flat_map(|run| run.glyphs.iter().map(|g| (g.index, f32::from(g.position.x)))).collect();
        // Several glyphs can share a cluster (combining marks): keep the
        // first. Stable sort keeps visual order within a cluster.
        clusters.sort_by_key(|&(i, _)| i);
        clusters.dedup_by_key(|&mut (i, _)| i);
        if clusters.first().is_none_or(|&(i, _)| i != 0) {
            clusters.insert(0, (0, 0.0));
        }
        let width = f32::from(line.width());
        Shaped { line, clusters, width }
    }

    fn slice(&mut self, line: &ShapedLine, from: usize, to: usize) -> ShapedLine {
        let (_, rest) = line.split_at(from);
        let (piece, _) = rest.split_at(to - from);
        piece
    }

    fn font_size(&mut self, style: StyleId) -> f32 {
        f32::from(self.table.get(style).size)
    }

    fn metrics(&mut self, style: StyleId) -> Metrics {
        let i = (style as usize).min(self.table.styles.len() - 1);
        if let Some(m) = self.table.metrics[i] {
            return m;
        }
        let s = self.table.get(style).clone();
        let id = self.text_system.resolve_font(&s.font);
        let ascent = f32::from(self.text_system.ascent(id, s.size));
        let descent = f32::from(self.text_system.descent(id, s.size)).abs();
        let m = Metrics { ascent, descent, row_height: (f32::from(s.size) * self.table.line_height).round() };
        self.table.metrics[i] = Some(m);
        m
    }

    fn tab_width(&self) -> f32 {
        self.tab_width
    }

    fn style_line(&mut self, char_start: usize, text: &str) -> LineStyle {
        let mut style = self.style_runs(char_start, text);
        if let Some(m) = &self.markup {
            let runs = style.runs.clone();
            let style_at = |b: usize| {
                let mut pos = 0;
                for &(len, id) in &runs {
                    if b < pos + len {
                        return id;
                    }
                    pos += len;
                }
                runs.last().map_or(0, |r| r.1)
            };
            let revealed = m.revealed(char_start, char_start + text.chars().count());
            let LineMarkup { mut displays, blocks, mut collapse, faces, table } = m.line(char_start, text, style_at);
            if !faces.is_empty() {
                style.runs = self.lay_faces(&style.runs, &faces);
                let mut h = std::collections::hash_map::DefaultHasher::new();
                style.runs.hash(&mut h);
                style.key = h.finish() | 1;
            }
            if let Some((i, row)) = table {
                let measuring = self.measuring;
                self.table_line(i, row, text, revealed, &mut style, &mut displays, &mut collapse, measuring);
                let mut h = std::collections::hash_map::DefaultHasher::new();
                style.key.hash(&mut h);
                style.runs.hash(&mut h);
                format!("{:?}{:?}{:?}", style.cells, style.pad, style.strokes).hash(&mut h);
                style.key = h.finish() | 1;
            }
            if !displays.is_empty() || !blocks.is_empty() || collapse {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                style.key.hash(&mut h);
                for d in &displays {
                    (d.start, d.end).hash(&mut h);
                    match &d.kind {
                        DisplayKind::Hide => 0u8.hash(&mut h),
                        DisplayKind::Text { text, style } => (1u8, text, style).hash(&mut h),
                        DisplayKind::Object { id, width, height, ascent, centre } => {
                            (2u8, id, width.to_bits(), height.to_bits(), ascent.to_bits(), centre).hash(&mut h)
                        }
                    }
                }
                for b in &blocks {
                    (b.id, b.width.to_bits(), b.height.to_bits()).hash(&mut h);
                }
                collapse.hash(&mut h);
                style.key = h.finish() | 1;
                style.displays = displays;
                style.blocks = blocks;
                style.collapse = collapse;
            }
        }
        if !self.notes.is_empty() && !self.measuring {
            let notes = self.notes_in(char_start, char_start + text.chars().count());
            if !notes.is_empty() {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                style.key.hash(&mut h);
                format!("{notes:?}").hash(&mut h);
                style.key = h.finish() | 1;
                style.notes.extend(notes);
            }
        }
        style
    }
}

impl GpuiShaper<'_> {
    /// Lays out row `row` of table `i` as a table in a paper (booktabs),
    /// the cursor in it or not: the pipes and padding hidden, each cell's
    /// text in its column (wrapping there), the header in bold, padding
    /// above and below, a heavy rule above the first row and below the
    /// last and a light one for each rule row. A rule row with the cursor
    /// on it shows its source.
    #[allow(clippy::too_many_arguments)]
    fn table_line(
        &mut self,
        i: usize,
        row: usize,
        text: &str,
        revealed: bool,
        style: &mut LineStyle,
        displays: &mut Vec<Display>,
        collapse: &mut bool,
        measuring: bool,
    ) {
        let Some(m) = &self.markup else { return };
        let (regions, cursors) = (m.regions, m.cursors);
        let block = &regions.tables[i];
        let table = &block.table;
        // The row the cursor is on measures as written (its markup shows).
        let cursor_row = block.cursor_row(cursors);
        if measuring {
            // Only what changes the cells' widths.
            if row < table.header {
                style.runs = self.lay_faces(&style.runs, &[(0, text.len(), "markup.bold".into())]);
            }
            let syntax = if table.org { hubert_core::fill::Syntax::Org } else { hubert_core::fill::Syntax::Markdown };
            let hide = between_cells(&hubert_core::table::cell_ranges(text, syntax), text.len());
            displays.retain(|d| hide.iter().all(|&(a, b)| d.end <= a || d.start >= b));
            return;
        }
        let cols = self.table_columns(i, cursor_row);
        let size = f32::from(self.table.get(0).size);
        let color = self.faces.default_face().foreground.map_or(0x000000ff, |c| c.0);
        let rule = |thickness: f32, bottom: bool| Stroke { x: cols.x, width: cols.width, thickness, bottom, color };
        let first = table.rows.iter().position(|r| !r.is_empty());
        let last = table.rows.iter().rposition(|r| !r.is_empty());
        if table.rows.get(row).is_none_or(Vec::is_empty) {
            if revealed {
                return;
            }
            *displays = vec![Display { start: 0, end: text.len(), kind: DisplayKind::Hide }];
            *collapse = true;
            if first.is_some_and(|f| f < row) && last.is_some_and(|l| row < l) {
                style.strokes.push(rule(size * 0.04, false));
            }
            return;
        }
        let syntax = if table.org { hubert_core::fill::Syntax::Org } else { hubert_core::fill::Syntax::Markdown };
        let ranges = hubert_core::table::cell_ranges(text, syntax);
        let hide = between_cells(&ranges, text.len());
        displays.retain(|d| hide.iter().all(|&(a, b)| d.end <= a || d.start >= b));
        displays.extend(hide.iter().map(|&(start, end)| Display { start, end, kind: DisplayKind::Hide }));
        displays.sort_by_key(|d| d.start);
        *collapse = false;
        if row < table.header {
            style.runs = self.lay_faces(&style.runs, &[(0, text.len(), "markup.bold".into())]);
        }
        let ranges: Vec<_> = ranges.into_iter().map(|r| (r, true)).collect();
        style.cells = cells_in(&ranges, &cols, &table.align);
        style.pad = (cols.pad, cols.pad);
        if first == Some(row) {
            style.strokes.push(rule(size * 0.07, false));
        }
        if last == Some(row) {
            style.strokes.push(rule(size * 0.07, true));
        }
    }

    /// Where the columns of table `i` go: each cell measured as it shows
    /// (its markup rendered, except on the cursor's row), the widths shared
    /// as an HTML table shares them, with Typst's cell inset (0.6 em to the
    /// sides, rows as tall as Typst's), the table centred in the measure.
    /// Kept in the style table until the table, the measure, the cursor's
    /// row, the highlighting or the faces change.
    fn table_columns(&mut self, i: usize, cursor_row: Option<usize>) -> std::sync::Arc<TableColumns> {
        let Some(m) = &self.markup else { return Default::default() };
        let (regions, measure) = (m.regions, m.measure);
        let table = &regions.tables[i].table;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        // The highlighting (which arrives after the text) changes widths.
        (table, measure.to_bits(), cursor_row, self.styles.revision()).hash(&mut h);
        // A proposal's old rows stand in the same columns.
        let old: Vec<OldLine> = self.old_rows(i).into_iter().map(|(_, l)| l).collect();
        old.hash(&mut h);
        let key = h.finish();
        if let Some(c) = self.table.tables.get(&key) {
            return c.clone();
        }
        let block = &regions.tables[i];
        let syntax = if table.org { hubert_core::fill::Syntax::Org } else { hubert_core::fill::Syntax::Markdown };
        let old_columns = old.iter().map(|l| hubert_core::table::cell_ranges(&l.text, syntax).len()).max();
        let columns = table.align.len().max(old_columns.unwrap_or(0)).max(1);
        let mut natural = vec![0.0f32; columns];
        let mut least = vec![0.0f32; columns];
        // Measured in the line as it is drawn: its highlighting, its
        // markup (but not on the cursor's row), bold in the header.
        for (r, cells) in table.rows.iter().enumerate() {
            let (Some(&start), Some(text)) = (block.lines.get(r), block.texts.get(r)) else { continue };
            if !cells.is_empty() {
                let ranges = hubert_core::table::cell_ranges(text, syntax);
                let layout = self.measure_line(start, text);
                widen(text, &ranges, &layout, &mut natural, &mut least);
            }
        }
        for l in &old {
            let ranges = l.cells(syntax);
            let style = self.old_row_style(l, &ranges);
            let layout = crate::layout::LineLayout::build(&l.text, &style, self, None);
            // A cell that does not show takes no room.
            let ranges: Vec<_> = ranges.into_iter().map(|(r, shown)| if shown { r } else { (r.0, r.0) }).collect();
            widen(&l.text, &ranges, &layout, &mut natural, &mut least);
        }
        let size = f32::from(self.table.get(0).size);
        let inset = (size * 0.6).round();
        let gap = 2.0 * inset;
        let widths = crate::markup::column_widths(&natural, &least, measure - 2.0 * inset, gap);
        let width = widths.iter().sum::<f32>() + gap * (columns - 1) as f32 + 2.0 * inset;
        let x = ((measure - width) / 2.0).max(0.0).round();
        let mut starts = Vec::with_capacity(columns);
        let mut at = x + inset;
        for w in &widths {
            starts.push(at);
            at += w + gap;
        }
        let row_h = self.metrics(0).row_height;
        let pad = ((size * 1.95 - row_h) / 2.0).max(size * 0.12).round();
        let cols = std::sync::Arc::new(TableColumns { starts, widths, x, width, pad });
        if self.table.tables.len() > 64 {
            self.table.tables.clear();
        }
        self.table.tables.insert(key, cols.clone());
        cols
    }

    /// A table line laid out unwrapped as it is drawn (the same styling:
    /// highlighting, markup unless the cursor is on it, bold in the
    /// header), without its cells: for measuring them.
    fn measure_line(&mut self, char_start: usize, text: &str) -> crate::layout::LineLayout<ShapedLine> {
        self.measuring = true;
        let style = self.style_line(char_start, text);
        self.measuring = false;
        crate::layout::LineLayout::build(text, &style, self, None)
    }

    /// Runs with named faces laid over byte ranges.
    fn lay_faces(&mut self, runs: &[(usize, StyleId)], faces: &[(usize, usize, String)]) -> Vec<(usize, StyleId)> {
        let mut cuts: Vec<usize> = vec![0];
        let mut pos = 0;
        for &(len, _) in runs {
            pos += len;
            cuts.push(pos);
        }
        let total = pos;
        for &(a, b, _) in faces {
            cuts.push(a.min(total));
            cuts.push(b.min(total));
        }
        cuts.sort_unstable();
        cuts.dedup();
        let mut out: Vec<(usize, StyleId)> = Vec::new();
        for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            let mut p = 0;
            let mut id = runs.last().map_or(0, |r| r.1);
            for &(len, rid) in runs {
                if a < p + len {
                    id = rid;
                    break;
                }
                p += len;
            }
            let over: Vec<&str> = faces.iter().filter(|f| f.0 <= a && b <= f.1).map(|f| f.2.as_str()).collect();
            if !over.is_empty() {
                let mut face = self.table.face(id).clone();
                for name in over {
                    if let Some(fid) = self.faces.id(name) {
                        face = face.merged(self.faces.get(fid));
                    }
                }
                id = self.table.intern(&face, self.faces);
            }
            match out.last_mut() {
                Some(last) if last.1 == id => last.0 += b - a,
                _ => out.push((b - a, id)),
            }
        }
        out
    }

    /// The style runs of a line from the styled ranges.
    fn style_runs(&mut self, char_start: usize, text: &str) -> LineStyle {
        let chars = text.chars().count();
        let end = char_start + chars;
        if self.styles.overlapping(char_start, end.max(char_start + 1)).next().is_none() {
            return LineStyle { runs: vec![(text.len(), 0)], ..Default::default() };
        }
        let resolved = self.styles.resolve(self.faces, char_start, end);
        let mut runs = Vec::with_capacity(resolved.len());
        let mut h = std::collections::hash_map::DefaultHasher::new();
        // Byte offset of each char boundary, walked once alongside the runs.
        let mut offsets = text.char_indices().map(|(b, _)| b).chain(std::iter::once(text.len()));
        let mut char_pos = char_start;
        let mut byte_at = offsets.next().unwrap_or(0);
        let mut byte_pos = 0usize;
        for (_, b, face) in resolved {
            while char_pos < b {
                byte_at = offsets.next().unwrap_or(text.len());
                char_pos += 1;
            }
            let id = self.table.intern(&face, self.faces);
            let len = byte_at - byte_pos;
            if len > 0 {
                runs.push((len, id));
                (len, id).hash(&mut h);
            }
            byte_pos = byte_at;
        }
        if byte_pos < text.len() {
            runs.push((text.len() - byte_pos, 0));
        }
        LineStyle { runs, key: h.finish() | 1, ..Default::default() }
    }
}

/// The bytes of a table line between its cells (pipes and padding).
fn between_cells(cells: &[(usize, usize)], len: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    for &(a, b) in cells {
        if a > at {
            out.push((at, a));
        }
        at = b;
    }
    if len > at {
        out.push((at, len));
    }
    out
}
