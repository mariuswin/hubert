//! Picture files: PNG, JPEG, GIF (first frame), WebP, BMP and SVG.

use std::path::Path;

use crate::Pixels;

/// Pictures larger than this (device pixels, either side) are scaled down.
const MAX_SIDE: u32 = 2400;

/// Decodes the picture at `path`. SVG is drawn at its natural size times
/// `scale`; other formats are decoded at their own size, scaled down to
/// fit [`MAX_SIDE`]. Its logical size is its pixel size over `scale`.
pub fn picture(path: &Path, scale: f32) -> Result<Pixels, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let is_svg = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    if is_svg {
        return svg(&bytes, scale).map_err(|e| format!("{}: {e}", path.display()));
    }
    let img = image::load_from_memory(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    // A picture's pixels are its logical size at scale 1: on a HiDPI screen
    // it shows at the same size as on a normal one.
    let img = img.resize(
        ((img.width() as f32 * scale) as u32).clamp(1, MAX_SIDE),
        ((img.height() as f32 * scale) as u32).clamp(1, MAX_SIDE),
        image::imageops::FilterType::Triangle,
    );
    let rgba = img.into_rgba8();
    Ok(Pixels { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw(), baseline: None })
}

fn svg(bytes: &[u8], scale: f32) -> Result<Pixels, String> {
    use resvg::{tiny_skia, usvg};
    let mut opts = usvg::Options::default();
    opts.fontdb_mut().load_system_fonts();
    let tree = usvg::Tree::from_data(bytes, &opts).map_err(|e| e.to_string())?;
    let size = tree.size();
    let s = scale.min(MAX_SIDE as f32 / size.width().max(size.height()).max(1.0));
    let (w, h) = (((size.width() * s).ceil() as u32).max(1), ((size.height() * s).ceil() as u32).max(1));
    let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or("empty picture")?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(s, s), &mut pixmap.as_mut());
    Ok(Pixels { width: w, height: h, rgba: demultiply(pixmap), baseline: None })
}

/// tiny-skia's premultiplied pixels to straight alpha.
pub(crate) fn demultiply(pixmap: resvg::tiny_skia::Pixmap) -> Vec<u8> {
    pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_png_and_svg_at_scale() {
        let dir = std::env::temp_dir().join(format!("hubert-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.png");
        image::RgbaImage::from_pixel(10, 4, image::Rgba([255, 0, 0, 255])).save(&png).unwrap();
        let p = picture(&png, 2.0).unwrap();
        assert_eq!((p.width, p.height), (20, 8));
        assert_eq!(&p.rgba[..4], &[255, 0, 0, 255]);
        let svg = dir.join("b.svg");
        std::fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="10"><rect width="30" height="10" fill="blue"/></svg>"#).unwrap();
        let p = picture(&svg, 1.0).unwrap();
        assert_eq!((p.width, p.height), (30, 10));
        assert_eq!(&p.rgba[..4], &[0, 0, 255, 255]);
        assert!(picture(&dir.join("missing.png"), 1.0).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
