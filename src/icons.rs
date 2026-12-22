//! Line icons (the FoxTrace look): a small set of 24 × 24 outline icons written as SVG snippets
//! (`<path d=…>`, `<circle>`, `<rect>`), flattened once into polylines and stroked with the
//! painter — any size, any colour, no image loading and no extra dependency.
//!
//! [`paint`] draws one by name; [`has`] tells whether a string is an icon name (the menus pass
//! either a name or a text glyph).

use eframe::egui;
use egui::{pos2, Color32, Pos2, Shape, Stroke};
use std::collections::HashMap;
use std::sync::LazyLock;

/// The icons, as SVG elements in a 24 × 24 box (Lucide-like shapes, drawn by hand).
const ICONS: &[(&str, &str)] = &[
    (
        "pin",
        r#"<path d="M12 17v5"/><path d="M9 4h6l-1 6 3 3v2H7v-2l3-3z"/>"#,
    ),
    (
        "home",
        r#"<path d="M3 10.5 12 3l9 7.5V20a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1z"/>"#,
    ),
    (
        "spark",
        r#"<path d="M12 3.5l1.9 4.8 4.8 1.9-4.8 1.9L12 16.9l-1.9-4.8-4.8-1.9 4.8-1.9z"/><path d="M18.5 15.5l.7 1.8 1.8.7-1.8.7-.7 1.8-.7-1.8-1.8-.7 1.8-.7z"/>"#,
    ),
    (
        "branch",
        r#"<path d="M6 3v12"/><circle cx="18" cy="6" r="2.5"/><circle cx="6" cy="18" r="2.5"/><path d="M18 8.5a9 9 0 0 1-9 9"/>"#,
    ),
    (
        "pr",
        r#"<circle cx="18" cy="18" r="2.5"/><circle cx="6" cy="6" r="2.5"/><path d="M13 6h3a2 2 0 0 1 2 2v7.5"/><path d="M6 8.5V21"/>"#,
    ),
    (
        "code",
        r#"<path d="m16 18 6-6-6-6"/><path d="M8 6l-6 6 6 6"/>"#,
    ),
    (
        "tasks",
        r#"<rect x="3" y="3" width="18" height="18" rx="4"/><path d="m8 12 3 3 5-6"/>"#,
    ),
    (
        "bell",
        r#"<path d="M6 9a6 6 0 0 1 12 0c0 6.5 2.5 8 2.5 8h-17S6 15.5 6 9"/><path d="M10.3 20.5a1.9 1.9 0 0 0 3.4 0"/>"#,
    ),
    (
        "gear",
        r#"<path d="M19.21 10.34 L21.70 10.64 L21.70 13.36 L19.21 13.66 L18.28 15.92 L19.83 17.90 L17.90 19.83 L15.92 18.28 L13.66 19.21 L13.36 21.70 L10.64 21.70 L10.34 19.21 L8.08 18.28 L6.10 19.83 L4.17 17.90 L5.72 15.92 L4.79 13.66 L2.30 13.36 L2.30 10.64 L4.79 10.34 L5.72 8.08 L4.17 6.10 L6.10 4.17 L8.08 5.72 L10.34 4.79 L10.64 2.30 L13.36 2.30 L13.66 4.79 L15.92 5.72 L17.90 4.17 L19.83 6.10 L18.28 8.08Z"/><circle cx="12" cy="12" r="3"/>"#,
    ),
    (
        "sliders",
        r#"<path d="M4 6h9M17 6h3M4 12h3M11 12h9M4 18h11M19 18h1"/><circle cx="15" cy="6" r="2"/><circle cx="9" cy="12" r="2"/><circle cx="17" cy="18" r="2"/>"#,
    ),
    (
        "search",
        r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/>"#,
    ),
    ("plus", r#"<path d="M12 5v14M5 12h14"/>"#),
    ("upright", r#"<path d="M7 17 17 7M8 7h9v9"/>"#),
    ("right", r#"<path d="M5 12h14M13 6l6 6-6 6"/>"#),
    ("down", r#"<path d="M12 5v14M6 13l6 6 6-6"/>"#),
    ("up", r#"<path d="M12 19V5M6 11l6-6 6 6"/>"#),
    ("chev", r#"<path d="m6 9 6 6 6-6"/>"#),
    ("chevright", r#"<path d="m9 6 6 6-6 6"/>"#),
    ("updown", r#"<path d="m7 15 5 5 5-5M7 9l5-5 5 5"/>"#),
    (
        "file",
        r#"<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z"/><path d="M14 3v5h5"/>"#,
    ),
    (
        "changes",
        r#"<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z"/><path d="M14 3v5h5M12 10.5v6M9 13.5h6"/>"#,
    ),
    (
        "history",
        r#"<path d="M3.5 12a8.5 8.5 0 1 0 2.6-6.1L3.5 8.5"/><path d="M3.5 3.5v5h5M12 7.5V12l3 2"/>"#,
    ),
    (
        "folder",
        r#"<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>"#,
    ),
    ("term", r#"<path d="m5 7 5 5-5 5M12 17h7"/>"#),
    ("play", r#"<path d="M7 4.5v15l12-7.5z"/>"#),
    (
        "tag",
        r#"<path d="M3 12V4a1 1 0 0 1 1-1h8l9 9-9 9z"/><circle cx="7.5" cy="7.5" r="1.5"/>"#,
    ),
    ("pulse", r#"<path d="M3 12h4l3 7 4-14 3 7h4"/>"#),
    (
        "alert",
        r#"<circle cx="12" cy="12" r="9"/><path d="M12 7.5v5.5M12 16.4v.2"/>"#,
    ),
    (
        "merge",
        r#"<circle cx="18" cy="18" r="2.5"/><circle cx="6" cy="6" r="2.5"/><path d="M6 8.5V21M6 8.5a9 9 0 0 0 9.5 9.5"/>"#,
    ),
    (
        "layers",
        r#"<path d="m12 3 9 5-9 5-9-5z"/><path d="m3 13 9 5 9-5"/>"#,
    ),
    (
        "refresh",
        r#"<path d="M20 11a8 8 0 0 0-14.9-3M4 4v4h4M4 13a8 8 0 0 0 14.9 3M20 20v-4h-4"/>"#,
    ),
    (
        "shield",
        r#"<path d="M12 3 4.5 6v6c0 4.6 3.2 7.8 7.5 9 4.3-1.2 7.5-4.4 7.5-9V6z"/><path d="m9 12 2 2 4-4"/>"#,
    ),
    (
        "bot",
        r#"<rect x="4.5" y="7.5" width="15" height="12" rx="3"/><path d="M12 3.5v4M9.5 13v.2M14.5 13v.2M9.5 16.5h5"/>"#,
    ),
    (
        "board",
        r#"<rect x="3" y="4" width="18" height="16" rx="2.5"/><path d="M9 4v16M15 4v16"/>"#,
    ),
    (
        "timer",
        r#"<circle cx="12" cy="13.5" r="7.5"/><path d="M12 10v3.5l2 2M10 2.5h4"/>"#,
    ),
    ("chat", r#"<path d="M4.5 5.5h15v10h-10l-5 4z"/>"#),
    ("check", r#"<path d="m5 12.5 4.5 4.5L19 7.5"/>"#),
    ("circle", r#"<circle cx="12" cy="12" r="8.5"/>"#),
    (
        "ccheck",
        r#"<circle cx="12" cy="12" r="8.5"/><path d="m8.5 12.3 2.4 2.4 4.6-5"/>"#,
    ),
    (
        "stash",
        r#"<path d="M4 7h16v12a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1z"/><path d="M3 4h18v3H3zM10 11h4"/>"#,
    ),
    ("dots", r#"<path d="M5 12h.2M12 12h.2M19 12h.2"/>"#),
    (
        "gh",
        r#"<circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="3"/>"#,
    ),
    (
        "inbox",
        r#"<path d="M3 13h5l1.5 3h5L16 13h5"/><path d="M5.5 5h13L21 13v5a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-5z"/>"#,
    ),
    (
        "gauge",
        r#"<path d="M4 17a8 8 0 1 1 16 0"/><path d="m12 15 4-5"/>"#,
    ),
    ("linear", r#"<path d="M12 3 21 12 12 21 3 12z"/>"#),
    ("x", r#"<path d="M6 6l12 12M18 6 6 18"/>"#),
    ("left", r#"<path d="M19 12H5M11 18l-6-6 6-6"/>"#),
    (
        "monitor",
        r#"<rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/>"#,
    ),
    (
        "tablet",
        r#"<rect x="5" y="3" width="14" height="18" rx="2"/><path d="M11 18h2"/>"#,
    ),
    (
        "phone",
        r#"<rect x="7.5" y="3" width="9" height="18" rx="2"/><path d="M11 18h2"/>"#,
    ),
    (
        "pointer",
        r#"<path d="M5.5 3.5 18 10l-5.5 1.8L10.5 17.5z"/>"#,
    ),
    (
        "moon",
        r#"<path d="M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5z"/>"#,
    ),
    (
        "sun",
        r#"<circle cx="12" cy="12" r="4"/><path d="M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M5.3 18.7l1.4-1.4M17.3 6.7l1.4-1.4"/>"#,
    ),
    (
        "sidebar",
        r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M9 4v16"/>"#,
    ),
    ("download", r#"<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>"#),
    ("upload", r#"<path d="M12 16V5M7 10l5-5 5 5M5 20h14"/>"#),
    (
        "cloud",
        r#"<path d="M7 18a4.5 4.5 0 0 1-.6-8.96A6 6 0 0 1 18 9.5a4 4 0 0 1-.5 8.5z"/>"#,
    ),
    (
        "box",
        r#"<path d="m12 3 8 4.5v9L12 21l-8-4.5v-9z"/><path d="m4 7.5 8 4.5 8-4.5M12 12v9"/>"#,
    ),
    (
        "users",
        r#"<circle cx="9" cy="8" r="3.5"/><path d="M3 20a6 6 0 0 1 12 0"/><path d="M16 4.5a3.5 3.5 0 0 1 0 7M18 14.5a6 6 0 0 1 3 5.5"/>"#,
    ),
    (
        "camera",
        r#"<path d="M3.5 8.5a2 2 0 0 1 2-2h2l1.5-2h6l1.5 2h2a2 2 0 0 1 2 2V18a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/><circle cx="12" cy="13" r="3.5"/>"#,
    ),
    (
        "star",
        r#"<path d="m12 3.5 2.6 5.3 5.9.9-4.25 4.1 1 5.85L12 16.9l-5.25 2.75 1-5.85L3.5 9.7l5.9-.9z"/>"#,
    ),
];

/// One stroke of an icon in the 24 × 24 box, and whether it closes.
type Line = (Vec<Pos2>, bool);

static PARSED: LazyLock<HashMap<&'static str, Vec<Line>>> = LazyLock::new(|| {
    ICONS
        .iter()
        .map(|(name, svg)| (*name, parse_svg(svg)))
        .collect()
});

/// Whether `name` is one of the icons.
pub fn has(name: &str) -> bool {
    PARSED.contains_key(name)
}

/// Paint icon `name` centred at `c`, `size` points wide; nothing for an unknown name.
pub fn paint(painter: &egui::Painter, name: &str, c: Pos2, size: f32, color: Color32) {
    let Some(lines) = PARSED.get(name) else {
        return;
    };
    let k = size / 24.0;
    let o = c - egui::vec2(12.0 * k, 12.0 * k);
    let width = (1.75 * k).max(1.15);
    let stroke = Stroke::new(width, color);
    for (pts, closed) in lines {
        let pts: Vec<Pos2> = pts.iter().map(|p| o + p.to_vec2() * k).collect();
        if pts.len() == 2 && pts[0].distance(pts[1]) < 0.6 {
            // a dot ("M12 16.4v.2")
            painter.circle_filled(pts[0], width * 0.75, color);
        } else if *closed {
            painter.add(Shape::closed_line(pts, stroke));
        } else {
            // round the open ends so short strokes don't look clipped
            painter.circle_filled(pts[0], width / 2.0, color);
            painter.circle_filled(*pts.last().unwrap_or(&pts[0]), width / 2.0, color);
            painter.add(Shape::line(pts, stroke));
        }
    }
}

// ---------------------------------------------------------------------------
// A tiny SVG subset: <path d>, <circle>, <rect rx> → polylines (pure, unit-tested)
// ---------------------------------------------------------------------------

fn attr(el: &str, name: &str) -> Option<String> {
    let key = format!(" {name}=\"");
    let i = el.find(&key)? + key.len();
    let j = el[i..].find('"')? + i;
    Some(el[i..j].to_string())
}

fn num(el: &str, name: &str) -> f32 {
    attr(el, name).and_then(|v| v.parse().ok()).unwrap_or(0.0)
}

fn parse_svg(svg: &str) -> Vec<Line> {
    let mut out = Vec::new();
    for el in svg.split('<').filter(|e| !e.trim().is_empty()) {
        let el = format!(" {}", el.trim_end_matches('>').trim_end_matches('/'));
        if el.starts_with(" path") {
            if let Some(d) = attr(&el, "d") {
                out.extend(parse_path(&d));
            }
        } else if el.starts_with(" circle") {
            let (cx, cy, r) = (num(&el, "cx"), num(&el, "cy"), num(&el, "r"));
            let n = 32;
            let pts = (0..n)
                .map(|i| {
                    let a = i as f32 / n as f32 * std::f32::consts::TAU;
                    pos2(cx + r * a.cos(), cy + r * a.sin())
                })
                .collect();
            out.push((pts, true));
        } else if el.starts_with(" rect") {
            let (x, y, w, h) = (
                num(&el, "x"),
                num(&el, "y"),
                num(&el, "width"),
                num(&el, "height"),
            );
            let r = num(&el, "rx").min(w / 2.0).min(h / 2.0);
            out.push((rounded_rect(x, y, w, h, r), true));
        }
    }
    out
}

fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Vec<Pos2> {
    if r <= 0.0 {
        return vec![
            pos2(x, y),
            pos2(x + w, y),
            pos2(x + w, y + h),
            pos2(x, y + h),
        ];
    }
    let mut pts = Vec::new();
    // corners clockwise from top-right: centre, start angle
    let corners = [
        (pos2(x + w - r, y + r), -90.0f32),
        (pos2(x + w - r, y + h - r), 0.0),
        (pos2(x + r, y + h - r), 90.0),
        (pos2(x + r, y + r), 180.0),
    ];
    for (c, a0) in corners {
        for i in 0..=6 {
            let a = (a0 + i as f32 * 15.0).to_radians();
            pts.push(pos2(c.x + r * a.cos(), c.y + r * a.sin()));
        }
    }
    pts
}

/// Numbers and command letters of a path's `d`.
fn tokens(d: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let b = d.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        if c.is_ascii_alphabetic() {
            out.push(Tok::Cmd(c));
            i += 1;
        } else if c == '-' || c == '.' || c.is_ascii_digit() {
            let start = i;
            let mut seen_dot = c == '.';
            i += 1;
            while i < b.len() {
                let ch = b[i] as char;
                if ch.is_ascii_digit() {
                    i += 1;
                } else if ch == '.' && !seen_dot {
                    seen_dot = true;
                    i += 1;
                } else {
                    break;
                }
            }
            if let Ok(v) = d[start..i].parse::<f32>() {
                out.push(Tok::Num(v));
            }
        } else {
            i += 1;
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tok {
    Cmd(char),
    Num(f32),
}

fn parse_path(d: &str) -> Vec<Line> {
    let toks = tokens(d);
    let mut lines: Vec<Line> = Vec::new();
    let mut cur: Vec<Pos2> = Vec::new();
    let mut p = pos2(0.0, 0.0);
    let mut start = p;
    let mut last_ctrl: Option<Pos2> = None;
    let mut cmd = 'M';
    let mut i = 0;
    let nums = |i: &mut usize, n: usize| -> Option<Vec<f32>> {
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            match toks.get(*i) {
                Some(Tok::Num(x)) => {
                    v.push(*x);
                    *i += 1;
                }
                _ => return None,
            }
        }
        Some(v)
    };
    let flush = |cur: &mut Vec<Pos2>, lines: &mut Vec<Line>, closed: bool| {
        if cur.len() >= 2 {
            lines.push((std::mem::take(cur), closed));
        } else {
            cur.clear();
        }
    };
    while i < toks.len() {
        if let Tok::Cmd(c) = toks[i] {
            cmd = c;
            i += 1;
            if c == 'z' || c == 'Z' {
                flush(&mut cur, &mut lines, true);
                p = start;
                continue;
            }
        }
        let rel = cmd.is_ascii_lowercase();
        let base = if rel { p } else { pos2(0.0, 0.0) };
        let at = |x: f32, y: f32| pos2(base.x + x, base.y + y);
        match cmd.to_ascii_uppercase() {
            'M' => {
                let Some(v) = nums(&mut i, 2) else { break };
                flush(&mut cur, &mut lines, false);
                p = at(v[0], v[1]);
                start = p;
                cur.push(p);
                // more pairs after M are line-tos
                cmd = if rel { 'l' } else { 'L' };
                last_ctrl = None;
            }
            'L' => {
                let Some(v) = nums(&mut i, 2) else { break };
                p = at(v[0], v[1]);
                cur.push(p);
                last_ctrl = None;
            }
            'H' => {
                let Some(v) = nums(&mut i, 1) else { break };
                p = pos2(if rel { p.x + v[0] } else { v[0] }, p.y);
                cur.push(p);
                last_ctrl = None;
            }
            'V' => {
                let Some(v) = nums(&mut i, 1) else { break };
                p = pos2(p.x, if rel { p.y + v[0] } else { v[0] });
                cur.push(p);
                last_ctrl = None;
            }
            'C' | 'S' => {
                let s = cmd.eq_ignore_ascii_case(&'S');
                let Some(v) = nums(&mut i, if s { 4 } else { 6 }) else {
                    break;
                };
                let (c1, c2, end) = if s {
                    let c1 = last_ctrl.map(|c| p + (p - c)).unwrap_or(p);
                    (c1, at(v[0], v[1]), at(v[2], v[3]))
                } else {
                    (at(v[0], v[1]), at(v[2], v[3]), at(v[4], v[5]))
                };
                for k in 1..=10 {
                    let t = k as f32 / 10.0;
                    let u = 1.0 - t;
                    let q = p.to_vec2() * (u * u * u)
                        + c1.to_vec2() * (3.0 * u * u * t)
                        + c2.to_vec2() * (3.0 * u * t * t)
                        + end.to_vec2() * (t * t * t);
                    cur.push(q.to_pos2());
                }
                last_ctrl = Some(c2);
                p = end;
            }
            'Q' => {
                let Some(v) = nums(&mut i, 4) else { break };
                let (c1, end) = (at(v[0], v[1]), at(v[2], v[3]));
                for k in 1..=8 {
                    let t = k as f32 / 8.0;
                    let u = 1.0 - t;
                    let q = p.to_vec2() * (u * u)
                        + c1.to_vec2() * (2.0 * u * t)
                        + end.to_vec2() * (t * t);
                    cur.push(q.to_pos2());
                }
                last_ctrl = None;
                p = end;
            }
            'A' => {
                let Some(v) = nums(&mut i, 7) else { break };
                let end = at(v[5], v[6]);
                cur.extend(arc(p, v[0], v[1], v[2], v[3] != 0.0, v[4] != 0.0, end));
                last_ctrl = None;
                p = end;
            }
            _ => {
                i += 1;
            }
        }
        if cur.is_empty() {
            cur.push(p);
        }
    }
    flush(&mut cur, &mut lines, false);
    lines
}

/// Points along an SVG elliptical arc from `p0` to `p1` (SVG 1.1 F.6.5), `p0` excluded.
fn arc(p0: Pos2, rx: f32, ry: f32, rot_deg: f32, large: bool, sweep: bool, p1: Pos2) -> Vec<Pos2> {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx < 1e-4 || ry < 1e-4 || p0 == p1 {
        return vec![p1];
    }
    let phi = rot_deg.to_radians();
    let (sin, cos) = phi.sin_cos();
    let dx = (p0.x - p1.x) / 2.0;
    let dy = (p0.y - p1.y) / 2.0;
    let x1 = cos * dx + sin * dy;
    let y1 = -sin * dx + cos * dy;
    let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut coef = (num / den).max(0.0).sqrt();
    if large == sweep {
        coef = -coef;
    }
    let cx1 = coef * rx * y1 / ry;
    let cy1 = -coef * ry * x1 / rx;
    let cx = cos * cx1 - sin * cy1 + (p0.x + p1.x) / 2.0;
    let cy = sin * cx1 + cos * cy1 + (p0.y + p1.y) / 2.0;
    let angle = |ux: f32, uy: f32, vx: f32, vy: f32| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
    let t1 = angle(1.0, 0.0, (x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut dt = angle(
        (x1 - cx1) / rx,
        (y1 - cy1) / ry,
        (-x1 - cx1) / rx,
        (-y1 - cy1) / ry,
    );
    if !sweep && dt > 0.0 {
        dt -= std::f32::consts::TAU;
    } else if sweep && dt < 0.0 {
        dt += std::f32::consts::TAU;
    }
    let n = ((dt.abs() / std::f32::consts::TAU) * 32.0).ceil().max(2.0) as usize;
    (1..=n)
        .map(|k| {
            let t = t1 + dt * k as f32 / n as f32;
            let (st, ct) = t.sin_cos();
            pos2(
                cx + cos * rx * ct - sin * ry * st,
                cy + sin * rx * ct + cos * ry * st,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: Pos2, b: Pos2) -> bool {
        a.distance(b) < 0.05
    }

    #[test]
    fn every_icon_parses_into_strokes_inside_its_box() {
        for (name, _) in ICONS {
            let lines = &PARSED[name];
            assert!(!lines.is_empty(), "{name} has no strokes");
            for (pts, _) in lines {
                assert!(pts.len() >= 2, "{name}: a stroke needs two points");
                for p in pts {
                    assert!(
                        (-0.5..=24.5).contains(&p.x) && (-0.5..=24.5).contains(&p.y),
                        "{name}: {p:?} is outside the box"
                    );
                }
            }
        }
    }

    #[test]
    fn paths_follow_absolute_and_relative_commands() {
        // M, implicit line-tos, h / v, relative l, z
        let l = parse_path("M3 4 5 4h2v3l-4 0z");
        assert_eq!(l.len(), 1);
        let (pts, closed) = &l[0];
        assert!(*closed);
        let want = [(3.0, 4.0), (5.0, 4.0), (7.0, 4.0), (7.0, 7.0), (3.0, 7.0)];
        assert_eq!(pts.len(), want.len());
        for (p, w) in pts.iter().zip(want) {
            assert!(near(*p, pos2(w.0, w.1)), "{p:?} vs {w:?}");
        }
        // two subpaths
        assert_eq!(parse_path("M4 6h10M17 6h3").len(), 2);
        // numbers glued together: "-1.8.7" = -1.8, .7
        let t = tokens("l-1.8.7");
        assert_eq!(t[1..], [Tok::Num(-1.8), Tok::Num(0.7)]);
    }

    #[test]
    fn arcs_and_curves_end_where_they_should() {
        // a quarter circle of radius 9 from (18, 8.5) sweeping to (9, 17.5)
        let l = parse_path("M18 8.5a9 9 0 0 1-9 9");
        let pts = &l[0].0;
        assert!(near(*pts.last().unwrap(), pos2(9.0, 17.5)));
        // every point stays on the circle around (9, 8.5)
        for p in pts {
            assert!((p.distance(pos2(9.0, 8.5)) - 9.0).abs() < 0.05, "{p:?}");
        }
        let c = parse_path("M6 9a6 6 0 0 1 12 0c0 6.5 2.5 8 2.5 8");
        assert!(near(*c[0].0.last().unwrap(), pos2(20.5, 17.0)));
    }

    #[test]
    fn circles_and_rects_close() {
        let c = parse_svg(r#"<circle cx="12" cy="12" r="8.5"/>"#);
        assert!(
            c[0].1
                && c[0]
                    .0
                    .iter()
                    .all(|p| (p.distance(pos2(12.0, 12.0)) - 8.5).abs() < 0.01)
        );
        let r = parse_svg(r#"<rect x="3" y="3" width="18" height="18" rx="4"/>"#);
        assert!(r[0].1);
        assert!(r[0].0.iter().all(|p| p.x >= 2.99 && p.x <= 21.01));
        assert!(has("branch") && !has("⎇"));
    }
}
