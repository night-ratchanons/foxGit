//! Dashboard — the sidebar's first entry: every agent chat of every project at a glance, live.
//! Four tiles (working · needs you · ready for review · today's spend), then the live map:
//! FoxLayers → each project → its chats, drawn as curves. A working chat's curve carries light
//! that runs from its project to it (faster when it just did something); one that waits on you
//! has a dashed, breathing curve; a ready one a calm green one. Under it, each project's chats as
//! a stacked bar and the agents at work. Click a chat to open it, a project to go to its board.
//!
//! Layout (`layout`, `lanes`) and the curve maths (`bezier`, `particles`) are pure and tested;
//! the page only repaints itself while something moves.

use crate::agents::overview::{Group, Ws};
use crate::look::{self, Kind, Tile};
use crate::nav::board::ProjectLook;
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Pos2, Rect, Sense, Stroke};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// What a working chat is doing right now (from `Agents::pulses`).
#[derive(Clone, Debug, Default)]
pub struct Pulse {
    /// "editing src/orders.rs", "running cargo test" …
    pub doing: String,
    /// Seconds since its latest tool call (None = none this turn).
    pub since_act: Option<f32>,
}

/// What the page shows.
pub struct Data<'a> {
    pub ws: &'a [Ws],
    /// The open projects, in the sidebar's order, with their colours.
    pub looks: &'a [ProjectLook],
    pub pulses: &'a HashMap<u64, Pulse>,
    pub today_cost: f64,
    pub today_messages: usize,
}

/// What a click asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The chat's own page (⌘-click on its card, Open full page in the dialog).
    OpenChat(PathBuf, u64),
    /// The chat in a dialog over the Dashboard (a click on its card).
    PeekChat(PathBuf, u64),
    Project(PathBuf),
    /// The Inbox board (a tile).
    Inbox,
    NewChat,
}

/// Chats shown on the map at most (the rest are counted).
const MAX_CHATS: usize = 24;
/// A chat card on the map: height and the gap under it.
const ROW: f32 = 58.0;
const GAP: f32 = 10.0;
/// Room between two projects' chats.
const LANE_GAP: f32 = 22.0;
const PROJECT_H: f32 = 46.0;

/// A project and the chats it shows on the map (indexes into `Data::ws`).
#[derive(Clone, Debug, PartialEq)]
pub struct Lane {
    pub repo: PathBuf,
    pub name: String,
    pub color: Color32,
    pub chats: Vec<usize>,
}

/// Where a chat goes in its project's lane: the ones that need you first, then working, ready,
/// idle.
fn rank(g: Group) -> u8 {
    match g {
        Group::NeedsYou => 0,
        Group::Working => 1,
        Group::Ready => 2,
        _ => 3,
    }
}

/// The live chats grouped by project, in the sidebar's order (projects not open come last,
/// named after their folder), each lane's chats by `rank`; at most `MAX_CHATS` in all. Returns
/// the lanes and how many chats didn't fit.
pub fn lanes(ws: &[Ws], looks: &[ProjectLook]) -> (Vec<Lane>, usize) {
    let live: Vec<usize> = (0..ws.len())
        .filter(|&i| ws[i].group != Group::Done)
        .collect();
    let mut lanes: Vec<Lane> = Vec::new();
    let same = |a: &Path, b: &Path| crate::shell::model::same(a, b);
    for (repo, name, color) in looks {
        let mut chats: Vec<usize> = live
            .iter()
            .copied()
            .filter(|&i| same(&ws[i].repo, repo))
            .collect();
        if chats.is_empty() {
            continue;
        }
        chats.sort_by_key(|&i| (rank(ws[i].group), std::cmp::Reverse(ws[i].id)));
        lanes.push(Lane {
            repo: repo.clone(),
            name: name.clone(),
            color: *color,
            chats,
        });
    }
    // chats of projects that aren't open
    for &i in &live {
        if lanes.iter().any(|l| same(&l.repo, &ws[i].repo)) {
            continue;
        }
        let repo = ws[i].repo.clone();
        let name = repo
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| repo.display().to_string());
        let mut chats: Vec<usize> = live
            .iter()
            .copied()
            .filter(|&j| same(&ws[j].repo, &repo))
            .collect();
        chats.sort_by_key(|&j| (rank(ws[j].group), std::cmp::Reverse(ws[j].id)));
        lanes.push(Lane {
            repo,
            name,
            color: Color32::from_rgb(120, 130, 140),
            chats,
        });
    }
    // at most MAX_CHATS: the busiest lanes keep theirs, the rest are cut from the end
    let mut left = MAX_CHATS;
    let mut cut = 0;
    for l in &mut lanes {
        if l.chats.len() > left {
            cut += l.chats.len() - left;
            l.chats.truncate(left);
        }
        left -= l.chats.len();
    }
    lanes.retain(|l| !l.chats.is_empty());
    (lanes, cut)
}

/// Where everything sits on the map (relative to its top left).
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// The hub (None when it's too narrow for one).
    pub hub: Option<Pos2>,
    /// One per lane.
    pub projects: Vec<Rect>,
    /// One per lane, one per chat of it.
    pub chats: Vec<Vec<Rect>>,
    pub height: f32,
}

/// The map for lanes with `counts` chats each, `width` wide.
pub fn layout(counts: &[usize], width: f32) -> Layout {
    let narrow = width < 640.0;
    let hub_x = 30.0;
    let proj_x = if narrow { 0.0 } else { 78.0 };
    let proj_w = (width * 0.22).clamp(140.0, 220.0);
    let chat_x = proj_x + proj_w + (width * 0.16).clamp(60.0, 170.0);
    let chat_w = (width - chat_x).clamp(160.0, 470.0);
    let mut y = 8.0;
    let mut projects = Vec::new();
    let mut chats = Vec::new();
    for &n in counts {
        let top = y;
        let mut rows = Vec::new();
        for _ in 0..n.max(1) {
            rows.push(Rect::from_min_size(pos2(chat_x, y), vec2(chat_w, ROW)));
            y += ROW + GAP;
        }
        let mid = (top + y - GAP) / 2.0;
        projects.push(Rect::from_min_size(
            pos2(proj_x, mid - PROJECT_H / 2.0),
            vec2(proj_w, PROJECT_H),
        ));
        chats.push(rows);
        y += LANE_GAP - GAP;
    }
    let height = (y - LANE_GAP + 8.0).max(120.0);
    Layout {
        hub: (!narrow).then(|| pos2(hub_x, height / 2.0)),
        projects,
        chats,
        height,
    }
}

/// A point on the curve from `a` to `b` that leaves and arrives level (`t` in 0..=1).
pub fn bezier(a: Pos2, b: Pos2, t: f32) -> Pos2 {
    let [p0, p1, p2, p3] = controls(a, b);
    let u = 1.0 - t;
    let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    pos2(
        w[0] * p0.x + w[1] * p1.x + w[2] * p2.x + w[3] * p3.x,
        w[0] * p0.y + w[1] * p1.y + w[2] * p2.y + w[3] * p3.y,
    )
}

fn controls(a: Pos2, b: Pos2) -> [Pos2; 4] {
    let dx = (b.x - a.x) * 0.5;
    [a, pos2(a.x + dx, a.y), pos2(b.x - dx, b.y), b]
}

/// Where the `n` lights on a curve are at `time` (0..1 along it), moving at `speed` runs a
/// second, evenly spaced.
pub fn particles(time: f64, speed: f32, n: usize) -> Vec<f32> {
    (0..n)
        .map(|k| ((time as f32 * speed) + k as f32 / n as f32).rem_euclid(1.0))
        .collect()
}

/// How fast a working chat's light runs: quick right after a tool call, slow when it's been
/// thinking a while.
pub fn speed(since_act: Option<f32>) -> f32 {
    match since_act {
        Some(s) if s < 8.0 => 0.75,
        Some(s) if s < 45.0 => 0.45,
        _ => 0.25,
    }
}

/// "3 agents working across 2 projects · 1 needs you · 2 ready for review"
pub fn lead(ws: &[Ws]) -> String {
    let count = |g: Group| ws.iter().filter(|w| w.group == g).count();
    let (work, needs, ready) = (
        count(Group::Working),
        count(Group::NeedsYou),
        count(Group::Ready),
    );
    let mut projects: Vec<&Path> = ws
        .iter()
        .filter(|w| w.group == Group::Working)
        .map(|w| w.repo.as_path())
        .collect();
    projects.sort();
    projects.dedup();
    let mut parts = Vec::new();
    if work > 0 {
        parts.push(format!(
            "{} working{}",
            if work == 1 {
                "1 agent".to_string()
            } else {
                format!("{work} agents")
            },
            if projects.len() > 1 {
                format!(" across {} projects", projects.len())
            } else {
                String::new()
            }
        ));
    }
    let bg: usize = ws.iter().map(|w| w.bg).sum();
    if bg > 0 {
        parts.push(format!(
            "{bg} background task{}",
            if bg == 1 { "" } else { "s" }
        ));
    }
    if needs > 0 {
        parts.push(format!(
            "{needs} need{} you",
            if needs == 1 { "s" } else { "" }
        ));
    }
    if ready > 0 {
        parts.push(format!("{ready} ready for review"));
    }
    if parts.is_empty() {
        "All quiet — nothing is running. Start a chat and it shows up here, live.".into()
    } else {
        parts.join(" · ")
    }
}

/// The page.
pub fn page(ui: &mut egui::Ui, d: &Data<'_>) -> Vec<Event> {
    let p = pal(ui);
    let mut out = Vec::new();
    let time = ui.input(|i| i.time);
    let moving =
        d.ws.iter()
            .any(|w| matches!(w.group, Group::Working | Group::NeedsYou));
    if moving {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
    }
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(p.base))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("mission_page")
                .auto_shrink(false)
                .show(ui, |ui| {
                    let avail = ui.available_width();
                    let w = (avail - 48.0).clamp(320.0, 1180.0);
                    let pad = ((avail - w) / 2.0).max(0.0).floor();
                    ui.horizontal_top(|ui| {
                        ui.add_space(pad);
                        ui.vertical(|ui| {
                            ui.set_width(w);
                            ui.add_space(30.0);
                            let projects = d.looks.len();
                            look::page_header(
                                ui,
                                &format!(
                                    "Dashboard · {} project{}",
                                    projects,
                                    if projects == 1 { "" } else { "s" }
                                ),
                                "Mission control",
                                &lead(d.ws),
                                |ui| {
                                    if look::button(
                                        ui,
                                        "spark",
                                        "New chat",
                                        Kind::Primary,
                                        true,
                                        true,
                                    )
                                    .clicked()
                                    {
                                        out.push(Event::NewChat);
                                    }
                                    if look::button(
                                        ui,
                                        "inbox",
                                        "Inbox",
                                        Kind::Secondary,
                                        true,
                                        true,
                                    )
                                    .on_hover_text("Every chat as a board")
                                    .clicked()
                                    {
                                        out.push(Event::Inbox);
                                    }
                                },
                            );
                            ui.add_space(16.0);
                            tiles(ui, d, w, &mut out);
                            ui.add_space(16.0);
                            live_map(ui, d, w, time, &mut out);
                            ui.add_space(16.0);
                            summaries(ui, d, w, &mut out);
                            ui.add_space(36.0);
                        });
                    });
                });
        });
    out
}

fn tiles(ui: &mut egui::Ui, d: &Data<'_>, w: f32, out: &mut Vec<Event>) {
    let p = pal(ui);
    let count = |g: Group| d.ws.iter().filter(|x| x.group == g).count();
    let (work, needs, ready) = (
        count(Group::Working),
        count(Group::NeedsYou),
        count(Group::Ready),
    );
    let cols = if w < 640.0 { 2 } else { 4 };
    let tw = (w - 12.0 * (cols - 1) as f32) / cols as f32;
    let (vw, vn, vr) = (work.to_string(), needs.to_string(), ready.to_string());
    let cost = format!("${:.2}", d.today_cost);
    let msgs = format!("{} messages", d.today_messages);
    // what the agents left running in the background (`agents/background.rs`)
    let bg: usize = d.ws.iter().map(|x| x.bg).sum();
    let work_foot = if bg > 0 {
        format!("+ {bg} background task{}", if bg == 1 { "" } else { "s" })
    } else if work > 0 {
        "agents at work now".into()
    } else {
        "nothing running".into()
    };
    let items: [(Tile<'_>, Option<Event>); 4] = [
        (
            Tile {
                label: "Working",
                icon: "pulse",
                value: &vw,
                value_color: (work > 0).then_some(p.accent_hover),
                foot: &work_foot,
                bar: None,
            },
            Some(Event::Inbox),
        ),
        (
            Tile {
                label: "Needs you",
                icon: "alert",
                value: &vn,
                value_color: (needs > 0).then_some(p.yellow),
                foot: if needs > 0 {
                    "a reply, a permission, or stopped"
                } else {
                    "nothing waiting"
                },
                bar: None,
            },
            Some(Event::Inbox),
        ),
        (
            Tile {
                label: "Ready for review",
                icon: "ccheck",
                value: &vr,
                value_color: (ready > 0).then_some(p.green),
                foot: "finished with changes",
                bar: None,
            },
            Some(Event::Inbox),
        ),
        (
            Tile {
                label: "Today",
                icon: "gauge",
                value: &cost,
                value_color: None,
                foot: &msgs,
                bar: None,
            },
            None,
        ),
    ];
    for row in items.chunks(cols) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            for (k, (t, ev)) in row.iter().enumerate() {
                let r = look::tile_sized(
                    ui,
                    egui::Id::unique(("mission_tile", t.label, k)),
                    t,
                    &[],
                    tw,
                    112.0,
                );
                if let Some(e) = ev {
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        out.push(e.clone());
                    }
                }
            }
        });
        ui.add_space(12.0);
    }
}

/// Colour of a chat's curve and card edge.
fn group_color(p: &theme::Palette, g: Group, failed: bool) -> Color32 {
    match g {
        Group::Working => p.accent_hover,
        Group::NeedsYou if failed => p.red,
        Group::NeedsYou => p.yellow,
        Group::Ready => p.green,
        _ => p.border_strong,
    }
}

fn live_map(ui: &mut egui::Ui, d: &Data<'_>, w: f32, time: f64, out: &mut Vec<Event>) {
    let p = pal(ui);
    let (lanes, cut) = lanes(d.ws, d.looks);
    look::card_frame(p, 16).show(ui, |ui| {
        ui.set_width(w - 32.0);
        ui.horizontal(|ui| {
            look::section_label(ui, "LIVE");
            let working = d.ws.iter().any(|x| x.group == Group::Working);
            if working {
                let a = (0.55 + 0.45 * (time as f32 * 3.0).sin()).clamp(0.1, 1.0);
                let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter()
                    .circle_filled(r.center(), 3.5, p.accent_hover.gamma_multiply(a));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if cut > 0 {
                    ui.label(
                        egui::RichText::new(format!("+{cut} more on the Inbox board"))
                            .size(11.5)
                            .color(p.faint),
                    );
                }
            });
        });
        ui.add_space(6.0);
        let width = ui.available_width();
        let counts: Vec<usize> = lanes.iter().map(|l| l.chats.len()).collect();
        let lay = layout(&counts, width);
        let (rect, _) = ui.allocate_exact_size(vec2(width, lay.height), Sense::hover());
        let o = rect.min.to_vec2();
        let painter = ui.painter_at(rect.expand(2.0));
        // a faint dot grid
        let grid = theme::alpha(p.text, if p.dark { 0.05 } else { 0.07 });
        let mut gy = rect.top() + 12.0;
        while gy < rect.bottom() {
            let mut gx = rect.left() + 12.0;
            while gx < rect.right() {
                painter.circle_filled(pos2(gx, gy), 0.9, grid);
                gx += 24.0;
            }
            gy += 24.0;
        }
        if lanes.is_empty() {
            let c = rect.center();
            painter.circle_stroke(c - vec2(0.0, 18.0), 16.0, Stroke::new(1.5, p.border_strong));
            crate::icons::paint(&painter, "layers", c - vec2(0.0, 18.0), 14.0, p.faint);
            painter.text(
                c + vec2(0.0, 18.0),
                egui::Align2::CENTER_CENTER,
                "Nothing running — start a chat and it shows up here, live.",
                FontId::proportional(13.0),
                p.faint,
            );
            return;
        }
        let pointer = ui.ctx().pointer_hover_pos();
        // hub → projects
        if let Some(h) = lay.hub {
            let h = h + o;
            for (li, l) in lanes.iter().enumerate() {
                let pr = lay.projects[li].translate(o);
                let to = pos2(pr.left(), pr.center().y);
                let busy = l.chats.iter().any(|&i| d.ws[i].group == Group::Working);
                curve(
                    &painter,
                    h + vec2(18.0, 0.0),
                    to,
                    if busy {
                        theme::alpha(p.accent_hover, 0.35)
                    } else {
                        theme::alpha(p.border_strong, 0.6)
                    },
                    1.5,
                    false,
                );
                if busy {
                    lights(
                        &painter,
                        h + vec2(18.0, 0.0),
                        to,
                        time,
                        0.35,
                        2,
                        p.accent_hover,
                    );
                }
            }
            // the hub
            let any = d.ws.iter().any(|x| x.group == Group::Working);
            if any {
                let r = 22.0 + 4.0 * ((time as f32 * 2.0).sin() * 0.5 + 0.5);
                painter.circle_stroke(h, r, Stroke::new(2.0, theme::alpha(p.accent_hover, 0.25)));
            }
            painter.circle_filled(h, 18.0, p.accent);
            crate::icons::paint(&painter, "layers", h, 18.0, p.on_accent);
        }
        // projects → chats, then the cards on top
        for (li, l) in lanes.iter().enumerate() {
            let pr = lay.projects[li].translate(o);
            for (ci, &wi) in l.chats.iter().enumerate() {
                let w = &d.ws[wi];
                let cr = lay.chats[li][ci].translate(o);
                let from = pos2(pr.right(), pr.center().y);
                let to = pos2(cr.left(), cr.center().y);
                let failed = w.why.contains("error");
                let c = group_color(p, w.group, failed);
                match w.group {
                    Group::Working => {
                        curve(&painter, from, to, theme::alpha(c, 0.45), 2.0, false);
                        let pulse = d.pulses.get(&w.id);
                        let sp = speed(pulse.and_then(|x| x.since_act));
                        lights(&painter, from, to, time, sp, 3, c);
                    }
                    Group::NeedsYou => {
                        let a = 0.45 + 0.35 * ((time as f32 * 2.4).sin() * 0.5 + 0.5);
                        curve(&painter, from, to, theme::alpha(c, a), 2.0, true);
                    }
                    Group::Ready => curve(&painter, from, to, theme::alpha(c, 0.7), 2.0, false),
                    _ => curve(&painter, from, to, theme::alpha(c, 0.7), 1.2, false),
                }
            }
            // the project
            let hover = pointer.is_some_and(|q| pr.contains(q));
            painter.rect(
                pr,
                10.0,
                if hover { p.hover } else { p.input },
                Stroke::new(1.0, if hover { p.accent } else { p.border }),
                egui::StrokeKind::Inside,
            );
            let sq =
                Rect::from_center_size(pos2(pr.left() + 22.0, pr.center().y), vec2(24.0, 24.0));
            painter.rect_filled(sq, 6.0, crate::nav::model::square_color(l.color));
            painter.text(
                sq.center(),
                egui::Align2::CENTER_CENTER,
                crate::nav::model::initials(&l.name),
                FontId::proportional(10.0),
                Color32::WHITE,
            );
            text_left(
                &painter,
                pos2(sq.right() + 8.0, pr.center().y - 7.0),
                &l.name,
                FontId::proportional(13.0),
                p.text_strong,
                pr.width() - 52.0,
            );
            let n = |g: Group| l.chats.iter().filter(|&&i| d.ws[i].group == g).count();
            let sub = [
                (n(Group::Working), "working"),
                (n(Group::NeedsYou), "needs you"),
                (n(Group::Ready), "ready"),
            ]
            .iter()
            .filter(|(k, _)| *k > 0)
            .map(|(k, s)| format!("{k} {s}"))
            .collect::<Vec<_>>()
            .join(" · ");
            painter.text(
                pos2(sq.right() + 8.0, pr.center().y + 9.0),
                egui::Align2::LEFT_CENTER,
                if sub.is_empty() {
                    "idle".to_string()
                } else {
                    sub
                },
                FontId::proportional(11.0),
                p.subtext,
            );
            let r = ui.interact(pr, egui::Id::unique(("mission_proj", li)), Sense::click());
            if r.on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Its board")
                .clicked()
            {
                out.push(Event::Project(l.repo.clone()));
            }
            // its chats
            for (ci, &wi) in l.chats.iter().enumerate() {
                let w = &d.ws[wi];
                let cr = lay.chats[li][ci].translate(o);
                let failed = w.why.contains("error");
                let c = group_color(p, w.group, failed);
                let hover = pointer.is_some_and(|q| cr.contains(q));
                if w.group == Group::NeedsYou {
                    let a = 0.15 + 0.15 * ((time as f32 * 2.4).sin() * 0.5 + 0.5);
                    painter.rect_filled(cr.expand(3.0), 12.0, theme::alpha(c, a));
                }
                painter.rect(
                    cr,
                    10.0,
                    if hover { p.hover } else { p.input },
                    Stroke::new(1.0, if hover { c } else { p.border }),
                    egui::StrokeKind::Inside,
                );
                painter.rect_filled(
                    Rect::from_min_size(cr.min + vec2(0.0, 8.0), vec2(3.0, cr.height() - 16.0)),
                    2.0,
                    c,
                );
                // right: the clock while it works, else its state
                let right = match (w.group, w.secs) {
                    (Group::Working, Some(s)) => crate::shell::model::clock(s),
                    (Group::Working, None) => "working".into(),
                    (Group::NeedsYou, _) if failed => "stopped".into(),
                    (Group::NeedsYou, _) => "needs you".into(),
                    (Group::Ready, _) if w.files == 1 => "1 file".into(),
                    (Group::Ready, _) => format!("{} files", w.files),
                    _ => "idle".into(),
                };
                let rg = painter.layout_no_wrap(right, FontId::monospace(11.0), c);
                let rw = rg.size().x;
                painter.galley(pos2(cr.right() - 12.0 - rw, cr.top() + 11.0), rg, c);
                // what you said last: what it's on now (the title is in the hover)
                text_left(
                    &painter,
                    pos2(cr.left() + 14.0, cr.top() + 18.0),
                    &w.said,
                    FontId::proportional(13.0),
                    p.text_strong,
                    cr.width() - 40.0 - rw,
                );
                let second = match w.group {
                    Group::Working => d
                        .pulses
                        .get(&w.id)
                        .map(|x| x.doing.clone())
                        .unwrap_or_else(|| "thinking…".into()),
                    Group::NeedsYou if !w.why.is_empty() => w.why.clone(),
                    _ => {
                        let m = w.model_label();
                        if m.is_empty() {
                            w.kind.name().to_string()
                        } else {
                            format!("{} · {m}", w.kind.name())
                        }
                    }
                };
                let line = format!(
                    "{}{}",
                    if w.group == Group::Working {
                        format!("{} · ", w.kind.name())
                    } else {
                        String::new()
                    },
                    second
                );
                let step_w = if w.step.is_some() { 60.0 } else { 0.0 };
                // what it runs in the background: "2 in background" at the right
                let bg_w = if w.bg > 0 {
                    let g = painter.layout_no_wrap(
                        format!("{} in background", w.bg),
                        FontId::proportional(10.5),
                        p.accent_hover,
                    );
                    let gw = g.size().x;
                    let pill = Rect::from_min_size(
                        pos2(cr.right() - 12.0 - step_w - gw - 12.0, cr.top() + 31.0),
                        vec2(gw + 12.0, 16.0),
                    );
                    painter.rect_filled(pill, 8.0, theme::alpha(p.accent, 0.14));
                    painter.galley(
                        pos2(pill.left() + 6.0, pill.center().y - g.size().y / 2.0),
                        g,
                        p.accent_hover,
                    );
                    gw + 18.0
                } else {
                    0.0
                };
                // how long it has waited on you / been done ("3m 12s ago"): a chat you forgot
                // to answer stands out
                let ago_w = match (w.group, w.since) {
                    (Group::Working, _) | (_, None) => 0.0,
                    (g, Some(t)) => {
                        let now = chrono::Utc::now().timestamp();
                        let c = if g == Group::NeedsYou {
                            p.yellow
                        } else {
                            p.faint
                        };
                        let g = painter.layout_no_wrap(
                            crate::shell::model::ago_exact(t, now),
                            FontId::proportional(11.0),
                            c,
                        );
                        let gw = g.size().x;
                        painter.galley(
                            pos2(
                                cr.right() - 12.0 - step_w - bg_w - gw,
                                cr.top() + 39.0 - g.size().y / 2.0,
                            ),
                            g,
                            c,
                        );
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_secs(1));
                        gw + 10.0
                    }
                };
                text_left(
                    &painter,
                    pos2(cr.left() + 14.0, cr.top() + 39.0),
                    &line,
                    FontId::proportional(11.5),
                    p.subtext,
                    cr.width() - 28.0 - step_w - bg_w - ago_w,
                );
                if let Some((a, b)) = w.step {
                    painter.text(
                        pos2(cr.right() - 12.0, cr.top() + 39.0),
                        egui::Align2::RIGHT_CENTER,
                        format!("step {a}/{b}"),
                        FontId::proportional(10.5),
                        p.faint,
                    );
                }
                let r = ui.interact(cr, egui::Id::unique(("mission_chat", w.id)), Sense::click());
                let r = r
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(format!(
                        "{}\nOpen here · {}-click: the chat's page",
                        w.title,
                        crate::theme::shortcut("").trim_end_matches('+')
                    ));
                if r.clicked() {
                    // ⌘-click: the whole page, else a dialog over the map
                    let page = ui.input(|i| i.modifiers.command);
                    out.push(if page {
                        Event::OpenChat(w.repo.clone(), w.id)
                    } else {
                        Event::PeekChat(w.repo.clone(), w.id)
                    });
                }
            }
        }
    });
}

/// Text cut to `max_w` (…), its left edge's middle at `at`.
fn text_left(
    painter: &egui::Painter,
    at: Pos2,
    text: &str,
    font: FontId,
    color: Color32,
    max_w: f32,
) {
    let g = crate::nav::ellipsized(painter, text, font, color, max_w.max(20.0));
    let h = g.size().y;
    painter.galley(pos2(at.x, at.y - h / 2.0), g, color);
}

/// A level curve from `a` to `b` (dashed: every other piece).
fn curve(painter: &egui::Painter, a: Pos2, b: Pos2, color: Color32, width: f32, dashed: bool) {
    if dashed {
        let n = 36;
        for k in (0..n).step_by(2) {
            let p0 = bezier(a, b, k as f32 / n as f32);
            let p1 = bezier(a, b, (k + 1) as f32 / n as f32);
            painter.line_segment([p0, p1], Stroke::new(width, color));
        }
    } else {
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
            controls(a, b),
            false,
            Color32::TRANSPARENT,
            Stroke::new(width, color),
        ));
    }
}

/// Lights running along a curve, each with a short fading tail and a soft glow.
fn lights(
    painter: &egui::Painter,
    a: Pos2,
    b: Pos2,
    time: f64,
    speed: f32,
    n: usize,
    color: Color32,
) {
    for t in particles(time, speed, n) {
        for j in 0..7 {
            let tt = t - j as f32 * 0.012;
            if tt < 0.0 {
                break;
            }
            let q = bezier(a, b, tt);
            let fade = 1.0 - j as f32 / 7.0;
            painter.circle_filled(q, 2.8 * fade + 0.6, theme::alpha(color, 0.9 * fade));
        }
        let head = bezier(a, b, t);
        painter.circle_filled(head, 7.0, theme::alpha(color, 0.16));
        painter.circle_filled(head, 2.2, Color32::WHITE.gamma_multiply(0.85));
    }
}

/// Under the map: each project's live chats as one stacked bar, and the agents at work.
fn summaries(ui: &mut egui::Ui, d: &Data<'_>, w: f32, out: &mut Vec<Event>) {
    let p = pal(ui);
    let (lanes, _) = lanes(d.ws, d.looks);
    let one_col = w < 760.0;
    let cw = if one_col { w } else { (w - 16.0) / 2.0 };
    let by_project = |ui: &mut egui::Ui, out: &mut Vec<Event>| {
        look::card_frame(p, 16).show(ui, |ui| {
            ui.set_width(cw - 32.0);
            look::section_label(ui, "BY PROJECT");
            ui.add_space(8.0);
            if lanes.is_empty() {
                ui.label(egui::RichText::new("No live chats.").color(p.faint));
            }
            let max = lanes
                .iter()
                .map(|l| l.chats.len())
                .max()
                .unwrap_or(1)
                .max(1);
            for (li, l) in lanes.iter().enumerate() {
                let bw = ui.available_width();
                let (rect, r) = ui.allocate_exact_size(vec2(bw, 26.0), Sense::click());
                let painter = ui.painter();
                let name_w = (bw * 0.36).min(180.0);
                text_left(
                    painter,
                    pos2(rect.left(), rect.center().y),
                    &l.name,
                    FontId::proportional(12.5),
                    if r.hovered() { p.text_strong } else { p.text },
                    name_w - 8.0,
                );
                let bar = Rect::from_min_size(
                    pos2(rect.left() + name_w, rect.center().y - 5.0),
                    vec2(bw - name_w - 28.0, 10.0),
                );
                painter.rect_filled(bar, 5.0, theme::alpha(p.border, 0.6));
                let unit = bar.width() / max as f32;
                let mut x = bar.left();
                for g in [Group::NeedsYou, Group::Working, Group::Ready, Group::Idle] {
                    let k = l.chats.iter().filter(|&&i| d.ws[i].group == g).count();
                    if k == 0 {
                        continue;
                    }
                    let seg = Rect::from_min_size(
                        pos2(x, bar.top()),
                        vec2(unit * k as f32, bar.height()),
                    );
                    painter.rect_filled(seg, 5.0, group_color(p, g, false));
                    x += seg.width();
                }
                painter.text(
                    pos2(rect.right(), rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    l.chats.len().to_string(),
                    FontId::monospace(11.5),
                    p.subtext,
                );
                if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    out.push(Event::Project(l.repo.clone()));
                }
                let _ = li;
                ui.add_space(4.0);
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (g, label) in [
                    (Group::NeedsYou, "needs you"),
                    (Group::Working, "working"),
                    (Group::Ready, "ready"),
                    (Group::Idle, "idle"),
                ] {
                    let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                    ui.painter()
                        .circle_filled(r.center(), 4.0, group_color(p, g, false));
                    ui.label(egui::RichText::new(label).size(11.5).color(p.subtext));
                    ui.add_space(6.0);
                }
            });
        });
    };
    let agents = |ui: &mut egui::Ui| {
        look::card_frame(p, 16).show(ui, |ui| {
            ui.set_width(cw - 32.0);
            look::section_label(ui, "AGENTS");
            ui.add_space(8.0);
            // per agent: chats live, working now, what they cost
            let mut rows: Vec<(String, usize, usize, f64)> = Vec::new();
            for w in d.ws.iter().filter(|w| w.group != Group::Done) {
                let name = w.kind.name().to_string();
                match rows.iter_mut().find(|r| r.0 == name) {
                    Some(r) => {
                        r.1 += 1;
                        r.2 += usize::from(w.group == Group::Working);
                        r.3 += w.cost;
                    }
                    None => rows.push((name, 1, usize::from(w.group == Group::Working), w.cost)),
                }
            }
            rows.sort_by_key(|r| std::cmp::Reverse(r.1));
            if rows.is_empty() {
                ui.label(egui::RichText::new("No live chats.").color(p.faint));
            }
            let max = rows.iter().map(|r| r.1).max().unwrap_or(1).max(1);
            for (name, n, working, cost) in rows {
                let bw = ui.available_width();
                let (rect, _) = ui.allocate_exact_size(vec2(bw, 26.0), Sense::hover());
                let painter = ui.painter();
                painter.text(
                    pos2(rect.left(), rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    &name,
                    FontId::proportional(12.5),
                    p.text,
                );
                let name_w = (bw * 0.34).min(150.0);
                let bar = Rect::from_min_size(
                    pos2(rect.left() + name_w, rect.center().y - 5.0),
                    vec2((bw - name_w - 120.0).max(40.0), 10.0),
                );
                painter.rect_filled(bar, 5.0, theme::alpha(p.border, 0.6));
                let fill = Rect::from_min_size(
                    bar.min,
                    vec2(bar.width() * n as f32 / max as f32, bar.height()),
                );
                painter.rect_filled(fill, 5.0, theme::alpha(p.accent_hover, 0.55));
                if working > 0 {
                    let wf = Rect::from_min_size(
                        bar.min,
                        vec2(bar.width() * working as f32 / max as f32, bar.height()),
                    );
                    painter.rect_filled(wf, 5.0, p.accent_hover);
                }
                painter.text(
                    pos2(rect.right(), rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    format!("{n} chat{} · ${cost:.2}", if n == 1 { "" } else { "s" }),
                    FontId::proportional(11.5),
                    p.subtext,
                );
                ui.add_space(4.0);
            }
        });
    };
    if one_col {
        by_project(ui, out);
        ui.add_space(16.0);
        agents(ui);
    } else {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            ui.vertical(|ui| {
                ui.set_width(cw);
                by_project(ui, out);
            });
            ui.vertical(|ui| {
                ui.set_width(cw);
                agents(ui);
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AgentKind;

    fn ws(id: u64, repo: &str, group: Group) -> Ws {
        Ws {
            id,
            repo: PathBuf::from(repo),
            title: format!("chat {id}"),
            said: String::new(),
            branch: String::new(),
            base: "main".into(),
            kind: AgentKind::Claude,
            model: String::new(),
            group,
            why: String::new(),
            asks: false,
            secs: None,
            step: None,
            files: 0,
            commits: 0,
            cost: 0.0,
            terminal: false,
            queued: 0,
            can_merge: false,
            bg: 0,
            since: None,
        }
    }

    #[test]
    fn chats_go_into_lanes_by_project() {
        let looks = vec![
            (PathBuf::from("/p/shop"), "shop".to_string(), Color32::RED),
            (
                PathBuf::from("/p/quiet"),
                "quiet".to_string(),
                Color32::BLUE,
            ),
        ];
        let all = vec![
            ws(1, "/p/shop", Group::Ready),
            ws(2, "/p/shop", Group::Working),
            ws(3, "/p/shop", Group::NeedsYou),
            ws(4, "/p/shop", Group::Done),
            ws(5, "/p/other", Group::Working),
        ];
        let (lanes, cut) = lanes(&all, &looks);
        assert_eq!(cut, 0);
        // open projects first (the quiet one has nothing live: no lane), then the others
        assert_eq!(lanes.len(), 2);
        assert_eq!(lanes[0].name, "shop");
        // needs you → working → ready; merged ones left out
        assert_eq!(lanes[0].chats, [2, 1, 0]);
        assert_eq!(lanes[1].name, "other");
        assert_eq!(lanes[1].chats, [4]);
        // at most MAX_CHATS
        let many: Vec<Ws> = (0..30).map(|i| ws(i, "/p/shop", Group::Idle)).collect();
        let (lanes, cut) = super::lanes(&many, &looks);
        assert_eq!((lanes[0].chats.len(), cut), (MAX_CHATS, 6));
    }

    #[test]
    fn the_map_is_laid_out_in_lanes() {
        let lay = layout(&[2, 1], 1000.0);
        assert!(lay.hub.is_some());
        assert_eq!(lay.chats[0].len(), 2);
        // a project sits in the middle of its chats
        let mid = (lay.chats[0][0].top() + lay.chats[0][1].bottom()) / 2.0;
        assert!((lay.projects[0].center().y - mid).abs() < 0.5);
        // lanes don't overlap, chats are right of projects
        assert!(lay.chats[1][0].top() > lay.chats[0][1].bottom());
        assert!(lay.chats[0][0].left() > lay.projects[0].right());
        assert!(lay.height >= lay.chats[1][0].bottom());
        // narrow: no hub, everything still inside
        let n = layout(&[3], 500.0);
        assert!(n.hub.is_none());
        assert!(n.chats[0][0].right() <= 500.0 + 0.5 || n.chats[0][0].width() >= 160.0);
    }

    #[test]
    fn curves_and_lights() {
        let (a, b) = (pos2(0.0, 0.0), pos2(100.0, 50.0));
        assert_eq!(bezier(a, b, 0.0), a);
        assert_eq!(bezier(a, b, 1.0), b);
        let m = bezier(a, b, 0.5);
        assert!((m.x - 50.0).abs() < 0.01 && (m.y - 25.0).abs() < 0.01);
        let ts = particles(10.25, 0.5, 4);
        assert_eq!(ts.len(), 4);
        assert!(ts.iter().all(|t| (0.0..1.0).contains(t)));
        // evenly spaced
        let mut s = ts.clone();
        s.sort_by(|x, y| x.partial_cmp(y).unwrap());
        assert!((s[1] - s[0] - 0.25).abs() < 1e-4);
        assert!(speed(Some(2.0)) > speed(Some(30.0)) && speed(Some(30.0)) > speed(None));
    }

    #[test]
    fn the_lead_says_what_goes_on() {
        let all = vec![
            ws(1, "/p/a", Group::Working),
            ws(2, "/p/b", Group::Working),
            ws(3, "/p/a", Group::NeedsYou),
            ws(4, "/p/a", Group::Ready),
        ];
        assert_eq!(
            lead(&all),
            "2 agents working across 2 projects · 1 needs you · 1 ready for review"
        );
        assert!(lead(&[]).starts_with("All quiet"));
    }
}
