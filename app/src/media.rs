//! The object renderer: pictures, formulas and tables from `hubert-media`, run on
//! the object store's worker threads.

use std::sync::Arc;

use hubert_render::objects::{ObjectKey, ObjectStore, Rendered, Renderer};

/// The app's object store.
pub fn store() -> ObjectStore {
    let renderer: Renderer = Arc::new(|key: &ObjectKey| {
        let p = match key {
            ObjectKey::Image { path, scale } => hubert_media::picture(path, *scale as f32 / 100.0)?,
            ObjectKey::Math { source, display, latex, size, color, scale } => {
                hubert_media::formula(source, *display, *latex, *size as f32 / 100.0, *color, *scale as f32 / 100.0)?
            }
            ObjectKey::Table { table, size, color, family, scale, width } => {
                let t = hubert_media::Table {
                    rows: &table.rows,
                    align: &table.align,
                    header: table.header,
                    org: table.org,
                };
                hubert_media::table(&t, *size as f32 / 100.0, *color, family, *scale as f32 / 100.0, *width as f32)?
            }
        };
        Ok(Rendered { width: p.width, height: p.height, rgba: p.rgba, baseline: p.baseline })
    });
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4));
    ObjectStore::new(renderer, threads)
}
