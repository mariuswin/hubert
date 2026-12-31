//! The built-in theme: named faces for the UI and for tree-sitter scopes,
//! and the colours of the window chrome (pickers, status line, dialogs).
//!
//! Faces are plain data from `hubert_core::style`. The face names and the
//! scope list are fixed here; colour schemes come from Scheme
//! (`scheme/hubert/themes.scm`) and are laid over this base with
//! [`Theme::apply`], which keeps every face id, so highlights already
//! computed stay valid. Scope names follow helix's highlight captures
//! (`keyword`, `function.builtin`, `markup.heading.1`, …); a capture uses
//! the face of its longest matching scope prefix.

use hubert_core::style::{Face, FaceId, FaceSize, Faces, Palette, Rgba, Slant};

/// Colours of everything around the text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiColors {
    /// Pickers and dialogs.
    pub panel: Rgba,
    pub panel_text: Rgba,
    pub border: Rgba,
    /// The selected picker entry.
    pub selected: Rgba,
    /// Prompt labels.
    pub title: Rgba,
    /// Details, group titles, hints.
    pub dimmed: Rgba,
    /// Matched characters, focused buttons.
    pub accent: Rgba,
    pub warning: Rgba,
    pub status: Rgba,
    pub status_text: Rgba,
    pub status_border: Rgba,
    /// Laid over the editor behind floating pickers and dialogs.
    pub overlay: Rgba,
}

impl Default for UiColors {
    fn default() -> Self {
        UiColors {
            panel: Rgba(0xf6f8faff),
            panel_text: Rgba(0x1f2328ff),
            border: Rgba(0xd0d7deff),
            selected: Rgba(0xdbe9ffff),
            title: Rgba(0x57606aff),
            dimmed: Rgba(0x6e7781ff),
            accent: Rgba(0x0969daff),
            warning: Rgba(0xbc4c00ff),
            status: Rgba(0xeeeeebff),
            status_text: Rgba(0x444444ff),
            status_border: Rgba(0xddddddff),
            overlay: Rgba(0x00000020),
        }
    }
}

#[derive(Clone)]
pub struct Theme {
    /// The colour scheme's name ("light" for the built-in base).
    pub name: String,
    pub faces: Faces,
    /// Scope names handed to the syntax worker, in highlight-index order.
    pub scopes: Vec<String>,
    /// Face for each entry of `scopes`.
    pub scope_faces: Vec<FaceId>,
    pub background: Rgba,
    pub selection: Rgba,
    pub cursor: Rgba,
    /// The agent's cursor: where it reads or writes.
    pub agent_cursor: Rgba,
    pub scrollbar: Rgba,
    pub ui: UiColors,
    /// The text and code font families it was built with.
    pub families: [String; 2],
}

/// Parses "#rrggbb" or "#rrggbbaa".
pub fn parse_color(s: &str) -> Option<Rgba> {
    let h = s.strip_prefix('#')?;
    let v = u32::from_str_radix(h, 16).ok()?;
    match h.len() {
        6 => Some(Rgba((v << 8) | 0xff)),
        8 => Some(Rgba(v)),
        _ => None,
    }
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
        faces.define("match", Face { foreground: fg(0x0969da), weight: Some(700), ..Default::default() });
        // What a language server underlines.
        faces.define("diagnostic.error", color(0xcf222e));
        faces.define("diagnostic.warning", color(0xbc4c00));
        faces.define("diagnostic.info", color(0x0969da));
        faces.define("diagnostic.hint", color(0x6e7781));
        // A proposal waiting for an answer, and the text it replaces (shown
        // below it).
        faces.define("proposal", Face { background: Some(Rgba(0x2da44e33)), ..Default::default() });
        faces
            .define("proposal.old", Face { foreground: fg(0xcf222e), strikethrough: Some(true), ..Default::default() });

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
            // A table's source while the cursor is in it: columns line up.
            ("markup.code", Face { family: Some(mono.into()), ..Default::default() }),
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
        let mut theme = Theme {
            name: "light".into(),
            faces,
            scopes,
            scope_faces,
            background: Rgba(0xfcfcfaff),
            selection: Rgba(0x2f81f740),
            cursor: Rgba(0x0b5cd5ff),
            agent_cursor: Rgba(0xd9480fff),
            scrollbar: Rgba(0x00000030),
            ui: UiColors::default(),
            families: [family.to_string(), mono.to_string()],
        };
        theme.set_palette();
        theme
    }

    /// The same theme with the code font for all text (a shell page: its
    /// columns line up).
    pub fn in_code_font(&self) -> Self {
        let mut t = self.clone();
        if let Some(code) = t.faces.id("markup.code") {
            let default = t.faces.default_face().merged(t.faces.get(code));
            t.faces.define("default", default);
        }
        t
    }

    /// The terminal colours, from the faces of the colour scheme: red is
    /// the red of a diff, blue that of constants. A scheme can set each as
    /// a face, `ansi.red` or `ansi.bright-red`.
    fn set_palette(&mut self) {
        let ink = self.faces.default_face().foreground.unwrap_or(Rgba(0x000000ff));
        let light = |c: Rgba| c.0.to_be_bytes()[..3].iter().map(|&v| v as u32).sum::<u32>();
        let dark_page = light(self.background) < light(ink);
        let (black, white) = if dark_page { (self.ui.border, ink) } else { (ink, self.ui.border) };
        let from = |name: &str| self.faces.id(name).and_then(|id| self.faces.get(id).foreground);
        let table = [
            ("black", None, black),
            ("red", Some("diff.minus"), Rgba(0xcf222eff)),
            ("green", Some("diff.plus"), Rgba(0x116329ff)),
            ("yellow", Some("type"), Rgba(0x7d4e00ff)),
            ("blue", Some("constant"), Rgba(0x0550aeff)),
            ("magenta", Some("function"), Rgba(0x8250dfff)),
            ("cyan", Some("string"), Rgba(0x0a3069ff)),
            ("white", None, white),
        ];
        let mut colors = [ink; 16];
        for (i, (name, face, fallback)) in table.into_iter().enumerate() {
            let plain = face.and_then(from).unwrap_or(fallback);
            colors[i] = from(&format!("ansi.{name}")).unwrap_or(plain);
            let bright = match name {
                "black" => self.ui.dimmed,
                "white" if !dark_page => self.background,
                _ => colors[i],
            };
            colors[i + 8] = from(&format!("ansi.bright-{name}")).unwrap_or(bright);
        }
        self.faces.set_palette(Palette { colors, background: self.background });
    }

    /// Lays a colour scheme over this theme. `colors` sets the editor and
    /// chrome colours by name (`background`, `foreground`, `selection`,
    /// `cursor`, `agent-cursor`, `scrollbar`, `panel`, …); `faces` merges each face over
    /// the face of that name (attributes left unset are kept). Returns the
    /// colour names it did not know.
    pub fn apply(&mut self, name: &str, colors: &[(String, Rgba)], faces: &[(String, Face)]) -> Vec<String> {
        self.name = name.to_string();
        let mut unknown = Vec::new();
        for (k, c) in colors {
            let c = *c;
            let ui = &mut self.ui;
            match k.as_str() {
                "background" => self.background = c,
                "foreground" => {
                    let mut d = self.faces.default_face().clone();
                    d.foreground = Some(c);
                    self.faces.define("default", d);
                }
                "selection" => self.selection = c,
                "cursor" => self.cursor = c,
                "agent-cursor" => self.agent_cursor = c,
                "scrollbar" => self.scrollbar = c,
                "panel" => ui.panel = c,
                "panel-text" => ui.panel_text = c,
                "border" => ui.border = c,
                "selected" => ui.selected = c,
                "title" => ui.title = c,
                "dimmed" => ui.dimmed = c,
                "accent" => ui.accent = c,
                "warning" => ui.warning = c,
                "status" => ui.status = c,
                "status-text" => ui.status_text = c,
                "status-border" => ui.status_border = c,
                "overlay" => ui.overlay = c,
                _ => unknown.push(k.clone()),
            }
        }
        for (n, over) in faces {
            let base = self.faces.id(n).map(|id| self.faces.get(id).clone()).unwrap_or_default();
            let mut face = base.merged(over);
            if over.size.is_some() {
                face.size = over.size; // a scheme's size replaces, not scales, the base's
            }
            self.faces.define(n, face);
        }
        self.set_palette();
        unknown
    }

    /// Changes whenever a face definition changes.
    pub fn key(&self) -> u64 {
        self.faces.generation()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_keeps_face_ids_and_changes_colours() {
        let base = Theme::light("Sans", "Mono", 16.0);
        let mut t = base.clone();
        let kw = t.faces.id("keyword").unwrap();
        let comment_slant = t.faces.get(t.faces.id("comment").unwrap()).slant;
        let unknown = t.apply(
            "dark",
            &[("background".into(), parse_color("#0d1117").unwrap()), ("nonsense".into(), Rgba(0))],
            &[("keyword".into(), Face { foreground: parse_color("#ff7b72"), ..Default::default() })],
        );
        assert_eq!(unknown, vec!["nonsense".to_string()]);
        assert_eq!(t.faces.id("keyword"), Some(kw));
        assert_eq!(t.faces.get(kw).foreground, Some(Rgba(0xff7b72ff)));
        // Attributes the scheme leaves unset are kept.
        assert_eq!(t.faces.get(t.faces.id("comment").unwrap()).slant, comment_slant);
        assert_eq!(t.background, Rgba(0x0d1117ff));
        assert_ne!(t.key(), base.key(), "layout caches must see a new generation");
        assert_eq!(parse_color("#11223344"), Some(Rgba(0x11223344)));
        assert_eq!(parse_color("112233"), None);
    }
}
