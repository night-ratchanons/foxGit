//! Mark up a picture before it's sent. An image chip's ✏ over the composer (or a click on its
//! picture), or **Mark up & attach** in the big picture viewer, opens an editor over the window
//! (`egui::Modal`) with the picture fitted large. Tools: Pen (freehand), Box, Arrow and Pin
//! (numbered pins 1, 2, 3 …, each with a note in the list beside the picture; deleting one
//! renumbers the rest), five colours, three widths, Undo / Redo (⌘Z / ⇧⌘Z), Clear, Cancel (Esc)
//! and Done.
//!
//! Marks are kept in the picture's own pixels ([`Map`] converts to and from the screen). Done
//! draws them onto the picture at its full size on a thread ([`render`]: anti-aliased capsules,
//! box outlines, triangles, discs and a built-in 5 × 7 digit font — no font rasteriser), saves a
//! new PNG through [`attach::stage_png`] (the original file stays as it is), puts it in place of
//! the chip (or adds it, from the viewer) and appends the pins' notes to the message
//! ([`notes_text`]), so the agent reads both. The screen shows the picture from
//! `imagediff::images` (decoded on a thread). The pure parts are unit-tested.

use super::{attach, Task};
use crate::imagediff::{self, Got, Source};
use crate::look::{button, Kind};
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------------------
// Marks (pure)
// ---------------------------------------------------------------------------

/// The tools.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Pen,
    Box,
    Arrow,
    Pin,
}

impl Tool {
    pub const ALL: [Tool; 4] = [Tool::Pen, Tool::Box, Tool::Arrow, Tool::Pin];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Pen => "Pen",
            Tool::Box => "Box",
            Tool::Arrow => "Arrow",
            Tool::Pin => "Pin",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Tool::Pen => "Drag to draw",
            Tool::Box => "Drag across what you mean",
            Tool::Arrow => "Drag from the tail to the tip",
            Tool::Pin => "Click to drop a numbered pin, then write its note",
        }
    }
}

/// The colours (name, RGB), red first — the default.
pub const COLORS: [(&str, [u8; 3]); 5] = [
    ("Red", [235, 59, 59]),
    ("Yellow", [255, 196, 0]),
    ("Green", [34, 177, 86]),
    ("Blue", [37, 125, 245]),
    ("White", [255, 255, 255]),
];

/// The stroke widths (name, times [`unit`]); Medium is the default.
pub const WIDTHS: [(&str, f32); 3] = [("Thin", 1.0), ("Medium", 1.8), ("Thick", 3.0)];

/// How far a small picture may be blown up in the editor.
const MAX_ZOOM: f32 = 2.0;

/// What a mark is.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// Freehand: the points the pointer went through.
    Pen(Vec<Pos2>),
    /// A rectangle outline between two corners.
    Box(Pos2, Pos2),
    /// From the tail to the tip.
    Arrow(Pos2, Pos2),
    /// A numbered pin (its number = its place among the pins).
    Pin(Pos2),
}

/// One mark, in the picture's pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// Stable while the editor is open (its note field's id).
    pub id: u64,
    pub shape: Shape,
    pub color: [u8; 3],
    /// A stroke's width; a pin's radius.
    pub size: f32,
    /// A pin's note.
    pub note: String,
}

impl Mark {
    fn new(shape: Shape, color: [u8; 3], size: f32) -> Mark {
        Mark {
            id: 0,
            shape,
            color,
            size,
            note: String::new(),
        }
    }
}

/// What marks are sized in for a picture this big (pixels): thin lines on a small picture,
/// thicker ones on a big (Retina) screenshot.
pub fn unit(size: Vec2) -> f32 {
    (size.x.max(size.y) / 400.0).max(1.5)
}

/// A stroke's width or a pin's radius (pixels of a picture `size` big) for width choice `w`.
pub fn mark_size(tool: Tool, size: Vec2, w: usize) -> f32 {
    let k = WIDTHS[w.min(WIDTHS.len() - 1)].1;
    let u = unit(size);
    if tool == Tool::Pin {
        u * (4.5 + 1.5 * k)
    } else {
        u * k
    }
}

/// A shape just drawn is kept: a box or an arrow too small to mean anything (on screen, at
/// `scale` points a pixel) was a slip.
pub fn worth_keeping(m: &Mark, scale: f32) -> bool {
    match &m.shape {
        Shape::Pen(pts) => !pts.is_empty(),
        Shape::Box(a, b) => (a.x - b.x).abs() * scale >= 3.0 && (a.y - b.y).abs() * scale >= 3.0,
        Shape::Arrow(a, b) => a.distance(*b) * scale >= 6.0,
        Shape::Pin(_) => true,
    }
}

/// The pins in order: (index in `marks`, its number from 1). Deleting one renumbers the rest.
pub fn pins(marks: &[Mark]) -> Vec<(usize, usize)> {
    marks
        .iter()
        .enumerate()
        .filter(|(_, m)| matches!(m.shape, Shape::Pin(_)))
        .enumerate()
        .map(|(n, (i, _))| (i, n + 1))
        .collect()
}

/// The pins' notes for the message — "Notes on shot.png:\n1. …\n2. …". Pins without a note
/// are left out (the others keep their numbers, as on the picture); None when none has one.
pub fn notes_text(name: &str, marks: &[Mark]) -> Option<String> {
    let lines: Vec<String> = pins(marks)
        .into_iter()
        .filter_map(|(i, n)| {
            let note = marks[i].note.trim();
            (!note.is_empty()).then(|| format!("{n}. {note}"))
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    Some(format!("Notes on {name}:\n{}", lines.join("\n")))
}

/// Put `notes` under what's typed, a blank line between.
pub fn append_notes(input: &mut String, notes: &str) {
    let keep = input.trim_end().len();
    input.truncate(keep);
    if !input.is_empty() {
        input.push_str("\n\n");
    }
    input.push_str(notes);
}

/// The stem of a marked copy: `pasted-20261214-101500.png` → `pasted-marked` (the staging
/// folder adds a new time stamp; a picture marked twice doesn't become `…-marked-marked`).
pub fn marked_stem(name: &str) -> String {
    let stem = Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    // "-YYYYMMDD-HHMMSS" the staging folder put there
    fn stamped(s: &str) -> bool {
        let b = s.as_bytes();
        let n = b.len();
        n >= 16
            && b[n - 16] == b'-'
            && b[n - 7] == b'-'
            && b[n - 15..n - 7].iter().all(u8::is_ascii_digit)
            && b[n - 6..].iter().all(u8::is_ascii_digit)
    }
    let mut s = stem.as_str();
    // "-2" when two came in the same second
    if let Some((head, tail)) = s.rsplit_once('-') {
        if (1..=3).contains(&tail.len())
            && tail.bytes().all(|c| c.is_ascii_digit())
            && stamped(head)
        {
            s = head;
        }
    }
    if stamped(s) {
        s = &s[..s.len() - 16];
    }
    let s = s.strip_suffix("-marked").unwrap_or(s);
    if s.is_empty() {
        "image-marked".into()
    } else {
        format!("{s}-marked")
    }
}

/// An arrow's head (the tip and its two back corners) and where its shaft ends (inside the
/// head, so the round end of the shaft doesn't show).
pub fn arrow_parts(from: Pos2, to: Pos2, width: f32) -> ([Pos2; 3], Pos2) {
    let d = to - from;
    let len = d.length();
    let dir = if len > 0.0 { d / len } else { vec2(1.0, 0.0) };
    let head = (width * 3.6).min(len * 0.6);
    let half = head * 0.55;
    let n = vec2(-dir.y, dir.x);
    let back = to - dir * head;
    (
        [to, back + n * half, back - n * half],
        to - dir * (head * 0.6),
    )
}

/// The ring around a pin of radius `r`.
pub fn pin_ring(r: f32) -> f32 {
    r + (r * 0.14).max(1.0)
}

/// Digits 0–9, 5 × 7 (each row's bits, left = 0b10000).
const DIGITS: [[u8; 7]; 10] = [
    [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
    [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
    [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
    [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
    [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
    [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
    [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
    [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
    [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
];

/// The number `n` in the built-in digit font, centred on `c` in a pin of radius `r`: its
/// filled cells as rectangles (a row's neighbours joined). The same on screen and in the saved
/// picture.
pub fn digit_rects(n: usize, c: Pos2, r: f32) -> Vec<Rect> {
    let digits: Vec<usize> = n
        .to_string()
        .bytes()
        .map(|b| usize::from(b - b'0'))
        .collect();
    let k = digits.len() as f32;
    let cols = 6.0 * k - 1.0;
    let cell = (r * 1.05 / 7.0).min(r * 1.3 / cols);
    let origin = c - vec2(cols * cell / 2.0, 7.0 * cell / 2.0);
    let mut out = Vec::new();
    for (i, d) in digits.iter().enumerate() {
        for (y, row) in DIGITS[*d].iter().enumerate() {
            let mut x = 0;
            while x < 5 {
                if row & (0x10 >> x) == 0 {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < 5 && row & (0x10 >> x) != 0 {
                    x += 1;
                }
                let left = origin.x + (6 * i + start) as f32 * cell;
                let top = origin.y + y as f32 * cell;
                out.push(Rect::from_min_max(
                    pos2(left, top),
                    pos2(left + (x - start) as f32 * cell, top + cell),
                ));
            }
        }
    }
    out
}

/// Digits on a pin of this colour: dark on light colours, white on the others.
pub fn ink_on(c: [u8; 3]) -> [u8; 3] {
    let l = 0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32;
    if l > 170.0 {
        [28, 28, 32]
    } else {
        [255, 255, 255]
    }
}

/// The ring around a pin: white, dark around a white one.
fn ring_for(c: [u8; 3]) -> [u8; 3] {
    if c == [255, 255, 255] {
        [60, 60, 66]
    } else {
        [255, 255, 255]
    }
}

/// White lines get a faint dark edge so they show on a white page too (RGB, opacity).
fn halo_for(c: [u8; 3]) -> Option<([u8; 3], f32)> {
    (c == [255, 255, 255]).then_some(([0, 0, 0], 0.45))
}

/// How much wider the halo is on each side.
fn halo_grow(size: f32) -> f32 {
    (size * 0.35).max(1.0)
}

/// Screen ↔ picture: where the picture is drawn and how big it really is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Map {
    /// The picture on screen.
    pub rect: Rect,
    /// Its size in pixels.
    pub size: Vec2,
}

impl Map {
    /// A picture `size` big fitted into `area` (centred, at most `max_zoom` × its size).
    pub fn fit(area: Rect, size: Vec2, max_zoom: f32) -> Map {
        let s = imagediff::fit(size, area.size(), max_zoom);
        Map {
            rect: Rect::from_center_size(area.center(), size * s),
            size,
        }
    }

    /// Screen points per picture pixel.
    pub fn scale(&self) -> f32 {
        if self.size.x > 0.0 {
            self.rect.width() / self.size.x
        } else {
            1.0
        }
    }

    /// The pixel under a screen point (kept inside the picture).
    pub fn to_image(self, p: Pos2) -> Pos2 {
        let q = (p - self.rect.min) / self.scale();
        pos2(q.x.clamp(0.0, self.size.x), q.y.clamp(0.0, self.size.y))
    }

    /// Where a pixel of the picture is on screen.
    pub fn to_screen(self, q: Pos2) -> Pos2 {
        self.rect.min + q.to_vec2() * self.scale()
    }
}

/// The marks with undo / redo. Notes are typed straight into the marks (not undo steps), and
/// undo never loses them: a mark taken off is kept as it is then.
#[derive(Clone, Debug, Default)]
pub struct Doc {
    pub marks: Vec<Mark>,
    undo: Vec<Undo>,
    redo: Vec<Redo>,
    next_id: u64,
}

#[derive(Clone, Debug)]
enum Undo {
    /// The last mark was added.
    Added,
    Removed(usize, Mark),
    Cleared(Vec<Mark>),
}

#[derive(Clone, Debug)]
enum Redo {
    Add(Mark),
    Remove(usize),
    Clear,
}

impl Doc {
    /// Add a mark; returns its id.
    pub fn add(&mut self, mut m: Mark) -> u64 {
        self.next_id += 1;
        m.id = self.next_id;
        self.marks.push(m);
        self.undo.push(Undo::Added);
        self.redo.clear();
        self.next_id
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.marks.len() {
            let m = self.marks.remove(i);
            self.undo.push(Undo::Removed(i, m));
            self.redo.clear();
        }
    }

    pub fn clear(&mut self) {
        if !self.marks.is_empty() {
            let all = std::mem::take(&mut self.marks);
            self.undo.push(Undo::Cleared(all));
            self.redo.clear();
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        let Some(u) = self.undo.pop() else { return };
        match u {
            Undo::Added => {
                if let Some(m) = self.marks.pop() {
                    self.redo.push(Redo::Add(m));
                }
            }
            Undo::Removed(i, m) => {
                self.marks.insert(i.min(self.marks.len()), m);
                self.redo.push(Redo::Remove(i));
            }
            Undo::Cleared(all) => {
                self.marks = all;
                self.redo.push(Redo::Clear);
            }
        }
    }

    pub fn redo(&mut self) {
        let Some(r) = self.redo.pop() else { return };
        match r {
            Redo::Add(m) => {
                self.marks.push(m);
                self.undo.push(Undo::Added);
            }
            Redo::Remove(i) => {
                if i < self.marks.len() {
                    let m = self.marks.remove(i);
                    self.undo.push(Undo::Removed(i, m));
                }
            }
            Redo::Clear => {
                let all = std::mem::take(&mut self.marks);
                self.undo.push(Undo::Cleared(all));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Drawing onto the picture (pure)
// ---------------------------------------------------------------------------

/// How much of each pixel in a box a shape covers (0–1), before it's painted in one colour.
struct Cover {
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    a: Vec<f32>,
}

impl Cover {
    fn new(min: Pos2, max: Pos2, iw: u32, ih: u32) -> Option<Cover> {
        let x0 = (min.x.floor() as i32).max(0);
        let y0 = (min.y.floor() as i32).max(0);
        let x1 = (max.x.ceil() as i32).min(iw as i32);
        let y1 = (max.y.ceil() as i32).min(ih as i32);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (w, h) = (x1 - x0, y1 - y0);
        Some(Cover {
            x0,
            y0,
            w,
            h,
            a: vec![0.0; (w * h) as usize],
        })
    }

    /// `f(x, y)` = how much of the pixel whose centre is (x, y) is covered, for the pixels in
    /// `min..max`; the larger value stays (overlapping parts don't add up).
    fn add(&mut self, min: Pos2, max: Pos2, f: impl Fn(f32, f32) -> f32) {
        let xa = (min.x.floor() as i32).max(self.x0);
        let ya = (min.y.floor() as i32).max(self.y0);
        let xb = (max.x.ceil() as i32).min(self.x0 + self.w);
        let yb = (max.y.ceil() as i32).min(self.y0 + self.h);
        for y in ya..yb {
            for x in xa..xb {
                let v = f(x as f32 + 0.5, y as f32 + 0.5);
                if v > 0.0 {
                    let k = ((y - self.y0) * self.w + (x - self.x0)) as usize;
                    self.a[k] = self.a[k].max(v.min(1.0));
                }
            }
        }
    }

    /// Paint the covered pixels with `c` at opacity `alpha`.
    fn paint(&self, img: &mut image::RgbaImage, c: [u8; 3], alpha: f32) {
        for y in 0..self.h {
            for x in 0..self.w {
                let a = self.a[(y * self.w + x) as usize] * alpha;
                if a > 0.0 {
                    let px = img.get_pixel_mut((self.x0 + x) as u32, (self.y0 + y) as u32);
                    blend(&mut px.0, c, a);
                }
            }
        }
    }
}

/// `c` at opacity `a` over a pixel (straight alpha).
fn blend(px: &mut [u8; 4], c: [u8; 3], a: f32) {
    let da = px[3] as f32 / 255.0;
    let oa = a + da * (1.0 - a);
    if oa <= 0.0 {
        return;
    }
    for i in 0..3 {
        let v = (c[i] as f32 * a + px[i] as f32 * da * (1.0 - a)) / oa;
        px[i] = v.round().clamp(0.0, 255.0) as u8;
    }
    px[3] = (oa * 255.0).round().clamp(0.0, 255.0) as u8;
}

/// Distance from `p` to the segment a–b.
fn seg_dist(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let l2 = ab.length_sq();
    let t = if l2 > 0.0 {
        ((p - a).dot(ab) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + ab * t)
}

/// Coverage of a pixel at distance `d` from a line `r` from its middle (½ px of soft edge).
fn edge(r: f32, d: f32) -> f32 {
    (r + 0.5 - d).clamp(0.0, 1.0)
}

/// Signed distance from `p` to the outline of the box min–max (negative inside).
fn box_sdf(p: Pos2, min: Pos2, max: Pos2) -> f32 {
    let c = min + (max - min) / 2.0;
    let e = (max - min) / 2.0;
    let d = vec2((p.x - c.x).abs() - e.x, (p.y - c.y).abs() - e.y);
    let outside = vec2(d.x.max(0.0), d.y.max(0.0)).length();
    outside + d.x.max(d.y).min(0.0)
}

/// Coverage of a pixel by a triangle grown by `grow`.
fn tri_cover(p: Pos2, t: &[Pos2; 3], grow: f32) -> f32 {
    let area = (t[1] - t[0]).x * (t[2] - t[0]).y - (t[1] - t[0]).y * (t[2] - t[0]).x;
    let sign = if area >= 0.0 { 1.0 } else { -1.0 };
    let mut inside = f32::INFINITY;
    for k in 0..3 {
        let (a, b) = (t[k], t[(k + 1) % 3]);
        let e = b - a;
        let len = e.length();
        if len <= 0.0 {
            return 0.0;
        }
        // inside = positive
        let d = sign * (e.x * (p.y - a.y) - e.y * (p.x - a.x)) / len;
        inside = inside.min(d);
    }
    (inside + grow + 0.5).clamp(0.0, 1.0)
}

/// How much of a pixel (centre x, y) a rectangle covers.
fn rect_cover(r: &Rect, x: f32, y: f32) -> f32 {
    let ox = (r.max.x.min(x + 0.5) - r.min.x.max(x - 0.5)).max(0.0);
    let oy = (r.max.y.min(y + 0.5) - r.min.y.max(y - 0.5)).max(0.0);
    ox * oy
}

fn bounds(pts: &[Pos2], pad: f32) -> (Pos2, Pos2) {
    let mut min = pos2(f32::INFINITY, f32::INFINITY);
    let mut max = pos2(f32::NEG_INFINITY, f32::NEG_INFINITY);
    for p in pts {
        min = min.min(*p);
        max = max.max(*p);
    }
    (min - vec2(pad, pad), max + vec2(pad, pad))
}

/// A line, box or arrow's coverage, grown by `grow` on each side (the halo).
fn cover_stroke(m: &Mark, grow: f32, iw: u32, ih: u32) -> Option<Cover> {
    let r = m.size / 2.0 + grow;
    match &m.shape {
        Shape::Pen(pts) => {
            let (min, max) = bounds(pts, r + 1.0);
            let mut cov = Cover::new(min, max, iw, ih)?;
            if pts.len() == 1 {
                let p = pts[0];
                cov.add(min, max, |x, y| edge(r, pos2(x, y).distance(p)));
            }
            for w in pts.windows(2) {
                let (a, b) = (w[0], w[1]);
                let (lo, hi) = bounds(&[a, b], r + 1.0);
                cov.add(lo, hi, |x, y| edge(r, seg_dist(pos2(x, y), a, b)));
            }
            Some(cov)
        }
        Shape::Box(a, b) => {
            let (min, max) = (a.min(*b), a.max(*b));
            let pad = r + 1.0;
            let mut cov = Cover::new(min - vec2(pad, pad), max + vec2(pad, pad), iw, ih)?;
            let f = |x: f32, y: f32| edge(r, box_sdf(pos2(x, y), min, max).abs());
            // only the four strips along the edges
            cov.add(min - vec2(pad, pad), pos2(max.x + pad, min.y + pad), f);
            cov.add(pos2(min.x - pad, max.y - pad), max + vec2(pad, pad), f);
            cov.add(min - vec2(pad, pad), pos2(min.x + pad, max.y + pad), f);
            cov.add(pos2(max.x - pad, min.y - pad), max + vec2(pad, pad), f);
            Some(cov)
        }
        Shape::Arrow(from, to) => {
            let (tri, end) = arrow_parts(*from, *to, m.size);
            let (min, max) = bounds(&[*from, end, tri[0], tri[1], tri[2]], r + grow + 1.0);
            let mut cov = Cover::new(min, max, iw, ih)?;
            let (lo, hi) = bounds(&[*from, end], r + 1.0);
            let a = *from;
            cov.add(lo, hi, |x, y| edge(r, seg_dist(pos2(x, y), a, end)));
            let (lo, hi) = bounds(&tri, grow + 1.0);
            cov.add(lo, hi, |x, y| tri_cover(pos2(x, y), &tri, grow));
            Some(cov)
        }
        Shape::Pin(_) => None,
    }
}

fn paint_disc(img: &mut image::RgbaImage, c: Pos2, r: f32, color: [u8; 3]) {
    let (iw, ih) = img.dimensions();
    let pad = vec2(r + 1.0, r + 1.0);
    if let Some(mut cov) = Cover::new(c - pad, c + pad, iw, ih) {
        cov.add(c - pad, c + pad, |x, y| edge(r, pos2(x, y).distance(c)));
        cov.paint(img, color, 1.0);
    }
}

/// A pin numbered `n`: the ring, the colour, the white (or dark) number.
fn paint_pin_px(img: &mut image::RgbaImage, c: Pos2, r: f32, color: [u8; 3], n: usize) {
    let (iw, ih) = img.dimensions();
    paint_disc(img, c, pin_ring(r), ring_for(color));
    paint_disc(img, c, r, color);
    let rects = digit_rects(n, c, r);
    let pad = vec2(r + 1.0, r + 1.0);
    if let Some(mut cov) = Cover::new(c - pad, c + pad, iw, ih) {
        cov.add(c - pad, c + pad, |x, y| {
            rects.iter().map(|q| rect_cover(q, x, y)).sum::<f32>()
        });
        cov.paint(img, ink_on(color), 1.0);
    }
}

/// A mark made on a picture `made_on` big, for one `s` times as big.
fn scaled(m: &Mark, s: Vec2) -> Mark {
    let f = |p: &Pos2| pos2(p.x * s.x, p.y * s.y);
    let shape = match &m.shape {
        Shape::Pen(pts) => Shape::Pen(pts.iter().map(f).collect()),
        Shape::Box(a, b) => Shape::Box(f(a), f(b)),
        Shape::Arrow(a, b) => Shape::Arrow(f(a), f(b)),
        Shape::Pin(p) => Shape::Pin(f(p)),
    };
    Mark {
        shape,
        size: m.size * (s.x + s.y) / 2.0,
        ..m.clone()
    }
}

/// Draw the marks (made on a picture `made_on` pixels big) onto the picture, at its size.
pub fn render(img: &mut image::RgbaImage, marks: &[Mark], made_on: Vec2) {
    let (iw, ih) = img.dimensions();
    let s = if made_on.x > 0.0 && made_on.y > 0.0 {
        vec2(iw as f32 / made_on.x, ih as f32 / made_on.y)
    } else {
        vec2(1.0, 1.0)
    };
    let numbers = pins(marks);
    for (i, m) in marks.iter().enumerate() {
        let m = scaled(m, s);
        if let Shape::Pin(c) = m.shape {
            let n = numbers.iter().find(|(k, _)| *k == i).map_or(1, |x| x.1);
            paint_pin_px(img, c, m.size, m.color, n);
            continue;
        }
        if let Some((h, a)) = halo_for(m.color) {
            if let Some(cov) = cover_stroke(&m, halo_grow(m.size), iw, ih) {
                cov.paint(img, h, a);
            }
        }
        if let Some(cov) = cover_stroke(&m, 0.0, iw, ih) {
            cov.paint(img, m.color, 1.0);
        }
    }
}

/// Read a picture for drawing on (the same limits as the viewer's).
fn load_rgba(path: &Path) -> Result<image::RgbaImage, String> {
    let len = std::fs::metadata(path)
        .map_err(|e| format!("Can't read the picture: {e}"))?
        .len();
    if len > imagediff::MAX_BYTES {
        return Err(format!(
            "The picture is too large ({})",
            imagediff::human_size(len)
        ));
    }
    let mut reader = image::ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| format!("Can't read the picture: {e}"))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(imagediff::MAX_SIDE);
    limits.max_image_height = Some(imagediff::MAX_SIDE);
    reader.limits(limits);
    Ok(reader
        .decode()
        .map_err(|e| format!("Can't read the picture: {e}"))?
        .to_rgba8())
}

/// The picture with the marks drawn on, as a PNG.
pub fn marked_png(path: &Path, marks: &[Mark], made_on: Vec2) -> Result<Vec<u8>, String> {
    let mut img = load_rgba(path)?;
    render(&mut img, marks, made_on);
    let mut bytes = Vec::new();
    img.write_to(
        &mut std::io::Cursor::new(&mut bytes),
        image::ImageFormat::Png,
    )
    .map_err(|e| format!("Could not save the picture: {e}"))?;
    Ok(bytes)
}

// ---------------------------------------------------------------------------
// The editor
// ---------------------------------------------------------------------------

/// Where the marked picture goes.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// In place of this attachment of the message.
    Chip(String),
    /// Added to the message (from the picture viewer).
    New,
}

/// What Done made: the new attachment and the notes for the message.
#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    pub target: Target,
    pub mention: String,
    pub notes: Option<String>,
}

/// Put a finished markup into the message: the new picture in place of the chip (or added),
/// the notes under the text.
pub fn apply(f: &Finished, input: &mut String, attached: &mut Vec<String>) {
    match &f.target {
        Target::Chip(old) => match attached.iter().position(|m| m == old) {
            Some(i) => attached[i] = f.mention.clone(),
            None => attached.push(f.mention.clone()),
        },
        Target::New => {
            if !attached.contains(&f.mention) {
                attached.push(f.mention.clone());
            }
        }
    }
    if let Some(n) = &f.notes {
        append_notes(input, n);
    }
}

type Saving = Arc<Mutex<Option<Result<String, String>>>>;

/// The markup editor of one chat (`ChatState::markup`).
pub struct Editor {
    path: PathBuf,
    name: String,
    target: Target,
    doc: Doc,
    tool: Tool,
    color: usize,
    width: usize,
    /// The shape being drawn.
    drawing: Option<Mark>,
    /// The picture's size in pixels, once it's loaded.
    size: Option<Vec2>,
    /// Where the picture was drawn last frame.
    map: Option<Map>,
    saving: Option<Saving>,
    error: Option<String>,
    /// A note field had the keyboard (Esc leaves it rather than closing; ⌘Z is its own).
    note_focused: bool,
    /// Give this pin's note field the keyboard.
    focus_note: Option<u64>,
}

impl Editor {
    pub fn new(path: PathBuf, target: Target) -> Editor {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        Editor {
            path,
            name,
            target,
            doc: Doc::default(),
            tool: Tool::Box,
            color: 0,
            width: 1,
            drawing: None,
            size: None,
            map: None,
            saving: None,
            error: None,
            note_focused: false,
            focus_note: None,
        }
    }

    /// Done: draw the marks onto a copy and stage it, on a thread (no marks, from the viewer =
    /// the picture as it is).
    fn start_save(&mut self, ctx: &egui::Context) {
        let slot: Saving = Arc::new(Mutex::new(None));
        self.saving = Some(slot.clone());
        self.error = None;
        let (path, marks) = (self.path.clone(), self.doc.marks.clone());
        let made_on = self.size.unwrap_or(Vec2::ZERO);
        let stem = marked_stem(&self.name);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = if marks.is_empty() {
                attach::stage_file(&path)
            } else {
                marked_png(&path, &marks, made_on).and_then(|b| attach::stage_png(&b, &stem))
            };
            if let Ok(mut g) = slot.lock() {
                *g = Some(res);
            }
            ctx.request_repaint();
        });
    }
}

/// An image chip's ✏ (or its picture) was clicked: mark that attachment up.
pub fn open_chip(t: &mut Task, mention: &str) {
    if let Some(path) = attach::file_of(mention, Some(&t.worktree)) {
        t.x.wb.markup = Some(Editor::new(path, Target::Chip(mention.to_string())));
    }
}

/// The picture viewer's Mark up & attach.
pub fn open_new(t: &mut Task, path: PathBuf) {
    t.x.wb.markup = Some(Editor::new(path, Target::New));
}

/// Draw the chat's markup editor (if open); what it finished goes into the message.
pub fn frame(ctx: &egui::Context, t: &mut Task) {
    if let Some(f) = show(ctx, &mut t.x.wb.markup) {
        apply(&f, &mut t.input, &mut t.x.wb.attached);
        t.x.wb.focus_input = true;
    }
}

fn c32(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// The editor over the window; `slot` becomes None when it closes.
fn show(ctx: &egui::Context, slot: &mut Option<Editor>) -> Option<Finished> {
    let ed = slot.as_mut()?;
    // a save that finished
    let done = ed
        .saving
        .as_ref()
        .and_then(|s| s.lock().ok().and_then(|mut g| g.take()));
    match done {
        Some(Ok(mention)) => {
            let name = Path::new(&mention)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let f = Finished {
                target: ed.target.clone(),
                notes: notes_text(&name, &ed.doc.marks),
                mention,
            };
            *slot = None;
            return Some(f);
        }
        Some(Err(e)) => {
            ed.error = Some(e);
            ed.saving = None;
        }
        None => {}
    }
    let busy = ed.saving.is_some();
    // keys: Esc cancels (unless it only left a note field), ⌘Z / ⇧⌘Z
    let free = !ed.note_focused && !busy;
    let (esc, undo, redo) = ctx.input_mut(|i| {
        use egui::{Key, Modifiers as M};
        let esc = i.key_pressed(Key::Escape);
        if !free {
            return (esc, false, false);
        }
        let redo = i.consume_key(M::COMMAND | M::SHIFT, Key::Z);
        (esc, i.consume_key(M::COMMAND, Key::Z), redo)
    });
    if esc && free && !egui::Popup::is_any_open(ctx) {
        *slot = None;
        return None;
    }
    if undo {
        ed.drawing = None;
        ed.doc.undo();
    }
    if redo {
        ed.doc.redo();
    }

    let screen = ctx.content_rect();
    let w = (screen.width() - 80.0).clamp(560.0, 1500.0);
    let h = (screen.height() - 200.0).max(240.0);
    let side_w = if w >= 900.0 { 290.0 } else { 220.0 };
    let (mut done, mut cancel) = (false, false);
    let mut note_focused = false;
    let mut canvas = None;
    egui::Modal::new(egui::Id::unique("markup_editor")).show(ctx, |ui| {
        let p = pal(ui);
        ui.set_width(w);
        // title · Cancel, Done
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(
                RichText::new("Mark up")
                    .size(15.0)
                    .color(p.text_strong)
                    .variation("wght", theme::SEMIBOLD),
            );
            ui.add(
                egui::Label::new(RichText::new(&ed.name).monospace().size(12.5).color(p.faint))
                    .truncate(),
            )
            .on_hover_text(ed.path.display().to_string());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if ed.target == Target::New {
                    "Attach"
                } else {
                    "Done"
                };
                if button(ui, "check", label, Kind::Primary, true, !busy && ed.size.is_some())
                    .on_hover_text(if ed.target == Target::New {
                        "Attach the picture with your marks to the message (the pins' notes go into it too)"
                    } else {
                        "Use the picture with your marks (the original stays as it is) and add the pins' notes to the message"
                    })
                    .clicked()
                {
                    done = true;
                }
                if button(ui, "", "Cancel", Kind::Secondary, true, !busy)
                    .on_hover_text("Close without changes (Esc)")
                    .clicked()
                {
                    cancel = true;
                }
                if busy {
                    ui.add(egui::Spinner::new().size(14.0));
                    ui.label(RichText::new("Saving…").size(12.0).color(p.subtext));
                }
                if let Some(e) = &ed.error {
                    ui.add(egui::Label::new(RichText::new(e).size(12.0).color(p.red)).truncate());
                }
            });
        });
        ui.add_space(6.0);
        toolbar(ui, ed);
        ui.add_space(8.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            canvas = Some(canvas_ui(ui, ed, vec2(w - side_w - 12.0, h), busy));
            ui.vertical(|ui| {
                ui.set_width(side_w);
                pins_ui(ui, ed, h, &mut note_focused);
            });
        });
    });
    ed.note_focused = note_focused;
    // the keyboard stays in the editor (so ⌘Z is the editor's, not the app's Undo)
    if !note_focused && ctx.memory(|m| m.focused().is_none()) {
        if let Some(c) = &canvas {
            c.request_focus();
        }
    }
    if cancel {
        *slot = None;
        return None;
    }
    if done {
        if ed.doc.marks.is_empty() && ed.target != Target::New {
            *slot = None;
            return None;
        }
        ed.start_save(ctx);
    }
    None
}

/// Tools · colours · widths · Undo, Redo, Clear · the tool's hint.
fn toolbar(ui: &mut egui::Ui, ed: &mut Editor) {
    let p = pal(ui);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let color = COLORS[ed.color].1;
        for tool in Tool::ALL {
            if tool_button(ui, tool, ed.tool == tool, color).clicked() {
                ed.tool = tool;
            }
        }
        divider(ui);
        for (k, (name, c)) in COLORS.iter().enumerate() {
            if swatch(ui, *c, ed.color == k).on_hover_text(*name).clicked() {
                ed.color = k;
            }
        }
        divider(ui);
        for (k, (name, _)) in WIDTHS.iter().enumerate() {
            if width_button(ui, k, ed.width == k)
                .on_hover_text(*name)
                .clicked()
            {
                ed.width = k;
            }
        }
        divider(ui);
        if button(ui, "", "Undo", Kind::Secondary, true, ed.doc.can_undo())
            .on_hover_text(format!("Undo ({})", theme::shortcut("Z")))
            .clicked()
        {
            ed.drawing = None;
            ed.doc.undo();
        }
        if button(ui, "", "Redo", Kind::Secondary, true, ed.doc.can_redo())
            .on_hover_text(format!("Redo (⇧{})", theme::shortcut("Z")))
            .clicked()
        {
            ed.doc.redo();
        }
        if button(
            ui,
            "",
            "Clear",
            Kind::Secondary,
            true,
            !ed.doc.marks.is_empty(),
        )
        .on_hover_text("Take every mark off (Undo brings them back)")
        .clicked()
        {
            ed.doc.clear();
        }
        if ui.available_width() > 200.0 {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(ed.tool.hint()).size(12.0).color(p.faint));
            });
        }
    });
}

fn divider(ui: &mut egui::Ui) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(13.0, 32.0), Sense::hover());
    ui.painter().vline(
        r.center().x,
        (r.top() + 7.0)..=(r.bottom() - 7.0),
        Stroke::new(1.0, p.border),
    );
}

/// A tool: its little picture (in the chosen colour where it shows one) and its name.
fn tool_button(ui: &mut egui::Ui, tool: Tool, on: bool, color: [u8; 3]) -> egui::Response {
    let p = pal(ui);
    let font = FontId::proportional(12.5);
    let g = ui
        .painter()
        .layout_no_wrap(tool.label().into(), font, Color32::PLACEHOLDER);
    let w = 10.0 + 16.0 + 6.0 + g.size().x + 11.0;
    let (rect, r) = ui.allocate_exact_size(vec2(w, 32.0), Sense::click());
    let fill = if on {
        theme::alpha(p.accent, 0.13)
    } else if r.hovered() {
        p.hover
    } else {
        Color32::TRANSPARENT
    };
    let line = if on { p.accent } else { p.border };
    ui.painter().rect(
        rect,
        8.0,
        fill,
        Stroke::new(1.0, line),
        egui::StrokeKind::Inside,
    );
    let ink = if on { p.accent } else { p.text };
    let icon = Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), vec2(16.0, 16.0));
    tool_glyph(ui.painter(), tool, icon, ink, color);
    ui.painter().galley(
        pos2(icon.right() + 6.0, rect.center().y - g.size().y / 2.0),
        g,
        ink,
    );
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn tool_glyph(painter: &egui::Painter, tool: Tool, r: Rect, ink: Color32, color: [u8; 3]) {
    let s = Stroke::new(1.6, ink);
    match tool {
        Tool::Pen => {
            let pts: Vec<Pos2> = (0..=16)
                .map(|k| {
                    let t = k as f32 / 16.0;
                    pos2(
                        r.left() + 1.0 + t * (r.width() - 2.0),
                        r.center().y + (t * std::f32::consts::TAU).sin() * r.height() * 0.26,
                    )
                })
                .collect();
            painter.add(egui::Shape::line(pts, s));
        }
        Tool::Box => {
            painter.rect_stroke(r.shrink(2.0), 2.0, s, egui::StrokeKind::Middle);
        }
        Tool::Arrow => {
            let (a, b) = (
                r.left_bottom() + vec2(2.0, -2.0),
                r.right_top() + vec2(-2.0, 2.0),
            );
            painter.line_segment([a, b], s);
            painter.line_segment([b, b + vec2(-6.0, 0.0)], s);
            painter.line_segment([b, b + vec2(0.0, 6.0)], s);
        }
        Tool::Pin => paint_pin(painter, r.center(), 7.0, color, 1),
    }
}

fn swatch(ui: &mut egui::Ui, c: [u8; 3], on: bool) -> egui::Response {
    let p = pal(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(26.0, 32.0), Sense::click());
    let painter = ui.painter();
    let center = rect.center();
    if on {
        painter.circle_stroke(center, 11.5, Stroke::new(2.0, p.accent));
    } else if r.hovered() {
        painter.circle_stroke(center, 11.5, Stroke::new(1.0, p.border_strong));
    }
    painter.circle_filled(center, 8.5, c32(c));
    painter.circle_stroke(
        center,
        8.5,
        Stroke::new(1.0, theme::alpha(p.text_strong, 0.22)),
    );
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn width_button(ui: &mut egui::Ui, k: usize, on: bool) -> egui::Response {
    let p = pal(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(28.0, 32.0), Sense::click());
    let painter = ui.painter();
    if on {
        painter.rect(
            rect.shrink2(vec2(0.0, 2.0)),
            7.0,
            theme::alpha(p.accent, 0.13),
            Stroke::new(1.0, p.accent),
            egui::StrokeKind::Inside,
        );
    } else if r.hovered() {
        painter.rect_filled(rect.shrink2(vec2(0.0, 2.0)), 7.0, p.hover);
    }
    let d = [3.5, 6.0, 9.5][k.min(2)];
    painter.circle_filled(rect.center(), d / 2.0, if on { p.accent } else { p.text });
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A pin on screen (centre, radius in points) — the same shapes as in the saved picture.
fn paint_pin(painter: &egui::Painter, c: Pos2, r: f32, color: [u8; 3], n: usize) {
    painter.circle_filled(c, pin_ring(r), c32(ring_for(color)));
    painter.circle_filled(c, r, c32(color));
    let ink = c32(ink_on(color));
    for q in digit_rects(n, c, r) {
        painter.rect_filled(q, 0.0, ink);
    }
}

/// One mark on screen (`n` = a pin's number).
fn paint_mark(painter: &egui::Painter, map: &Map, m: &Mark, n: usize) {
    let s = map.scale();
    let w = (m.size * s).max(1.0);
    let color = c32(m.color);
    let halo = halo_for(m.color).map(|(h, a)| {
        Stroke::new(
            w + 2.0 * halo_grow(m.size) * s,
            Color32::from_rgba_unmultiplied(h[0], h[1], h[2], (a * 255.0) as u8),
        )
    });
    match &m.shape {
        Shape::Pen(pts) => {
            let pts: Vec<Pos2> = pts.iter().map(|q| map.to_screen(*q)).collect();
            for st in halo.into_iter().chain([Stroke::new(w, color)]) {
                if pts.len() > 1 {
                    painter.add(egui::Shape::line(pts.clone(), st));
                }
                for end in [pts.first(), pts.last()].into_iter().flatten() {
                    painter.circle_filled(*end, st.width / 2.0, st.color);
                }
            }
        }
        Shape::Box(a, b) => {
            let r = Rect::from_two_pos(map.to_screen(*a), map.to_screen(*b));
            for st in halo.into_iter().chain([Stroke::new(w, color)]) {
                painter.rect_stroke(r, w * 0.25, st, egui::StrokeKind::Middle);
            }
        }
        Shape::Arrow(a, b) => {
            let (tri, end) = arrow_parts(*a, *b, m.size);
            let tri: Vec<Pos2> = tri.iter().map(|q| map.to_screen(*q)).collect();
            let (a, end) = (map.to_screen(*a), map.to_screen(end));
            if let Some(h) = halo {
                painter.line_segment([a, end], h);
                painter.circle_filled(a, h.width / 2.0, h.color);
                painter.add(egui::Shape::convex_polygon(
                    tri.clone(),
                    h.color,
                    Stroke::new(h.width - w, h.color),
                ));
            }
            painter.line_segment([a, end], Stroke::new(w, color));
            painter.circle_filled(a, w / 2.0, color);
            painter.add(egui::Shape::convex_polygon(tri, color, Stroke::NONE));
        }
        Shape::Pin(c) => paint_pin(painter, map.to_screen(*c), m.size * s, m.color, n),
    }
}

/// The picture with the marks, taking the pointer.
fn canvas_ui(ui: &mut egui::Ui, ed: &mut Editor, size: Vec2, busy: bool) -> egui::Response {
    let p = pal(ui);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let resp = ui.interact(
        area,
        egui::Id::unique("markup_canvas"),
        Sense::click_and_drag(),
    );
    ui.painter().rect_filled(area, 8.0, p.surface0);
    let painter = ui.painter_at(area);
    let got = Source::file(&ed.path).map(|src| {
        imagediff::images(ui.ctx())
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(ui.ctx(), &src)
    });
    match got {
        Some(Got::Ready(pic)) => {
            let s = pic.size_vec();
            ed.size = Some(s);
            let map = Map::fit(area.shrink(14.0), s, MAX_ZOOM);
            ed.map = Some(map);
            painter.image(
                pic.tex.id(),
                map.rect,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            if !busy {
                pointer(ui, ed, &resp, &map);
            }
            let numbers = pins(&ed.doc.marks);
            for (i, m) in ed.doc.marks.iter().enumerate() {
                let n = numbers.iter().find(|x| x.0 == i).map_or(0, |x| x.1);
                paint_mark(&painter, &map, m, n);
            }
            if let Some(m) = &ed.drawing {
                paint_mark(&painter, &map, m, 0);
            }
            painter.text(
                pos2(area.right() - 10.0, area.bottom() - 6.0),
                egui::Align2::RIGHT_BOTTOM,
                pic.info(),
                FontId::proportional(11.0),
                p.faint,
            );
        }
        Some(Got::Loading) => {
            ui.put(
                Rect::from_center_size(area.center(), vec2(24.0, 24.0)),
                egui::Spinner::new().size(18.0),
            );
        }
        Some(Got::Failed(e)) => {
            painter.text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                e,
                FontId::proportional(13.0),
                p.red,
            );
        }
        None => {
            painter.text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                "The picture isn't there any more",
                FontId::proportional(13.0),
                p.subtext,
            );
        }
    }
    resp
}

/// Drawing with the pointer: drag = a pen line / box / arrow, click = a pin (or a dot).
fn pointer(ui: &egui::Ui, ed: &mut Editor, resp: &egui::Response, map: &Map) {
    let over = |p: &Pos2| map.rect.expand(6.0).contains(*p);
    if resp.hovered()
        && ui
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| over(&p))
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    let color = COLORS[ed.color].1;
    let size = mark_size(ed.tool, map.size, ed.width);
    if resp.clicked() {
        if let Some(q) = resp.interact_pointer_pos().filter(over) {
            let q = map.to_image(q);
            match ed.tool {
                Tool::Pin => {
                    let id = ed.doc.add(Mark::new(Shape::Pin(q), color, size));
                    ed.focus_note = Some(id);
                }
                Tool::Pen => {
                    ed.doc.add(Mark::new(Shape::Pen(vec![q]), color, size));
                }
                Tool::Box | Tool::Arrow => {}
            }
        }
        return;
    }
    if ed.tool == Tool::Pin {
        return;
    }
    if resp.drag_started() {
        let start = ui
            .input(|i| i.pointer.press_origin())
            .or(resp.interact_pointer_pos());
        if let Some(a) = start.filter(over).map(|p| map.to_image(p)) {
            let shape = match ed.tool {
                Tool::Pen => Shape::Pen(vec![a]),
                Tool::Box => Shape::Box(a, a),
                _ => Shape::Arrow(a, a),
            };
            ed.drawing = Some(Mark::new(shape, color, size));
        }
    }
    if let (Some(m), Some(pos), true) = (
        ed.drawing.as_mut(),
        resp.interact_pointer_pos(),
        resp.dragged(),
    ) {
        let q = map.to_image(pos);
        match &mut m.shape {
            Shape::Pen(pts) => {
                if pts
                    .last()
                    .is_none_or(|l| l.distance(q) * map.scale() >= 1.5)
                {
                    pts.push(q);
                }
            }
            Shape::Box(_, b) | Shape::Arrow(_, b) => *b = q,
            Shape::Pin(_) => {}
        }
    }
    if resp.drag_stopped() {
        if let Some(m) = ed.drawing.take() {
            if worth_keeping(&m, map.scale()) {
                ed.doc.add(m);
            }
        }
    }
}

/// The pins and their notes, beside the picture.
fn pins_ui(ui: &mut egui::Ui, ed: &mut Editor, h: f32, note_focused: &mut bool) {
    let p = pal(ui);
    let list = pins(&ed.doc.marks);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Pins")
                .size(13.5)
                .color(p.text_strong)
                .variation("wght", theme::SEMIBOLD),
        );
        if !list.is_empty() {
            ui.label(
                RichText::new(list.len().to_string())
                    .size(12.0)
                    .color(p.faint),
            );
        }
    });
    ui.add_space(4.0);
    if list.is_empty() {
        ui.label(
            RichText::new(
                "Choose Pin and click the picture: each pin gets a number, and a note here. The notes go into your message with the picture.",
            )
            .size(12.0)
            .color(p.subtext),
        );
    }
    let mut remove = None;
    egui::ScrollArea::vertical()
        .id_salt("markup_pins")
        .max_height((h - 110.0).max(80.0))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (i, n) in list {
                let m = &mut ed.doc.marks[i];
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (r, _) = ui.allocate_exact_size(vec2(24.0, 26.0), Sense::hover());
                    paint_pin(ui.painter(), r.center(), 9.5, m.color, n);
                    let id = egui::Id::unique(("markup_note", m.id));
                    let te = ui.add(
                        egui::TextEdit::singleline(&mut m.note)
                            .id(id)
                            .hint_text(RichText::new("What about it?").color(p.faint))
                            .desired_width((ui.available_width() - 30.0).max(60.0)),
                    );
                    if ed.focus_note == Some(m.id) {
                        te.request_focus();
                        ed.focus_note = None;
                    }
                    if te.has_focus() {
                        *note_focused = true;
                    }
                    if ui
                        .small_button("×")
                        .on_hover_text("Delete the pin (the others are numbered again)")
                        .clicked()
                    {
                        remove = Some(i);
                    }
                });
                ui.add_space(2.0);
            }
        });
    if let Some(i) = remove {
        ed.doc.remove(i);
    }
    ui.add_space(10.0);
    ui.label(
        RichText::new(format!(
            "Done saves a copy with the marks — the original stays as it is — and adds the notes to your message.\n{} undo · ⇧{} redo · Esc cancel",
            theme::shortcut("Z"),
            theme::shortcut("Z")
        ))
        .size(11.5)
        .color(p.faint),
    );
}

// ---------------------------------------------------------------------------
// Demo
// ---------------------------------------------------------------------------

#[cfg(debug_assertions)]
impl super::Agents {
    /// Dev only (`FOXGIT_DEMO=agentsfake:chat,markup[:done]`): a made-up screenshot attached to
    /// the open chat's message and the markup editor open on it with a box, an arrow, a pen line
    /// and two pins with notes; `done` = Done pressed too (the marked copy takes the chip's
    /// place, the notes go into the message).
    pub fn demo_markup(&mut self, id: u64, done: bool) {
        let ctx = self.ctx.clone();
        let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let img = super::demo_mockup(1280, 800, 3);
        let mut bytes = Vec::new();
        if img
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .is_err()
        {
            return;
        }
        let Ok(m) = attach::stage_png(&bytes, "screenshot") else {
            return;
        };
        t.input = "The product cards on the checkout page need work:".into();
        t.x.wb.attached.push(m.clone());
        let Some(path) = attach::file_of(&m, None) else {
            return;
        };
        let mut ed = Editor::new(path, Target::Chip(m));
        let size = vec2(1280.0, 800.0);
        ed.size = Some(size);
        let red = COLORS[0].1;
        let mk = |tool, shape| Mark::new(shape, red, mark_size(tool, size, 1));
        ed.doc.add(mk(
            Tool::Box,
            Shape::Box(pos2(36.0, 294.0), pos2(184.0, 348.0)),
        ));
        ed.doc.add(mk(
            Tool::Arrow,
            Shape::Arrow(pos2(700.0, 470.0), pos2(640.0, 182.0)),
        ));
        let wave: Vec<Pos2> = (0..=40)
            .map(|k| {
                let t = k as f32 / 40.0;
                pos2(878.0 + t * 200.0, 140.0 + (t * 18.0).sin() * 4.0)
            })
            .collect();
        ed.doc.add(Mark::new(
            Shape::Pen(wave),
            COLORS[3].1,
            mark_size(Tool::Pen, size, 1),
        ));
        let mut pin = |at: Pos2, note: &str| {
            let id = ed.doc.add(mk(Tool::Pin, Shape::Pin(at)));
            if let Some(m) = ed.doc.marks.iter_mut().find(|m| m.id == id) {
                m.note = note.into();
            }
        };
        pin(
            pos2(196.0, 292.0),
            "Make this button bigger and say \"Add to cart\"",
        );
        pin(pos2(664.0, 156.0), "ช่องนี้แคบไป — make the field full width");
        ed.tool = Tool::Pin;
        if done {
            ed.start_save(&ctx);
        }
        t.x.wb.markup = Some(ed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(at: Pos2, note: &str) -> Mark {
        let mut m = Mark::new(Shape::Pin(at), COLORS[0].1, 12.0);
        m.note = note.into();
        m
    }

    fn white(w: u32, h: u32) -> image::RgbaImage {
        image::RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255]))
    }

    fn px(img: &image::RgbaImage, x: u32, y: u32) -> [u8; 4] {
        img.get_pixel(x, y).0
    }

    #[test]
    fn screen_and_picture_coordinates() {
        // 1200 × 800 into 600 × 400: half size, filling it
        let area = Rect::from_min_size(pos2(100.0, 50.0), vec2(600.0, 400.0));
        let m = Map::fit(area, vec2(1200.0, 800.0), MAX_ZOOM);
        assert_eq!(m.rect, area);
        assert_eq!(m.scale(), 0.5);
        assert_eq!(m.to_image(pos2(400.0, 250.0)), pos2(600.0, 400.0));
        assert_eq!(m.to_screen(pos2(600.0, 400.0)), pos2(400.0, 250.0));
        // outside the picture: its nearest edge
        assert_eq!(m.to_image(pos2(0.0, 900.0)), pos2(0.0, 800.0));
        // a small picture is blown up at most MAX_ZOOM times, centred
        let m = Map::fit(area, vec2(150.0, 50.0), MAX_ZOOM);
        assert_eq!(m.scale(), 2.0);
        assert_eq!(
            m.rect,
            Rect::from_center_size(area.center(), vec2(300.0, 100.0))
        );
        let q = pos2(37.0, 12.5);
        assert!((m.to_image(m.to_screen(q)) - q).length() < 1e-4);
    }

    #[test]
    fn pins_are_numbered_and_renumbered() {
        let mut d = Doc::default();
        d.add(Mark::new(
            Shape::Box(pos2(0.0, 0.0), pos2(9.0, 9.0)),
            COLORS[0].1,
            2.0,
        ));
        d.add(pin(pos2(1.0, 1.0), "a"));
        d.add(pin(pos2(2.0, 2.0), "b"));
        d.add(pin(pos2(3.0, 3.0), "c"));
        assert_eq!(pins(&d.marks), [(1, 1), (2, 2), (3, 3)]);
        // deleting pin 1: b and c are 1 and 2 now
        d.remove(1);
        assert_eq!(pins(&d.marks), [(1, 1), (2, 2)]);
        assert_eq!(d.marks[1].note, "b");
        // undo puts it back where it was
        d.undo();
        assert_eq!(pins(&d.marks).len(), 3);
        assert_eq!(d.marks[1].note, "a");
        d.redo();
        assert_eq!(d.marks[1].note, "b");
    }

    #[test]
    fn undo_redo_and_clear_keep_notes() {
        let mut d = Doc::default();
        let box_ = Mark::new(Shape::Box(pos2(0.0, 0.0), pos2(9.0, 9.0)), [1, 2, 3], 2.0);
        d.add(box_);
        let id = d.add(pin(pos2(5.0, 5.0), ""));
        assert_ne!(id, d.marks[0].id, "ids are unique");
        // a note typed after the pin was dropped isn't lost by undo / redo
        d.marks[1].note = "make it bigger".into();
        d.undo();
        assert_eq!(d.marks.len(), 1);
        d.redo();
        assert_eq!(d.marks[1].note, "make it bigger");
        d.clear();
        assert!(d.marks.is_empty());
        assert!(d.can_undo());
        d.undo();
        assert_eq!(d.marks.len(), 2);
        assert_eq!(d.marks[1].note, "make it bigger");
        d.redo();
        assert!(d.marks.is_empty());
        d.undo();
        // a new mark after an undo drops what could be redone
        d.undo();
        assert!(d.can_redo());
        d.add(pin(pos2(1.0, 1.0), "new"));
        assert!(!d.can_redo());
        assert_eq!(d.marks.len(), 2);
        // nothing left to undo: nothing happens
        let mut e = Doc::default();
        e.undo();
        e.redo();
        e.clear();
        e.remove(3);
        assert!(!e.can_undo() && e.marks.is_empty());
    }

    #[test]
    fn notes_for_the_message() {
        let marks = vec![
            Mark::new(Shape::Arrow(pos2(0.0, 0.0), pos2(9.0, 9.0)), [0, 0, 0], 2.0),
            pin(pos2(1.0, 1.0), "make this button bigger"),
            pin(pos2(2.0, 2.0), "   "),
            pin(pos2(3.0, 3.0), "  ชื่อสินค้าตัดคำ — wrap the title "),
        ];
        assert_eq!(
            notes_text("shot.png", &marks).as_deref(),
            Some("Notes on shot.png:\n1. make this button bigger\n3. ชื่อสินค้าตัดคำ — wrap the title")
        );
        assert_eq!(notes_text("shot.png", &marks[..1]), None);
        assert_eq!(notes_text("shot.png", &marks[2..3]), None);

        let mut input = String::new();
        append_notes(&mut input, "Notes on a.png:\n1. x");
        assert_eq!(input, "Notes on a.png:\n1. x");
        let mut input = "Fix the cards  \n".to_string();
        append_notes(&mut input, "Notes on a.png:\n1. x");
        assert_eq!(input, "Fix the cards\n\nNotes on a.png:\n1. x");
    }

    #[test]
    fn finished_markup_goes_into_the_message() {
        let mut attached = vec![
            "src/cart.rs".to_string(),
            ".foxgit/attachments/a.png".into(),
        ];
        let mut input = "Look:".to_string();
        let f = Finished {
            target: Target::Chip(".foxgit/attachments/a.png".into()),
            mention: ".foxgit/attachments/a-marked.png".into(),
            notes: Some("Notes on a-marked.png:\n1. here".into()),
        };
        apply(&f, &mut input, &mut attached);
        assert_eq!(
            attached,
            ["src/cart.rs", ".foxgit/attachments/a-marked.png"]
        );
        assert_eq!(input, "Look:\n\nNotes on a-marked.png:\n1. here");
        // from the viewer: added, once
        let f = Finished {
            target: Target::New,
            mention: ".foxgit/attachments/b-marked.png".into(),
            notes: None,
        };
        apply(&f, &mut input, &mut attached);
        apply(&f, &mut input, &mut attached);
        assert_eq!(attached.len(), 3);
        assert_eq!(input, "Look:\n\nNotes on a-marked.png:\n1. here");
    }

    #[test]
    fn names_of_marked_copies() {
        assert_eq!(marked_stem("pasted-20261214-101500.png"), "pasted-marked");
        assert_eq!(marked_stem("pasted-20261214-101500-2.png"), "pasted-marked");
        assert_eq!(
            marked_stem("pasted-marked-20261214-101900.png"),
            "pasted-marked"
        );
        assert_eq!(marked_stem("desktop.png"), "desktop-marked");
        assert_eq!(marked_stem("v-2.jpg"), "v-2-marked");
        assert_eq!(marked_stem("20261214-101500.png"), "20261214-101500-marked");
        assert_eq!(marked_stem(""), "image-marked");
    }

    #[test]
    fn small_slips_are_not_kept() {
        let m = |shape| Mark::new(shape, [0, 0, 0], 2.0);
        assert!(!worth_keeping(
            &m(Shape::Box(pos2(10.0, 10.0), pos2(40.0, 11.0))),
            1.0
        ));
        assert!(worth_keeping(
            &m(Shape::Box(pos2(10.0, 10.0), pos2(40.0, 11.0))),
            4.0
        ));
        assert!(!worth_keeping(
            &m(Shape::Arrow(pos2(10.0, 10.0), pos2(12.0, 12.0))),
            1.0
        ));
        assert!(worth_keeping(&m(Shape::Pen(vec![pos2(1.0, 1.0)])), 1.0));
        assert!(!worth_keeping(&m(Shape::Pen(vec![])), 1.0));
    }

    #[test]
    fn sizes_follow_the_picture() {
        let small = vec2(320.0, 200.0);
        let big = vec2(2880.0, 1800.0);
        assert_eq!(unit(small), 1.5);
        assert!(mark_size(Tool::Pen, big, 1) > mark_size(Tool::Pen, small, 1) * 3.0);
        assert!(mark_size(Tool::Pen, big, 2) > mark_size(Tool::Pen, big, 0));
        assert!(mark_size(Tool::Pin, small, 0) > mark_size(Tool::Box, small, 2));
        assert_eq!(ink_on(COLORS[0].1), [255, 255, 255]);
        assert_eq!(ink_on(COLORS[1].1)[0], 28, "dark digits on yellow");
        assert_eq!(ink_on(COLORS[4].1)[0], 28, "dark digits on white");
        assert_ne!(ring_for(COLORS[4].1), [255, 255, 255]);
    }

    #[test]
    fn digits_fit_their_pin() {
        let c = pos2(50.0, 40.0);
        for n in [1, 7, 10, 42, 128] {
            let rects = digit_rects(n, c, 12.0);
            assert!(!rects.is_empty());
            let all = rects.iter().fold(Rect::NOTHING, |a, r| a.union(*r));
            // inside the circle's square, centred
            assert!(all.width() <= 24.0 && all.height() <= 24.0, "{n}: {all:?}");
            assert!((all.center().y - c.y).abs() < 0.01, "{n}");
            assert!((all.center().x - c.x).abs() < 12.0 / 7.0, "{n}");
        }
        let area = |n| {
            digit_rects(n, c, 12.0)
                .iter()
                .map(|r| r.area())
                .sum::<f32>()
        };
        assert!(area(8) > area(1));
        // "1" is 3 + 1 + … cells: the top row, then the stem, then the foot
        assert_eq!(digit_rects(1, c, 12.0).len(), 7);
    }

    #[test]
    fn marks_are_drawn_onto_the_picture() {
        let red = COLORS[0].1;
        let blue = COLORS[3].1;
        let mut img = white(100, 80);
        let marks = vec![
            Mark::new(Shape::Box(pos2(20.0, 20.0), pos2(80.0, 60.0)), red, 4.0),
            Mark::new(Shape::Arrow(pos2(10.0, 70.0), pos2(90.0, 70.0)), blue, 3.0),
            Mark::new(Shape::Pen(vec![pos2(5.0, 5.0), pos2(60.0, 5.0)]), blue, 2.0),
        ];
        render(&mut img, &marks, vec2(100.0, 80.0));
        // the box's outline, not its inside
        assert_eq!(&px(&img, 50, 20)[..3], &red);
        assert_eq!(&px(&img, 20, 40)[..3], &red);
        assert_eq!(&px(&img, 79, 59)[..3], &red);
        assert_eq!(px(&img, 50, 40), [255, 255, 255, 255]);
        assert_eq!(px(&img, 50, 26), [255, 255, 255, 255]);
        // the arrow's shaft and head; nothing above it
        assert_eq!(&px(&img, 40, 70)[..3], &blue);
        assert_eq!(&px(&img, 86, 70)[..3], &blue);
        assert_eq!(
            &px(&img, 82, 73)[..3],
            &blue,
            "the head is wider than the shaft"
        );
        assert_eq!(px(&img, 70, 73), [255, 255, 255, 255]);
        assert_eq!(px(&img, 40, 75), [255, 255, 255, 255]);
        // the pen line
        assert_eq!(&px(&img, 30, 5)[..3], &blue);
        assert_eq!(px(&img, 30, 9), [255, 255, 255, 255]);
        // soft edges: a pixel half on the line (the 3 px shaft covers y 68.5–71.5) is between
        let edge = px(&img, 40, 68);
        assert!(edge[0] > 37 + 40 && edge[0] < 255 - 40, "{edge:?}");
    }

    #[test]
    fn pins_get_their_number() {
        let red = COLORS[0].1;
        let mut img = white(60, 60);
        let mut marks = vec![pin(pos2(30.0, 30.0), "")];
        render(&mut img, &marks, vec2(60.0, 60.0));
        // the stem of the "1" is white, beside it red, the ring white, outside white
        let stem = (0..60)
            .find(|&x| px(&img, x, 30) != [255, 255, 255, 255])
            .unwrap();
        assert!(
            stem > 15 && stem < 20,
            "the fill starts near the rim: {stem}"
        );
        let white_inside = (stem..45)
            .filter(|&x| px(&img, x, 30) == [255, 255, 255, 255])
            .count();
        assert!(white_inside >= 2, "the number's stem is white");
        assert_eq!(&px(&img, 21, 30)[..3], &red);
        // a second pin (on top of the first) is "2": more white ink than "1" (14 cells to 10)
        marks.push(pin(pos2(30.0, 30.0), ""));
        let ink = |img: &image::RgbaImage| {
            (20..41)
                .flat_map(|y| (20..41).map(move |x| (x, y)))
                .map(|(x, y)| u32::from(px(img, x, y)[1]))
                .sum::<u32>()
        };
        let mut both = white(60, 60);
        render(&mut both, &marks, vec2(60.0, 60.0));
        assert!(ink(&both) > ink(&img), "pin 2 has a 2 on it");
    }

    #[test]
    fn marks_follow_the_picture_size_and_keep_transparency() {
        // made on a 50 × 40 view of a 100 × 80 picture: drawn twice as big
        let red = COLORS[0].1;
        let mut img = image::RgbaImage::from_pixel(100, 80, image::Rgba([0, 0, 0, 0]));
        let marks = vec![Mark::new(
            Shape::Box(pos2(10.0, 10.0), pos2(40.0, 30.0)),
            red,
            2.0,
        )];
        render(&mut img, &marks, vec2(50.0, 40.0));
        assert_eq!(px(&img, 50, 20), [red[0], red[1], red[2], 255]);
        assert_eq!(px(&img, 20, 40), [red[0], red[1], red[2], 255]);
        assert_eq!(px(&img, 50, 40), [0, 0, 0, 0], "inside stays transparent");
        // white lines get a dark edge
        let mut img = white(40, 20);
        render(
            &mut img,
            &[Mark::new(
                Shape::Pen(vec![pos2(5.0, 10.0), pos2(35.0, 10.0)]),
                COLORS[4].1,
                4.0,
            )],
            vec2(40.0, 20.0),
        );
        assert_eq!(px(&img, 20, 10), [255, 255, 255, 255]);
        assert!(px(&img, 20, 12)[0] < 255 || px(&img, 20, 13)[0] < 255);
    }

    #[test]
    fn a_marked_copy_is_saved_and_the_original_kept() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("shot.png");
        let mut img = white(320, 200);
        for y in 40..60 {
            for x in 20..300 {
                img.put_pixel(x, y, image::Rgba([220, 80, 90, 255]));
            }
        }
        img.save(&src).unwrap();
        let before = std::fs::read(&src).unwrap();
        let size = vec2(320.0, 200.0);
        let marks = vec![
            Mark::new(
                Shape::Box(pos2(14.0, 34.0), pos2(306.0, 66.0)),
                COLORS[1].1,
                mark_size(Tool::Box, size, 1),
            ),
            Mark::new(
                Shape::Arrow(pos2(200.0, 160.0), pos2(150.0, 72.0)),
                COLORS[0].1,
                mark_size(Tool::Arrow, size, 2),
            ),
            Mark::new(
                Shape::Pen(
                    (0..=30)
                        .map(|k| pos2(30.0 + k as f32 * 6.0, 110.0 + (k as f32).sin() * 5.0))
                        .collect(),
                ),
                COLORS[3].1,
                mark_size(Tool::Pen, size, 1),
            ),
            Mark::new(
                Shape::Pen(vec![pos2(30.0, 140.0), pos2(200.0, 140.0)]),
                COLORS[4].1,
                mark_size(Tool::Pen, size, 2),
            ),
            pin(pos2(40.0, 50.0), "a"),
            Mark::new(
                Shape::Pin(pos2(260.0, 150.0)),
                COLORS[2].1,
                mark_size(Tool::Pin, size, 2),
            ),
            Mark::new(
                Shape::Pin(pos2(290.0, 120.0)),
                COLORS[1].1,
                mark_size(Tool::Pin, size, 0),
            ),
        ];
        let png = marked_png(&src, &marks, size).unwrap();
        let out = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(out.dimensions(), (320, 200));
        assert_ne!(out, image::open(&src).unwrap().to_rgba8());
        assert_eq!(
            std::fs::read(&src).unwrap(),
            before,
            "the original is untouched"
        );
        // a look at it: FOXGIT_MARKUP_PNG=/tmp/m.png cargo test marked_copy
        if let Ok(p) = std::env::var("FOXGIT_MARKUP_PNG") {
            std::fs::write(p, &png).unwrap();
        }
        assert!(marked_png(&d.path().join("gone.png"), &marks, size).is_err());
    }

    /// Drive the editor through egui like a person would: drag a box, drop a pin and type its
    /// note, Esc out of the note, ⌘Z / ⇧⌘Z, Done, and Esc on a fresh one.
    #[test]
    fn the_editor_works_with_the_pointer_and_the_keys() {
        use egui::{Event, Key, Modifiers, PointerButton};
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("shot.png");
        white(400, 300).save(&src).unwrap();
        let before = std::fs::read(&src).unwrap();
        let ctx = egui::Context::default();
        let frame = |slot: &mut Option<Editor>, events: Vec<Event>| -> Option<Finished> {
            let input = egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))),
                ..Default::default()
            };
            let mut got = None;
            ctx.run_ui(input, |ui| got = got.take().or(show(ui.ctx(), slot)))
                .drop_without_applying_deltas();
            got
        };
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let key = |key, modifiers| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let chip = ".foxgit/attachments/shot.png".to_string();
        let mut slot = Some(Editor::new(src.clone(), Target::Chip(chip.clone())));
        // the picture loads on a thread
        for _ in 0..500 {
            frame(&mut slot, vec![]);
            if slot.as_ref().unwrap().map.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let map = slot.as_ref().unwrap().map.expect("the picture loaded");
        assert_eq!(map.size, vec2(400.0, 300.0));
        // drag a box (Box is the tool it opens with)
        let (a, b) = (
            map.to_screen(pos2(50.0, 50.0)),
            map.to_screen(pos2(200.0, 150.0)),
        );
        frame(&mut slot, vec![Event::PointerMoved(a)]);
        frame(&mut slot, vec![button(a, true)]);
        for i in 1..=6 {
            frame(
                &mut slot,
                vec![Event::PointerMoved(a.lerp(b, i as f32 / 6.0))],
            );
        }
        frame(&mut slot, vec![button(b, false)]);
        let ed = slot.as_ref().unwrap();
        assert_eq!(ed.doc.marks.len(), 1);
        let Shape::Box(p, q) = ed.doc.marks[0].shape else {
            panic!("{:?}", ed.doc.marks[0].shape)
        };
        assert!(p.distance(pos2(50.0, 50.0)) < 1.0 && q.distance(pos2(200.0, 150.0)) < 1.0);
        assert_eq!(ed.doc.marks[0].color, COLORS[0].1, "red by default");
        // the keyboard stays in the editor, so ⌘Z isn't the app's Undo
        assert_eq!(
            ctx.memory(|m| m.focused()),
            Some(egui::Id::unique("markup_canvas"))
        );
        // a pin: its note field takes what's typed
        slot.as_mut().unwrap().tool = Tool::Pin;
        let c = map.to_screen(pos2(300.0, 100.0));
        frame(&mut slot, vec![Event::PointerMoved(c)]);
        frame(&mut slot, vec![button(c, true)]);
        frame(&mut slot, vec![button(c, false)]);
        frame(&mut slot, vec![Event::Text("make it bigger".into())]);
        let ed = slot.as_ref().unwrap();
        assert_eq!(ed.doc.marks.len(), 2);
        assert_eq!(ed.doc.marks[1].note, "make it bigger");
        // Esc leaves the note, the editor stays; then ⌘Z / ⇧⌘Z
        frame(&mut slot, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(slot.is_some(), "Esc in a note only leaves the note");
        frame(&mut slot, vec![]);
        frame(&mut slot, vec![key(Key::Z, Modifiers::COMMAND)]);
        assert_eq!(slot.as_ref().unwrap().doc.marks.len(), 1);
        frame(
            &mut slot,
            vec![key(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT)],
        );
        let ed = slot.as_ref().unwrap();
        assert_eq!(ed.doc.marks.len(), 2);
        assert_eq!(ed.doc.marks[1].note, "make it bigger");
        // Done: saved on a thread, then handed back
        slot.as_mut().unwrap().start_save(&ctx);
        let mut done = None;
        for _ in 0..500 {
            done = frame(&mut slot, vec![]);
            if done.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let f = done.expect("Done finished");
        assert!(slot.is_none(), "the editor closed");
        assert!(f.mention.starts_with(".foxgit/attachments/shot-marked-"));
        let name = Path::new(&f.mention).file_name().unwrap().to_string_lossy();
        assert_eq!(
            f.notes.as_deref(),
            Some(format!("Notes on {name}:\n1. make it bigger").as_str())
        );
        let saved = attach::staging_dir().join(name.as_ref());
        let out = image::open(&saved).unwrap().to_rgba8();
        assert_eq!(out.dimensions(), (400, 300));
        assert_eq!(
            &out.get_pixel(125, 50).0[..3],
            &COLORS[0].1,
            "the box is on it"
        );
        assert_eq!(
            std::fs::read(&src).unwrap(),
            before,
            "the original is untouched"
        );
        let _ = std::fs::remove_file(saved);
        let (mut input, mut attached) = ("See:".to_string(), vec![chip.clone()]);
        apply(&f, &mut input, &mut attached);
        assert_eq!(attached, vec![f.mention.clone()]);
        assert!(input.starts_with("See:\n\nNotes on "));
        // Esc closes a fresh one without changes
        let mut slot = Some(Editor::new(src.clone(), Target::New));
        frame(&mut slot, vec![]);
        assert!(frame(&mut slot, vec![key(Key::Escape, Modifiers::NONE)]).is_none());
        assert!(slot.is_none());
    }
}
