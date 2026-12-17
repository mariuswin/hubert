//! The [`TextShaper`] over GPUI's text system (cosmic-text on Linux), the
//! only place where the layout engine touches GPUI's shaping API.

use gpui::{Font, Hsla, Pixels, ShapedLine, SharedString, TextRun, WindowTextSystem};

use crate::layout::{Shaped, TextShaper};

pub struct GpuiShaper<'a> {
    pub text_system: &'a WindowTextSystem,
    pub font: Font,
    pub font_size: Pixels,
    pub color: Hsla,
    pub row_height: f32,
    pub tab_width: f32,
}

impl TextShaper for GpuiShaper<'_> {
    type Line = ShapedLine;

    fn shape(&mut self, text: &str) -> Shaped<ShapedLine> {
        let run = TextRun {
            len: text.len(),
            font: self.font.clone(),
            color: self.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = self.text_system.shape_line(SharedString::from(text.to_string()), self.font_size, &[run], None);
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

    fn row_height(&self) -> f32 {
        self.row_height
    }

    fn tab_width(&self) -> f32 {
        self.tab_width
    }
}
