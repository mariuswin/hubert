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

use crate::layout::{Block, Display, DisplayKind, LineStyle, Metrics, Note, Shaped, Stroke, StyleId, TextShaper};
use crate::markup::{Action, Regions, Rules};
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
        // A table being edited: its source in the code face, so the
        // columns line up.
        if let Some(t) = self.regions.table_at(char_start, end)
            && self.revealed(t.line_start, t.line_end)
        {
            out.faces.insert(0, (0, text.len(), "markup.table".into()));
            out.unwrapped = true;
            return out;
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
        // A table (not being edited, see above): set as text, its row
        // by the style.
        if let Some(i) =
            self.regions.tables.iter().position(|t| t.line_start < end.max(char_start + 1) && char_start <= t.line_end)
        {
            let row = self.regions.tables[i].lines.partition_point(|&l| l <= char_start).saturating_sub(1);
            out.table = Some((i, row));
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
    /// See [`LineStyle::unwrapped`].
    unwrapped: bool,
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
    /// Rendered tables laid out, by their table, room and styles.
    pub tables: HashMap<u64, std::sync::Arc<crate::markup::TableText>>,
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
    /// The old text of each proposal, by the char its line is shown
    /// below (sorted).
    notes: Vec<(usize, String)>,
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
            .map(|p| (if p.end > p.start { p.end - 1 } else { p.start }, p.old.clone()))
            .collect();
        Self { text_system, table, styles: &buffer.styles, faces, tab_width, markup: None, notes }
    }

    /// The notes below the line of chars `start..=end`.
    fn notes_in(&mut self, start: usize, end: usize) -> Vec<Note> {
        let Some(id) = self.faces.id("proposal.old") else { return Vec::new() };
        let face = self.faces.default_face().merged(self.faces.get(id));
        let style = self.table.intern(&face, self.faces);
        let mut out = Vec::new();
        for (_, old) in self.notes.iter().filter(|(at, _)| (start..=end).contains(at)) {
            let old = old.strip_suffix('\n').unwrap_or(old);
            for l in old.split('\n') {
                let text = l.trim_end_matches('\r').replace('\t', "    ");
                out.push(Note::line(text, style));
            }
        }
        out
    }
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
            let LineMarkup { displays, blocks, collapse, faces, table, unwrapped } = m.line(char_start, text, style_at);
            if !faces.is_empty() {
                style.runs = self.lay_faces(&style.runs, &faces);
                let mut h = std::collections::hash_map::DefaultHasher::new();
                style.runs.hash(&mut h);
                unwrapped.hash(&mut h);
                style.key = h.finish() | 1;
            }
            style.unwrapped = unwrapped;
            let mut collapse = collapse;
            if let Some((i, row)) = table {
                // The row's source line takes no height; its lines are
                // notes, a cell each at its column's x.
                let (notes, strokes) = self.table_row(i, row);
                let mut h = std::collections::hash_map::DefaultHasher::new();
                notes.hash(&mut h);
                format!("{strokes:?}").hash(&mut h);
                style.key ^= h.finish().rotate_left(7) | 1;
                style.notes = notes;
                style.strokes = strokes;
                collapse = true;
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
        if !self.notes.is_empty() {
            let notes = self.notes_in(char_start, char_start + text.chars().count());
            if !notes.is_empty() {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                style.key.hash(&mut h);
                notes.hash(&mut h);
                style.key = h.finish() | 1;
                style.notes.extend(notes);
            }
        }
        style
    }
}

impl GpuiShaper<'_> {
    /// Row `row` of table `i` as notes, a cell each at its column's x in
    /// the text font (a header row in bold), and the row's borders. A
    /// table's layout is kept in the style table, so it is measured again
    /// only when the table, the room or the faces change.
    fn table_row(&mut self, i: usize, row: usize) -> (Vec<Note>, Vec<Stroke>) {
        let Some(m) = &self.markup else { return (Vec::new(), Vec::new()) };
        let (regions, measure) = (m.regions, m.measure);
        let table = &regions.tables[i].table;
        let body = self.faces.default_face().clone();
        let mut bold = body.clone();
        if let Some(id) = self.faces.id("markup.bold") {
            bold = bold.merged(self.faces.get(id));
        }
        let (body_id, bold_id) = (self.table.intern(&body, self.faces), self.table.intern(&bold, self.faces));
        let gap = (f32::from(self.table.get(body_id).size) * 1.2).round();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (table, measure.to_bits(), body_id, bold_id).hash(&mut h);
        let key = h.finish();
        let text = match self.table.tables.get(&key) {
            Some(t) => t.clone(),
            None => {
                let mut measure_text = |t: &str, header: bool| {
                    if t.is_empty() {
                        return 0.0;
                    }
                    self.shape(t, &[(t.len(), if header { bold_id } else { body_id })]).width
                };
                let t = std::sync::Arc::new(crate::markup::lay_out_table(table, measure, gap, &mut measure_text));
                if self.table.tables.len() > 64 {
                    self.table.tables.clear();
                }
                self.table.tables.insert(key, t.clone());
                t
            }
        };
        let style = if row < table.header { bold_id } else { body_id };
        let mut notes = Vec::new();
        for line in text.rows.get(row).map_or(&[][..], Vec::as_slice) {
            if line.is_empty() {
                notes.push(Note::line(String::new(), style));
            }
            for (j, (x, cell)) in line.iter().enumerate() {
                notes.push(Note { text: cell.clone(), style, x: x.round() as u32, joins: j > 0 });
            }
        }
        let color = self.faces.default_face().foreground.map_or(0x000000ff, |c| c.0);
        let mut strokes: Vec<Stroke> =
            text.separators.iter().map(|&x| Stroke::Vertical { x: x.round(), color }).collect();
        if table.rows.get(row).is_some_and(Vec::is_empty) {
            strokes.push(Stroke::Horizontal { x: 0.0, width: text.width, color });
        }
        (notes, strokes)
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
