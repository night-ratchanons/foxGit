//! Project-first navigation, drawn from plain data (`app/chrome.rs` builds the data and applies
//! what was clicked):
//!
//! - level 1 — the project rail (64 pt): ⌂ Home, one rounded square per open project (initials
//!   in its colour, a white bar on the active one, a yellow badge = chats waiting for you, a
//!   green dot = its run panel has a live process; drag to reorder), `+`, and at the bottom the
//!   notifications, Settings and the account (drawn by the app);
//! - level 2 — the menu (256 pt) of the selected project: a header (square, name, branch chip,
//!   Pull / Push) and the AI · Git · GitHub · Code · Tasks groups, or Home's entries. The rows
//!   here are the menu's building blocks; `views::section` / `side_row` draw the git sections in
//!   the same look.

pub mod board;
pub mod model;

use crate::agents::overview::Group as ChatGroup;
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Rect, Response, Sense, Stroke};
use model::{Summary, Tone};

pub const RAIL_W: f32 = 64.0;
/// The rail with project names next to the squares (» in the rail, `NavSaved::rail_wide`).
pub const RAIL_WIDE: f32 = 220.0;

/// The rail's width: icons only, or icons + names.
pub fn rail_width(wide: bool) -> f32 {
    if wide {
        RAIL_WIDE
    } else {
        RAIL_W
    }
}
pub const MENU_W: f32 = 256.0;
/// The menu folded to icons (narrow windows).
pub const COMPACT_W: f32 = 52.0;
const SQ: f32 = 42.0;
const SQ_GAP: f32 = 10.0;
/// Menu text size (the mockup's 12.5 px).
const FONT: f32 = 12.5;

/// Text drawn twice, half a point apart: the fonts have no bold weight.
pub fn bold_text(
    painter: &egui::Painter,
    pos: egui::Pos2,
    align: egui::Align2,
    text: &str,
    font: FontId,
    color: Color32,
) -> Rect {
    let mut job = egui::text::LayoutJob::default();
    let mut f = egui::TextFormat::simple(font, color);
    f.coords.push("wght", crate::theme::SEMIBOLD);
    job.append(text, 0.0, f);
    let g = painter.layout_job(job);
    let rect = align.anchor_size(pos, g.size());
    painter.galley(rect.min, g, color);
    rect
}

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

/// Colour of a summary tone.
pub fn tone(p: &theme::Palette, t: Tone) -> Color32 {
    match t {
        Tone::Faint => p.faint,
        Tone::Accent => p.accent_hover,
        Tone::Yellow => p.yellow,
        Tone::Green => p.green,
        Tone::Red => p.red,
        Tone::Orange => p.orange,
    }
}

// ---------------------------------------------------------------------------
// Level 1 — the project rail
// ---------------------------------------------------------------------------

/// One project square.
pub struct RailProject {
    /// Stable id of its row (the project's path): clicks / drags must not depend on auto ids.
    pub key: String,
    pub name: String,
    /// Current branch ("" = unknown).
    pub branch: String,
    pub initials: String,
    pub color: Color32,
    /// Chats that need you (yellow badge).
    pub needs: usize,
    /// Its run panel has a live process (green dot).
    pub running: bool,
    /// New / reopened tasks in the ClickUp Lists it watches (orange dot).
    pub fresh: bool,
    /// Its agents are working: the line shown under its name ("Claude working · 0:43") —
    /// a spinner on the square's bottom-left corner.
    pub working: Option<String>,
    pub active: bool,
}

pub struct RailData<'a> {
    pub home_on: bool,
    /// Unseen ClickUp alerts anywhere (an orange dot on ⌂ while Home isn't shown).
    pub home_fresh: bool,
    /// The Projects pages (open / clone) are showing.
    pub add_on: bool,
    pub projects: &'a [RailProject],
    /// Names shown next to the squares.
    pub wide: bool,
}

/// What the project's right-click menu asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailMenu {
    Close,
    Reveal,
    Editor,
    TerminalApp,
    CopyPath,
}

pub enum RailEvent {
    Home,
    Select(usize),
    Move {
        from: usize,
        to: usize,
    },
    /// `+`: open a folder / clone (the Projects pages); the response for its popup.
    Add,
    Menu(usize, RailMenu),
    /// » / «: show or hide the project names.
    ToggleWide,
}

/// The top part of the rail (Home, projects, `+`, » / «). The caller draws the bottom icons.
pub fn rail_projects(ui: &mut egui::Ui, d: &RailData<'_>) -> Vec<RailEvent> {
    let p = pal(ui);
    let mut out = Vec::new();
    let wide = d.wide;
    ui.add_space(10.0);
    // ⌂ Home
    let (r, sq) = rail_slot(ui, "home", wide);
    let hover = r.hovered();
    paint_row_hover(ui, &r, wide, hover || d.home_on);
    paint_square(
        ui,
        sq,
        SquareLook {
            fill: if d.home_on {
                p.selection
            } else if hover {
                p.surface1
            } else {
                p.raised
            },
            text: "home",
            text_color: if d.home_on { p.accent } else { p.subtext },
            font: FontId::proportional(18.0),
            active: false,
            hover,
        },
    );
    if d.home_fresh && !d.home_on {
        paint_fresh_dot(ui.painter(), sq, p);
    }
    let home_sub = format!("every project · {}", theme::shortcut("Shift+H"));
    if wide {
        paint_row_label(ui, sq, r.rect, "Home", &home_sub, d.home_on);
    } else if hover {
        flyout(ui, sq, "Home", &home_sub);
    }
    if r.clicked() {
        out.push(RailEvent::Home);
    }
    ui.add_space(SQ_GAP);
    // separator
    let (sep, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    let (x0, x1) = if wide {
        (sep.left() + 14.0, sep.right() - 14.0)
    } else {
        (sep.center().x - 14.0, sep.center().x + 14.0)
    };
    ui.painter().line_segment(
        [pos2(x0, sep.center().y), pos2(x1, sep.center().y)],
        Stroke::new(1.0, p.border),
    );
    ui.add_space(SQ_GAP);
    // the projects, draggable
    let drag_id = egui::Id::unique("nav_rail_drag");
    let mut dragging: Option<(usize, f32)> = ui.ctx().data(|m| m.get_temp(drag_id));
    let first_top = ui.cursor().top();
    let pitch = SQ + SQ_GAP;
    let n = d.projects.len();
    let pointer_y = ui.ctx().pointer_interact_pos().map(|p| p.y);
    let target = match (dragging, pointer_y) {
        (Some((_, grab)), Some(y)) => Some(model::drop_index(
            y - grab - first_top + pitch / 2.0,
            pitch,
            n,
        )),
        _ => None,
    };
    let mut dragged: Option<(&RailProject, Rect, Rect)> = None;
    // dev only (`FOXGIT_DEMO=railhover:<n>`): show a row as hovered in a screenshot
    #[cfg(debug_assertions)]
    let demo_hover: Option<usize> = ui
        .ctx()
        .data(|m| m.get_temp(egui::Id::unique("nav_rail_demo_hover")));
    #[cfg(not(debug_assertions))]
    let demo_hover: Option<usize> = None;
    for (i, pr) in d.projects.iter().enumerate() {
        let (r, sq) = rail_slot(ui, ("project", pr.key.as_str()), wide);
        let hover = r.hovered() || demo_hover == Some(i);
        if r.drag_started() {
            let grab = pointer_y.map_or(SQ / 2.0, |y| y - sq.top());
            dragging = Some((i, grab));
            ui.ctx().data_mut(|m| m.insert_temp(drag_id, (i, grab)));
        }
        let is_dragged = dragging.is_some_and(|(f, _)| f == i);
        // shift the others to show where the dragged one lands
        let shift = match (dragging, target) {
            (Some((from, _)), Some(to)) if !is_dragged => {
                if from < i && i <= to {
                    -pitch
                } else if to <= i && i < from {
                    pitch
                } else {
                    0.0
                }
            }
            _ => 0.0,
        };
        let key = if i < 9 {
            theme::shortcut(&(i + 1).to_string())
        } else {
            String::new()
        };
        let sub = match &pr.working {
            Some(w) => w.clone(),
            None => branch_line(&pr.branch, &key),
        };
        if is_dragged {
            dragged = Some((pr, sq, r.rect));
        } else {
            let off = vec2(0.0, shift);
            let quiet = dragging.is_none();
            if wide {
                paint_row_hover_rect(ui, r.rect.translate(off), hover && quiet || pr.active);
            }
            paint_project(ui, sq.translate(off), pr, hover && quiet);
            if wide {
                label_with(
                    ui.painter(),
                    ui,
                    sq.translate(off),
                    r.rect.translate(off),
                    &pr.name,
                    &sub,
                    pr.active,
                    pr.working.is_some(),
                );
            } else if hover && quiet {
                flyout(ui, sq, &pr.name, &sub);
            }
        }
        if r.drag_stopped() {
            if let (Some((from, _)), Some(to)) = (dragging, target) {
                if from != to {
                    out.push(RailEvent::Move { from, to });
                }
            }
            ui.ctx().data_mut(|m| m.remove::<(usize, f32)>(drag_id));
            dragging = None;
        }
        if r.clicked() {
            out.push(RailEvent::Select(i));
        }
        r.context_menu(|ui| {
            let editor = crate::desktop::editor()
                .map(|e| format!("Open in {}", e.0))
                .unwrap_or_else(|| "Open in editor".into());
            for (label, m) in [
                (editor.as_str(), RailMenu::Editor),
                ("Open in Terminal app", RailMenu::TerminalApp),
                ("Show in file manager", RailMenu::Reveal),
                ("Copy path", RailMenu::CopyPath),
            ] {
                if ui.button(label).clicked() {
                    out.push(RailEvent::Menu(i, m));
                    ui.close();
                }
            }
            ui.separator();
            if ui
                .button(if wide {
                    "Hide project names"
                } else {
                    "Show project names"
                })
                .clicked()
            {
                out.push(RailEvent::ToggleWide);
                ui.close();
            }
            if ui
                .button(format!("Close project   ({})", theme::shortcut("W")))
                .clicked()
            {
                out.push(RailEvent::Menu(i, RailMenu::Close));
                ui.close();
            }
        });
        ui.add_space(SQ_GAP);
    }
    // the dragged one follows the pointer, on top
    if let (Some((pr, sq, row)), Some(y), Some((_, grab))) = (dragged, pointer_y, dragging) {
        let top = (y - grab).clamp(first_top, first_top + pitch * (n.max(1) - 1) as f32);
        let dy = top - sq.top();
        let layer = egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::unique("nav_rail_drag_layer"),
        );
        let painter = ui.ctx().layer_painter(layer);
        if wide {
            painter.rect_filled(row.translate(vec2(0.0, dy)), 10.0, p.surface1);
            label_with(
                &painter,
                ui,
                sq.translate(vec2(0.0, dy)),
                row.translate(vec2(0.0, dy)),
                &pr.name,
                &branch_line(&pr.branch, ""),
                true,
                false,
            );
        }
        paint_project_with(&painter, ui, sq.translate(vec2(0.0, dy)), pr, true);
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }
    // + open / clone
    let (r, rect) = rail_slot(ui, "add", wide);
    let hover = r.hovered();
    if wide {
        paint_row_hover_rect(ui, r.rect, hover || d.add_on);
    }
    let painter = ui.painter();
    if hover || d.add_on {
        painter.rect_filled(rect, 12.0, p.hover);
    }
    dashed_rounded_rect(
        painter,
        rect.shrink(0.75),
        12.0,
        Stroke::new(1.5, if hover { p.accent } else { p.border_strong }),
    );
    paint_plus(
        painter,
        rect.center(),
        6.0,
        if hover { p.text } else { p.subtext },
    );
    if d.add_on {
        paint_active_bar(ui, rect);
    }
    if wide {
        paint_row_label(
            ui,
            rect,
            r.rect,
            "Open project",
            "folder or clone",
            d.add_on,
        );
    } else if hover {
        flyout(ui, rect, "Open project", "a folder, or clone a repository");
    }
    if r.clicked() {
        out.push(RailEvent::Add);
    }
    // » / «: names on or off
    ui.add_space(SQ_GAP);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let hit = if wide {
        Rect::from_min_max(
            pos2(row.left() + 6.0, row.top()),
            pos2(row.right() - 8.0, row.bottom()),
        )
    } else {
        Rect::from_center_size(row.center(), vec2(SQ, 26.0))
    };
    let r = ui
        .interact(hit, egui::Id::unique("nav_rail_wide"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let c = if r.hovered() { p.text } else { p.faint };
    if r.hovered() {
        ui.painter().rect_filled(hit, 7.0, p.hover);
    }
    let icon_x = if wide {
        row.left() + RAIL_W / 2.0
    } else {
        row.center().x
    };
    ui.painter().text(
        pos2(icon_x, row.center().y),
        egui::Align2::CENTER_CENTER,
        if wide { "«" } else { "»" },
        FontId::proportional(16.0),
        c,
    );
    if wide {
        ui.painter().text(
            pos2(row.left() + RAIL_W - 6.0, row.center().y),
            egui::Align2::LEFT_CENTER,
            "Hide names",
            FontId::proportional(12.0),
            c,
        );
    }
    let r = if wide {
        r
    } else {
        r.on_hover_text("Show project names")
    };
    if r.clicked() {
        out.push(RailEvent::ToggleWide);
    }
    out
}

/// "⎇ branch · ⌘1" (either part may be missing).
fn branch_line(branch: &str, key: &str) -> String {
    match (branch.is_empty(), key.is_empty()) {
        (false, false) => format!("{} {branch}  ·  {key}", theme::BRANCH),
        (false, true) => format!("{} {branch}", theme::BRANCH),
        (true, false) => key.to_string(),
        (true, true) => String::new(),
    }
}

/// One rail row: the clickable area (the square, or the whole row when names show) and the 42×42
/// square (centred, or at the left). The id comes from `key` — never an auto id, which shifts
/// with the rows above and made clicks land on the wrong widget.
fn rail_slot(
    ui: &mut egui::Ui,
    key: impl std::hash::Hash + std::fmt::Debug,
    wide: bool,
) -> (Response, Rect) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), SQ), Sense::hover());
    let sq = if wide {
        Rect::from_min_size(
            pos2(row.left() + (RAIL_W - SQ) / 2.0, row.top()),
            vec2(SQ, SQ),
        )
    } else {
        Rect::from_center_size(row.center(), vec2(SQ, SQ))
    };
    let hit = if wide {
        Rect::from_min_max(
            pos2(row.left() + 6.0, row.top()),
            pos2(row.right() - 8.0, row.bottom()),
        )
    } else {
        sq
    };
    let r = ui
        .interact(
            hit,
            egui::Id::unique(("nav_rail", key)),
            Sense::click_and_drag(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    (r, sq)
}

/// The row background when names show (hover / selected).
fn paint_row_hover(ui: &egui::Ui, r: &Response, wide: bool, on: bool) {
    if wide {
        paint_row_hover_rect(ui, r.rect, on);
    }
}

fn paint_row_hover_rect(ui: &egui::Ui, rect: Rect, on: bool) {
    if on {
        ui.painter().rect_filled(rect, 10.0, pal(ui).hover);
    }
}

/// Name (+ a second line) to the right of a square, cut with "…".
fn paint_row_label(ui: &egui::Ui, sq: Rect, row: Rect, title: &str, sub: &str, strong: bool) {
    label_with(ui.painter(), ui, sq, row, title, sub, strong, false);
}

/// `working`: the second line says what its agents do — a spinner in front, in the accent colour.
#[allow(clippy::too_many_arguments)]
fn label_with(
    painter: &egui::Painter,
    ui: &egui::Ui,
    sq: Rect,
    row: Rect,
    title: &str,
    sub: &str,
    strong: bool,
    working: bool,
) {
    let p = pal(ui);
    let x = sq.right() + 10.0;
    let max_w = row.right() - x - 6.0;
    let tc = if strong { p.text_strong } else { p.text };
    let tg = ellipsized(painter, title, FontId::proportional(13.0), tc, max_w);
    if sub.is_empty() {
        painter.galley(pos2(x, sq.center().y - tg.size().y / 2.0), tg, tc);
        return;
    }
    let (sx, sc) = if working {
        (x + 13.0, p.accent_hover)
    } else {
        (x, p.faint)
    };
    let sg = ellipsized(
        painter,
        sub,
        FontId::proportional(11.0),
        sc,
        max_w - (sx - x),
    );
    let h = tg.size().y + 1.0 + sg.size().y;
    let top = sq.center().y - h / 2.0;
    let weight = if strong {
        theme::SEMIBOLD
    } else {
        theme::MEDIUM
    };
    let mut job = theme::weighted_job(title, 13.0, weight, Color32::PLACEHOLDER);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w.max(8.0));
    drop(tg);
    let tg = painter.layout_job(job);
    painter.galley(pos2(x, top), tg.clone(), tc);
    let sy = top + tg.size().y + 1.0;
    if working {
        paint_spinner_at(ui, painter, pos2(x + 4.5, sy + sg.size().y / 2.0), 4.0);
    }
    painter.galley(pos2(sx, sy), sg, sc);
}

/// A small turning arc (an agent at work), like the menu's chat rows.
fn paint_spinner_at(ui: &egui::Ui, painter: &egui::Painter, c: egui::Pos2, r: f32) {
    let p = pal(ui);
    painter.circle_stroke(c, r, Stroke::new(1.8, theme::alpha(p.accent, 0.35)));
    let t = ui.input(|i| i.time) as f32 * 5.0;
    let pts: Vec<egui::Pos2> = (0..=10)
        .map(|k| {
            let a = t + k as f32 / 10.0 * std::f32::consts::FRAC_PI_2 * 1.2;
            c + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    painter.add(egui::Shape::line(pts, Stroke::new(1.8, p.accent_hover)));
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(60));
}

/// The name card shown right away next to a hovered square (icons-only rail).
fn flyout(ui: &egui::Ui, sq: Rect, title: &str, sub: &str) {
    let p = pal(ui);
    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("nav_rail_flyout"));
    let painter = ui.ctx().layer_painter(layer);
    let tg = painter.layout_no_wrap(title.to_string(), FontId::proportional(13.0), p.text_strong);
    let sg = (!sub.is_empty())
        .then(|| painter.layout_no_wrap(sub.to_string(), FontId::proportional(11.0), p.subtext));
    let w = tg.size().x.max(sg.as_ref().map_or(0.0, |g| g.size().x)) + 22.0;
    let h = tg.size().y + sg.as_ref().map_or(0.0, |g| g.size().y + 2.0) + 14.0;
    let r = Rect::from_min_size(pos2(sq.right() + 14.0, sq.center().y - h / 2.0), vec2(w, h));
    painter.rect_filled(r.expand(1.0), 9.0, p.border_strong);
    painter.rect_filled(r, 8.0, p.raised);
    let tip = [
        pos2(r.left() - 6.0, r.center().y),
        pos2(r.left() + 1.0, r.center().y - 6.0),
        pos2(r.left() + 1.0, r.center().y + 6.0),
    ];
    painter.add(egui::Shape::convex_polygon(
        tip.to_vec(),
        p.raised,
        Stroke::NONE,
    ));
    let y = r.top() + 7.0;
    painter.galley(pos2(r.left() + 11.45, y), tg.clone(), p.text_strong);
    painter.galley(pos2(r.left() + 11.0, y), tg.clone(), p.text_strong);
    if let Some(g) = sg {
        painter.galley(pos2(r.left() + 11.0, y + tg.size().y + 2.0), g, p.subtext);
    }
}

struct SquareLook<'a> {
    fill: Color32,
    text: &'a str,
    text_color: Color32,
    font: FontId,
    active: bool,
    hover: bool,
}

fn paint_square(ui: &egui::Ui, rect: Rect, l: SquareLook<'_>) {
    let painter = ui.painter();
    paint_square_with(painter, ui, rect, l);
}

fn paint_square_with(painter: &egui::Painter, ui: &egui::Ui, rect: Rect, l: SquareLook<'_>) {
    let p = pal(ui);
    let radius = 11.0;
    if l.active {
        // a green ring around the selected square, 2 pt away
        painter.rect_stroke(
            rect.expand(2.5),
            radius + 2.5,
            Stroke::new(2.0, p.accent),
            egui::StrokeKind::Inside,
        );
    }
    painter.rect_filled(rect, radius, l.fill);
    if l.hover && !l.active {
        painter.rect_stroke(
            rect.expand(2.5),
            radius + 2.5,
            Stroke::new(1.5, p.border_strong),
            egui::StrokeKind::Inside,
        );
    }
    if crate::icons::has(l.text) {
        crate::icons::paint(painter, l.text, rect.center(), 21.0, l.text_color);
    } else if l.text == "✦" {
        paint_star(painter, rect.center(), 6.5, l.text_color);
    } else if l.text.chars().all(|c| c.is_alphanumeric()) {
        bold_text(
            painter,
            rect.center(),
            egui::Align2::CENTER_CENTER,
            l.text,
            l.font,
            l.text_color,
        );
    } else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            l.text,
            l.font,
            l.text_color,
        );
    }
    if l.active {
        paint_active_bar(ui, rect);
    }
}

/// The orange dot at a square's top-left: something new in watched ClickUp Lists.
fn paint_fresh_dot(painter: &egui::Painter, sq: Rect, p: &theme::Palette) {
    let c = pos2(sq.left() + 3.0, sq.top() + 3.0);
    painter.circle_filled(c, 7.0, p.rail);
    painter.circle_filled(c, 5.0, p.orange);
}

/// The white bar at the rail's left edge next to the selected square.
fn paint_active_bar(ui: &egui::Ui, sq: Rect) {
    let p = pal(ui);
    let left = ui.max_rect().left();
    let bar = Rect::from_min_max(
        pos2(left, sq.top() + 8.0),
        pos2(left + 4.0, sq.bottom() - 8.0),
    );
    let c = p.accent;
    ui.painter().rect_filled(
        bar,
        egui::CornerRadius {
            nw: 0,
            sw: 0,
            ne: 4,
            se: 4,
        },
        c,
    );
}

fn paint_project(ui: &egui::Ui, rect: Rect, pr: &RailProject, hover: bool) {
    paint_project_with(ui.painter(), ui, rect, pr, hover);
}

fn paint_project_with(
    painter: &egui::Painter,
    ui: &egui::Ui,
    rect: Rect,
    pr: &RailProject,
    hover: bool,
) {
    let p = pal(ui);
    let fill = model::square_color(pr.color);
    paint_square_with(
        painter,
        ui,
        rect,
        SquareLook {
            fill: if hover {
                fill.gamma_multiply(1.12)
            } else {
                fill
            },
            text: &pr.initials,
            text_color: Color32::WHITE,
            font: FontId::proportional(13.0),
            active: pr.active,
            hover,
        },
    );
    if pr.running {
        let c = pos2(rect.right() - 3.0, rect.top() + 3.0);
        painter.circle_filled(c, 7.0, p.rail);
        painter.circle_filled(c, 5.0, p.green);
    }
    if pr.fresh {
        paint_fresh_dot(painter, rect, p);
    }
    if pr.working.is_some() {
        // an agent at work: a spinner on the bottom-left corner
        let c = pos2(rect.left() + 3.0, rect.bottom() - 3.0);
        painter.circle_filled(c, 8.0, p.rail);
        painter.circle_filled(c, 6.0, p.surface0);
        paint_spinner_at(ui, painter, c, 4.0);
    }
    if pr.needs > 0 {
        let t = if pr.needs > 9 {
            "9+".to_string()
        } else {
            pr.needs.to_string()
        };
        let g = painter.layout_no_wrap(t, FontId::proportional(9.5), Color32::from_gray(17));
        let w = (g.size().x + 10.0).max(16.0);
        let r = Rect::from_min_max(
            pos2(rect.right() + 4.0 - w, rect.bottom() + 3.0 - 14.0),
            pos2(rect.right() + 4.0, rect.bottom() + 3.0),
        );
        painter.rect_filled(r.expand(2.0), 9.0, p.rail);
        painter.rect_filled(r, 7.0, p.yellow);
        painter.galley(
            pos2(
                r.center().x - g.size().x / 2.0,
                r.center().y - g.size().y / 2.0,
            ),
            g,
            Color32::from_gray(17),
        );
    }
}

/// A row at the rail's bottom: centred in the icons-only rail, or at the squares' column with
/// `label` to its right when names show (the hover area is then the whole row). Its id comes
/// from `key` (auto ids collided with the next row's and made clicks miss).
fn bottom_slot(
    ui: &mut egui::Ui,
    key: &str,
    h: f32,
    icon_w: f32,
    label: Option<&str>,
) -> (Response, Rect, Rect) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let (icon, hit) = match label {
        Some(_) => {
            let icon = Rect::from_center_size(
                pos2(row.left() + RAIL_W / 2.0, row.center().y),
                vec2(icon_w, h),
            );
            let hit = Rect::from_min_max(
                pos2(row.left() + 6.0, row.top()),
                pos2(row.right() - 8.0, row.bottom()),
            );
            (icon, hit)
        }
        None => {
            let icon = Rect::from_center_size(row.center(), vec2(icon_w, h));
            (icon, icon)
        }
    };
    let r = ui
        .interact(
            hit,
            egui::Id::unique(("nav_rail_bottom", key)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    (r, icon, hit)
}

/// The label of a wide bottom row.
fn bottom_label(ui: &egui::Ui, icon: Rect, hit: Rect, label: &str, color: Color32) {
    let painter = ui.painter();
    let x = icon.center().x + RAIL_W / 2.0 - 6.0;
    let g = ellipsized(
        painter,
        label,
        FontId::proportional(13.0),
        color,
        hit.right() - x - 6.0,
    );
    painter.galley(pos2(x, icon.center().y - g.size().y / 2.0), g, color);
}

/// An icon at the rail's bottom (🔔, ⚙): 16 pt, a count pill when `badge` > 0; `label` when the
/// rail shows names.
pub fn rail_icon(
    ui: &mut egui::Ui,
    key: &str,
    icon: &str,
    label: Option<&str>,
    badge: usize,
    active: bool,
) -> Response {
    let p = pal(ui);
    let (r, rect, hit) = bottom_slot(ui, key, 32.0, 36.0, label);
    let painter = ui.painter();
    if r.hovered() || active {
        painter.rect_filled(hit, 8.0, p.hover);
    }
    if let Some(l) = label {
        bottom_label(
            ui,
            rect,
            hit,
            l,
            if r.hovered() || active {
                p.text
            } else {
                p.subtext
            },
        );
    }
    let painter = ui.painter();
    paint_icon_sized(
        painter,
        icon,
        rect.center(),
        if r.hovered() || active {
            p.text
        } else {
            p.subtext
        },
        15.0,
    );
    if badge > 0 {
        let t = if badge > 99 {
            "99+".into()
        } else {
            badge.to_string()
        };
        let w = theme::pill_width(painter, &t);
        theme::paint_pill(
            painter,
            rect.center().x + 3.0,
            rect.top() + 6.0,
            &t,
            p.accent,
            p.on_accent,
        );
        let _ = w;
    }
    r
}

/// The avatar at the rail's bottom (30 pt circle); `login` None = signed out; `label` (the
/// account) next to it when the rail shows names.
pub fn rail_avatar(
    ui: &mut egui::Ui,
    login: Option<&str>,
    problem: bool,
    label: Option<&str>,
) -> Response {
    let p = pal(ui);
    let (r, rect, hit) = bottom_slot(ui, "avatar", 36.0, 34.0, label);
    let c = rect.center();
    if let Some(l) = label {
        if r.hovered() {
            ui.painter().rect_filled(hit, 8.0, p.hover);
        }
        bottom_label(
            ui,
            rect,
            hit,
            l,
            if r.hovered() { p.text } else { p.subtext },
        );
    }
    let painter = ui.painter();
    if r.hovered() && label.is_none() {
        painter.circle_filled(c, 17.5, p.hover);
    }
    match login {
        Some(l) => {
            // the mockup's orange → red, as two half discs
            painter.circle_filled(c, 15.0, Color32::from_rgb(229, 83, 75));
            let mut pts = Vec::new();
            for k in 0..=16 {
                let a = std::f32::consts::PI * (0.75 + k as f32 / 16.0);
                pts.push(c + vec2(a.cos(), a.sin()) * 15.0);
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
                FontId::proportional(14.0),
                Color32::WHITE,
            );
            if problem {
                painter.circle_filled(c + vec2(11.0, 11.0), 4.5, p.red);
            }
        }
        None => {
            painter.circle_stroke(c, 14.0, Stroke::new(1.5, p.border_strong));
            painter.text(
                c,
                egui::Align2::CENTER_CENTER,
                "\u{E624}",
                FontId::proportional(15.0),
                p.subtext,
            );
        }
    }
    r
}

// ---------------------------------------------------------------------------
// Level 2 — the menu's building blocks
// ---------------------------------------------------------------------------

/// The project header's data.
pub struct Header<'a> {
    pub initials: &'a str,
    pub color: Color32,
    pub name: &'a str,
    /// Under the name (the project's folder, `~/…`).
    pub sub: &'a str,
    /// Branch name ("" = none yet), shown in the branch chip.
    pub branch: &'a str,
    pub ahead: usize,
    pub behind: usize,
    pub loading: bool,
}

pub struct HeaderResp {
    pub name: Response,
    pub branch: Response,
    pub pull: Response,
    pub push: Response,
}

/// The card at the top of a menu (FoxTrace's workspace card); returns the card's rect.
fn header_card(ui: &mut egui::Ui, height: f32) -> Rect {
    let p = pal(ui);
    let w = ui.available_width();
    let (outer, _) = ui.allocate_exact_size(vec2(w, height + 18.0), Sense::hover());
    let card = Rect::from_min_max(
        pos2(outer.left() + 12.0, outer.top() + 12.0),
        pos2(outer.right() - 12.0, outer.bottom() - 6.0),
    );
    ui.painter().rect(
        card,
        12.0,
        p.raised,
        Stroke::new(1.0, p.border),
        egui::StrokeKind::Inside,
    );
    card
}

/// The name row of a header card: a square (initials or an icon), the name in semibold, a
/// faint line under it, ⇅ at the right. Returns the row's response (a click opens its menu).
fn header_row(
    ui: &mut egui::Ui,
    row: Rect,
    id: &str,
    square: (Color32, &str, Color32),
    name: &str,
    sub: &str,
    loading: bool,
) -> Response {
    let p = pal(ui);
    let resp = ui
        .interact(row, egui::Id::unique(id), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    let painter = ui.painter().clone();
    if resp.hovered() || open {
        painter.rect_filled(row, 8.0, p.hover);
    }
    let sq = Rect::from_min_size(
        pos2(row.left() + 6.0, row.center().y - 15.0),
        vec2(30.0, 30.0),
    );
    let (fill, mark, mark_color) = square;
    painter.rect_filled(sq, 8.0, fill);
    if crate::icons::has(mark) {
        crate::icons::paint(&painter, mark, sq.center(), 17.0, mark_color);
    } else {
        bold_text(
            &painter,
            sq.center(),
            egui::Align2::CENTER_CENTER,
            mark,
            FontId::proportional(11.0),
            mark_color,
        );
    }
    let x = sq.right() + 10.0;
    let right = row.right() - 26.0;
    let mut job = theme::weighted_job(name, 14.0, theme::SEMIBOLD, p.text_strong);
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(8.0));
    let g = painter.layout_job(job);
    let name_w = g.size().x;
    let top = if sub.is_empty() {
        row.center().y - g.size().y / 2.0
    } else {
        row.center().y - g.size().y + 1.0
    };
    painter.galley(pos2(x, top), g, p.text_strong);
    if !sub.is_empty() {
        let g = ellipsized(
            &painter,
            sub,
            FontId::proportional(11.5),
            p.faint,
            right - x,
        );
        painter.galley(pos2(x, row.center().y + 1.0), g, p.faint);
    }
    if loading {
        crate::shell::paint_spinner(
            ui,
            pos2((x + name_w + 10.0).min(right), top + 9.0),
            4.0,
            p.faint,
        );
    }
    crate::icons::paint(
        &painter,
        "updown",
        pos2(row.right() - 12.0, row.center().y),
        14.0,
        p.faint,
    );
    resp
}

/// The project card: square + name + folder (▾ = the project menu), then the branch chip and
/// ↓ Pull / ↑ Push.
pub fn header(ui: &mut egui::Ui, h: &Header<'_>) -> HeaderResp {
    let p = pal(ui);
    let card = header_card(ui, 94.0);
    let row = Rect::from_min_max(
        pos2(card.left() + 4.0, card.top() + 4.0),
        pos2(card.right() - 4.0, card.top() + 46.0),
    );
    let name = header_row(
        ui,
        row,
        "nav_header_name",
        (model::square_color(h.color), h.initials, Color32::WHITE),
        h.name,
        h.sub,
        h.loading,
    );
    let painter = ui.painter().clone();
    painter.line_segment(
        [
            pos2(card.left() + 10.0, card.top() + 50.0),
            pos2(card.right() - 10.0, card.top() + 50.0),
        ],
        Stroke::new(1.0, p.border),
    );
    // branch chip · ↓ · ↑ (with the number of commits to pull / push)
    let y0 = card.top() + 57.0;
    let count = |n: usize| if n == 0 { String::new() } else { n.to_string() };
    let font = FontId::proportional(12.0);
    // laid out with the placeholder colour: painted green when there's something to do
    let gpull = painter.layout_no_wrap(count(h.behind), font.clone(), Color32::PLACEHOLDER);
    let gpush = painter.layout_no_wrap(count(h.ahead), font, Color32::PLACEHOLDER);
    let bw = |g: &std::sync::Arc<egui::Galley>| {
        if g.size().x > 0.0 {
            g.size().x + 30.0
        } else {
            30.0
        }
    };
    let right = card.right() - 10.0;
    let push_r = Rect::from_min_max(pos2(right - bw(&gpush), y0), pos2(right, y0 + 28.0));
    let pull_r = Rect::from_min_max(
        pos2(push_r.left() - 6.0 - bw(&gpull), y0),
        pos2(push_r.left() - 6.0, y0 + 28.0),
    );
    let chip_r = Rect::from_min_max(
        pos2(card.left() + 10.0, y0),
        pos2(pull_r.left() - 6.0, y0 + 28.0),
    );
    let mk = |r: Rect, id: &str| {
        ui.interact(r, egui::Id::unique(id), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
    };
    let branch = mk(chip_r, "nav_header_branch");
    let pull = mk(pull_r, "nav_header_pull");
    let push = mk(push_r, "nav_header_push");
    let bopen = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&branch));
    let tint = if p.dark {
        theme::alpha(p.accent, 0.14)
    } else {
        Color32::from_rgb(242, 248, 244)
    };
    let edge = if p.dark {
        theme::alpha(p.accent, 0.45)
    } else {
        Color32::from_rgb(207, 226, 216)
    };
    painter.rect(
        chip_r,
        8.0,
        if branch.hovered() || bopen {
            p.selection
        } else {
            tint
        },
        Stroke::new(1.0, edge),
        egui::StrokeKind::Inside,
    );
    let green = if p.dark { p.accent_hover } else { p.accent };
    crate::icons::paint(
        &painter,
        "branch",
        pos2(chip_r.left() + 15.0, chip_r.center().y),
        14.0,
        green,
    );
    let label = if h.branch.is_empty() {
        "no branch"
    } else {
        h.branch
    };
    let bclip = Rect::from_min_max(
        pos2(chip_r.left() + 26.0, chip_r.top()),
        pos2(chip_r.right() - 20.0, chip_r.bottom()),
    );
    let g = ellipsized(
        &painter,
        label,
        FontId::proportional(12.5),
        green,
        bclip.width(),
    );
    painter.galley(
        pos2(bclip.left(), chip_r.center().y - g.size().y / 2.0),
        g,
        green,
    );
    crate::icons::paint(
        &painter,
        "chev",
        pos2(chip_r.right() - 11.0, chip_r.center().y),
        12.0,
        green,
    );
    for (r, g, resp, icon, n) in [
        (pull_r, gpull, &pull, "down", h.behind),
        (push_r, gpush, &push, "up", h.ahead),
    ] {
        let hot = n > 0;
        painter.rect(
            r,
            8.0,
            if resp.hovered() {
                p.hover
            } else if hot {
                tint
            } else {
                p.raised
            },
            Stroke::new(1.0, if hot { edge } else { p.border }),
            egui::StrokeKind::Inside,
        );
        let c = if hot {
            green
        } else if resp.hovered() {
            p.text
        } else {
            p.subtext
        };
        let gw = g.size().x;
        let total = 13.0 + if gw > 0.0 { 4.0 + gw } else { 0.0 };
        let x0 = r.center().x - total / 2.0;
        crate::icons::paint(&painter, icon, pos2(x0 + 6.5, r.center().y), 13.0, c);
        if gw > 0.0 {
            painter.galley(pos2(x0 + 17.0, r.center().y - g.size().y / 2.0), g, c);
        }
    }
    HeaderResp {
        name,
        branch,
        pull,
        push,
    }
}

/// Home's card: the ⌂ tile, "Home" and what it covers.
pub fn home_header(ui: &mut egui::Ui, sub: &str) -> Response {
    let p = pal(ui);
    let card = header_card(ui, 50.0);
    let row = Rect::from_min_max(
        pos2(card.left() + 4.0, card.top() + 4.0),
        pos2(card.right() - 4.0, card.bottom() - 4.0),
    );
    header_row(
        ui,
        row,
        "nav_home_header",
        (p.selection, "home", p.accent),
        "Home",
        sub,
        false,
    )
}

/// The status line at the bottom of a menu (● text, a faint line under it).
pub fn menu_footer(ui: &mut egui::Ui, dot: Color32, text: &str, sub: &str) -> Response {
    let p = pal(ui);
    let h = if sub.is_empty() { 40.0 } else { 54.0 };
    let (outer, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let painter = ui.painter();
    painter.line_segment(
        [outer.left_top(), outer.right_top()],
        Stroke::new(1.0, p.border),
    );
    let x = outer.left() + 18.0;
    let y = outer.top() + 18.0;
    painter.circle_filled(pos2(x + 3.5, y), 3.5, dot);
    let g = ellipsized(
        painter,
        text,
        FontId::proportional(12.0),
        p.text,
        outer.right() - x - 30.0,
    );
    painter.galley(pos2(x + 13.0, y - g.size().y / 2.0), g, p.text);
    if !sub.is_empty() {
        let g = ellipsized(
            painter,
            sub,
            FontId::proportional(11.5),
            p.faint,
            outer.right() - x - 30.0,
        );
        painter.galley(pos2(x + 13.0, y + 9.0), g, p.faint);
    }
    resp
}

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

/// Where the project menu's columns are, from a row's left edge: the group icons and the guide
/// line of the open group, then the labels (group names and their items line up).
pub const GUIDE_X: f32 = 22.0;
pub const LABEL_X: f32 = 40.0;

/// A group header's parts: the row (a click goes to the group / folds the page's group) and
/// its ▾ / ▸ (folds it without leaving the page).
pub struct GroupResp {
    pub row: Response,
    pub caret: Response,
}

/// A group of the project menu: icon · name, its summary (when closed) and ▾ / ▸ on the right.
/// `current` = the group of the page shown; `open` = its items follow.
pub fn group_header(
    ui: &mut egui::Ui,
    icon: &str,
    label: &str,
    current: bool,
    open: bool,
    right: &Summary,
) -> GroupResp {
    let p = pal(ui);
    let (outer, row) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    let caret_rect = Rect::from_center_size(
        pos2(outer.right() - 22.0, outer.center().y),
        vec2(26.0, 26.0),
    );
    let caret = ui.interact(
        caret_rect,
        egui::Id::unique(("nav_group_caret", label)),
        Sense::click(),
    );
    if !ui.is_rect_visible(outer) {
        return GroupResp { row, caret };
    }
    let rect = Rect::from_min_max(
        pos2(outer.left() + 6.0, outer.top() + 2.0),
        pos2(outer.right() - 6.0, outer.bottom() - 2.0),
    );
    let painter = ui.painter();
    let hover = (row.hovered() || caret.hovered()) && !open;
    if hover {
        painter.rect_filled(rect, 7.0, p.hover);
    }
    let cy = rect.center().y;
    let (icon_c, text_c) = if current {
        (p.accent_hover, p.text_strong)
    } else if open || hover {
        (p.text, p.text)
    } else {
        (p.subtext, label_color(p))
    };
    paint_icon_sized(
        painter,
        icon,
        pos2(outer.left() + GUIDE_X, cy),
        icon_c,
        14.0,
    );
    // ▾ / ▸ — brighter under the pointer
    if caret.hovered() {
        painter.rect_filled(caret_rect.shrink(2.0), 6.0, p.surface1);
    }
    theme::paint_caret(
        painter,
        caret_rect.center(),
        open,
        if caret.hovered() || row.hovered() {
            p.text
        } else {
            p.faint
        },
    );
    let x = outer.left() + LABEL_X;
    let summary_right = caret_rect.left() - 2.0;
    let left = if open {
        summary_right
    } else {
        paint_summary(painter, ui, pos2(summary_right, cy), right)
    };
    let weight = if current || open {
        theme::SEMIBOLD
    } else {
        theme::MEDIUM
    };
    let mut job = theme::weighted_job(label, 14.0, weight, Color32::PLACEHOLDER);
    job.wrap = egui::text::TextWrapping::truncate_at_width((left - 8.0 - x).max(8.0));
    let g = painter.layout_job(job);
    painter.galley(pos2(x, cy - g.size().y / 2.0), g, text_c);
    GroupResp {
        row: row.on_hover_cursor(egui::CursorIcon::PointingHand),
        caret: caret.on_hover_cursor(egui::CursorIcon::PointingHand),
    }
}

/// An open group's card: call [`card_start`] before its header and [`card_end`] after its
/// last item; the card goes under them, so the group reads as one block.
pub fn card_start(ui: &egui::Ui) -> (egui::layers::ShapeIdx, egui::Pos2) {
    (ui.painter().add(egui::Shape::Noop), ui.cursor().min)
}

pub fn card_end(ui: &mut egui::Ui, start: (egui::layers::ShapeIdx, egui::Pos2)) {
    ui.add_space(4.0);
    let (idx, top) = start;
    let bottom = ui.cursor().top();
    let p = pal(ui);
    let r = Rect::from_min_max(
        pos2(top.x + 2.0, top.y),
        pos2(top.x + ui.available_width() - 2.0, bottom),
    );
    ui.painter().set(
        idx,
        egui::Shape::Rect(egui::epaint::RectShape::new(
            r,
            10.0,
            p.base,
            Stroke::new(1.0, p.border),
            egui::StrokeKind::Inside,
        )),
    );
}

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

/// The open group's guide line: call [`guide_start`] before its items and [`guide_end`] after;
/// the line goes under them (a selected item lights its part of it).
pub fn guide_start(ui: &egui::Ui) -> (egui::layers::ShapeIdx, egui::Pos2) {
    (ui.painter().add(egui::Shape::Noop), ui.cursor().min)
}

pub fn guide_end(ui: &egui::Ui, start: (egui::layers::ShapeIdx, egui::Pos2)) {
    let (idx, top) = start;
    let bottom = ui.cursor().top();
    if bottom - top.y < 8.0 {
        return;
    }
    let x = top.x + GUIDE_X;
    ui.painter().set(
        idx,
        egui::Shape::line_segment(
            [pos2(x, top.y + 2.0), pos2(x, bottom - 4.0)],
            Stroke::new(1.0, pal(ui).border),
        ),
    );
}

/// A selected item's part of the guide line.
fn paint_guide_mark(painter: &egui::Painter, p: &theme::Palette, outer: Rect) {
    let x = outer.left() + GUIDE_X;
    painter.rect_filled(
        Rect::from_min_max(
            pos2(x - 1.0, outer.top() + 5.0),
            pos2(x + 1.0, outer.bottom() - 5.0),
        ),
        1.0,
        p.accent,
    );
}

/// An item of the open group: its name under the group's, a count / status on the right.
pub fn sub_item(ui: &mut egui::Ui, label: &str, right: Right<'_>, selected: bool) -> Response {
    let p = pal(ui);
    let (outer, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
    if !ui.is_rect_visible(outer) {
        return resp;
    }
    let rect = Rect::from_min_max(
        pos2(outer.left() + LABEL_X - 10.0, outer.top() + 1.0),
        pos2(outer.right() - 6.0, outer.bottom() - 1.0),
    );
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 8.0, p.selection);
        paint_guide_mark(painter, p, outer);
    } else if resp.hovered() {
        painter.rect_filled(rect, 8.0, p.hover);
    }
    let cy = rect.center().y;
    let fg = if selected {
        p.sel_text
    } else if resp.hovered() {
        p.text
    } else {
        label_color(p)
    };
    let x = outer.left() + LABEL_X;
    let limit = paint_right(painter, p, right, rect.right() - 10.0, cy, selected);
    let g = if selected {
        let mut job = theme::weighted_job(label, FONT, theme::SEMIBOLD, fg);
        job.wrap = egui::text::TextWrapping::truncate_at_width((limit - x).max(8.0));
        painter.layout_job(job)
    } else {
        ellipsized(painter, label, FontId::proportional(FONT), fg, limit - x)
    };
    painter.galley(pos2(x, cy - g.size().y / 2.0), g, fg);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A plain small-caps heading (Home's "TASKS OF ALL PROJECTS").
pub fn caps_heading(ui: &mut egui::Ui, text: &str) {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 27.0), Sense::hover());
    let g = ui.painter().layout_job(caps_job(text, 10.5, p.faint));
    ui.painter().galley(
        pos2(
            rect.left() + GUIDE_X - 6.0,
            rect.top() + 17.0 - g.size().y / 2.0,
        ),
        g,
        p.faint,
    );
}

/// "● 1 · ! 1" right-aligned at `right_center`; returns where it starts.
fn paint_summary(
    painter: &egui::Painter,
    ui: &egui::Ui,
    right_center: egui::Pos2,
    s: &Summary,
) -> f32 {
    if s.is_empty() {
        return right_center.x;
    }
    let p = pal(ui);
    let mut job = egui::text::LayoutJob::default();
    let font = FontId::proportional(11.0);
    for (k, (t, tn)) in s.iter().enumerate() {
        if k > 0 {
            job.append(" · ", 0.0, egui::TextFormat::simple(font.clone(), p.faint));
        }
        job.append(t, 0.0, egui::TextFormat::simple(font.clone(), tone(p, *tn)));
    }
    let g = painter.layout_job(job);
    let left = right_center.x - g.size().x;
    painter.galley(pos2(left, right_center.y - g.size().y / 2.0), g, p.faint);
    left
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

/// An agent chat in the menu.
pub struct ChatRow<'a> {
    pub title: &'a str,
    pub meta: &'a str,
    pub right: &'a str,
    pub group: ChatGroup,
    pub failed: bool,
}

/// A chat row: status dot / spinner · title · right text, the meta line under it.
pub fn chat_row(ui: &mut egui::Ui, c: &ChatRow<'_>, selected: bool) -> Response {
    let p = pal(ui);
    let (outer, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 43.0), Sense::click());
    if !ui.is_rect_visible(outer) {
        return resp;
    }
    // the title lines up with the menu's items; the status dot sits on the guide line
    let rect = Rect::from_min_max(
        pos2(outer.left() + LABEL_X - 10.0, outer.top() + 1.0),
        pos2(outer.right() - 6.0, outer.bottom() - 1.0),
    );
    let painter = ui.painter().clone();
    if selected {
        painter.rect_filled(rect, 8.0, p.selection);
    } else if resp.hovered() {
        painter.rect_filled(rect, 8.0, p.hover);
    }
    let top_y = rect.top() + 5.0 + 9.0;
    let dot = pos2(outer.left() + GUIDE_X, top_y);
    // in the menu panel the dot cuts the guide line (popups have no line)
    if ui.layer_id().order == egui::Order::Background {
        painter.circle_filled(dot, 6.5, p.mantle);
    }
    if selected {
        painter.circle_stroke(dot, 6.5, Stroke::new(1.5, p.accent));
    }
    paint_group_dot(ui, &painter, dot, c.group, c.failed);
    let x = outer.left() + LABEL_X;
    let mut limit = rect.right() - 8.0;
    if !c.right.is_empty() {
        let color = match c.group {
            ChatGroup::NeedsYou if c.failed => p.red,
            ChatGroup::NeedsYou => p.yellow,
            ChatGroup::Ready => p.accent_hover,
            _ => p.faint,
        };
        let g = painter.layout_no_wrap(c.right.to_string(), FontId::proportional(10.5), color);
        limit -= g.size().x;
        painter.galley(pos2(limit, top_y - g.size().y / 2.0), g, color);
        limit -= 6.0;
    }
    let tc = p.text_strong;
    let g = ellipsized(&painter, c.title, FontId::proportional(FONT), tc, limit - x);
    painter.galley(pos2(x, top_y - g.size().y / 2.0), g, tc);
    let g = ellipsized(
        &painter,
        c.meta,
        FontId::proportional(10.5),
        p.faint,
        rect.right() - 8.0 - x,
    );
    painter.galley(
        pos2(x, rect.top() + 5.0 + 17.0 + 6.5 - g.size().y / 2.0),
        g,
        p.faint,
    );
    resp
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

/// "+ New chat ⌘N" with a dashed outline.
pub fn new_chat(ui: &mut egui::Ui, key: &str) -> Response {
    let p = pal(ui);
    let (outer, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    let rect = Rect::from_min_max(
        pos2(outer.left() + LABEL_X - 10.0, outer.top() + 3.0),
        pos2(outer.right() - 6.0, outer.bottom() - 3.0),
    );
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(rect, 7.0, p.hover);
    }
    dashed_rounded_rect(
        painter,
        rect,
        7.0,
        Stroke::new(
            1.0,
            if resp.hovered() {
                p.accent
            } else {
                p.border_strong
            },
        ),
    );
    painter.text(
        pos2(outer.left() + LABEL_X - 1.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        "+ New chat",
        FontId::proportional(12.0),
        if resp.hovered() { p.text } else { p.subtext },
    );
    painter.text(
        pos2(rect.right() - 8.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        key,
        FontId::monospace(10.5),
        p.faint,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A small row under a menu item (a folder of files, a script): `dot` · text · right.
pub fn fold_row(
    ui: &mut egui::Ui,
    depth: usize,
    dot: Option<Color32>,
    text: &str,
    right: &str,
    color: Color32,
) -> Response {
    let p = pal(ui);
    let (outer, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    if !ui.is_rect_visible(outer) {
        return resp;
    }
    let rect = Rect::from_min_max(
        pos2(outer.left() + 30.0, outer.top() + 1.0),
        pos2(outer.right() - 6.0, outer.bottom() - 1.0),
    );
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(rect, 6.0, p.hover);
    }
    let cy = rect.center().y;
    let mut x = rect.left() + 8.0 + depth as f32 * 16.0;
    if let Some(c) = dot {
        painter.circle_filled(pos2(x + 4.0, cy), 4.0, c);
        x += 14.0;
    }
    // "▾ src": a painted caret (the glyph is too big in this font)
    let text = match text.strip_prefix("▾ ") {
        Some(rest) => {
            theme::paint_caret(painter, pos2(x + 3.5, cy), true, p.faint);
            x += 12.0;
            rest
        }
        None => text,
    };
    let mut limit = rect.right() - 8.0;
    if !right.is_empty() {
        let g = painter.layout_no_wrap(right.to_string(), FontId::proportional(11.0), p.faint);
        limit -= g.size().x;
        painter.galley(pos2(limit, cy - g.size().y / 2.0), g, p.faint);
        limit -= 6.0;
    }
    let clip = Rect::from_min_max(pos2(x, rect.top()), pos2(limit, rect.bottom()))
        .intersect(ui.clip_rect());
    painter.with_clip_rect(clip).text(
        pos2(x, cy),
        egui::Align2::LEFT_CENTER,
        text,
        FontId::proportional(12.0),
        color,
    );
    resp
}

/// An icon of the folded menu (narrow windows): 36 pt, highlighted when selected; `badge` =
/// (count, needs you → yellow).
pub fn compact_item(
    ui: &mut egui::Ui,
    icon: &str,
    selected: bool,
    badge: (usize, bool),
) -> Response {
    let p = pal(ui);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
    let rect = Rect::from_center_size(row.center(), vec2(36.0, 32.0));
    let r = ui.interact(rect, ui.next_auto_id(), Sense::click());
    let painter = ui.painter();
    paint_row_bg(painter, p, rect, selected, r.hovered());
    paint_icon(
        painter,
        icon,
        rect.center(),
        if selected || r.hovered() {
            p.text
        } else {
            p.subtext
        },
    );
    if badge.0 > 0 {
        let t = badge.0.to_string();
        let g = painter.layout_no_wrap(t, FontId::proportional(9.5), Color32::WHITE);
        let w = (g.size().x + 8.0).max(14.0);
        let b = Rect::from_min_size(
            pos2(rect.right() - w + 2.0, rect.top() - 1.0),
            vec2(w, 13.0),
        );
        let (fill, fg) = if badge.1 {
            (p.yellow, Color32::from_gray(17))
        } else {
            (p.surface2, p.text)
        };
        painter.rect_filled(b.expand(1.5), 7.0, p.mantle);
        painter.rect_filled(b, 6.5, fill);
        painter.text(
            b.center(),
            egui::Align2::CENTER_CENTER,
            g.text(),
            FontId::proportional(9.5),
            fg,
        );
    }
    r
}

fn paint_plus(painter: &egui::Painter, c: egui::Pos2, s: f32, color: Color32) {
    painter.line_segment(
        [c - vec2(s, 0.0), c + vec2(s, 0.0)],
        Stroke::new(1.5, color),
    );
    painter.line_segment(
        [c - vec2(0.0, s), c + vec2(0.0, s)],
        Stroke::new(1.5, color),
    );
}

/// A dashed outline with rounded corners.
pub fn dashed_rounded_rect(painter: &egui::Painter, r: Rect, radius: f32, stroke: Stroke) {
    let rad = radius.min(r.width() / 2.0).min(r.height() / 2.0);
    let mut pts = Vec::new();
    let corners = [
        (pos2(r.right() - rad, r.top() + rad), -90.0f32),
        (pos2(r.right() - rad, r.bottom() - rad), 0.0),
        (pos2(r.left() + rad, r.bottom() - rad), 90.0),
        (pos2(r.left() + rad, r.top() + rad), 180.0),
    ];
    for (c, start) in corners {
        for k in 0..=6 {
            let a = (start + k as f32 * 15.0).to_radians();
            pts.push(c + vec2(a.cos(), a.sin()) * rad);
        }
    }
    pts.push(pts[0]);
    painter.extend(egui::Shape::dashed_line(&pts, stroke, 4.0, 3.0));
}
