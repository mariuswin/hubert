//! Pictures for the image viewer: decoded once, with every size the
//! viewer draws made here, on a background thread.
//!
//! The GPU samples a texture between neighbouring pixels only, so drawing a
//! large picture small would flicker and lose lines. A picture therefore
//! has levels, each half the size of the one before (the viewer takes the
//! one just larger than what it draws), and one version of exactly the
//! size that fits the window. Large levels are cut into tiles, since a
//! texture has a largest size, and so that only what is visible is sent
//! to the GPU.
//!
//! Pixels are BGRA with straight alpha, as GPUI wants them.

use std::io::Cursor;
use std::path::Path;
use std::time::Duration;

use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader};

/// The sides of a tile, at most.
pub const TILE: u32 = 4096;
/// No smaller level than this is made.
const SMALLEST: u32 = 512;
/// The longest side an SVG is drawn at.
const MAX_VECTOR: f32 = 8192.;
/// Bytes of an animation's frames; the rest is left out.
const MAX_ANIMATION: usize = 400 << 20;

/// `width` x `height` pixels, BGRA.
pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// A piece of a level, at `x`, `y` in it.
pub struct Tile {
    pub x: u32,
    pub y: u32,
    pub raster: Raster,
}

pub struct Level {
    pub width: u32,
    pub height: u32,
    pub tiles: Vec<Tile>,
}

pub struct Picture {
    /// The picture's own size.
    pub width: u32,
    pub height: u32,
    /// Exactly the size asked for, when the picture is larger than that.
    pub fit: Option<Raster>,
    /// From the picture's own size down; at least one. An SVG has one, of
    /// the size it was drawn at.
    pub levels: Vec<Level>,
    /// More than one for an animation, which has one level (its first).
    pub frames: Vec<(Raster, Duration)>,
    /// An SVG: it can be drawn again, sharp at any size.
    pub vector: bool,
}

/// The formats the viewer opens, by file name.
pub fn is_picture(path: &Path) -> bool {
    const EXTENSIONS: &[&str] = &["png", "apng", "jpg", "jpeg", "jpe", "jfif", "gif", "webp", "bmp", "svg"];
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The size of `width` x `height` made to fit `into`; never larger, except
/// for a `vector` picture.
pub fn fitted(width: u32, height: u32, into: (u32, u32), vector: bool) -> (u32, u32) {
    let s = (into.0 as f32 / width.max(1) as f32).min(into.1 as f32 / height.max(1) as f32);
    let s = if vector { s } else { s.min(1.) };
    (((width as f32 * s).round() as u32).max(1), ((height as f32 * s).round() as u32).max(1))
}

/// Decodes the picture at `path` for a window of `window` pixels. An SVG's
/// own size is its size times `scale` (pixels per logical pixel); it is
/// drawn to fit the window, or `zoom` times its own size.
pub fn load(path: &Path, window: (u32, u32), scale: f32, zoom: Option<f32>) -> Result<Picture, String> {
    let named = |e: String| format!("{}: {e}", path.display());
    let bytes = std::fs::read(path).map_err(|e| named(e.to_string()))?;
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg")) {
        return vector(&bytes, window, scale, zoom).map_err(named);
    }
    raster(&bytes, window).map_err(named)
}

fn vector(bytes: &[u8], window: (u32, u32), scale: f32, zoom: Option<f32>) -> Result<Picture, String> {
    use resvg::{tiny_skia, usvg};
    let mut opts = usvg::Options::default();
    opts.fontdb_mut().load_system_fonts();
    let tree = usvg::Tree::from_data(bytes, &opts).map_err(|e| e.to_string())?;
    let size = tree.size();
    let own = (((size.width() * scale).round() as u32).max(1), ((size.height() * scale).round() as u32).max(1));
    let s = match zoom {
        Some(z) => scale * z,
        None => fitted(own.0, own.1, window, true).0 as f32 / size.width(),
    };
    let s = s.min(MAX_VECTOR / size.width().max(size.height()));
    let (w, h) = (((size.width() * s).round() as u32).max(1), ((size.height() * s).round() as u32).max(1));
    let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or("empty picture")?;
    let to = tiny_skia::Transform::from_scale(w as f32 / size.width(), h as f32 / size.height());
    resvg::render(&tree, to, &mut pixmap.as_mut());
    let mut bgra = crate::picture::demultiply(pixmap);
    swap_red_blue(&mut bgra);
    let level = tiled(Raster { width: w, height: h, bgra });
    Ok(Picture { width: own.0, height: own.1, fit: None, levels: vec![level], frames: Vec::new(), vector: true })
}

fn raster(bytes: &[u8], window: (u32, u32)) -> Result<Picture, String> {
    // By content: a wrong extension is common.
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let frames = animation(bytes, reader.format());
    if frames.len() > 1 {
        let (width, height) = (frames[0].0.width, frames[0].0.height);
        return Ok(Picture { width, height, fit: None, levels: Vec::new(), frames, vector: false });
    }
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    // How the camera was held.
    let orientation = decoder.orientation().map_err(|e| e.to_string())?;
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    img.apply_orientation(orientation);

    let own = to_bgra(img);
    let (width, height) = (own.width, own.height);
    let (fw, fh) = fitted(width, height, window, false);
    let mut rasters = vec![own];
    while let Some(last) = rasters.last()
        && last.width.max(last.height) / 2 >= SMALLEST
        && last.width.min(last.height) >= 2
    {
        let next = half(last);
        rasters.push(next);
    }
    // From the smallest level that is still larger.
    let fit = ((fw, fh) != (width, height)).then(|| {
        let from = rasters.iter().rev().find(|r| r.width >= fw && r.height >= fh).unwrap_or(&rasters[0]);
        resized(from, fw, fh)
    });
    let levels = rasters.into_iter().map(tiled).collect();
    Ok(Picture { width, height, fit, levels, frames: Vec::new(), vector: false })
}

/// The frames of an animation; empty or one for everything else, and for
/// what does not decode (the still picture then says why).
fn animation(bytes: &[u8], format: Option<ImageFormat>) -> Vec<(Raster, Duration)> {
    use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
    let data = Cursor::new(bytes);
    let frames = match format {
        Some(ImageFormat::Gif) => GifDecoder::new(data).ok().map(|d| d.into_frames()),
        Some(ImageFormat::WebP) => WebPDecoder::new(data).ok().filter(|d| d.has_animation()).map(|d| d.into_frames()),
        Some(ImageFormat::Png) => PngDecoder::new(data)
            .ok()
            .filter(|d| d.is_apng().unwrap_or(false))
            .and_then(|d| d.apng().ok())
            .map(|d| d.into_frames()),
        _ => None,
    };
    let mut out = Vec::new();
    let mut total = 0;
    for frame in frames.into_iter().flatten() {
        let Ok(frame) = frame else { break };
        let delay = Duration::from(frame.delay());
        // As browsers do: a delay of (almost) none means "not said".
        let delay = if delay < Duration::from_millis(20) { Duration::from_millis(100) } else { delay };
        let buffer = frame.into_buffer();
        let (width, height) = buffer.dimensions();
        let mut bgra = buffer.into_raw();
        swap_red_blue(&mut bgra);
        total += bgra.len();
        if total > MAX_ANIMATION && !out.is_empty() {
            break;
        }
        out.push((Raster { width, height, bgra }, delay));
    }
    out
}

fn swap_red_blue(px: &mut [u8]) {
    for p in px.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
}

fn to_bgra(img: DynamicImage) -> Raster {
    let (width, height) = (img.width(), img.height());
    let bgra = match img {
        // Photos: in one pass.
        DynamicImage::ImageRgb8(rgb) => {
            let rgb = rgb.into_raw();
            let mut out = vec![0; width as usize * height as usize * 4];
            let row = width as usize;
            in_rows(&mut out, row * 4, |y, dst| {
                let src = &rgb[y * row * 3..][..row * 3];
                for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src.as_chunks::<3>().0) {
                    *d = [s[2], s[1], s[0], 255];
                }
            });
            out
        }
        other => {
            let mut px = other.into_rgba8().into_raw();
            swap_red_blue(&mut px);
            px
        }
    };
    Raster { width, height, bgra }
}

/// Fills the rows of `out` (each `row` bytes) on several threads.
fn in_rows(out: &mut [u8], row: usize, fill: impl Fn(usize, &mut [u8]) + Sync) {
    let rows = out.len() / row.max(1);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8).min(rows / 64 + 1);
    let each = rows.div_ceil(threads).max(1);
    std::thread::scope(|s| {
        for (n, part) in out.chunks_mut(each * row).enumerate() {
            let fill = &fill;
            s.spawn(move || {
                for (y, line) in part.chunks_mut(row).enumerate() {
                    fill(n * each + y, line);
                }
            });
        }
    });
}

/// Half the size, each pixel the mean of four, a transparent one without
/// its colour.
fn half(src: &Raster) -> Raster {
    let (width, height) = (src.width / 2, src.height / 2);
    let from = src.width as usize * 4;
    let row = width as usize * 4;
    let mut bgra = vec![0; row * height as usize];
    in_rows(&mut bgra, row, |y, dst| {
        let a = &src.bgra[2 * y * from..][..row * 2];
        let b = &src.bgra[(2 * y + 1) * from..][..row * 2];
        for ((d, a), b) in dst.as_chunks_mut::<4>().0.iter_mut().zip(a.as_chunks::<8>().0).zip(b.as_chunks::<8>().0) {
            let alpha = [a[3], a[7], b[3], b[7]].map(u32::from);
            let sum: u32 = alpha.iter().sum();
            if sum == 4 * 255 {
                for c in 0..3 {
                    d[c] = ((a[c] as u32 + a[c + 4] as u32 + b[c] as u32 + b[c + 4] as u32 + 2) / 4) as u8;
                }
                d[3] = 255;
            } else {
                for c in 0..3 {
                    let weighed = a[c] as u32 * alpha[0]
                        + a[c + 4] as u32 * alpha[1]
                        + b[c] as u32 * alpha[2]
                        + b[c + 4] as u32 * alpha[3];
                    d[c] = (weighed + sum / 2).checked_div(sum).unwrap_or(0) as u8;
                }
                d[3] = ((sum + 2) / 4) as u8;
            }
        }
    });
    Raster { width, height, bgra }
}

/// For each of `to` pixels: the first of the `from` pixels it is made of,
/// and their weights (a tent as wide as the reduction).
fn weights(from: u32, to: u32) -> Vec<(usize, Vec<f32>)> {
    let ratio = from as f32 / to as f32;
    let reach = ratio.max(1.);
    (0..to)
        .map(|i| {
            let middle = (i as f32 + 0.5) * ratio - 0.5;
            let first = (middle - reach).ceil().max(0.) as usize;
            let last = ((middle + reach).floor() as usize).min(from as usize - 1);
            let mut w: Vec<f32> = (first..=last).map(|x| (1. - (x as f32 - middle).abs() / reach).max(0.)).collect();
            let sum: f32 = w.iter().sum();
            w.iter_mut().for_each(|v| *v /= sum);
            (first, w)
        })
        .collect()
}

/// `src` at a smaller size.
fn resized(src: &Raster, width: u32, height: u32) -> Raster {
    let across = weights(src.width, width);
    let down = weights(src.height, height);
    let from = src.width as usize * 4;
    let row = width as usize * 4;
    let mut bgra = vec![0; row * height as usize];
    // A source row, reduced across, colours times alpha.
    let line = |y: usize| -> Vec<[f32; 4]> {
        let px = src.bgra[y * from..][..from].as_chunks::<4>().0;
        across
            .iter()
            .map(|(first, w)| {
                let mut sum = [0f32; 4];
                for (p, w) in px[*first..].iter().zip(w) {
                    let a = p[3] as f32 * w;
                    sum[0] += p[0] as f32 * a;
                    sum[1] += p[1] as f32 * a;
                    sum[2] += p[2] as f32 * a;
                    sum[3] += a;
                }
                sum
            })
            .collect()
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    let each = (height as usize).div_ceil(threads).max(1);
    std::thread::scope(|s| {
        for (n, part) in bgra.chunks_mut(each * row).enumerate() {
            let (down, line) = (&down, &line);
            s.spawn(move || {
                // Rows next to each other share most source rows.
                let mut lines: std::collections::VecDeque<(usize, Vec<[f32; 4]>)> = Default::default();
                for (y, dst) in part.chunks_mut(row).enumerate() {
                    let (first, w) = &down[n * each + y];
                    while lines.front().is_some_and(|(at, _)| at < first) {
                        lines.pop_front();
                    }
                    for at in *first..first + w.len() {
                        if lines.back().is_none_or(|(have, _)| *have < at) {
                            lines.push_back((at, line(at)));
                        }
                    }
                    for (x, d) in dst.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let mut sum = [0f32; 4];
                        for ((_, l), w) in lines.iter().zip(w) {
                            for c in 0..4 {
                                sum[c] += l[x][c] * w;
                            }
                        }
                        if sum[3] > 0. {
                            for c in 0..3 {
                                d[c] = (sum[c] / sum[3]).round() as u8;
                            }
                            d[3] = sum[3].round() as u8;
                        }
                    }
                }
            });
        }
    });
    Raster { width, height, bgra }
}

fn tiled(r: Raster) -> Level {
    let (width, height) = (r.width, r.height);
    if width <= TILE && height <= TILE {
        return Level { width, height, tiles: vec![Tile { x: 0, y: 0, raster: r }] };
    }
    let mut tiles = Vec::new();
    for y in (0..height).step_by(TILE as usize) {
        for x in (0..width).step_by(TILE as usize) {
            let (w, h) = (TILE.min(width - x), TILE.min(height - y));
            let mut bgra = Vec::with_capacity(w as usize * h as usize * 4);
            for line in y..y + h {
                let at = (line as usize * width as usize + x as usize) * 4;
                bgra.extend_from_slice(&r.bgra[at..at + w as usize * 4]);
            }
            tiles.push(Tile { x, y, raster: Raster { width: w, height: h, bgra } });
        }
    }
    Level { width, height, tiles }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("hubert-viewer-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn fits_without_growing() {
        assert_eq!(fitted(6000, 4000, (1500, 1500), false), (1500, 1000));
        assert_eq!(fitted(30, 20, (1500, 1500), false), (30, 20));
        assert_eq!(fitted(30, 20, (1500, 1500), true), (1500, 1000));
        assert_eq!(fitted(10000, 1, (100, 100), false), (100, 1));
    }

    #[test]
    fn a_photo_has_a_fit_and_levels() {
        let dir = folder("levels");
        let path = dir.join("a.png");
        image::RgbImage::from_fn(
            3000,
            1500,
            |x, _| if x < 1500 { image::Rgb([200, 0, 0]) } else { image::Rgb([0, 0, 100]) },
        )
        .save(&path)
        .unwrap();
        let p = load(&path, (900, 900), 1., None).unwrap();
        assert_eq!((p.width, p.height), (3000, 1500));
        assert_eq!(p.levels.iter().map(|l| l.width).collect::<Vec<_>>(), [3000, 1500, 750]);
        let fit = p.fit.unwrap();
        assert_eq!((fit.width, fit.height), (900, 450));
        // Red at the left, blue at the right, as BGRA; flat areas stay flat.
        assert_eq!(&fit.bgra[..4], &[0, 0, 200, 255]);
        assert_eq!(&fit.bgra[fit.bgra.len() - 4..], &[100, 0, 0, 255]);
        assert_eq!(&p.levels[2].tiles[0].raster.bgra[..4], &[0, 0, 200, 255]);
        // Smaller than the window: as it is.
        assert!(load(&path, (4000, 4000), 1., None).unwrap().fit.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_photo_is_turned_as_the_camera_was() {
        use image::ImageEncoder;
        let dir = folder("turned");
        let path = dir.join("a.jpg");
        // Red above blue; EXIF says: turn it by 90 degrees clockwise.
        let img = image::RgbImage::from_fn(40, 80, |_, y| image::Rgb(if y < 40 { [250, 0, 0] } else { [0, 0, 250] }));
        let mut e = image::codecs::jpeg::JpegEncoder::new_with_quality(std::fs::File::create(&path).unwrap(), 95);
        let exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        e.set_exif_metadata(exif.to_vec()).unwrap();
        e.write_image(img.as_raw(), 40, 80, image::ExtendedColorType::Rgb8).unwrap();
        let p = load(&path, (500, 500), 1., None).unwrap();
        assert_eq!((p.width, p.height), (80, 40));
        let px = &p.levels[0].tiles[0].raster.bgra;
        assert!(px[0] > 200 && px[2] < 50, "blue on the left: {:?}", &px[..4]);
        assert!(px[79 * 4 + 2] > 200, "red on the right");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn transparent_pixels_do_not_darken_edges() {
        let mut bgra = vec![0u8; 4 * 4 * 4];
        for y in 0..4 {
            bgra[y * 16..y * 16 + 4].copy_from_slice(&[10, 20, 250, 255]); // the first column
        }
        let r = Raster { width: 4, height: 4, bgra };
        assert_eq!(&half(&r).bgra[..4], &[10, 20, 250, 128]);
        assert_eq!(&resized(&r, 3, 3).bgra[..3], &[10, 20, 250]);
    }

    #[test]
    fn large_levels_are_tiled() {
        let l = tiled(Raster {
            width: TILE + 10,
            height: 3,
            bgra: (0..(TILE + 10) * 3).flat_map(|n| n.to_le_bytes()).collect(),
        });
        assert_eq!(l.tiles.iter().map(|t| (t.x, t.raster.width)).collect::<Vec<_>>(), [(0, TILE), (TILE, 10)]);
        assert_eq!(&l.tiles[1].raster.bgra[..4], &TILE.to_le_bytes());
        assert_eq!(&l.tiles[1].raster.bgra[40..44], &(2 * TILE + 10).to_le_bytes());
    }

    #[test]
    fn animations_and_svg() {
        let dir = folder("kinds");
        let gif = dir.join("a.gif");
        {
            let mut e = image::codecs::gif::GifEncoder::new(std::fs::File::create(&gif).unwrap());
            for c in [0u8, 255] {
                let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([c, c, c, 255]));
                e.encode_frame(image::Frame::from_parts(img, 0, 0, image::Delay::from_numer_denom_ms(50, 1))).unwrap();
            }
        }
        let p = load(&gif, (100, 100), 1., None).unwrap();
        assert_eq!(p.frames.len(), 2);
        assert_eq!(p.frames[0].1, Duration::from_millis(50));
        let svg = dir.join("b.svg");
        std::fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="10"><rect width="30" height="10" fill="blue"/></svg>"#).unwrap();
        let p = load(&svg, (300, 300), 2., None).unwrap();
        assert_eq!((p.width, p.height, p.levels[0].width), (60, 20, 300));
        assert_eq!(&p.levels[0].tiles[0].raster.bgra[..4], &[255, 0, 0, 255]);
        assert_eq!(load(&svg, (300, 300), 2., Some(10.)).unwrap().levels[0].width, 600);
        std::fs::write(dir.join("c.png"), "no picture").unwrap();
        assert!(load(&dir.join("c.png"), (9, 9), 1., None).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `cargo test --release -p hubert-media photo -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement"]
    fn photo_speed() {
        let dir = folder("speed");
        let path = dir.join("a.jpg");
        image::RgbImage::from_fn(6000, 4000, |x, y| {
            let n = (x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503)) >> 27;
            image::Rgb([(x / 24) as u8 ^ n as u8, (y / 16) as u8, ((x + y) / 40) as u8 ^ n as u8])
        })
        .save(&path)
        .unwrap();
        for _ in 0..4 {
            let t = std::time::Instant::now();
            load(&path, (2560, 1440), 1., None).unwrap();
            println!("24 megapixels, decoded with every size: {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
        }
        let bytes = std::fs::read(&path).unwrap();
        let t = std::time::Instant::now();
        let img = image::load_from_memory(&bytes).unwrap();
        println!("  of it decoding: {:.0} ms ({} MB)", t.elapsed().as_secs_f64() * 1e3, bytes.len() >> 20);
        drop(img);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
