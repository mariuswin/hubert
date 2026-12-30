//! The custom GPUI element that paints an [`Editor`].
//!
//! Prepaint lays out only the visible lines (reusing cached shapes) and
//! computes selection, cursor and scrollbar geometry; paint draws the cached
//! shaped pieces. Cursor blink and selection changes therefore repaint
//! without reshaping.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    App, Bounds, ContentMask, Corners, CursorStyle, Element, ElementId, ElementInputHandler, Entity, GlobalElementId,
    Hitbox, HitboxBehavior, Hsla, InspectorElementId, LayoutId, Pixels, RenderImage, ShapedLine, SharedString, Style,
    TextAlign, TextRun, Window, fill, point, px, relative, size,
};

use crate::editor::{Editor, FrameSample};
use crate::gpui_shaper::{GpuiShaper, MarkupContext, hsla};
use crate::layout::{LineLayout, PieceKind};

pub const SCROLLBAR_WIDTH: f32 = 10.0;

pub struct EditorElement {
    pub editor: Entity<Editor>,
}

pub struct Prepainted {
    hitbox: Hitbox,
    text_origin: gpui::Point<Pixels>,
    lines: Vec<(f32, Arc<LineLayout<ShapedLine>>)>,
    rects: Vec<(Bounds<Pixels>, Hsla)>,
    cursors: Vec<Bounds<Pixels>>,
    /// The agent's cursor, in its own colour, shown also without focus.
    agent_cursor: Option<Bounds<Pixels>>,
    agent_cursor_color: Hsla,
    /// Flash jump labels: the box and the shaped letter in it.
    labels: Vec<(Bounds<Pixels>, ShapedLine)>,
    thumb: Option<Bounds<Pixels>>,
    background: Option<Hsla>,
    cursor_color: Hsla,
    scrollbar_color: Hsla,
    show_cursor: bool,
    /// Images of the objects on the visible lines.
    images: HashMap<u64, Arc<RenderImage>>,
    layout_us: u32,
    shaped: u32,
    started: Instant,
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepainted;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepainted {
        let started = Instant::now();
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.editor.update(cx, |ed, cx| {
            if let Some(mut driver) = ed.driver.take() {
                let sample = ed.last_sample.take();
                if driver(ed, sample, window, cx) {
                    ed.driver = Some(driver);
                    window.request_animation_frame();
                }
            }
            let t0 = Instant::now();
            let pad = f32::from(ed.style.padding);
            let bar = if ed.show_scrollbar { SCROLLBAR_WIDTH } else { 0.0 };
            let avail = (f32::from(bounds.size.width) - 2.0 * pad - bar).max(1.0);
            let style_key = ed.theme.key() ^ ((f32::from(ed.style.font_size).to_bits() as u64) << 32);
            // A measure: a column of N characters, centred.
            let text_w = match ed.measure {
                Some(n) => (n as f32 * zero_width(ed, style_key, window)).min(avail),
                None => avail,
            };
            let left = pad + ((avail - text_w) / 2.0).max(0.0);
            let text_origin = point(bounds.origin.x + px(left), bounds.origin.y + px(pad * 0.5));
            let text_h = (f32::from(bounds.size.height) - pad * 0.5).max(1.0);
            ed.text_bounds = Some(Bounds::new(text_origin, size(px(text_w), px(text_h))));
            let row_height = ed.style.row_height();
            let wrap = ed.soft_wrap.then_some(text_w);
            let rope = ed.buffer.text().clone();
            let tab = ed.style.tab_width();
            let misses = ed.view.cache.misses;
            ed.mark_proposals();
            // Rendered markup: regions once per version, cursors this frame.
            if let Some((_, syntax)) = &ed.markup {
                let version = ed.buffer.version();
                if ed.regions.as_ref().is_none_or(|(v, _)| *v != version) {
                    ed.regions = Some((version, Arc::new(crate::markup::scan(&rope, *syntax))));
                }
            }
            let mut cursors: Vec<usize> = ed.buffer.selection().iter().map(|r| r.head).collect();
            cursors.sort_unstable();
            let base_dir = ed.buffer.path().and_then(|p| p.parent()).map(|p| p.to_path_buf());
            let math_color = ed.theme.faces.default_face().foreground.unwrap_or(hubert_core::style::Rgba(0x000000ff));
            let scale = window.scale_factor();
            {
                let mut shaper = GpuiShaper::new(window.text_system(), &mut ed.table, &ed.buffer, &ed.theme.faces, tab);
                if let (Some((rules, _)), Some((_, regions))) = (&ed.markup, &ed.regions) {
                    shaper.markup = Some(MarkupContext {
                        rules,
                        regions,
                        cursors: &cursors,
                        objects: ed.objects.as_ref(),
                        base_dir: base_dir.as_deref(),
                        math_size: f32::from(ed.style.font_size),
                        math_color,
                        scale,
                        measure: text_w,
                    });
                }
                ed.view.configure(&rope, row_height, wrap, style_key, text_h);
                if ed.autoscroll {
                    ed.autoscroll = false;
                    let head = ed.buffer.selection().primary().head;
                    ed.view.autoscroll(&rope, head, &mut shaper);
                }
                ed.view.layout_viewport(&rope, &mut shaper);
            }
            ed.request_highlights();
            let shaped = (ed.view.cache.misses - misses) as u32;

            let lines: Vec<_> = ed.view.visible().iter().map(|v| (v.y, v.layout.clone())).collect();
            let mut images = HashMap::new();
            if let Some(store) = &ed.objects {
                for l in lines.iter().flat_map(|(_, l)| std::iter::once(&**l).chain(l.notes.iter().map(|n| &n.layout)))
                {
                    let ids = l
                        .pieces
                        .iter()
                        .filter_map(|p| match p.kind {
                            PieceKind::Object { id, .. } => Some(id),
                            PieceKind::Text(_) => None,
                        })
                        .chain(l.blocks.iter().map(|b| b.id));
                    for id in ids {
                        if let Some(img) = store.image(id) {
                            images.insert(id, img);
                        }
                    }
                }
            }

            // Selections (and the IME composition underline).
            let mut rects = Vec::new();
            let nl_width = f32::from(ed.style.font_size) * 0.35;
            for r in ed.buffer.selection().iter().filter(|r| !r.is_empty()) {
                selection_rects(ed, &rope, r.from(), r.to(), text_origin, nl_width, None, &mut rects);
            }
            if let Some(m) = ed.marked.clone() {
                selection_rects(ed, &rope, m.start, m.end, text_origin, 0.0, Some(2.0), &mut rects);
            }

            let mut cursors = Vec::new();
            for r in ed.buffer.selection().iter() {
                if let Some((x, y, h)) = ed.view.cursor_point(&rope, r.head) {
                    cursors.push(Bounds::new(
                        point(text_origin.x + px(x - 1.0), text_origin.y + px(y)),
                        size(px(2.), px(h)),
                    ));
                }
            }

            let agent_cursor = ed.buffer.agent_cursor().and_then(|pos| {
                let (x, y, h) = ed.view.cursor_point(&rope, pos)?;
                Some(Bounds::new(point(text_origin.x + px(x - 1.0), text_origin.y + px(y)), size(px(2.), px(h))))
            });

            // Flash jump labels, in the cursor's colour, over the character
            // after each match.
            let mut labels = Vec::new();
            if let Some(f) = &ed.flash {
                let base = ed.table.get(0);
                let (font, font_size) = (base.font.clone(), base.size);
                let ink = hsla(ed.theme.background);
                for &(_, at, label) in &f.labels {
                    let Some((x, y, h)) = ed.view.cursor_point(&rope, at) else { continue };
                    let text = SharedString::from(label.to_string());
                    let run = TextRun {
                        len: text.len(),
                        font: font.clone(),
                        color: ink,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line = window.text_system().shape_line(text, font_size, &[run], None);
                    let w = f32::from(line.width) + 4.0;
                    let at = point(text_origin.x + px(x), text_origin.y + px(y));
                    labels.push((Bounds::new(at, size(px(w), px(h))), line));
                }
            }

            // Scrollbar thumb from the height index.
            let range = ed.view.scroll_range();
            let thumb = (range > 0.0 && ed.show_scrollbar).then(|| {
                let track_h = f32::from(bounds.size.height);
                let total = range + text_h as f64;
                let thumb_h = ((text_h as f64 / total) * track_h as f64).max(24.0) as f32;
                let frac = (ed.view.scroll_y() / range).clamp(0.0, 1.0) as f32;
                Bounds::new(
                    point(bounds.right() - px(SCROLLBAR_WIDTH), bounds.top() + px(frac * (track_h - thumb_h))),
                    size(px(SCROLLBAR_WIDTH - 2.0), px(thumb_h)),
                )
            });
            ed.scrollbar_track = Some(Bounds::new(
                point(bounds.right() - px(SCROLLBAR_WIDTH), bounds.top()),
                size(px(SCROLLBAR_WIDTH), bounds.size.height),
            ));

            Prepainted {
                hitbox,
                text_origin,
                lines,
                rects,
                cursors,
                agent_cursor,
                agent_cursor_color: hsla(ed.theme.agent_cursor),
                labels,
                thumb,
                background: ed.paint_background.then(|| hsla(ed.theme.background)),
                cursor_color: hsla(ed.theme.cursor),
                scrollbar_color: hsla(ed.theme.scrollbar),
                show_cursor: ed.cursor_visible && ed.focus_handle_ref().is_focused(window),
                images,
                layout_us: t0.elapsed().as_micros() as u32,
                shaped,
                started,
            }
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        p: &mut Prepainted,
        window: &mut Window,
        cx: &mut App,
    ) {
        let t0 = Instant::now();
        let focus = self.editor.read(cx).focus_handle_ref().clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.editor.clone()), cx);
        window.set_cursor_style(CursorStyle::IBeam, &p.hitbox);
        if let Some(bg) = p.background {
            window.paint_quad(fill(bounds, bg));
        }
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (y, layout) in &p.lines {
                paint_backgrounds(layout, p.text_origin, *y, window, cx);
            }
            for (r, color) in &p.rects {
                window.paint_quad(fill(*r, *color));
            }
            for (y, layout) in &p.lines {
                paint_line(layout, p.text_origin, *y, &p.images, bounds, window, cx);
            }
            if let Some(c) = p.agent_cursor {
                window.paint_quad(fill(c, p.agent_cursor_color));
            }
            if p.show_cursor {
                for c in &p.cursors {
                    window.paint_quad(fill(*c, p.cursor_color));
                }
            }
            for (b, line) in &p.labels {
                window.paint_quad(fill(*b, p.cursor_color).corner_radii(px(2.)));
                let _ = line.paint(
                    point(b.origin.x + px(2.0), b.origin.y),
                    b.size.height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
            if let Some(t) = p.thumb {
                window.paint_quad(fill(t, p.scrollbar_color).corner_radii(px(4.)));
            }
        });
        let paint_us = t0.elapsed().as_micros() as u32;
        let lines = p.lines.len() as u32;
        let (layout_us, shaped) = (p.layout_us, p.shaped);
        let _ = p.started;
        self.editor.update(cx, |ed, _| {
            ed.last_sample = Some(FrameSample { layout_us, paint_us, lines, shaped });
        });
    }
}

/// The backgrounds of a line's text with its top at `y`, and of its notes'.
fn paint_backgrounds(
    layout: &LineLayout<ShapedLine>,
    origin: gpui::Point<Pixels>,
    y: f32,
    window: &mut Window,
    cx: &mut App,
) {
    for piece in &layout.pieces {
        let Some(line) = piece.text() else { continue };
        let row = layout.rows[piece.row];
        let at = point(origin.x + px(piece.x), origin.y + px(y + row.y));
        let _ = line.paint_background(at, px(row.height), TextAlign::Left, None, window, cx);
    }
    for n in &layout.notes {
        paint_backgrounds(&n.layout, origin, y + n.top, window, cx);
    }
}

/// A line with its top at `y`: text, objects, notes, rules and pictures.
fn paint_line(
    layout: &LineLayout<ShapedLine>,
    text_origin: gpui::Point<Pixels>,
    y: f32,
    images: &HashMap<u64, Arc<RenderImage>>,
    clip: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    for piece in &layout.pieces {
        let row = layout.rows[piece.row];
        let baseline = text_origin.y + px(y + row.y + row.baseline);
        match &piece.kind {
            PieceKind::Text(line) => {
                // Every piece's baseline sits on the row's baseline.
                let (ascent, descent) = (line.ascent, line.descent);
                let origin = point(text_origin.x + px(piece.x), baseline - ascent);
                let _ = line.paint(origin, ascent + descent, TextAlign::Left, None, window, cx);
            }
            &PieceKind::Object { id, width, height } => {
                let origin = point(text_origin.x + px(piece.x), baseline - px(piece.ascent));
                paint_object(images, id, Bounds::new(origin, size(px(width), px(height))), clip, window);
            }
        }
    }
    for n in &layout.notes {
        paint_line(&n.layout, text_origin, y + n.top, images, clip, window, cx);
    }
    for s in &layout.strokes {
        let edge = if s.bottom { layout.height() - s.thickness } else { 0.0 };
        let at = point(text_origin.x + px(s.x), text_origin.y + px(y + edge));
        let quad = Bounds::new(at, size(px(s.width), px(s.thickness)));
        window.paint_quad(fill(quad, hsla(hubert_core::style::Rgba(s.color))));
    }
    for b in &layout.blocks {
        let origin = point(text_origin.x + px(b.x), text_origin.y + px(y + b.y));
        paint_object(images, b.id, Bounds::new(origin, size(px(b.width), px(b.height))), clip, window);
    }
}

/// Paints object `id` into `at`, clipped to `clip`; nothing if its image
/// is not ready.
fn paint_object(
    images: &HashMap<u64, Arc<RenderImage>>,
    id: u64,
    at: Bounds<Pixels>,
    clip: Bounds<Pixels>,
    window: &mut Window,
) {
    if let Some(img) = images.get(&id) {
        let _ = window.paint_image(clip, at, Corners::default(), img.clone(), 0, false);
    }
}

/// Rectangles covering chars `from..to` on the visible lines. With
/// `underline`, draws a bar of that thickness at the row bottom instead.
#[allow(clippy::too_many_arguments)]
fn selection_rects(
    ed: &Editor,
    rope: &hubert_core::Rope,
    from: usize,
    to: usize,
    origin: gpui::Point<Pixels>,
    nl_width: f32,
    underline: Option<f32>,
    out: &mut Vec<(Bounds<Pixels>, Hsla)>,
) {
    let color = if underline.is_some() {
        hsla(ed.theme.faces.default_face().foreground.unwrap_or(hubert_core::style::Rgba(0x000000ff)))
    } else {
        hsla(ed.theme.selection)
    };
    for v in ed.view.visible() {
        let line_chars = v.text.chars().count();
        let line_end = v.char_start + line_chars;
        if to < v.char_start || from > line_end {
            continue;
        }
        let bf = crate::view::char_to_byte_clamped(&v.text, from.saturating_sub(v.char_start));
        let bt =
            if to > line_end { v.text.len() } else { crate::view::char_to_byte_clamped(&v.text, to - v.char_start) };
        let continues = to > line_end && v.line + 1 < rope.len_lines();
        let rows = v.layout.rows.len();
        for (i, row) in v.layout.rows.iter().enumerate() {
            let a = bf.max(row.start);
            let b = bt.min(row.end);
            let last = i + 1 == rows;
            let extra = if last && continues { nl_width } else { 0.0 };
            if a > b || (a == b && extra == 0.0) {
                continue;
            }
            let x1 = v.layout.x_of_byte(a) - row.x_start + row.x;
            let x2 = v.layout.x_of_byte(b) - row.x_start + row.x + extra;
            let top = v.y + row.y;
            let (y, h) = match underline {
                Some(t) => (top + row.height - t, t),
                None => (top, row.height),
            };
            out.push((Bounds::new(point(origin.x + px(x1), origin.y + px(y)), size(px(x2 - x1), px(h))), color));
        }
    }
}

/// Width of "0" in the editor's default face (the CSS `ch` unit), cached
/// per style key.
fn zero_width(ed: &mut Editor, style_key: u64, window: &mut Window) -> f32 {
    if let Some((k, w)) = ed.zero_width
        && k == style_key
    {
        return w;
    }
    ed.table.sync(&ed.theme.faces);
    let s = ed.table.get(0);
    let ts = window.text_system();
    let fallback = f32::from(s.size) * 0.5;
    let w = ts.advance(ts.resolve_font(&s.font), s.size, '0').map_or(fallback, |a| f32::from(a.width));
    ed.zero_width = Some((style_key, w));
    w
}
