//! The frame card (F2, `VICTORY_FPS_CARD=1` to show it from the start): the
//! frame rate in large figures, the frame time with its 90th percentile and
//! longest, a graph of the last frames' times, and the card's, submitting
//! thread's and video memory's numbers, in the upper right corner of what is
//! shown. Painted on the CPU ten times a second and copied onto the swap
//! chain's buffer as [`super::panel`] does (an opaque box: no blending).

use std::collections::VecDeque;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_F2;

use super::font::glyph;
use super::panel::{Buffers, COUNTERS, Counters, key_pressed};
use super::{Host, HostList};

/// How often the picture is painted again (the graph moves), and how often
/// its numbers change.
const PAINT_EVERY: Duration = Duration::from_millis(100);
const NUMBERS_EVERY: Duration = Duration::from_millis(500);
/// The frames the 90th percentile and the longest are of.
const RECENT: Duration = Duration::from_secs(2);
/// The frame time the graph marks (30 frames a second).
const TARGET_MS: f64 = 1000.0 / 30.0;

/// Whether it is shown now.
pub(super) fn shown() -> &'static AtomicBool {
    static SHOWN: OnceLock<AtomicBool> = OnceLock::new();
    SHOWN.get_or_init(|| AtomicBool::new(crate::switch::on("VICTORY_FPS_CARD")))
}

type Rgb = [u8; 3];
const BACKGROUND: Rgb = [22, 19, 33];
const GRAPH_BACKGROUND: Rgb = [33, 27, 47];
const EDGE: Rgb = [62, 55, 86];
const GUIDE: Rgb = [78, 70, 104];
const TEAL: Rgb = [94, 214, 205];
const PINK: Rgb = [232, 96, 150];
const GREY: Rgb = [168, 163, 188];
const WHITE: Rgb = [240, 238, 246];
const AMBER: Rgb = [240, 180, 90];

/// The card's layout for a picture that high: `dot` the pixels of a dot of
/// the small letters.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Layout {
    dot: u32,
}

/// Rows of numbers below the graph.
const ROWS: u32 = 5;

impl Layout {
    fn for_height(height: u32) -> Layout {
        Layout { dot: (3 * height / 1440).max(1) }
    }
    fn pad(self) -> u32 {
        4 * self.dot
    }
    fn size(self) -> (u32, u32) {
        (150 * self.dot, self.graph_top() + self.graph_height() + 5 * self.dot + ROWS * self.row() + 2 * self.dot)
    }
    fn big(self) -> u32 {
        3 * self.dot
    }
    fn small(self) -> u32 {
        (2 * self.dot / 3).max(1)
    }
    fn graph_top(self) -> u32 {
        self.pad() + 7 * self.big() + 4 * self.dot
    }
    fn graph_height(self) -> u32 {
        26 * self.dot
    }
    fn row(self) -> u32 {
        12 * self.dot
    }
    /// The graph's inner width in pixels: one frame a column.
    fn graph_width(self) -> u32 {
        let (w, _) = self.size();
        w - 2 * self.pad() - 2
    }
}

/// A picture in sRGB.
struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<Rgb>,
}

impl Canvas {
    fn new((width, height): (u32, u32), fill: Rgb) -> Canvas {
        Canvas { width, height, pixels: vec![fill; (width * height) as usize] }
    }

    fn rect(&mut self, x: u32, y: u32, w: u32, h: u32, colour: Rgb) {
        for yy in y..(y + h).min(self.height) {
            let row = (yy * self.width) as usize;
            for xx in x..(x + w).min(self.width) {
                self.pixels[row + xx as usize] = colour;
            }
        }
    }

    /// `colour` laid over what is there, `alpha` of 255 of it.
    fn blend(&mut self, x: u32, y: u32, colour: Rgb, alpha: u16) {
        if x >= self.width || y >= self.height {
            return;
        }
        let p = &mut self.pixels[(y * self.width + x) as usize];
        for i in 0..3 {
            p[i] = ((u16::from(p[i]) * (255 - alpha) + u16::from(colour[i]) * alpha) / 255) as u8;
        }
    }

    fn outline(&mut self, x: u32, y: u32, w: u32, h: u32, colour: Rgb) {
        self.rect(x, y, w, 1, colour);
        self.rect(x, y + h - 1, w, 1, colour);
        self.rect(x, y, 1, h, colour);
        self.rect(x + w - 1, y, 1, h, colour);
    }

    /// Writes `text` with its upper left corner at `(x, y)`, a dot being
    /// `dot` pixels each way; its width.
    fn text(&mut self, x: u32, y: u32, dot: u32, text: &str, colour: Rgb) -> u32 {
        for (i, c) in text.bytes().enumerate() {
            let left = x + i as u32 * 6 * dot;
            for (row, bits) in glyph(c.to_ascii_uppercase()).iter().enumerate() {
                for column in 0..5 {
                    if (bits >> (4 - column)) & 1 != 0 {
                        self.rect(left + column * dot, y + row as u32 * dot, dot, dot, colour);
                    }
                }
            }
        }
        text_width(text, dot)
    }

    /// As [`Canvas::text`], its right edge at `right`.
    fn text_right(&mut self, right: u32, y: u32, dot: u32, text: &str, colour: Rgb) {
        self.text(right.saturating_sub(text_width(text, dot)), y, dot, text, colour);
    }

    /// The picture as rows of `pitch` bytes in `format`.
    fn encoded(&self, format: DXGI_FORMAT, pitch: usize) -> Option<Vec<u8>> {
        let size = bytes_per_pixel(format)?;
        let mut out = vec![0; pitch * self.height as usize];
        let mut last = ([0u8; 3], [0u8; 8]);
        last.1[..size].copy_from_slice(&encode(format, last.0)?[..size]);
        for y in 0..self.height as usize {
            for x in 0..self.width as usize {
                let p = self.pixels[y * self.width as usize + x];
                if p != last.0 {
                    last = (p, encode(format, p)?);
                }
                let at = y * pitch + x * size;
                out[at..at + size].copy_from_slice(&last.1[..size]);
            }
        }
        Some(out)
    }
}

fn text_width(text: &str, dot: u32) -> u32 {
    (text.len() as u32 * 6).saturating_sub(1) * dot
}

fn bytes_per_pixel(format: DXGI_FORMAT) -> Option<usize> {
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_R10G10B10A2_UNORM => Some(4),
        DXGI_FORMAT_R16G16B16A16_FLOAT => Some(8),
        _ => None,
    }
}

/// An sRGB colour as a pixel of `format` (the half-float one is linear).
fn encode(format: DXGI_FORMAT, [r, g, b]: Rgb) -> Option<[u8; 8]> {
    let mut out = [0u8; 8];
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM => out[..4].copy_from_slice(&[r, g, b, 0xFF]),
        DXGI_FORMAT_B8G8R8A8_UNORM => out[..4].copy_from_slice(&[b, g, r, 0xFF]),
        DXGI_FORMAT_R10G10B10A2_UNORM => {
            let ten = |v: u8| u32::from(v) * 1023 / 255;
            out[..4].copy_from_slice(&(ten(r) | ten(g) << 10 | ten(b) << 20 | 3 << 30).to_le_bytes());
        }
        DXGI_FORMAT_R16G16B16A16_FLOAT => {
            for (i, v) in [r, g, b].into_iter().enumerate() {
                out[i * 2..i * 2 + 2].copy_from_slice(&half(linear(v)).to_le_bytes());
            }
            out[6..8].copy_from_slice(&half(1.0).to_le_bytes());
        }
        _ => return None,
    }
    Some(out)
}

fn linear(v: u8) -> f32 {
    let c = f32::from(v) / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// A half float of `v` in 0..=1 (no infinities or NaNs come here).
fn half(v: f32) -> u16 {
    if v <= 0.0 {
        return 0;
    }
    let bits = v.to_bits();
    let exponent = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    let mantissa = bits & 0x7F_FFFF;
    if exponent <= 0 {
        // Below the smallest normal half: a subnormal one.
        let shift = 14 - exponent;
        if shift > 24 {
            return 0;
        }
        return ((mantissa | 0x80_0000) >> shift) as u16;
    }
    ((exponent as u32) << 10 | mantissa >> 13) as u16
}

/// The numbers shown, as of the last half second.
#[derive(Clone, Default)]
struct Numbers {
    fps: f64,
    ms: f64,
    p90: f64,
    longest: f64,
    gpu_busy_ms: f64,
    submit_ms: f64,
    vram: (f64, f64),
    generated: u32,
    draws: f64,
}

/// The frame card of a presenter.
pub(super) struct FrameCard {
    /// Frame times in milliseconds, the newest last, with when each ended.
    times: VecDeque<(f64, Instant)>,
    last: Option<Instant>,
    since: Instant,
    frames: u32,
    before: Counters,
    numbers: Option<Numbers>,
    painted: Option<Instant>,
    /// The graph's top in milliseconds, eased towards what the frames ask.
    top_ms: f64,
    buffers: Option<Buffers>,
    dirty: bool,
    failed: bool,
}

impl FrameCard {
    pub(super) fn new() -> FrameCard {
        FrameCard {
            times: VecDeque::new(),
            last: None,
            since: Instant::now(),
            frames: 0,
            before: Counters::default(),
            numbers: None,
            painted: None,
            top_ms: 50.0,
            buffers: None,
            dirty: false,
            failed: false,
        }
    }

    /// A frame was presented; `line`: the counters go back to 0 right behind
    /// this call.
    pub(super) fn frame(&mut self, line: bool) {
        static DOWN: AtomicBool = AtomicBool::new(false);
        if key_pressed(VK_F2, &DOWN) {
            shown().fetch_xor(true, Ordering::Relaxed);
        }
        let now = Instant::now();
        if !shown().load(Ordering::Relaxed) {
            self.last = None;
            self.numbers = None;
            self.times.clear();
            return;
        }
        let Some(last) = self.last.replace(now) else {
            // (Shown from here on.)
            (self.since, self.frames, self.before) = (now, 0, Counters::now());
            return;
        };
        self.times.push_back(((now - last).as_secs_f64() * 1e3, now));
        // (Enough for the widest graph.)
        while self.times.len() > 2048 {
            self.times.pop_front();
        }
        self.frames += 1;
        let elapsed = now - self.since;
        if elapsed >= NUMBERS_EVERY || (line && elapsed * 2 >= NUMBERS_EVERY) {
            let frames = f64::from(self.frames.max(1));
            let counters = Counters::now();
            let c = counters.since(self.before, frames);
            self.before = counters;
            self.numbers = super::host().map(|host| self.numbers_now(&c, elapsed.as_secs_f64() * 1e3 / frames, host));
            (self.since, self.frames) = (now, 0);
            self.dirty = true;
        }
        if self.painted.is_none_or(|p| now - p >= PAINT_EVERY) {
            self.dirty = true;
        }
    }

    fn numbers_now(&self, c: &[f64; COUNTERS], ms: f64, host: &Host) -> Numbers {
        let now = Instant::now();
        let mut recent: Vec<f64> = self.times.iter().rev().take_while(|(_, at)| now - *at <= RECENT).map(|(t, _)| *t).collect();
        recent.sort_by(f64::total_cmp);
        let p90 = recent.get((recent.len() * 9 / 10).min(recent.len().saturating_sub(1))).copied().unwrap_or(ms);
        let longest = recent.last().copied().unwrap_or(ms);
        let [budget, used, _, _] = host.video_memory().unwrap_or_default();
        let gb = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
        // As the panel: what the card was idle of a frame, the rest busy.
        let idle = (c[1] / 1e3).min(ms);
        Numbers {
            fps: 1e3 / ms.max(0.001),
            ms,
            p90,
            longest,
            gpu_busy_ms: ms - idle,
            submit_ms: c[0] / 1e3,
            vram: (gb(used), gb(budget)),
            generated: crate::streamline::shown_per_frame(),
            draws: c[10],
        }
    }

    /// Records the copy of the card onto `back`, a buffer of the swap chain
    /// of that size and format in the state to be copied into.
    pub(super) fn draw(&mut self, host: &Host, list: &HostList, back: &ID3D12Resource, (width, height): (u32, u32), format: DXGI_FORMAT) {
        if !shown().load(Ordering::Relaxed) || self.failed {
            return;
        }
        let Some(numbers) = self.numbers.clone() else { return };
        #[cfg(feature = "diagnostics")]
        let _ours = crate::replay::record::unrecorded();
        let layout = Layout::for_height(height);
        let size = layout.size();
        if size.0 + 32 > width || size.1 + 32 > height {
            return;
        }
        if self.buffers.as_ref().is_none_or(|b| b.made_for() != (format, layout.dot, size)) {
            // (What the card may still read stays: a picture's size changes once or twice in a run.)
            std::mem::forget(self.buffers.take());
            self.buffers = Buffers::of_pixels(host, size, format, layout.dot);
            self.failed = self.buffers.is_none() || bytes_per_pixel(format).is_none();
            self.dirty = true;
        }
        let Some(buffers) = &mut self.buffers else { return };
        if std::mem::take(&mut self.dirty) {
            let canvas = paint(layout, &numbers, &self.times, &mut self.top_ms);
            match canvas.encoded(format, buffers.pitch()) {
                Some(picture) => buffers.write_picture(&picture),
                None => {
                    self.failed = true;
                    return;
                }
            }
            self.painted = Some(Instant::now());
        }
        let margin = 4 * layout.dot;
        buffers.copy(&list.list, back, (width - size.0 - margin, margin), (width, height));
    }
}

/// The card's picture.
fn paint(layout: Layout, n: &Numbers, times: &VecDeque<(f64, Instant)>, top_ms: &mut f64) -> Canvas {
    let (w, h) = layout.size();
    let (pad, dot, big, small) = (layout.pad(), layout.dot, layout.big(), layout.small());
    let mut c = Canvas::new((w, h), BACKGROUND);
    c.outline(0, 0, w, h, EDGE);

    // The frame rate, large; the frame time on the right.
    let fps = format!("{:.0}", n.fps);
    let fps_colour = if n.fps + 0.5 >= 30.0 { TEAL } else if n.fps + 0.5 >= 20.0 { AMBER } else { PINK };
    let width = c.text(pad, pad, big, &fps, fps_colour);
    c.text(pad + width + 3 * dot, pad + dot, dot, "FPS", PINK);
    c.text_right(w - pad, pad + dot, dot, &format!("{:.1} MS", n.ms), WHITE);
    c.text_right(w - pad, pad + 11 * dot, small, &format!("P90 {:.0}  MAX {:.0}", n.p90, n.longest), GREY);

    // The graph: one frame a column, the newest on the right.
    let (gx, gy, gw, gh) = (pad, layout.graph_top(), w - 2 * pad, layout.graph_height());
    c.rect(gx, gy, gw, gh, GRAPH_BACKGROUND);
    c.outline(gx, gy, gw, gh, EDGE);
    let (ix, iy, iw, ih) = (gx + 1, gy + 1, layout.graph_width(), gh - 2);
    let shown: Vec<f64> = times.iter().rev().take(iw as usize).map(|(t, _)| *t).collect();
    // The top: 50 ms, or room above nearly all of the frames shown (a
    // hitch of a second would flatten the rest; it runs off the top), in
    // steps of 10 ms up to 200; it rises at once and falls slowly.
    let mut sorted = shown.clone();
    sorted.sort_by(f64::total_cmp);
    let most = sorted.get(sorted.len() * 97 / 100).copied().unwrap_or(0.0);
    let wanted = ((most * 1.25 / 10.0).ceil() * 10.0).clamp(50.0, 200.0);
    *top_ms = if wanted > *top_ms { wanted } else { *top_ms + (wanted - *top_ms) * 0.05 };
    let top = top_ms.max(1.0);
    let y_of = |ms: f64| iy + ih - 1 - ((ms / top).clamp(0.0, 1.0) * f64::from(ih - 1)).round() as u32;
    let guide = y_of(TARGET_MS);
    for x in (ix..ix + iw).step_by((2 * dot) as usize) {
        c.rect(x, guide, dot, 1, GUIDE);
    }
    let thick = dot.div_ceil(2).max(1);
    let mut previous: Option<u32> = None;
    for (i, &ms) in shown.iter().enumerate() {
        let x = ix + iw - 1 - i as u32;
        let y = y_of(ms);
        for yy in y..iy + ih {
            c.blend(x, yy, PINK, 52);
        }
        let (from, to) = match previous {
            Some(p) => (p.min(y), p.max(y)),
            None => (y, y),
        };
        c.rect(x, from.saturating_sub(thick / 2), 1, to - from + thick, PINK);
        previous = Some(y);
    }
    c.text(ix + 2 * dot, guide.saturating_sub(5 * small + dot).max(iy + dot), small, "30", GUIDE);

    // The rows.
    let rows: [(&str, String); ROWS as usize] = [
        ("GPU BUSY", format!("{:.0}%  {:.1} MS", 100.0 * n.gpu_busy_ms / n.ms.max(0.001), n.gpu_busy_ms)),
        ("SUBMIT", format!("{:.1} MS", n.submit_ms)),
        ("VRAM", format!("{:.1}/{:.1} GB  {:.0}%", n.vram.0, n.vram.1, 100.0 * n.vram.0 / n.vram.1.max(0.001))),
        ("FRAME GEN", if n.generated > 1 { format!("{}X  {:.0} SHOWN", n.generated, n.fps * f64::from(n.generated)) } else { "OFF".to_owned() }),
        ("DRAWS", format!("{:.0}", n.draws)),
    ];
    let mut y = gy + gh + 5 * dot;
    for (label, value) in rows {
        c.text(pad, y + 2 * dot, dot, label, GREY);
        c.text_right(w - pad, y + 2 * dot, dot, &value, WHITE);
        y += layout.row();
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves() {
        assert_eq!(half(1.0), 0x3C00);
        assert_eq!(half(0.5), 0x3800);
        assert_eq!(half(0.0), 0);
        assert!(half(1e-6) < 0x0400);
    }

    #[test]
    fn a_card_is_painted_in_each_format() {
        let times: VecDeque<(f64, Instant)> = (0..500).map(|i| (30.0 + f64::from(i % 7), Instant::now())).collect();
        let n = Numbers { fps: 30.0, ms: 33.3, p90: 34.0, longest: 36.0, gpu_busy_ms: 25.1, submit_ms: 20.1, vram: (9.3, 11.2), generated: 3, draws: 5000.0 };
        for height in [720, 1080, 1440, 2160] {
            let layout = Layout::for_height(height);
            let mut top = 50.0;
            let canvas = paint(layout, &n, &times, &mut top);
            assert_eq!((canvas.width, canvas.height), layout.size());
            for format in [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT] {
                let pitch = (canvas.width as usize * bytes_per_pixel(format).unwrap()).next_multiple_of(256);
                assert_eq!(canvas.encoded(format, pitch).unwrap().len(), pitch * canvas.height as usize);
            }
        }
    }

    /// The widest row fits the card.
    #[test]
    fn rows_fit() {
        let layout = Layout::for_height(1440);
        let (w, _) = layout.size();
        for (label, value) in [("GPU BUSY", "100%  99.9 MS"), ("VRAM", "99.9/99.9 GB  100%"), ("FRAME GEN", "6X  999 SHOWN"), ("SUBMIT", "999.9 MS")] {
            let needed = text_width(label, layout.dot) + text_width(value, layout.dot) + 2 * layout.pad() + 4 * layout.dot;
            assert!(needed < w, "{label} {value}: {needed} of {w}");
        }
        let top = text_width("144", layout.big()) + text_width("FPS", layout.dot) + text_width("999.9 MS", layout.dot) + 2 * layout.pad();
        assert!(top < w, "{top} {w}");
    }
}
