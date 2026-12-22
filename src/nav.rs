//! The chat-first shell's building blocks, drawn from plain data (`app/sidebar.rs` builds the
//! data and applies what was clicked):
//!
//! - the sidebar — rows of Search · Inbox · Tasks · Automations (`item`), the "PROJECTS"
//!   heading with its `+` (`side_heading`), every open project (`tree_project`: its square,
//!   name, needs-you count, working spinner, live-run / ClickUp dots) with its chats and its own
//!   folder under it (`tree_row` with a [`Lead`]), the foot's `icon_button`s and `avatar`;
//! - the tab strip of the shown project (`tab`) and the status bar (`status_item`);
//! - the git sidebar of the Git tab: `views::section` / `side_row` draw its sections with
//!   `section_header` and the rows here.

pub mod board;
pub mod model;

use crate::agents::overview::Group as ChatGroup;
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Rect, Response, Sense, Stroke};

/// Menu text size (the mockup's 12.5 px).
const FONT: f32 = 12.5;

/// One line of text cut with "…" to `max_w`.
pub fn ellipsized(
    painter: &egui::Painter,
    text: &str,
    font: FontId,
    color: Color32,
    max_w: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping {
        max_width: max_w.max(8.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    painter.layout_job(job)
}

// ---------------------------------------------------------------------------
// Level 1 — the project rail
// ---------------------------------------------------------------------------

/// What the project's right-click menu asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailMenu {
    Close,
    Reveal,
    Editor,
    TerminalApp,
    CopyPath,
}

/// The GitHub account's avatar (28 pt): the login's first letter on orange → red, a red dot
/// when the account has a problem; `login` None = signed out.
pub fn avatar(ui: &mut egui::Ui, login: Option<&str>, problem: bool) -> Response {
    let p = pal(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    let c = rect.center();
    let painter = ui.painter();
    if r.hovered() {
        painter.circle_filled(c, 16.0, p.hover);
    }
    match login {
        Some(l) => {
            // the mockup's orange → red, as two half discs
            painter.circle_filled(c, 13.0, Color32::from_rgb(229, 83, 75));
            let mut pts = Vec::new();
            for k in 0..=16 {
                let a = std::f32::consts::PI * (0.75 + k as f32 / 16.0);
                pts.push(c + vec2(a.cos(), a.sin()) * 13.0);
            }
            painter.add(egui::Shape::convex_polygon(
                pts,
                Color32::from_rgb(240, 136, 62),
                Stroke::NONE,
            ));
            let letter = l
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_default();
            painter.text(
                c,
                egui::Align2::CENTER_CENTER,
                letter,
                FontId::proportional(13.0),
                Color32::WHITE,
            );
            if problem {
                painter.circle_filled(c + vec2(10.0, 10.0), 4.0, p.red);
            }
        }
        None => {
            painter.circle_stroke(c, 12.0, Stroke::new(1.5, p.border_strong));
            crate::icons::paint(painter, "users", c, 14.0, p.subtext);
        }
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

// ---------------------------------------------------------------------------
// Level 2 — the menu's building blocks
// ---------------------------------------------------------------------------

/// Small caps text with the mockup's letter spacing.
fn caps_job(text: &str, size: f32, color: Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &text.to_uppercase(),
        0.0,
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            extra_letter_spacing: size * 0.12,
            coords: egui::epaint::text::VariationCoords::new([(b"wght", theme::SEMIBOLD)]),
            ..Default::default()
        },
    );
    job
}

pub const LABEL_X: f32 = 40.0;

/// A part of an open group ("▾ BRANCHES  15" in Git): caret, small caps title under the
/// group's name, a count on the right; a click folds it.
pub fn section_header(ui: &mut egui::Ui, title: &str, right: &str, open: bool) -> Response {
    let p = pal(ui);
    let (outer, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    if !ui.is_rect_visible(outer) {
        return resp;
    }
    let rect = Rect::from_min_max(
        pos2(outer.left() + LABEL_X - 16.0, outer.top() + 2.0),
        pos2(outer.right() - 6.0, outer.bottom() - 2.0),
    );
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(rect, 7.0, p.hover);
    }
    let cy = rect.center().y;
    let c = if resp.hovered() { p.text } else { p.subtext };
    theme::paint_caret(painter, pos2(outer.left() + LABEL_X - 7.0, cy), open, c);
    let mut limit = rect.right() - 10.0;
    if !right.is_empty() {
        let g = painter.layout_no_wrap(right.to_string(), FontId::proportional(11.0), p.faint);
        limit -= g.size().x;
        painter.galley(pos2(limit, cy - g.size().y / 2.0), g, p.faint);
        limit -= 8.0;
    }
    let x = outer.left() + LABEL_X;
    let mut job = caps_job(title, 10.5, Color32::PLACEHOLDER);
    job.wrap = egui::text::TextWrapping::truncate_at_width((limit - x).max(8.0));
    let g = painter.layout_job(job);
    painter.galley(pos2(x, cy - g.size().y / 2.0), g, c);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// What a menu row shows on its right.
pub enum Right<'a> {
    None,
    /// Faint text ("7", "origin", "⇧⌘F").
    Faint(&'a str),
    /// A count in a filled pill (Changes 3).
    Badge(&'a str),
    /// Coloured text ("● 1 running", "passing").
    Color(&'a str, Color32),
    /// A count in a tinted pill (Home's Needs you).
    Pill(&'a str, Color32),
}

/// A menu row: icon · label · right. `indent` = extra left padding (Board / Automations under AI).
pub fn item(
    ui: &mut egui::Ui,
    icon: &str,
    label: &str,
    right: Right<'_>,
    selected: bool,
    indent: f32,
) -> Response {
    let p = pal(ui);
    let (outer, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), 29.0), Sense::click_and_drag());
    if !ui.is_rect_visible(outer) {
        return resp;
    }
    let rect = Rect::from_min_max(
        pos2(outer.left() + 6.0, outer.top() + 1.0),
        pos2(outer.right() - 6.0, outer.bottom() - 1.0),
    );
    let painter = ui.painter();
    paint_row_bg(painter, p, rect, selected, resp.hovered());
    let cy = rect.center().y;
    let icon_c = pos2(rect.left() + 10.0 + indent + 8.0, cy);
    let fg = if selected { p.sel_text } else { label_color(p) };
    paint_icon(
        painter,
        icon,
        icon_c,
        if selected { p.accent } else { p.subtext },
    );
    let x = icon_c.x + 8.0 + 8.0;
    let limit = paint_right(painter, p, right, rect.right() - 10.0, cy, selected);
    let g = ellipsized(painter, label, FontId::proportional(FONT), fg, limit - x);
    painter.galley(pos2(x, cy - g.size().y / 2.0), g, fg);
    resp
}

/// A row's right side (text, badge or pill) ending at `limit`; returns where the label must end.
fn paint_right(
    painter: &egui::Painter,
    p: &theme::Palette,
    right: Right<'_>,
    mut limit: f32,
    cy: f32,
    selected: bool,
) -> f32 {
    match right {
        Right::None => {}
        Right::Faint(t) | Right::Color(t, _) => {
            let c = match right {
                Right::Color(_, c) => c,
                _ => p.faint,
            };
            let g = painter.layout_no_wrap(t.to_string(), FontId::proportional(11.0), c);
            limit -= g.size().x;
            painter.galley(pos2(limit, cy - g.size().y / 2.0), g, c);
            limit -= 6.0;
        }
        Right::Badge(t) | Right::Pill(t, _) => {
            let (fill, fg) = match right {
                Right::Pill(_, c) => (theme::alpha(c, 0.16), c),
                _ if selected => (p.accent, p.on_accent),
                _ => (p.surface1, p.text),
            };
            let g = painter.layout_no_wrap(t.to_string(), FontId::proportional(11.0), fg);
            let w = g.size().x + 12.0;
            let r = Rect::from_min_max(pos2(limit - w, cy - 8.0), pos2(limit, cy + 8.0));
            painter.rect_filled(r, 6.0, fill);
            painter.galley(
                pos2(r.center().x - g.size().x / 2.0, cy - g.size().y / 2.0),
                g,
                fg,
            );
            limit -= w + 6.0;
        }
    }
    limit
}

/// A menu row's label: between the palette's subtext and text (the mockup's `--sub`; the UI
/// font is lighter than the mockup's, so a little brighter).
pub fn label_color(p: &theme::Palette) -> Color32 {
    let (a, b) = (p.subtext, p.text);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * 0.35) as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

fn paint_row_bg(
    painter: &egui::Painter,
    p: &theme::Palette,
    rect: Rect,
    selected: bool,
    hover: bool,
) {
    if selected {
        painter.rect_filled(rect, 8.0, p.selection);
    } else if hover {
        painter.rect_filled(rect, 7.0, p.hover);
    }
}

/// An icon glyph centred at `c` (✦ painted).
pub fn paint_icon(painter: &egui::Painter, icon: &str, c: egui::Pos2, color: Color32) {
    paint_icon_sized(painter, icon, c, color, 12.5);
}

fn paint_icon_sized(painter: &egui::Painter, icon: &str, c: egui::Pos2, color: Color32, size: f32) {
    if crate::icons::has(icon) {
        // a line icon (`icons.rs`), a little larger than a glyph of the same size
        crate::icons::paint(painter, icon, c, size * 1.25, color);
    } else if icon == "✦" {
        paint_star(painter, c, size * 0.4, color);
    } else if !icon.is_empty() {
        // ⎇ sits high in its font
        let c = if icon == theme::BRANCH {
            c + vec2(0.0, size * 0.14)
        } else {
            c
        };
        painter.text(
            c,
            egui::Align2::CENTER_CENTER,
            icon,
            FontId::proportional(size),
            color,
        );
    }
}

/// The four-pointed star of the AI group (the fonts have no ✦).
pub fn paint_star(painter: &egui::Painter, c: egui::Pos2, r: f32, color: Color32) {
    let k = r * 0.24;
    let pts = [
        c + vec2(0.0, -r),
        c + vec2(k, -k),
        c + vec2(r, 0.0),
        c + vec2(k, k),
        c + vec2(0.0, r),
        c + vec2(-k, k),
        c + vec2(-r, 0.0),
        c + vec2(-k, -k),
    ];
    // not convex: a fan of triangles from the centre
    for i in 0..8 {
        let a = pts[i];
        let b = pts[(i + 1) % 8];
        painter.add(egui::Shape::convex_polygon(
            vec![c, a, b],
            color,
            Stroke::NONE,
        ));
    }
}

/// A chat's status: a spinner while it works, yellow (red when it failed) when it needs you,
/// blue when it's ready for review, grey otherwise.
pub fn paint_group_dot(
    ui: &egui::Ui,
    painter: &egui::Painter,
    dot: egui::Pos2,
    group: ChatGroup,
    failed: bool,
) {
    let p = pal(ui);
    match group {
        ChatGroup::Working => {
            painter.circle_stroke(dot, 4.0, Stroke::new(2.0, theme::alpha(p.accent, 0.4)));
            let t = ui.input(|i| i.time) as f32 * 5.0;
            let pts: Vec<egui::Pos2> = (0..=10)
                .map(|k| {
                    let a = t + k as f32 / 10.0 * std::f32::consts::FRAC_PI_2 * 1.2;
                    dot + vec2(a.cos(), a.sin()) * 4.0
                })
                .collect();
            painter.add(egui::Shape::line(pts, Stroke::new(2.0, p.accent_hover)));
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(60));
        }
        ChatGroup::NeedsYou => {
            painter.circle_filled(dot, 4.0, if failed { p.red } else { p.yellow });
        }
        ChatGroup::Ready => {
            painter.circle_filled(dot, 4.0, p.accent_hover);
        }
        ChatGroup::Idle => {
            painter.circle_filled(dot, 4.0, p.faint);
        }
        ChatGroup::Done => {
            painter.circle_stroke(dot, 3.5, Stroke::new(1.2, p.faint));
        }
    }
}

// ---------------------------------------------------------------------------
// The chat-first shell: the sidebar's project tree, the tab strip, the status bar
// ---------------------------------------------------------------------------

/// The sidebar's default width (it can be resized).
pub const SIDE_W: f32 = 264.0;
/// The tab strip's height.
pub const TABS_H: f32 = 40.0;
/// The status bar's height.
pub const STATUS_H: f32 = 26.0;

/// A small-caps heading of the sidebar ("PROJECTS") with a `+` on its right; returns the `+`.
pub fn side_heading(ui: &mut egui::Ui, text: &str, plus_tip: &str) -> Response {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let g = ui.painter().layout_job(caps_job(text, 10.5, p.faint));
    ui.painter().galley(
        pos2(rect.left() + 16.0, rect.center().y - g.size().y / 2.0),
        g,
        p.faint,
    );
    let plus = Rect::from_center_size(pos2(rect.right() - 20.0, rect.center().y), vec2(22.0, 22.0));
    let r = ui.interact(
        plus,
        ui.scope_id().with(("side_heading", text)),
        Sense::click(),
    );
    if r.hovered() {
        ui.painter().rect_filled(plus, 6.0, p.hover);
    }
    crate::icons::paint(
        ui.painter(),
        "plus",
        plus.center(),
        14.0,
        if r.hovered() { p.text } else { p.subtext },
    );
    r.on_hover_text(plus_tip)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A project group's header in the sidebar: caret · colour dot · NAME · what waits inside
/// (when folded). `collapsed` None = it can't fold (no caret). Click folds it; right-click is its
/// menu (the caller's).
pub fn group_header(
    ui: &mut egui::Ui,
    name: &str,
    color: Color32,
    collapsed: Option<bool>,
    needs: usize,
) -> Response {
    let p = pal(ui);
    let (outer, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    let rect = outer.shrink2(vec2(8.0, 1.0));
    if resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, p.hover);
    }
    let cy = rect.center().y;
    if let Some(c) = collapsed {
        theme::paint_caret(ui.painter(), pos2(rect.left() + 10.0, cy), !c, p.faint);
    }
    let collapsed = collapsed.unwrap_or(false);
    ui.painter()
        .circle_filled(pos2(rect.left() + 24.0, cy), 4.0, color);
    let right = rect.right() - 8.0;
    let mut limit = right;
    if collapsed && needs > 0 {
        let t = needs.to_string();
        let tw = ui
            .painter()
            .layout_no_wrap(t.clone(), FontId::proportional(10.5), p.yellow)
            .size()
            .x;
        let w = (tw + 10.0).max(18.0);
        theme::paint_pill(
            ui.painter(),
            right - w,
            cy,
            &t,
            theme::alpha(p.yellow, 0.18),
            p.yellow,
        );
        limit -= w + 6.0;
    }
    let g = ui.painter().layout_job(caps_job(name, 10.5, p.subtext));
    let max_w = (limit - (rect.left() + 34.0)).max(8.0);
    let g = if g.size().x > max_w {
        ellipsized(
            ui.painter(),
            name,
            FontId::proportional(10.5),
            p.subtext,
            max_w,
        )
    } else {
        g
    };
    ui.painter().galley(
        pos2(rect.left() + 34.0, cy - g.size().y / 2.0),
        g,
        p.subtext,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A project of the sidebar's tree.
pub struct TreeProject<'a> {
    pub initials: &'a str,
    pub color: Color32,
    pub name: &'a str,
    /// Chats that wait for you (a yellow count).
    pub needs: usize,
    /// Its agents are working (a spinner).
    pub working: bool,
    /// A live process in its run panel (a green dot).
    pub running: bool,
    /// New ClickUp work in the Lists it watches (an orange dot).
    pub fresh: bool,
    /// The project shown.
    pub active: bool,
}

/// A project row: its square, its name, what's going on at the right.
pub fn tree_project(ui: &mut egui::Ui, t: &TreeProject<'_>) -> Response {
    let p = pal(ui);
    // a drag reorders the projects (the caller moves them)
    let (outer, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click_and_drag());
    if !ui.is_rect_visible(outer) {
        return resp;
    }
    let rect = Rect::from_min_max(
        pos2(outer.left() + 8.0, outer.top() + 1.0),
        pos2(outer.right() - 8.0, outer.bottom() - 1.0),
    );
    let painter = ui.painter().clone();
    if resp.hovered() {
        painter.rect_filled(rect, 8.0, p.hover);
    }
    let cy = rect.center().y;
    let sq = Rect::from_center_size(pos2(rect.left() + 17.0, cy), vec2(20.0, 20.0));
    painter.rect_filled(sq, 5.5, model::square_color(t.color));
    let g = painter.layout_job(theme::weighted_job(
        t.initials,
        8.5,
        theme::BOLD,
        Color32::WHITE,
    ));
    painter.galley(sq.center() - g.size() / 2.0, g, Color32::WHITE);
    // the right side, from the edge inwards
    let mut limit = rect.right() - 8.0;
    if t.needs > 0 {
        let txt = t.needs.to_string();
        let g = painter.layout_no_wrap(txt, FontId::proportional(10.5), Color32::from_gray(20));
        let w = (g.size().x + 10.0).max(17.0);
        let b = Rect::from_min_max(pos2(limit - w, cy - 8.5), pos2(limit, cy + 8.5));
        painter.rect_filled(b, 8.5, p.yellow);
        painter.galley(b.center() - g.size() / 2.0, g, Color32::from_gray(20));
        limit -= w + 6.0;
    }
    if t.working {
        paint_group_dot(
            ui,
            &painter,
            pos2(limit - 5.0, cy),
            ChatGroup::Working,
            false,
        );
        limit -= 16.0;
    }
    if t.running {
        painter.circle_filled(pos2(limit - 4.0, cy), 3.5, p.green);
        limit -= 13.0;
    }
    if t.fresh {
        painter.circle_filled(pos2(limit - 4.0, cy), 3.5, p.orange);
        limit -= 13.0;
    }
    let x = sq.right() + 9.0;
    let color = if t.active { p.text_strong } else { p.text };
    let mut job = theme::weighted_job(
        t.name,
        13.0,
        if t.active {
            theme::BOLD
        } else {
            theme::SEMIBOLD
        },
        color,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((limit - x).max(8.0));
    let g = painter.layout_job(job);
    painter.galley(pos2(x, cy - g.size().y / 2.0), g, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// What leads a row of the tree or a tab.
#[derive(Clone, Copy)]
pub enum Lead<'a> {
    /// A chat's status (spinner, yellow / red, blue …); `bool` = it failed.
    Chat(ChatGroup, bool),
    /// A line icon.
    Icon(&'a str),
}

fn paint_lead(
    ui: &egui::Ui,
    painter: &egui::Painter,
    lead: Lead<'_>,
    c: egui::Pos2,
    color: Color32,
) {
    match lead {
        Lead::Chat(g, failed) => paint_group_dot(ui, painter, c, g, failed),
        Lead::Icon(icon) => crate::icons::paint(painter, icon, c, 14.0, color),
    }
}

/// A row under a project in the tree (a chat, the project's own folder, New chat).
pub fn tree_row(
    ui: &mut egui::Ui,
    lead: Lead<'_>,
    label: &str,
    right: Right<'_>,
    selected: bool,
) -> Response {
    tree_row_ex(ui, lead, label, right, selected, RowMark::default())
}

/// What a chat row says besides its title.
#[derive(Clone, Copy, Default)]
pub struct RowMark {
    /// It said something since you last looked: a dot and a stronger title.
    pub unread: bool,
    /// Pinned to the top of its project.
    pub pinned: bool,
}

/// A tree row with marks (a chat of the sidebar).
pub fn tree_row_ex(
    ui: &mut egui::Ui,
    lead: Lead<'_>,
    label: &str,
    right: Right<'_>,
    selected: bool,
    mark: RowMark,
) -> Response {
    let p = pal(ui);
    let (outer, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    if !ui.is_rect_visible(outer) {
        return resp;
    }
    let rect = Rect::from_min_max(
        pos2(outer.left() + 8.0, outer.top() + 1.0),
        pos2(outer.right() - 8.0, outer.bottom() - 1.0),
    );
    let painter = ui.painter().clone();
    paint_row_bg(&painter, p, rect, selected, resp.hovered());
    let cy = rect.center().y;
    let fg = if selected {
        p.sel_text
    } else if resp.hovered() {
        p.text
    } else {
        label_color(p)
    };
    paint_lead(ui, &painter, lead, pos2(rect.left() + 26.0, cy), p.subtext);
    let x = rect.left() + 38.0;
    let mut limit = paint_right(&painter, p, right, rect.right() - 8.0, cy, selected);
    if mark.unread {
        painter.circle_filled(pos2(limit - 5.0, cy), 3.5, p.accent_hover);
        limit -= 14.0;
    }
    if mark.pinned {
        crate::icons::paint(&painter, "pin", pos2(limit - 7.0, cy), 12.0, p.faint);
        limit -= 18.0;
    }
    let fg = if mark.unread && !selected {
        p.text_strong
    } else {
        fg
    };
    let g = if selected || mark.unread {
        let weight = if mark.unread {
            theme::SEMIBOLD
        } else {
            theme::MEDIUM
        };
        let mut job = theme::weighted_job(label, FONT, weight, fg);
        job.wrap = egui::text::TextWrapping::truncate_at_width((limit - x).max(8.0));
        painter.layout_job(job)
    } else {
        ellipsized(&painter, label, FontId::proportional(FONT), fg, limit - x)
    };
    painter.galley(pos2(x, cy - g.size().y / 2.0), g, fg);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A tab of the tab strip.
pub struct TabResp {
    pub click: Response,
    /// × (or a middle click).
    pub close: bool,
}

/// One tab: lead · label · × (when `closable`). The shown tab joins the page under it.
pub fn tab(
    ui: &mut egui::Ui,
    id: egui::Id,
    lead: Lead<'_>,
    label: &str,
    active: bool,
    closable: bool,
) -> TabResp {
    let p = pal(ui);
    let font = FontId::proportional(12.5);
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), p.text)
        .size()
        .x;
    let w = (text_w + 62.0).clamp(96.0, 236.0);
    let h = ui.available_height();
    let (outer, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let rect = Rect::from_min_max(pos2(outer.left(), outer.bottom() - 32.0), outer.max);
    let click = ui.interact(rect, id, Sense::click());
    let close_rect =
        Rect::from_center_size(pos2(rect.right() - 15.0, rect.center().y), vec2(18.0, 18.0));
    let close_r = ui.interact(close_rect, id.with("x"), Sense::click());
    let painter = ui.painter().clone();
    if active {
        let shape = egui::epaint::RectShape::new(
            rect.expand2(vec2(0.0, 1.0)),
            egui::CornerRadius {
                nw: 8,
                ne: 8,
                sw: 0,
                se: 0,
            },
            p.base,
            Stroke::new(1.0, p.border),
            egui::StrokeKind::Inside,
        );
        painter.add(shape);
        // the page's colour over the strip's bottom line: the tab and the page are one
        painter.line_segment(
            [
                pos2(rect.left() + 1.0, rect.bottom()),
                pos2(rect.right() - 1.0, rect.bottom()),
            ],
            Stroke::new(2.0, p.base),
        );
    } else if click.hovered() {
        painter.rect_filled(rect.shrink2(vec2(1.0, 3.0)), 7.0, p.hover);
    }
    let cy = rect.center().y;
    paint_lead(
        ui,
        &painter,
        lead,
        pos2(rect.left() + 15.0, cy),
        if active { p.accent } else { p.subtext },
    );
    let show_x = closable && (active || click.hovered() || close_r.hovered());
    let x = rect.left() + 28.0;
    let limit = rect.right() - if show_x { 26.0 } else { 10.0 };
    let fg = if active { p.text_strong } else { p.subtext };
    let g = if active {
        let mut job = theme::weighted_job(label, 12.5, theme::MEDIUM, fg);
        job.wrap = egui::text::TextWrapping::truncate_at_width((limit - x).max(8.0));
        painter.layout_job(job)
    } else {
        ellipsized(&painter, label, font, fg, limit - x)
    };
    painter.galley(pos2(x, cy - g.size().y / 2.0), g, fg);
    if show_x {
        if close_r.hovered() {
            painter.rect_filled(close_rect, 5.0, p.surface1);
        }
        crate::icons::paint(
            &painter,
            "x",
            close_rect.center(),
            12.0,
            if close_r.hovered() { p.text } else { p.faint },
        );
    }
    let close = closable && (close_r.clicked() || click.middle_clicked());
    TabResp {
        click: click.on_hover_cursor(egui::CursorIcon::PointingHand),
        close,
    }
}

/// An icon button of the tab strip, the status bar and the sidebar's foot; `badge` = a count
/// in a small pill.
pub fn icon_button(ui: &mut egui::Ui, icon: &str, badge: usize, on: bool, size: f32) -> Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter();
    if on || resp.hovered() {
        painter.rect_filled(rect, 7.0, if on { p.selection } else { p.hover });
    }
    let color = if on {
        p.accent
    } else if resp.hovered() {
        p.text
    } else {
        p.subtext
    };
    crate::icons::paint(painter, icon, rect.center(), (size * 0.5).min(16.0), color);
    if badge > 0 {
        let t = badge.to_string();
        let g = painter.layout_no_wrap(t, FontId::proportional(9.0), p.on_accent);
        let w = (g.size().x + 7.0).max(13.0);
        let b = Rect::from_min_size(
            pos2(rect.right() - w + 3.0, rect.top() - 2.0),
            vec2(w, 13.0),
        );
        painter.rect_filled(b, 6.5, p.accent);
        painter.galley(b.center() - g.size() / 2.0, g, p.on_accent);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A piece of the status bar: an optional icon (or a coloured dot when `icon` is "●") and a
/// short text; clickable.
pub fn status_item(ui: &mut egui::Ui, icon: Option<&str>, text: &str, color: Color32) -> Response {
    let p = pal(ui);
    let font = FontId::proportional(11.5);
    let g = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, Color32::PLACEHOLDER);
    let icon_w = if icon.is_some() { 16.0 } else { 0.0 };
    let w = g.size().x + icon_w + 12.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, ui.available_height()), Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(rect.shrink2(vec2(0.0, 3.0)), 5.0, p.hover);
    }
    let cy = rect.center().y;
    let mut x = rect.left() + 6.0;
    match icon {
        Some("●") => {
            painter.circle_filled(pos2(x + 5.0, cy), 3.5, color);
        }
        Some(i) => crate::icons::paint(painter, i, pos2(x + 6.0, cy), 12.0, color),
        None => {}
    }
    x += icon_w;
    let tc = if resp.hovered() { p.text } else { p.subtext };
    painter.galley(pos2(x, cy - g.size().y / 2.0), g, tc);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A place of the Git tab's row (Changes · History · Pull requests …): icon · label · a count
/// or a coloured dot; the shown one is filled.
pub fn sub_tab(ui: &mut egui::Ui, icon: &str, label: &str, right: Right<'_>, on: bool) -> Response {
    let p = pal(ui);
    if label.is_empty() {
        // icon only; a count sits on the icon's corner
        let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 30.0), Sense::click());
        if !ui.is_rect_visible(rect) {
            return resp;
        }
        let painter = ui.painter();
        paint_row_bg(painter, p, rect, on, resp.hovered());
        let c = rect.center();
        crate::icons::paint(
            painter,
            icon,
            c,
            15.0,
            if on {
                p.accent
            } else if resp.hovered() {
                p.text
            } else {
                p.subtext
            },
        );
        if let Right::Badge(t) | Right::Pill(t, _) | Right::Color(t, _) | Right::Faint(t) = right {
            let g = painter.layout_no_wrap(t.to_string(), FontId::proportional(9.0), p.on_accent);
            let w = (g.size().x + 6.0).max(13.0);
            let r = Rect::from_center_size(pos2(c.x + 9.0, c.y - 7.0), vec2(w, 13.0));
            painter.rect_filled(r, 6.5, p.yellow);
            painter.galley(r.center() - g.size() / 2.0, g, p.on_accent);
        }
        return resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    let font = FontId::proportional(12.5);
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), Color32::PLACEHOLDER);
    let extra = match right {
        Right::None => 0.0,
        Right::Faint(t) | Right::Badge(t) | Right::Pill(t, _) | Right::Color(t, _) => {
            ui.painter()
                .layout_no_wrap(t.to_string(), FontId::proportional(11.0), p.text)
                .size()
                .x
                + 16.0
        }
    };
    let w = 10.0 + 14.0 + 6.0 + g.size().x + extra + 12.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter();
    paint_row_bg(painter, p, rect, on, resp.hovered());
    let cy = rect.center().y;
    let fg = if on {
        p.sel_text
    } else if resp.hovered() {
        p.text
    } else {
        p.subtext
    };
    crate::icons::paint(
        painter,
        icon,
        pos2(rect.left() + 17.0, cy),
        14.0,
        if on { p.accent } else { p.subtext },
    );
    painter.galley(pos2(rect.left() + 30.0, cy - g.size().y / 2.0), g, fg);
    paint_right(painter, p, right, rect.right() - 8.0, cy, on);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}
