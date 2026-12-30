//! The image viewer: one picture in the window, next to text and folders.
//!
//! The fast part is here: decoding in the background, drawing, zooming and
//! moving with the mouse, and keeping the pictures before and after ready.
//! What the keys do is Scheme (`scheme/hubert/images.scm`), through the
//! `image` requests and the `image-state` query of the workspace.
//!
//! Lengths called `device` are pixels of the screen. A zoom of 1 shows one
//! pixel of the picture on one of the screen.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, Corners, EventEmitter, FocusHandle, Focusable, MouseButton, MouseDownEvent, MouseMoveEvent,
    PinchEvent, Pixels, Point, RenderImage, ScrollDelta, ScrollEvent, Task, Window, canvas, div, point, prelude::*, px,
    size,
};
use hubert_guile::Value;
use hubert_media::viewer as media;
use hubert_render::gpui_shaper::hsla;
use hubert_render::objects::bgra_image;

use crate::workspace::CurrentTheme;

/// Bytes of decoded pictures kept: the one you see and its neighbours.
const CACHE: usize = 700 << 20;
/// The largest zoom.
const MAX_ZOOM: f32 = 64.;
/// Lines of a mouse wheel to a factor of e.
const WHEEL: f32 = 5.;
/// The window's size has to rest this long before pictures are fitted anew.
const RESIZE_REST: Duration = Duration::from_millis(150);

pub enum ViewerEvent {
    Message(String),
    /// Another picture is shown.
    Shown(PathBuf),
}

struct Tile {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    image: Arc<RenderImage>,
}

struct Level {
    width: f32,
    tiles: Vec<Tile>,
}

/// A decoded picture, ready for the GPU.
struct Picture {
    width: u32,
    height: u32,
    fit: Option<(u32, u32, Arc<RenderImage>)>,
    levels: Vec<Level>,
    frames: Vec<(Arc<RenderImage>, Duration)>,
    vector: bool,
    /// The window it was fitted into.
    window: (u32, u32),
    bytes: usize,
    took: Duration,
    stamp: Option<Stamp>,
}

type Stamp = (std::time::SystemTime, u64);

fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

fn decode(path: &Path, window: (u32, u32), scale: f32, zoom: Option<f32>) -> Result<Picture, String> {
    let started = Instant::now();
    let stamp = stamp(path);
    let p = media::load(path, window, scale, zoom)?;
    let mut bytes = 0;
    let mut image = |r: media::Raster| {
        bytes += r.bgra.len();
        bgra_image(r.width, r.height, r.bgra).ok_or("empty picture".to_string())
    };
    let fit = match p.fit {
        Some(r) => Some((r.width, r.height, image(r)?)),
        None => None,
    };
    let mut levels = Vec::new();
    for l in p.levels {
        let mut tiles = Vec::new();
        for t in l.tiles {
            let (x, y, width, height) = (t.x as f32, t.y as f32, t.raster.width as f32, t.raster.height as f32);
            tiles.push(Tile { x, y, width, height, image: image(t.raster)? });
        }
        levels.push(Level { width: l.width as f32, tiles });
    }
    let mut frames = Vec::new();
    for (r, delay) in p.frames {
        frames.push((image(r)?, delay));
    }
    Ok(Picture {
        width: p.width,
        height: p.height,
        fit,
        levels,
        frames,
        vector: p.vector,
        window,
        bytes,
        took: started.elapsed(),
        stamp,
    })
}

/// Which part of a picture is seen, and how large.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Camera {
    /// `None`: all of it, as large as the window lets it.
    zoom: Option<f32>,
    /// The point of the picture in the middle of the window.
    center: (f32, f32),
}

impl Camera {
    fn new() -> Self {
        Camera { zoom: None, center: (0., 0.) }
    }

    fn scale(&self, picture: (f32, f32), window: (f32, f32), vector: bool) -> f32 {
        self.zoom.unwrap_or_else(|| {
            let s = (window.0 / picture.0).min(window.1 / picture.1);
            if vector { s } else { s.min(1.) }
        })
    }

    /// Where the picture's corner is in the window (device), with nothing
    /// empty at a side the picture could fill.
    fn origin(&self, picture: (f32, f32), window: (f32, f32), scale: f32) -> (f32, f32) {
        let along = |picture: f32, window: f32, center: f32| {
            let shown = picture * scale;
            if shown <= window {
                (window - shown) / 2.
            } else {
                (window / 2. - center * scale).clamp(window - shown, 0.)
            }
        };
        (along(picture.0, window.0, self.center.0), along(picture.1, window.1, self.center.1))
    }

    /// The centre that is really shown (`center` may ask for a place at
    /// the picture's edge).
    fn settle(&mut self, picture: (f32, f32), window: (f32, f32), scale: f32) {
        let o = self.origin(picture, window, scale);
        self.center = ((window.0 / 2. - o.0) / scale, (window.1 / 2. - o.1) / scale);
    }

    /// Zooms to `to`, keeping the point at `at` (device) where it is.
    fn zoom_to(&mut self, to: f32, at: (f32, f32), picture: (f32, f32), window: (f32, f32), vector: bool) {
        let from = self.scale(picture, window, vector);
        let fit = Camera::new().scale(picture, window, vector);
        let to = to.clamp(fit.min(0.05), MAX_ZOOM);
        let o = self.origin(picture, window, from);
        let under = ((at.0 - o.0) / from, (at.1 - o.1) / from);
        self.zoom = Some(to);
        self.center = (under.0 + (window.0 / 2. - at.0) / to, under.1 + (window.1 / 2. - at.1) / to);
        self.settle(picture, window, to);
    }

    fn pan(&mut self, by: (f32, f32), picture: (f32, f32), window: (f32, f32), vector: bool) {
        let scale = self.scale(picture, window, vector);
        self.settle(picture, window, scale);
        self.center = (self.center.0 - by.0 / scale, self.center.1 - by.1 / scale);
        self.settle(picture, window, scale);
    }
}

pub struct Viewer {
    path: PathBuf,
    /// The pictures of the folder, in the file browser's order.
    list: Vec<PathBuf>,
    camera: Camera,
    cache: HashMap<PathBuf, Arc<Picture>>,
    loading: HashMap<PathBuf, Task<()>>,
    /// Why the current picture cannot be shown.
    failed: Option<String>,
    /// What is drawn: the current picture, or the one before until that is
    /// decoded.
    shown: Option<(PathBuf, Arc<Picture>)>,
    /// The window (device) and its pixels per logical pixel.
    window: (u32, u32),
    scale: f32,
    /// Where it is in the window (logical).
    origin: Point<Pixels>,
    forward: bool,
    drag: Option<Point<Pixels>>,
    frame: usize,
    _animation: Option<Task<()>>,
    _resize: Option<Task<()>>,
    /// An SVG being drawn at another size.
    _redraw: Option<Task<()>>,
    focus: FocusHandle,
}

impl EventEmitter<ViewerEvent> for Viewer {}

impl Focusable for Viewer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Viewer {
    pub fn new(path: PathBuf, list: Vec<PathBuf>, cx: &mut Context<Self>) -> Self {
        Viewer {
            path,
            list,
            camera: Camera::new(),
            cache: HashMap::new(),
            loading: HashMap::new(),
            failed: None,
            shown: None,
            window: (0, 0),
            scale: 1.,
            origin: Point::default(),
            forward: true,
            drag: None,
            frame: 0,
            _animation: None,
            _resize: None,
            _redraw: None,
            focus: cx.focus_handle(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Its place among the folder's pictures, from 0, and their number.
    pub fn place(&self) -> (usize, usize) {
        (self.index(), self.list.len())
    }

    fn index(&self) -> usize {
        self.list.iter().position(|p| *p == self.path).unwrap_or(0)
    }

    /// The picture's size, once it is decoded.
    pub fn dimensions(&self) -> Option<(u32, u32)> {
        self.current().map(|p| (p.width, p.height))
    }

    pub fn zoom_percent(&self) -> Option<u32> {
        let p = self.current()?;
        Some((self.camera.scale(p.own(), self.window(), p.vector) * 100.).round() as u32)
    }

    fn current(&self) -> Option<&Arc<Picture>> {
        self.cache.get(&self.path)
    }

    fn window(&self) -> (f32, f32) {
        (self.window.0 as f32, self.window.1 as f32)
    }

    /// Shows `path`; `list` are the pictures around it.
    pub fn show(&mut self, path: PathBuf, list: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.list = list;
        let from = self.index();
        if path != self.path {
            self.path = path;
            self.forward = self.index() >= from;
            self.camera = Camera::new();
        }
        self.failed = None;
        self.update_shown(cx);
        self.load_around(cx);
        cx.emit(ViewerEvent::Shown(self.path.clone()));
        cx.notify();
    }

    /// The picture `by` places on (stops at the ends).
    pub fn step(&mut self, by: i64, cx: &mut Context<Self>) {
        let last = self.list.len().saturating_sub(1) as i64;
        let to = (self.index() as i64).saturating_add(by).clamp(0, last) as usize;
        if to == self.index() {
            cx.emit(ViewerEvent::Message(if by < 0 { "The first picture" } else { "The last picture" }.into()));
        } else {
            self.show(self.list[to].clone(), self.list.clone(), cx);
        }
    }

    /// The folder's pictures are `list` now: another one if this one is
    /// gone, false if none is left.
    pub fn refresh(&mut self, list: Vec<PathBuf>, cx: &mut Context<Self>) -> bool {
        let at = self.index();
        self.cache.retain(|p, _| list.contains(p));
        if list.contains(&self.path) {
            self.list = list;
            self.load_around(cx);
            cx.notify();
        } else if let Some(p) = list.get(at.min(list.len().saturating_sub(1))) {
            let p = p.clone();
            self.show(p, list, cx);
        } else {
            return false;
        }
        true
    }

    /// Decodes it again if the file changed.
    pub fn check_disk(&mut self, cx: &mut Context<Self>) {
        let now = stamp(&self.path);
        if now.is_some() && self.current().is_some_and(|p| p.stamp != now) {
            self.load(self.path.clone(), None, cx);
        }
    }

    // ----- decoding ----------------------------------------------------------------

    fn load(&mut self, path: PathBuf, zoom: Option<f32>, cx: &mut Context<Self>) {
        let (window, scale) = (self.window, self.scale);
        let job = cx.background_spawn({
            let path = path.clone();
            async move { decode(&path, window, scale, zoom) }
        });
        let task = cx.spawn({
            let path = path.clone();
            async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |v, cx| v.loaded(path, result, cx));
            }
        });
        if zoom.is_some() {
            self._redraw = Some(task);
        } else {
            self.loading.insert(path, task);
        }
    }

    fn loaded(&mut self, path: PathBuf, result: Result<Picture, String>, cx: &mut Context<Self>) {
        self.loading.remove(&path);
        match result {
            Ok(p) => {
                let took = p.took;
                let first = self.shown.as_ref().is_none_or(|(p, _)| *p != path);
                self.cache.insert(path.clone(), Arc::new(p));
                if path == self.path {
                    self.failed = None;
                    self.update_shown(cx);
                    if first {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        cx.emit(ViewerEvent::Message(format!("Opened {name} ({:.0} ms)", took.as_secs_f64() * 1e3)));
                    }
                }
                self.forget();
            }
            Err(e) if path == self.path => {
                self.shown = None;
                self._animation = None;
                self.failed = Some(e);
            }
            // A neighbour says so when you get there.
            Err(_) => {}
        }
        if path == self.path {
            self.load_around(cx);
        }
        cx.notify();
    }

    /// The current picture first, then the next one in the direction you
    /// are going, then the one behind.
    fn load_around(&mut self, cx: &mut Context<Self>) {
        if self.window.0 == 0 {
            return;
        }
        let at = self.index();
        let next = self.list.get(at + 1).cloned();
        let previous = at.checked_sub(1).and_then(|i| self.list.get(i).cloned());
        let (ahead, behind) = if self.forward { (next, previous) } else { (previous, next) };
        let near: Vec<PathBuf> = [Some(self.path.clone()), ahead, behind].into_iter().flatten().collect();
        // What you went past and is not decoded yet need not be.
        self.loading.retain(|p, _| near.contains(p));
        let window = self.window;
        for path in near {
            let have = self.cache.get(&path).is_some_and(|p| p.window == window);
            if !have && !self.loading.contains_key(&path) && !(path == self.path && self.failed.is_some()) {
                let current = path == self.path;
                self.load(path, None, cx);
                if current && self.current().is_none() {
                    return; // all threads for this one
                }
            }
        }
    }

    /// Drops the pictures farthest away until the rest fits the cache.
    fn forget(&mut self) {
        let place: HashMap<&PathBuf, usize> = self.list.iter().enumerate().map(|(i, p)| (p, i)).collect();
        let at = self.index();
        let mut kept: Vec<(usize, PathBuf, usize)> = self
            .cache
            .iter()
            .map(|(p, pic)| (place.get(p).map_or(usize::MAX, |i| i.abs_diff(at)), p.clone(), pic.bytes))
            .collect();
        kept.sort();
        let mut total = 0;
        for (distance, path, bytes) in kept {
            total += bytes;
            if distance > 0 && (total > CACHE || distance > 8) {
                self.cache.remove(&path);
            }
        }
    }

    fn update_shown(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.current().cloned() else { return };
        if self.camera.zoom.is_none() {
            self.camera.center = (p.width as f32 / 2., p.height as f32 / 2.);
        }
        if self.shown.as_ref().is_some_and(|(_, old)| Arc::ptr_eq(old, &p)) {
            return;
        }
        self.frame = 0;
        self._animation = (p.frames.len() > 1).then(|| {
            let p = p.clone();
            cx.spawn(async move |this, cx| {
                for n in (0..p.frames.len()).cycle() {
                    if this
                        .update(cx, |v: &mut Viewer, cx| {
                            v.frame = n;
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                    cx.background_executor().timer(p.frames[n].1).await;
                }
            })
        });
        self.shown = Some((self.path.clone(), p));
    }

    // ----- zoom and place -----------------------------------------------------------

    fn change(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Camera, (f32, f32), (f32, f32), bool)) {
        let Some(p) = self.current().cloned() else { return };
        let window = self.window();
        f(&mut self.camera, p.own(), window, p.vector);
        if p.vector {
            self.redraw_vector(&p, cx);
        }
        cx.notify();
    }

    /// An SVG larger than it was drawn: draws it again at that size.
    fn redraw_vector(&mut self, p: &Picture, cx: &mut Context<Self>) {
        let wanted = self.camera.scale(p.own(), self.window(), true);
        let drawn = p.levels.first().map_or(1., |l| l.width) / p.width as f32;
        if wanted > drawn * 1.01 && (p.width.max(p.height) as f32) * drawn < 8191. {
            self.load(self.path.clone(), Some(wanted), cx);
        }
    }

    /// Zooms by `factor` around the middle, or `at` (in the window).
    pub fn zoom_by(&mut self, factor: f32, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let at = at.map(|p| self.device(p));
        self.change(cx, |c, picture, window, vector| {
            let to = c.scale(picture, window, vector) * factor;
            c.zoom_to(to, at.unwrap_or((window.0 / 2., window.1 / 2.)), picture, window, vector);
        });
    }

    /// Shows it at `zoom`, or fitted into the window.
    pub fn zoom_to(&mut self, zoom: Option<f32>, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let at = at.map(|p| self.device(p));
        self.change(cx, |c, picture, window, vector| match zoom {
            Some(z) => c.zoom_to(z, at.unwrap_or((window.0 / 2., window.1 / 2.)), picture, window, vector),
            None => *c = Camera { zoom: None, center: (picture.0 / 2., picture.1 / 2.) },
        });
    }

    /// Fitted if it is not, else one to one.
    pub fn toggle_zoom(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let to = if self.camera.zoom.is_none() { Some(1.) } else { None };
        self.zoom_to(to, at, cx);
    }

    /// Moves the picture by parts of the window.
    pub fn pan(&mut self, right: f32, down: f32, cx: &mut Context<Self>) {
        let w = self.window();
        self.pan_device((-right * w.0, -down * w.1), cx);
    }

    fn pan_device(&mut self, by: (f32, f32), cx: &mut Context<Self>) {
        self.change(cx, |c, picture, window, vector| c.pan(by, picture, window, vector));
    }

    fn device(&self, p: Point<Pixels>) -> (f32, f32) {
        (f32::from(p.x - self.origin.x) * self.scale, f32::from(p.y - self.origin.y) * self.scale)
    }

    fn wheel(&mut self, ev: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        match ev.delta {
            ScrollDelta::Lines(d) => self.zoom_by((d.y / WHEEL).exp(), Some(ev.position), cx),
            // A touchpad: two fingers move it, with Ctrl they zoom.
            ScrollDelta::Pixels(d) if ev.modifiers.control => {
                self.zoom_by((f32::from(d.y) / 200.).exp(), Some(ev.position), cx)
            }
            ScrollDelta::Pixels(d) => {
                self.pan_device((f32::from(d.x) * self.scale, f32::from(d.y) * self.scale), cx);
            }
        }
    }

    fn mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if ev.click_count == 2 {
            self.drag = None;
            self.toggle_zoom(Some(ev.position), cx);
        } else {
            self.drag = Some(ev.position);
        }
    }

    fn mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if ev.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
        } else if let Some(from) = self.drag.replace(ev.position) {
            let by = ev.position - from;
            self.pan_device((f32::from(by.x) * self.scale, f32::from(by.y) * self.scale), cx);
        }
    }

    /// Where it is drawn, told before every frame.
    fn placed(&mut self, bounds: Bounds<Pixels>, scale: f32, cx: &mut Context<Self>) {
        self.origin = bounds.origin;
        let device = |p: Pixels| ((f32::from(p) * scale).round() as u32).max(1);
        let window = (device(bounds.size.width), device(bounds.size.height));
        if (window, scale) == (self.window, self.scale) {
            return;
        }
        let first = self.window.0 == 0;
        self.window = window;
        self.scale = scale;
        if first {
            self.load_around(cx);
            return;
        }
        // The levels stand in until the size rests.
        self._resize = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESIZE_REST).await;
            let _ = this.update(cx, |v: &mut Viewer, cx| {
                v.loading.clear();
                v.load_around(cx);
            });
        }));
    }

    /// Everything Scheme needs (`image-state`).
    pub fn state(&self) -> Value {
        let pair = |k: &str, v: Value| Value::List(vec![Value::sym(k), v]);
        let (at, count) = self.place();
        let or_false = |v: Option<u32>| v.map_or(Value::Bool(false), |v| Value::Int(v as i64));
        Value::List(vec![
            pair("path", Value::Str(self.path.display().to_string())),
            pair("index", Value::Int(at as i64)),
            pair("count", Value::Int(count as i64)),
            pair("width", or_false(self.dimensions().map(|d| d.0))),
            pair("height", or_false(self.dimensions().map(|d| d.1))),
            pair("zoom", or_false(self.zoom_percent())),
            pair("fitted", Value::Bool(self.camera.zoom.is_none())),
        ])
    }
}

impl Picture {
    fn own(&self) -> (f32, f32) {
        (self.width as f32, self.height as f32)
    }

    /// The images to draw for `camera` in a window at `at` (logical).
    fn paint(&self, camera: &Camera, frame: usize, bounds: Bounds<Pixels>, scale: f32, window: &mut Window) {
        let device = (f32::from(bounds.size.width) * scale, f32::from(bounds.size.height) * scale);
        let zoom = camera.scale(self.own(), device, self.vector);
        let (x, y) = camera.origin(self.own(), device, zoom);
        // On whole pixels, so that a pixel of the picture is one of the
        // screen's when it should be.
        let (x, y) = (x.round(), y.round());
        let mut draw = |x: f32, y: f32, w: f32, h: f32, image: &Arc<RenderImage>| {
            let to =
                Bounds::new(bounds.origin + point(px(x / scale), px(y / scale)), size(px(w / scale), px(h / scale)));
            // Only what is seen goes to the GPU.
            if to.intersects(&bounds) {
                let _ = window.paint_image(to, to, Corners::default(), image.clone(), 0, false);
            }
        };
        let (w, h) = ((self.width as f32 * zoom).round(), (self.height as f32 * zoom).round());
        if let Some((image, _)) = self.frames.get(frame) {
            draw(x, y, w, h, image);
            return;
        }
        if let Some((fw, fh, image)) = &self.fit
            && (*fw as f32 - w).abs() < 1.5
            && (*fh as f32 - h).abs() < 1.5
        {
            draw(x, y, *fw as f32, *fh as f32, image);
            return;
        }
        let Some(level) = self.levels.iter().rev().find(|l| l.width >= w * 0.99).or(self.levels.first()) else {
            return;
        };
        let s = w / level.width;
        for t in &level.tiles {
            // Both sides of a seam round alike.
            let (left, top) = ((t.x * s).round(), (t.y * s).round());
            let (right, bottom) = (((t.x + t.width) * s).round(), ((t.y + t.height) * s).round());
            draw(x + left, y + top, right - left, bottom - top, &t.image);
        }
    }
}

impl Render for Viewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let shown = self.shown.clone();
        // The picture before stays as it was until the new one is there.
        let camera = match &shown {
            Some((p, _)) if *p == self.path => self.camera,
            _ => Camera::new(),
        };
        let frame = self.frame;
        div()
            .key_context("Image")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .on_scroll(cx.listener(Self::wheel))
            .on_pinch(cx.listener(|v, ev: &PinchEvent, _, cx| v.zoom_by(1. + ev.delta, Some(ev.position), cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let scale = window.scale_factor();
                        entity.update(cx, |v, cx| v.placed(bounds, scale, cx));
                    },
                    move |bounds, _, window, _| {
                        if let Some((_, p)) = shown {
                            p.paint(&camera, frame, bounds, window.scale_factor(), window);
                        }
                    },
                )
                .size_full(),
            )
            .children(self.failed.clone().map(|e| {
                let ui = cx.try_global::<CurrentTheme>().map(|t| t.0.ui).unwrap_or_default();
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_4()
                    .text_color(hsla(ui.dimmed))
                    .child(e)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHOTO: (f32, f32) = (6000., 4000.);
    const WINDOW: (f32, f32) = (1500., 1000.);

    #[test]
    fn fits_and_centres() {
        let c = Camera::new();
        assert_eq!(c.scale(PHOTO, WINDOW, false), 0.25);
        assert_eq!(c.scale((30., 20.), WINDOW, false), 1.);
        assert_eq!(c.scale((30., 20.), WINDOW, true), 50.);
        assert_eq!(c.origin((30., 20.), WINDOW, 1.), (735., 490.));
    }

    #[test]
    fn zooming_keeps_what_is_under_the_pointer() {
        let mut c = Camera { zoom: None, center: (3000., 2000.) };
        let at = (1200., 300.);
        let under = |c: &Camera| {
            let s = c.scale(PHOTO, WINDOW, false);
            let o = c.origin(PHOTO, WINDOW, s);
            ((at.0 - o.0) / s, (at.1 - o.1) / s)
        };
        let before = under(&c);
        for z in [0.5, 2., 1.] {
            c.zoom_to(z, at, PHOTO, WINDOW, false);
            let now = under(&c);
            assert!((now.0 - before.0).abs() < 0.1 && (now.1 - before.1).abs() < 0.1, "{z}: {now:?} {before:?}");
        }
        c.zoom_to(1000., at, PHOTO, WINDOW, false);
        assert_eq!(c.zoom, Some(MAX_ZOOM));
    }

    #[test]
    fn moving_stops_at_the_edges() {
        let mut c = Camera { zoom: Some(1.), center: (3000., 2000.) };
        c.pan((1e6, 0.), PHOTO, WINDOW, false);
        assert_eq!(c.origin(PHOTO, WINDOW, 1.), (0., -1500.));
        // One step back moves at once.
        c.pan((-10., 0.), PHOTO, WINDOW, false);
        assert_eq!(c.origin(PHOTO, WINDOW, 1.).0, -10.);
        // Where all of it is seen, nothing moves.
        let mut c = Camera { zoom: Some(0.1), center: (3000., 2000.) };
        c.pan((100., 100.), PHOTO, WINDOW, false);
        assert_eq!(c.origin(PHOTO, WINDOW, 0.1), (450., 300.));
    }
}
