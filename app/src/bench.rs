//! Scroll benchmark: `hubert --bench-scroll FILE`.
//!
//! Drives the editor once per frame through three phases and reports, per
//! phase, the editor element's CPU time per frame (viewport layout plus
//! paint) and the interval between presented frames:
//!
//! - `smooth`: 30 px per frame, like fast wheel or touchpad scrolling;
//!   most lines come from the shape cache.
//! - `page`: one full viewport per frame; every visible line is new and
//!   must be shaped (worst case for continuous scrolling).
//! - `jump`: a random position in the file every frame (scrollbar drags);
//!   all lines new, height index lookups across the whole file.
//!
//! The frame budget at 120 Hz is 8.33 ms.

use std::path::PathBuf;
use std::time::Instant;

use gpui::{App, Window};
use hubert_render::editor::{Editor, FrameDriver, FrameSample};

#[derive(Clone, Copy)]
enum Kind {
    Smooth(f32),
    Page,
    Jump,
}

struct Phase {
    name: &'static str,
    kind: Kind,
    frames: usize,
}

#[derive(Default)]
struct Collected {
    cpu_ms: Vec<f64>,
    layout_ms: Vec<f64>,
    paint_ms: Vec<f64>,
    interval_ms: Vec<f64>,
    lines: Vec<u32>,
    shaped: Vec<u32>,
}

pub struct ScrollBench {
    phases: Vec<Phase>,
    phase: usize,
    frame: usize,
    warmup: usize,
    last_frame: Option<Instant>,
    current: Collected,
    report: String,
    out: Option<PathBuf>,
    seed: u64,
    file_lines: usize,
}

impl ScrollBench {
    pub fn new(out: Option<PathBuf>, frames_scale: f32) -> Self {
        let n = |f: f32| ((f * frames_scale) as usize).max(10);
        Self {
            phases: vec![
                Phase { name: "smooth (30 px/frame)", kind: Kind::Smooth(30.0), frames: n(600.0) },
                Phase { name: "page (1 viewport/frame)", kind: Kind::Page, frames: n(300.0) },
                Phase { name: "jump (random position/frame)", kind: Kind::Jump, frames: n(300.0) },
            ],
            phase: 0,
            frame: 0,
            warmup: 30,
            last_frame: None,
            current: Collected::default(),
            report: String::new(),
            out,
            seed: 0x853C_49E6_748F_EA9B,
            file_lines: 0,
        }
    }

    pub fn into_driver(mut self) -> FrameDriver {
        Box::new(move |ed: &mut Editor, sample: Option<FrameSample>, window: &mut Window, cx: &mut App| {
            self.step(ed, sample, window, cx)
        })
    }

    fn rand(&mut self) -> f64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed >> 11) as f64 / (1u64 << 53) as f64
    }

    fn step(&mut self, ed: &mut Editor, sample: Option<FrameSample>, window: &mut Window, cx: &mut App) -> bool {
        let now = Instant::now();
        let interval = self.last_frame.map(|t| now.duration_since(t).as_secs_f64() * 1e3);
        self.last_frame = Some(now);

        if self.report.is_empty() {
            let vp = window.viewport_size();
            self.file_lines = ed.buffer.text().len_lines();
            self.report = format!(
                "Hubert scroll benchmark\nfile: {} ({} lines)\nwindow: {:.0}x{:.0} logical px, scale {}, {:.0}x{:.0} device px, active: {} (GPUI frame throttling off)\nfont: {} {} px, soft wrap {}\nbudget at 120 Hz: 8.33 ms\n\n",
                ed.buffer.path().map_or("-".into(), |p| p.display().to_string()),
                self.file_lines,
                f32::from(vp.width),
                f32::from(vp.height),
                window.scale_factor(),
                f32::from(vp.width) * window.scale_factor(),
                f32::from(vp.height) * window.scale_factor(),
                window.is_window_active(),
                ed.theme.faces.default_face().family.as_deref().unwrap_or("?"),
                f32::from(ed.style.font_size),
                if ed.soft_wrap { "on" } else { "off" },
            );
        }

        if self.warmup > 0 {
            self.warmup -= 1;
            return true;
        }
        if let (Some(s), Some(iv)) = (sample, interval)
            && self.frame > 0
        {
            let c = &mut self.current;
            c.layout_ms.push(s.layout_us as f64 / 1e3);
            c.paint_ms.push(s.paint_us as f64 / 1e3);
            c.cpu_ms.push((s.layout_us + s.paint_us) as f64 / 1e3);
            c.interval_ms.push(iv);
            c.lines.push(s.lines);
            c.shaped.push(s.shaped);
        }

        if self.frame >= self.phases[self.phase].frames {
            self.finish_phase();
            self.phase += 1;
            self.frame = 0;
            if self.phase == self.phases.len() {
                print!("{}", self.report);
                if let Some(out) = &self.out
                    && let Err(e) = std::fs::write(out, &self.report)
                {
                    eprintln!("cannot write {}: {e}", out.display());
                }
                cx.defer(|cx| cx.quit());
                return false;
            }
            if matches!(self.phases[self.phase].kind, Kind::Smooth(_) | Kind::Page) {
                ed.view.scroll_to_y(0.0);
            }
        }

        match self.phases[self.phase].kind {
            Kind::Smooth(px) => ed.view.scroll_by(px),
            Kind::Page => {
                let h = ed.view.viewport_height();
                ed.view.scroll_by(h);
            }
            Kind::Jump => {
                let y = self.rand() * ed.view.scroll_range();
                ed.view.scroll_to_y(y);
            }
        }
        self.frame += 1;
        true
    }

    fn finish_phase(&mut self) {
        let c = std::mem::take(&mut self.current);
        let name = self.phases[self.phase].name;
        let n = c.cpu_ms.len();
        if n == 0 {
            return;
        }
        let over = c.cpu_ms.iter().filter(|&&t| t > 8.333).count();
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        let mean_iv = mean(&c.interval_ms);
        let avg_u32 = |v: &[u32]| v.iter().map(|&x| x as f64).sum::<f64>() / v.len() as f64;
        self.report += &format!(
            "{name}: {n} frames, {:.0} visible lines/frame, {:.1} lines shaped/frame\n\
             \x20 editor CPU per frame (layout+paint) ms: mean {:.2}  p50 {:.2}  p95 {:.2}  p99 {:.2}  max {:.2}  over 8.33: {over} ({:.1}%)\n\
             \x20   layout ms: mean {:.2}  p99 {:.2}   paint ms: mean {:.2}  p99 {:.2}\n\
             \x20 presented frame interval ms: mean {:.2} ({:.0} fps)  p50 {:.2}  p95 {:.2}  p99 {:.2}  max {:.2}\n\n",
            avg_u32(&c.lines),
            avg_u32(&c.shaped),
            mean(&c.cpu_ms),
            pct(&c.cpu_ms, 50.0),
            pct(&c.cpu_ms, 95.0),
            pct(&c.cpu_ms, 99.0),
            pct(&c.cpu_ms, 100.0),
            100.0 * over as f64 / n as f64,
            mean(&c.layout_ms),
            pct(&c.layout_ms, 99.0),
            mean(&c.paint_ms),
            pct(&c.paint_ms, 99.0),
            mean_iv,
            1000.0 / mean_iv,
            pct(&c.interval_ms, 50.0),
            pct(&c.interval_ms, 95.0),
            pct(&c.interval_ms, 99.0),
            pct(&c.interval_ms, 100.0),
        );
    }
}

fn pct(v: &[f64], p: f64) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let i = ((p / 100.0) * (s.len() - 1) as f64).round() as usize;
    s[i.min(s.len() - 1)]
}
