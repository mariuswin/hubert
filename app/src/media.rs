//! The object renderer: pictures and formulas from `hubert-media`, run on
//! the object store's worker threads.

use std::sync::Arc;

use hubert_render::objects::{ObjectKey, ObjectStore, Rendered, Renderer};

/// The app's object store.
pub fn store() -> ObjectStore {
    let renderer: Renderer = Arc::new(|key: &ObjectKey| {
        let p = match key {
            ObjectKey::Image { path, scale } => hubert_media::picture(path, *scale as f32 / 100.0)?,
            ObjectKey::Math { .. } => return Err("formulas are not rendered yet".into()),
        };
        Ok(Rendered { width: p.width, height: p.height, rgba: p.rgba, baseline: p.baseline })
    });
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4));
    ObjectStore::new(renderer, threads)
}
