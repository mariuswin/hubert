//! The built-in theme: named faces for the UI and for tree-sitter scopes.
//!
//! Faces are plain data from `hubert_core::style`; in milestone 3 Guile
//! defines them. Scope names follow helix's highlight captures
//! (`keyword`, `function.builtin`, `markup.heading.1`, …); a capture uses
//! the face of its longest matching scope prefix.

use hubert_core::style::{Face, FaceId, FaceSize, Faces, Rgba, Slant};

pub struct Theme {
    pub faces: Faces,
    /// Scope names handed to the syntax worker, in highlight-index order.
    pub scopes: Vec<String>,
    /// Face for each entry of `scopes`.
    pub scope_faces: Vec<FaceId>,
    pub background: Rgba,
    pub selection: Rgba,
    pub cursor: Rgba,
    pub scrollbar: Rgba,
}

fn fg(c: u32) -> Option<Rgba> {
    Some(Rgba((c << 8) | 0xff))
}

impl Theme {
    /// A light theme over `family` at `size` px, with `mono` for code spans.
    pub fn light(family: &str, mono: &str, size: f32) -> Self {
        let mut faces = Faces::new(Face {
            family: Some(family.into()),
            size: Some(FaceSize::Px(size)),
            weight: Some(400),
            slant: Some(Slant::Normal),
            foreground: fg(0x1f2328),
            background: None,
            underline: Some(false),
            strikethrough: Some(false),
        });
        let color = |c: u32| Face { foreground: fg(c), ..Default::default() };
        let bold = |c: u32| Face { foreground: fg(c), weight: Some(700), ..Default::default() };
        let italic = |c: u32| Face { foreground: fg(c), slant: Some(Slant::Italic), ..Default::default() };
        let heading = |scale: f32| Face {
            foreground: fg(0x0b3d91),
            weight: Some(700),
            size: Some(FaceSize::Scale(scale)),
            ..Default::default()
        };
        let mono_face = |c: u32| Face { family: Some(mono.into()), foreground: fg(c), ..Default::default() };

        // UI faces used by Rust code (file browser, pickers).
        faces.define("directory", bold(0x0550ae));
        faces.define("symlink", color(0x8250df));
        faces.define("executable", color(0x116329));
        faces.define("dimmed", color(0x6e7781));
        faces.define("header", Face { weight: Some(700), foreground: fg(0x57606a), ..Default::default() });
        faces.define("marked", Face { foreground: fg(0xbc4c00), weight: Some(700), ..Default::default() });
        faces.define("match", Face { foreground: fg(0x0969da), weight: Some(700), ..Default::default() });

        let scope_table: Vec<(&str, Face)> = vec![
            ("attribute", color(0x953800)),
            ("comment", italic(0x6e7781)),
            ("constant", color(0x0550ae)),
            ("constant.numeric", color(0x0550ae)),
            ("constant.character.escape", color(0x116329)),
            ("constructor", color(0x953800)),
            ("function", color(0x8250df)),
            ("function.macro", color(0x0550ae)),
            ("keyword", color(0xcf222e)),
            ("label", color(0x953800)),
            ("namespace", color(0x953800)),
            ("operator", color(0xcf222e)),
            ("punctuation", color(0x57606a)),
            ("special", color(0x0550ae)),
            ("string", color(0x0a3069)),
            ("string.special", color(0x0a3069)),
            ("tag", color(0x116329)),
            ("type", color(0x953800)),
            ("type.builtin", color(0xcf222e)),
            ("variable.builtin", color(0x0550ae)),
            ("variable.other.member", color(0x0550ae)),
            ("variable.parameter", color(0x24292f)),
            ("markup.heading.1", heading(1.6)),
            ("markup.heading.2", heading(1.4)),
            ("markup.heading.3", heading(1.25)),
            ("markup.heading.4", heading(1.15)),
            ("markup.heading.5", heading(1.05)),
            ("markup.heading.6", heading(1.0)),
            ("markup.heading.marker", color(0x8c959f)),
            ("markup.heading", heading(1.0)),
            ("markup.bold", Face { weight: Some(700), ..Default::default() }),
            ("markup.italic", Face { slant: Some(Slant::Italic), ..Default::default() }),
            ("markup.strikethrough", Face { strikethrough: Some(true), ..Default::default() }),
            ("markup.link.url", Face { foreground: fg(0x0969da), underline: Some(true), ..Default::default() }),
            ("markup.link.text", color(0x0969da)),
            ("markup.link.label", color(0x0969da)),
            ("markup.link", color(0x0969da)),
            ("markup.quote", italic(0x57606a)),
            ("markup.list", color(0xcf222e)),
            ("markup.raw", mono_face(0x953800)),
            ("diff.plus", color(0x116329)),
            ("diff.minus", color(0xcf222e)),
            ("diff.delta", color(0x953800)),
        ];
        let mut scopes = Vec::new();
        let mut scope_faces = Vec::new();
        for (name, face) in scope_table {
            scope_faces.push(faces.define(name, face));
            scopes.push(name.to_string());
        }
        Theme {
            faces,
            scopes,
            scope_faces,
            background: Rgba(0xfcfcfaff),
            selection: Rgba(0x2f81f740),
            cursor: Rgba(0x0b5cd5ff),
            scrollbar: Rgba(0x00000030),
        }
    }

    /// Changes whenever a face definition changes.
    pub fn key(&self) -> u64 {
        self.faces.generation()
    }
}
