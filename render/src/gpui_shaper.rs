//! The [`TextShaper`] over GPUI's text system (cosmic-text on Linux), the
//! only place where the layout engine touches GPUI's shaping API.
//!
//! Faces merged by the styling layer are interned into a [`StyleTable`] of
//! GPUI fonts and colours; the layout engine sees only their ids.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use gpui::{
    Font, FontStyle, FontWeight, Hsla, Pixels, ShapedLine, SharedString, StrikethroughStyle, TextRun, UnderlineStyle,
    WindowTextSystem, font, px, rgba,
};
use hubert_core::style::{Face, FaceSize, Faces, Rgba, Slant, StyleLayer};

use crate::layout::{LineStyle, Metrics, Shaped, StyleId, TextShaper};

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
    by_face: HashMap<Face, StyleId>,
    metrics: Vec<Option<Metrics>>,
    /// Row height as a multiple of the font size.
    pub line_height: f32,
    generation: u64,
}

impl StyleTable {
    pub fn new(line_height: f32) -> Self {
        Self { styles: Vec::new(), by_face: HashMap::new(), metrics: Vec::new(), line_height, generation: u64::MAX }
    }

    /// Drops everything when the faces changed.
    pub fn sync(&mut self, faces: &Faces) {
        if self.generation != faces.generation() {
            self.styles.clear();
            self.by_face.clear();
            self.metrics.clear();
            self.generation = faces.generation();
            let d = faces.default_face().clone();
            self.intern(&d, faces);
        }
    }

    pub fn get(&self, id: StyleId) -> &ResolvedStyle {
        &self.styles[(id as usize).min(self.styles.len() - 1)]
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
}

impl<'a> GpuiShaper<'a> {
    pub fn new(
        text_system: &'a WindowTextSystem,
        table: &'a mut StyleTable,
        styles: &'a StyleLayer,
        faces: &'a Faces,
        tab_width: f32,
    ) -> Self {
        table.sync(faces);
        Self { text_system, table, styles, faces, tab_width }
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
        let chars = text.chars().count();
        let end = char_start + chars;
        if self.styles.overlapping(char_start, end.max(char_start + 1)).next().is_none() {
            return LineStyle { runs: vec![(text.len(), 0)], key: 0 };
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
        LineStyle { runs, key: h.finish() | 1 }
    }
}
