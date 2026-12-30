//! Pictures and formulas rendered to pixels, for Hubert's object
//! workers.
//!
//! Everything here runs on a worker thread and returns straight-alpha
//! RGBA pixels; nothing knows about GPUI.

mod math;
mod picture;
pub mod viewer;

pub use math::formula;
pub use picture::picture;

/// Pixels: `width` x `height`, straight-alpha RGBA, and for objects that
/// sit in a line the baseline in pixels from the top.
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub baseline: Option<f32>,
}
