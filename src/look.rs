//! Building blocks of the FoxTrace look, shared by the pages: the page header (overline, title,
//! lead, actions), buttons with a line icon, cards with a header row, number tiles and chips.
//! Colours come from `theme::pal`, so both themes work.

// some of these are only used by the pages still being moved to the new look
#![allow(dead_code)]

use crate::icons;
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Rect, Response, Sense, Stroke};

/// Small caps with letter spacing ("GIT · SHOP-API · MAIN").
pub fn overline_job(text: &str, color: Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut f = egui::TextFormat::simple(FontId::proportional(11.0), color);
    f.extra_letter_spacing = 1.5;
    f.coords.push("wght", theme::SEMIBOLD);
    job.append(&text.to_uppercase(), 0.0, f);
    job
}

/// A page's header: overline, title, a lead line, and the page's actions on the right
/// (`actions` is laid out right to left, so add the primary button first).
pub fn page_header<R>(
    ui: &mut egui::Ui,
    overline: &str,
    title: &str,
    lead: &str,
    actions: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let p = pal(ui);
    let mut out = None;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if !overline.is_empty() {
                ui.label(overline_job(overline, p.faint));
                ui.add_space(6.0);
            }
            let mut job = theme::weighted_job(title, 28.0, theme::BOLD, p.text_strong);
            job.wrap = egui::text::TextWrapping::truncate_at_width(ui.available_width().max(40.0));
            ui.label(job);
            if !lead.is_empty() {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(lead).size(13.5).color(p.subtext));
            }
        });
        out = Some(
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Max), |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                actions(ui)
            })
            .inner,
        );
    });
    out.expect("drawn")
}

/// How a [`button`] looks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Filled with the accent (the page's main action).
    Primary,
    /// White with a thin border.
    Secondary,
    /// Text only, in the accent colour ("Board →").
    Link,
}

/// A button with an optional line icon (`icon` = an `icons.rs` name or ""). `small` = 32 pt
/// tall instead of 38.
pub fn button(
    ui: &mut egui::Ui,
    icon: &str,
    label: &str,
    kind: Kind,
    small: bool,
    enabled: bool,
) -> Response {
    let p = pal(ui);
    let (h, size) = if small { (32.0, 12.5) } else { (38.0, 13.5) };
    let fg = match kind {
        Kind::Primary => p.on_accent,
        Kind::Secondary => p.text_strong,
        Kind::Link => {
            if p.dark {
                p.accent_hover
            } else {
                p.accent
            }
        }
    };
    let mut job = theme::weighted_job(label, size, theme::SEMIBOLD, Color32::PLACEHOLDER);
    job.wrap.max_rows = 1;
    let g = ui.painter().layout_job(job);
    let icon_only = label.is_empty();
    let icon_w = if icon.is_empty() {
        0.0
    } else if icon_only {
        size + 2.0
    } else {
        size + 7.0
    };
    let pad = if kind == Kind::Link {
        4.0
    } else if icon_only {
        (h - size - 2.0) / 2.0
    } else {
        14.0
    };
    let w = pad * 2.0 + icon_w + g.size().x;
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), sense);
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let hover = enabled && resp.hovered();
    let painter = ui.painter();
    match kind {
        Kind::Primary => {
            let fill = if !enabled {
                theme::alpha(p.accent, 0.45)
            } else if hover {
                darker(p.accent, p.dark)
            } else {
                p.accent
            };
            painter.rect_filled(rect, 10.0, fill);
        }
        Kind::Secondary => {
            painter.rect(
                rect,
                10.0,
                if hover { p.hover } else { p.raised },
                Stroke::new(1.0, p.border_strong),
                egui::StrokeKind::Inside,
            );
        }
        Kind::Link => {
            if hover {
                painter.rect_filled(rect, 8.0, p.hover);
            }
        }
    }
    let fg = if enabled { fg } else { theme::alpha(fg, 0.6) };
    let mut x = rect.left() + pad;
    if !icon.is_empty() {
        icons::paint(
            painter,
            icon,
            pos2(x + size / 2.0, rect.center().y),
            size + 2.0,
            fg,
        );
        x += icon_w;
    }
    painter.galley(pos2(x, rect.center().y - g.size().y / 2.0), g, fg);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

fn darker(c: Color32, dark: bool) -> Color32 {
    let k = if dark { 1.12 } else { 0.86 };
    let f = |v: u8| ((v as f32 * k).min(255.0)) as u8;
    Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
}

/// A card: white, thin border, 14 pt corners. `body` draws inside (no margin — use
/// [`card_header`] and [`card_row`] or add your own).
pub fn card<R>(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let p = pal(ui);
    egui::Frame::new()
        .fill(p.raised)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(14.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            body(ui)
        })
        .inner
}

/// A tinted card (FoxTrace's green hero card; `color` = the tint, e.g. the accent or yellow).
pub fn tinted_card<R>(
    ui: &mut egui::Ui,
    color: Color32,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let p = pal(ui);
    let fill = if p.dark {
        theme::alpha(color, 0.10)
    } else {
        mix(Color32::WHITE, color, 0.07)
    };
    let edge = if p.dark {
        theme::alpha(color, 0.35)
    } else {
        mix(Color32::WHITE, color, 0.22)
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, edge))
        .corner_radius(16.0)
        .inner_margin(egui::Margin::symmetric(20, 18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui)
        })
        .inner
}

/// `a` mixed with `b` (`t` = how much of `b`).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// A card's header row: title in semibold, then whatever `right` adds at the right (links,
/// chips, segmented controls; right to left), a line under it.
pub fn card_header<R>(ui: &mut egui::Ui, title: &str, right: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let p = pal(ui);
    let r = egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 20,
            right: 16,
            top: 12,
            bottom: 12,
        })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(28.0);
                ui.label(theme::weighted_job(
                    title,
                    14.5,
                    theme::SEMIBOLD,
                    p.text_strong,
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right)
                    .inner
            })
            .inner
        })
        .inner;
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment(
        [line.left_center(), line.right_center()],
        Stroke::new(1.0, p.border),
    );
    r
}

/// A square icon tile (40 pt; FoxTrace's white rounded square with a green line icon).
pub fn icon_tile(ui: &mut egui::Ui, icon: &str, color: Color32, size: f32) -> Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let fill = if p.dark {
        theme::alpha(color, 0.12)
    } else {
        mix(Color32::WHITE, color, 0.06)
    };
    ui.painter().rect(
        rect,
        size * 0.27,
        fill,
        Stroke::new(1.0, mix(p.raised, color, 0.22)),
        egui::StrokeKind::Inside,
    );
    icons::paint(ui.painter(), icon, rect.center(), size * 0.5, color);
    resp
}

/// A number tile: label, icon at the top right, a big number, a foot line (and an optional
/// 0..1 bar under the number). `width` = the tile's width.
pub struct Tile<'a> {
    pub label: &'a str,
    pub icon: &'a str,
    pub value: &'a str,
    pub value_color: Option<Color32>,
    pub foot: &'a str,
    pub bar: Option<f32>,
}

pub fn tile(ui: &mut egui::Ui, t: &Tile<'_>, width: f32) -> Response {
    let p = pal(ui);
    let h = if t.bar.is_some() { 128.0 } else { 116.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(width, h), Sense::click());
    let painter = ui.painter();
    painter.rect(
        rect,
        14.0,
        p.raised,
        Stroke::new(
            1.0,
            if resp.hovered() {
                p.border_strong
            } else {
                p.border
            },
        ),
        egui::StrokeKind::Inside,
    );
    let x = rect.left() + 18.0;
    painter.text(
        pos2(x, rect.top() + 24.0),
        egui::Align2::LEFT_CENTER,
        t.label,
        FontId::proportional(12.5),
        p.subtext,
    );
    icons::paint(
        painter,
        t.icon,
        pos2(rect.right() - 24.0, rect.top() + 24.0),
        17.0,
        p.faint,
    );
    let vc = t.value_color.unwrap_or(p.text_strong);
    let g = painter.layout_job(theme::weighted_job(t.value, 32.0, theme::BOLD, vc));
    painter.galley(pos2(x, rect.top() + 42.0), g, vc);
    let mut y = rect.top() + 92.0;
    if let Some(v) = t.bar {
        let bar = Rect::from_min_size(pos2(x, y - 6.0), vec2(rect.width() - 36.0, 6.0));
        painter.rect_filled(bar, 3.0, p.surface1);
        let mut fill = bar;
        fill.set_width(bar.width() * v.clamp(0.0, 1.0));
        painter.rect_filled(fill, 3.0, if v >= 0.9 { p.red } else { p.accent });
        y += 12.0;
    }
    let g = crate::nav::ellipsized(
        painter,
        t.foot,
        FontId::proportional(12.0),
        p.faint,
        rect.width() - 36.0,
    );
    painter.galley(pos2(x, y), g, p.faint);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A coloured chip with a dot ("● Ready"); the same as the top bar's.
pub fn chip(ui: &mut egui::Ui, text: &str, color: Color32) -> Response {
    theme::status_chip(ui, text, color)
}

// ---------------------------------------------------------------------------
// More building blocks (Home): segmented control, pickers, checkbox, links, tiles of a fixed
// height, a card header with something next to its title.
// ---------------------------------------------------------------------------

/// FoxTrace's segmented control ("All 6 · Needs you 1 · Working 2"): a pale rounded track, the
/// picked option white and semibold. 32 pt tall. `id` keeps the segments' ids stable (never
/// auto ids). Returns true when the pick changed.
pub fn seg(ui: &mut egui::Ui, id: egui::Id, options: &[&str], selected: &mut usize) -> bool {
    let p = pal(ui);
    let painter = ui.painter().clone();
    let jobs: Vec<_> = options
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let w = if i == *selected {
                theme::SEMIBOLD
            } else {
                theme::MEDIUM
            };
            painter.layout_job(theme::weighted_job(o, 12.0, w, Color32::PLACEHOLDER))
        })
        .collect();
    let widths: Vec<f32> = jobs.iter().map(|g| g.size().x + 20.0).collect();
    let total = widths.iter().sum::<f32>() + 6.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, 32.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    painter.rect(
        rect,
        9.0,
        p.surface0,
        Stroke::new(1.0, p.border_strong),
        egui::StrokeKind::Inside,
    );
    let mut changed = false;
    let mut x = rect.left() + 3.0;
    for (i, (g, w)) in jobs.into_iter().zip(&widths).enumerate() {
        let r = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(*w, 26.0));
        let resp = ui
            .interact(r, id.with(("seg", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let on = *selected == i;
        if on {
            painter.rect_filled(
                r.translate(vec2(0.0, 1.0)),
                7.0,
                theme::alpha(Color32::BLACK, 0.07),
            );
            painter.rect_filled(r, 7.0, if p.dark { p.surface2 } else { p.raised });
        } else if resp.hovered() {
            painter.rect_filled(r, 7.0, p.hover);
        }
        let c = if on { p.text_strong } else { p.subtext };
        painter.galley(r.center() - g.size() / 2.0, g, c);
        if resp.clicked() && !on {
            *selected = i;
            changed = true;
        }
        x += w;
    }
    changed
}

/// What a [`picker`] shows before its text.
#[derive(Clone, Copy)]
pub enum Lead<'a> {
    None,
    /// A line icon (an `icons.rs` name).
    Icon(&'a str),
    /// A small coloured square with initials (a project).
    Square(&'a str, Color32),
}

/// A dropdown-looking field (FoxTrace's white rounded picker): lead, text, a chevron; 32 pt
/// tall, clicks on `id` (stable — attach the menu with `egui::Popup::menu(&resp)`).
pub fn picker(ui: &mut egui::Ui, id: egui::Id, lead: Lead<'_>, text: &str) -> Response {
    let p = pal(ui);
    let mut job = theme::weighted_job(text, 12.5, theme::MEDIUM, Color32::PLACEHOLDER);
    job.wrap = egui::text::TextWrapping {
        max_width: 260.0,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let g = ui.painter().layout_job(job);
    let lead_w = match lead {
        Lead::None => 0.0,
        Lead::Icon(_) => 21.0,
        Lead::Square(..) => 25.0,
    };
    let w = 10.0 + lead_w + g.size().x + 8.0 + 12.0 + 9.0;
    let (rect, _) = ui.allocate_exact_size(vec2(w, 32.0), Sense::hover());
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter();
    painter.rect(
        rect,
        9.0,
        if resp.hovered() { p.hover } else { p.input },
        Stroke::new(
            1.0,
            if resp.hovered() {
                mix(p.border_strong, p.accent, 0.35)
            } else {
                p.border_strong
            },
        ),
        egui::StrokeKind::Inside,
    );
    let cy = rect.center().y;
    let x = rect.left() + 10.0;
    match lead {
        Lead::None => {}
        Lead::Icon(name) => {
            icons::paint(painter, name, pos2(x + 7.0, cy), 14.0, p.subtext);
        }
        Lead::Square(initials, color) => {
            let sq = Rect::from_center_size(pos2(x + 9.0, cy), vec2(18.0, 18.0));
            painter.rect_filled(sq, 5.0, color);
            painter.text(
                sq.center(),
                egui::Align2::CENTER_CENTER,
                initials,
                FontId::proportional(8.0),
                Color32::WHITE,
            );
        }
    }
    painter.galley(pos2(x + lead_w, cy - g.size().y / 2.0), g, p.text);
    icons::paint(
        painter,
        "chev",
        pos2(rect.right() - 15.0, cy),
        12.0,
        p.faint,
    );
    resp
}

/// A checkbox with a label (FoxTrace's square box, accent when ticked). `clicked()` = toggle.
pub fn check(ui: &mut egui::Ui, id: egui::Id, on: bool, label: &str) -> Response {
    let p = pal(ui);
    let g = ui.painter().layout_job(theme::weighted_job(
        label,
        12.5,
        theme::MEDIUM,
        Color32::PLACEHOLDER,
    ));
    let w = 16.0 + 8.0 + g.size().x + 6.0;
    let (rect, _) = ui.allocate_exact_size(vec2(w, 32.0), Sense::hover());
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter();
    let b = Rect::from_center_size(pos2(rect.left() + 8.0, rect.center().y), vec2(16.0, 16.0));
    if on {
        painter.rect_filled(b, 4.0, p.accent);
        icons::paint(painter, "check", b.center(), 12.0, p.on_accent);
    } else {
        painter.rect(
            b,
            4.0,
            p.input,
            Stroke::new(
                1.5,
                if resp.hovered() {
                    p.accent
                } else {
                    mix(p.border_strong, p.faint, 0.45)
                },
            ),
            egui::StrokeKind::Inside,
        );
    }
    painter.galley(
        pos2(b.right() + 8.0, rect.center().y - g.size().y / 2.0),
        g,
        p.text,
    );
    resp
}

/// A text link in the accent colour with an arrow after it ("Board →").
pub fn link(ui: &mut egui::Ui, label: &str) -> Response {
    let p = pal(ui);
    let fg = if p.dark { p.accent_hover } else { p.accent };
    let g = ui.painter().layout_job(theme::weighted_job(
        label,
        12.5,
        theme::SEMIBOLD,
        Color32::PLACEHOLDER,
    ));
    let w = 4.0 + g.size().x + 5.0 + 13.0 + 4.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(rect, 7.0, p.hover);
    }
    let cy = rect.center().y;
    painter.galley(pos2(rect.left() + 4.0, cy - g.size().y / 2.0), g, fg);
    icons::paint(painter, "right", pos2(rect.right() - 10.5, cy), 13.0, fg);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A card header like [`card_header`], with `after` drawn right after the title (a segmented
/// filter) and `right` at the right edge (right to left).
pub fn card_header_with<R>(
    ui: &mut egui::Ui,
    title: &str,
    after: impl FnOnce(&mut egui::Ui),
    right: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let p = pal(ui);
    let r = egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 20,
            right: 16,
            top: 12,
            bottom: 12,
        })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(32.0);
                ui.label(theme::weighted_job(
                    title,
                    14.5,
                    theme::SEMIBOLD,
                    p.text_strong,
                ));
                ui.add_space(8.0);
                after(ui);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right)
                    .inner
            })
            .inner
        })
        .inner;
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment(
        [line.left_center(), line.right_center()],
        Stroke::new(1.0, p.border),
    );
    r
}

/// [`icon_tile`] for rows that paint themselves.
pub fn paint_icon_tile(ui: &egui::Ui, rect: Rect, icon: &str, color: Color32) {
    let p = pal(ui);
    let fill = if p.dark {
        theme::alpha(color, 0.12)
    } else {
        mix(Color32::WHITE, color, 0.06)
    };
    let painter = ui.painter();
    painter.rect(
        rect,
        rect.height() * 0.27,
        fill,
        Stroke::new(1.0, mix(p.raised, color, 0.22)),
        egui::StrokeKind::Inside,
    );
    icons::paint(painter, icon, rect.center(), rect.height() * 0.45, color);
}

/// [`tile`] at a given height (tiles in a row keep one height whether they have a bar or not),
/// clicked through `id`; `foot_parts` = the foot line as coloured runs (empty = `t.foot` in the
/// faint colour).
pub fn tile_sized(
    ui: &mut egui::Ui,
    id: egui::Id,
    t: &Tile<'_>,
    foot_parts: &[(&str, Color32)],
    width: f32,
    height: f32,
) -> Response {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let resp = ui.interact(rect, id, Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter();
    painter.rect(
        rect,
        14.0,
        if resp.hovered() { p.stripe } else { p.raised },
        Stroke::new(
            1.0,
            if resp.hovered() {
                p.border_strong
            } else {
                p.border
            },
        ),
        egui::StrokeKind::Inside,
    );
    let x = rect.left() + 18.0;
    let inner = rect.width() - 36.0;
    let label = crate::nav::ellipsized(
        painter,
        t.label,
        FontId::proportional(12.5),
        p.subtext,
        inner - 26.0,
    );
    painter.galley(
        pos2(x, rect.top() + 24.0 - label.size().y / 2.0),
        label,
        p.subtext,
    );
    icons::paint(
        painter,
        t.icon,
        pos2(rect.right() - 24.0, rect.top() + 24.0),
        17.0,
        p.faint,
    );
    let vc = t.value_color.unwrap_or(p.text_strong);
    let g = painter.layout_job(theme::weighted_job(t.value, 32.0, theme::BOLD, vc));
    painter.galley(pos2(x, rect.top() + 40.0), g, vc);
    let mut y = rect.top() + 90.0;
    if let Some(v) = t.bar {
        let bar = Rect::from_min_size(pos2(x, y - 4.0), vec2(inner, 6.0));
        painter.rect_filled(bar, 3.0, p.surface1);
        let mut fill = bar;
        fill.set_width((bar.width() * v.clamp(0.0, 1.0)).max(3.0));
        let c = if v >= 0.9 {
            p.red
        } else if v >= 0.75 {
            p.yellow
        } else {
            p.accent
        };
        painter.rect_filled(fill, 3.0, c);
        y += 14.0;
    }
    let mut job = egui::text::LayoutJob::default();
    if foot_parts.is_empty() {
        job.append(
            t.foot,
            0.0,
            egui::TextFormat::simple(FontId::proportional(12.0), p.faint),
        );
    }
    for (s, c) in foot_parts {
        job.append(
            s,
            0.0,
            egui::TextFormat::simple(FontId::proportional(12.0), *c),
        );
    }
    job.wrap = egui::text::TextWrapping {
        max_width: inner.max(8.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let g = painter.layout_job(job);
    painter.galley(pos2(x, y), g, p.faint);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}
