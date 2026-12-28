//! Formulas: Typst math rendered by the Typst library, LaTeX converted to
//! Typst first by mitex.
//!
//! Each worker thread keeps its own small Typst world: the standard
//! library, the bundled fonts (New Computer Modern Math, Libertinus) and
//! the mitex definitions. A formula is compiled as a page that fits it
//! exactly, rendered at the screen's scale, and handed back with its
//! baseline so it sits on the text's baseline.

use std::cell::RefCell;

use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::layout::{Frame, FrameItem};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};

use crate::Pixels;
use crate::picture::demultiply;

const MITEX_PRELUDE: &str = include_str!("../../vendor/mitex/specs/prelude.typ");
const MITEX_STANDARD: &str = include_str!("../../vendor/mitex/specs/latex/standard.typ");

pub(crate) struct MathWorld {
    library: LazyHash<Library>,
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
    main: Source,
    files: Vec<Source>,
}

fn file_id(path: &str) -> FileId {
    RootedPath::new(VirtualRoot::Project, VirtualPath::new(path).expect("valid path")).intern()
}

impl MathWorld {
    fn new() -> Self {
        let fonts: Vec<Font> = typst_assets::fonts().flat_map(|d| Font::iter(Bytes::new(d))).collect();
        let book = FontBook::from_fonts(&fonts);
        let files = vec![
            Source::new(file_id("/mitex/specs/prelude.typ"), MITEX_PRELUDE.to_string()),
            Source::new(file_id("/mitex/specs/latex/standard.typ"), MITEX_STANDARD.to_string()),
        ];
        MathWorld {
            library: LazyHash::new(Library::default()),
            book: LazyHash::new(book),
            fonts,
            main: Source::new(file_id("/main.typ"), String::new()),
            files,
        }
    }
}

impl World for MathWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }
    fn book(&self) -> &LazyHash<FontBook> {
        &self.book
    }
    fn main(&self) -> FileId {
        self.main.id()
    }
    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main.id() {
            return Ok(self.main.clone());
        }
        self.files.iter().find(|s| s.id() == id).cloned().ok_or(FileError::AccessDenied)
    }
    fn file(&self, id: FileId) -> FileResult<Bytes> {
        self.source(id).map(|s| Bytes::from_string(s.text().to_string()))
    }
    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.get(index).cloned()
    }
    fn today(&self, _: Option<Duration>) -> Option<Datetime> {
        None
    }
}

thread_local! {
    static WORLD: RefCell<Option<MathWorld>> = const { RefCell::new(None) };
}

/// A Typst string literal holding `s`.
pub(crate) fn typst_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The Typst document for one formula.
fn document(source: &str, display: bool, latex: bool, size: f32, color: u32) -> Result<String, String> {
    let (r, g, b) = (color >> 24, (color >> 16) & 0xff, (color >> 8) & 0xff);
    let mut doc = format!(
        "#set page(width: auto, height: auto, margin: (x: 1pt, y: 1pt), fill: none)\n\
         #set text(size: {size}pt, fill: rgb({r}, {g}, {b}), top-edge: \"bounds\", bottom-edge: \"bounds\")\n"
    );
    if latex {
        let converted = mitex::convert_math(source, None).map_err(|e| format!("LaTeX: {e}"))?;
        doc.push_str("#import \"/mitex/specs/latex/standard.typ\": package as latex-std\n");
        doc.push_str(&format!(
            "#math.equation(block: {display}, eval(\"$\" + {} + \"$\", scope: latex-std.scope))\n",
            typst_string(&converted)
        ));
    } else if display {
        doc.push_str(&format!("$ {source} $\n"));
    } else {
        doc.push_str(&format!("${source}$\n"));
    }
    Ok(doc)
}

/// The baseline of the first line in `frame`, from its top.
pub(crate) fn baseline(frame: &Frame, y: f64) -> Option<f64> {
    for (pos, item) in frame.items() {
        match item {
            FrameItem::Group(g) if g.frame.has_baseline() => {
                return Some(y + pos.y.to_pt() + g.frame.baseline().to_pt());
            }
            FrameItem::Group(g) => {
                if let Some(b) = baseline(&g.frame, y + pos.y.to_pt()) {
                    return Some(b);
                }
            }
            FrameItem::Text(_) => return Some(y + pos.y.to_pt()),
            _ => {}
        }
    }
    None
}

/// Renders a formula `size` pixels tall (the text size) in `color`
/// (0xRRGGBBAA) at `scale` device pixels per pixel. `display` sets it as a
/// block; `latex` converts it from LaTeX first.
pub fn formula(source: &str, display: bool, latex: bool, size: f32, color: u32, scale: f32) -> Result<Pixels, String> {
    render(document(source, display, latex, size, color)?, scale)
}

/// Compiles the Typst document `doc` (a page that fits its content) and
/// renders it at `scale`.
pub(crate) fn render(doc: String, scale: f32) -> Result<Pixels, String> {
    WORLD.with(|w| {
        let mut w = w.borrow_mut();
        let world = w.get_or_insert_with(MathWorld::new);
        world.main = Source::new(world.main.id(), doc);
        let compiled = typst::compile::<typst_layout::PagedDocument>(&*world).output;
        let doc = compiled
            .map_err(|errors| errors.first().map_or_else(|| "Typst error".to_string(), |e| e.message.to_string()))?;
        let page = doc.pages().first().ok_or("empty page")?;
        let opts =
            typst_render::RenderOptions { pixel_per_pt: typst::utils::Scalar::new(scale as f64), render_bleed: false };
        let pixmap = typst_render::render(page, &opts);
        let base = baseline(&page.frame, 0.0).map(|b| (b * scale as f64) as f32);
        Ok(Pixels { width: pixmap.width(), height: pixmap.height(), rgba: demultiply(pixmap), baseline: base })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_typst_and_latex() {
        let t = formula("x^2 + y^2 = z^2", false, false, 20.0, 0x000000ff, 1.0).unwrap();
        assert!(t.width > 50 && t.height > 10, "{}x{}", t.width, t.height);
        let b = t.baseline.unwrap();
        assert!(b > 0.0 && b < t.height as f32);
        assert!(t.rgba.chunks(4).any(|p| p[3] > 0), "some ink");
        let l =
            formula(r"\frac{a}{b} + \sqrt{x} \xrightarrow{f} \mathbb{R}", true, true, 20.0, 0x336699ff, 2.0).unwrap();
        assert!(l.height > t.height, "a fraction at scale 2 is taller");
        assert!(formula("x^", false, false, 20.0, 0, 1.0).is_err());
    }
}
