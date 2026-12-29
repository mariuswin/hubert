//! Objects shown in the text: rendered formulas, tables and images.
//!
//! The layout asks the store for an object by key and gets its state at
//! once. A new key is queued for the worker threads, which run the
//! renderer the app installed (Typst for formulas, the image decoder for
//! pictures); until it is ready the text shows its source. When an object
//! finishes, every subscriber is told so the editors repaint. Rendering
//! never waits.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::RenderImage;

/// What to render. Sizes and scales are hundredths, so keys hash.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ObjectKey {
    /// A formula: Typst math, or LaTeX math converted first.
    Math { source: String, display: bool, latex: bool, size: u32, color: u32, scale: u32 },
    /// A picture file.
    Image { path: PathBuf, scale: u32 },
    /// A table, typeset in the text's size, ink colour and font family.
    /// `width`: the most the table may take (px); a wider one wraps.
    Table { table: crate::markup::Table, size: u32, color: u32, family: String, scale: u32, width: u32 },
}

/// A renderer's result: straight-alpha RGBA pixels at device scale, and
/// the baseline in pixels from the top for objects that sit in a line.
pub struct Rendered {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub baseline: Option<f32>,
}

pub type Renderer = Arc<dyn Fn(&ObjectKey) -> Result<Rendered, String> + Send + Sync>;

/// An object's state as the layout sees it; sizes in logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub enum ObjectState {
    Pending,
    Ready { width: f32, height: f32, ascent: f32 },
    Failed(String),
}

struct Entry {
    state: ObjectState,
    image: Option<Arc<RenderImage>>,
}

#[derive(Default)]
struct Inner {
    by_key: HashMap<ObjectKey, u64>,
    entries: HashMap<u64, Entry>,
    next: u64,
    listeners: Vec<UnboundedSender<()>>,
}

/// Shared by every editor of the app; cheap to clone.
#[derive(Clone)]
pub struct ObjectStore {
    inner: Arc<Mutex<Inner>>,
    jobs: mpsc::Sender<(u64, ObjectKey)>,
}

impl ObjectStore {
    pub fn new(renderer: Renderer, threads: usize) -> Self {
        let inner = Arc::new(Mutex::new(Inner { next: 1, ..Default::default() }));
        let (tx, rx) = mpsc::channel::<(u64, ObjectKey)>();
        let rx = Arc::new(Mutex::new(rx));
        for n in 0..threads.max(1) {
            let (rx, inner, renderer) = (rx.clone(), inner.clone(), renderer.clone());
            std::thread::Builder::new()
                .name(format!("hubert-objects-{n}"))
                .spawn(move || {
                    loop {
                        let job = rx.lock().map(|r| r.recv());
                        let Ok(Ok((id, key))) = job else { return };
                        let scale = match &key {
                            ObjectKey::Math { scale, .. }
                            | ObjectKey::Image { scale, .. }
                            | ObjectKey::Table { scale, .. } => *scale as f32 / 100.0,
                        };
                        let result = renderer(&key);
                        let (state, image) = match result {
                            Ok(r) => {
                                let state = ObjectState::Ready {
                                    width: r.width as f32 / scale,
                                    height: r.height as f32 / scale,
                                    ascent: r.baseline.unwrap_or(r.height as f32) / scale,
                                };
                                (state, to_image(r))
                            }
                            Err(e) => (ObjectState::Failed(e), None),
                        };
                        let Ok(mut inner) = inner.lock() else { return };
                        if let Some(e) = inner.entries.get_mut(&id) {
                            e.state = state;
                            e.image = image;
                        }
                        inner.listeners.retain(|l| l.unbounded_send(()).is_ok());
                    }
                })
                .expect("spawn object worker");
        }
        Self { inner, jobs: tx }
    }

    /// The object for `key` and its state; queues it if it is new.
    pub fn get(&self, key: &ObjectKey) -> (u64, ObjectState) {
        let mut inner = self.inner.lock().expect("object store");
        if let Some(&id) = inner.by_key.get(key) {
            return (id, inner.entries[&id].state.clone());
        }
        let id = inner.next;
        inner.next += 1;
        inner.by_key.insert(key.clone(), id);
        inner.entries.insert(id, Entry { state: ObjectState::Pending, image: None });
        let _ = self.jobs.send((id, key.clone()));
        (id, ObjectState::Pending)
    }

    pub fn image(&self, id: u64) -> Option<Arc<RenderImage>> {
        self.inner.lock().ok()?.entries.get(&id)?.image.clone()
    }

    /// A channel that receives a message whenever an object finished.
    pub fn subscribe(&self) -> UnboundedReceiver<()> {
        let (tx, rx) = unbounded();
        if let Ok(mut inner) = self.inner.lock() {
            inner.listeners.push(tx);
        }
        rx
    }

    /// Forgets every object (pictures changed on disk); they render again
    /// when next shown.
    pub fn clear(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.by_key.clear();
            inner.entries.clear();
            inner.listeners.retain(|l| l.unbounded_send(()).is_ok());
        }
    }
}

/// RGBA pixels to the BGRA image GPUI paints.
fn to_image(r: Rendered) -> Option<Arc<RenderImage>> {
    let mut px = r.rgba;
    for p in px.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    let buf = image::RgbaImage::from_raw(r.width, r.height, px)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn objects_render_once_in_the_background() {
        let renderer: Renderer = Arc::new(|key| match key {
            ObjectKey::Image { .. } => Ok(Rendered { width: 4, height: 2, rgba: vec![255; 32], baseline: None }),
            ObjectKey::Math { .. } | ObjectKey::Table { .. } => Err("bad formula".into()),
        });
        let store = ObjectStore::new(renderer, 1);
        let mut done = store.subscribe();
        let img = ObjectKey::Image { path: "a.png".into(), scale: 200 };
        let (id, state) = store.get(&img);
        assert_eq!(state, ObjectState::Pending);
        futures::executor::block_on(futures::StreamExt::next(&mut done));
        assert_eq!(store.get(&img), (id, ObjectState::Ready { width: 2.0, height: 1.0, ascent: 1.0 }));
        assert!(store.image(id).is_some());
        let math =
            ObjectKey::Math { source: "x".into(), display: false, latex: false, size: 1600, color: 0, scale: 100 };
        store.get(&math);
        futures::executor::block_on(futures::StreamExt::next(&mut done));
        assert!(matches!(store.get(&math).1, ObjectState::Failed(_)));
    }
}
