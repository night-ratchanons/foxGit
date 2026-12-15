//! The floating status: FoxLayers on your screen while you're in another app (macOS). A
//! capsule in a see-through window of its own over everything: the FoxLayers mark (layers) on a
//! green disc in a ring of light — light runs round it while an agent works, it breathes yellow
//! while a chat needs you, steady green when work is ready — and beside it, in words, what's
//! going on ("● 1 needs you  ◌ 2 working  ✓ 1 ready"; just the disc when nothing is). A click →
//! the panel over it: every project's chats with a status dot (working · needs you · ready ·
//! idle); a chat clicked opens in a chat window of its own (`app/floating.rs`). While it's shown,
//! a notification is a speech bubble beside it instead of the system's (`Note`).
//!
//! Here: what it shows (`Snapshot`, `parts`, pure), how it's drawn (`capsule`, `panel`,
//! `bubble` — also inside the main window for demos), where things go (`start_pos`,
//! `clamp_pos`, `above`).

use crate::agents::overview::{Group, Ws};
use crate::menubar::Mood;
use crate::mission::Pulse;
use crate::nav::board::ProjectLook;
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use std::collections::HashMap;
use std::path::PathBuf;

/// The capsule's height (its window's; the width follows what it says — `capsule_width`).
pub const H: f32 = 48.0;
/// The mark's disc: radius, and its centre's distance from the capsule's left / top.
const DISC: f32 = 15.0;
const C: f32 = 24.0;
pub const PANEL_W: f32 = 340.0;
pub const NOTE_W: f32 = 300.0;
/// Chats the panel lists at most.
const MAX_CHATS: usize = 12;

/// One chat as the floating status shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Chat {
    pub id: u64,
    pub title: String,
    pub group: Group,
    pub failed: bool,
    /// The line under its title: what it does now, why it needs you, what's ready.
    pub doing: String,
    /// Seconds into its turn (working).
    pub secs: Option<u64>,
    /// It asks to do something (Claude Code's permission ask): Allow from the panel.
    pub can_allow: bool,
    /// Since when it has waited on you / been done (Unix seconds).
    pub since: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub repo: PathBuf,
    pub name: String,
    pub color: Color32,
    pub chats: Vec<Chat>,
}

/// Everything the wolf and its panel show — built by the app (`snapshot`), read by the wolf's
/// own window between the app's frames.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub mood: Mood,
    pub working: usize,
    pub needs: usize,
    pub ready: usize,
    /// Background tasks running (`agents/background.rs`).
    pub bg: usize,
    pub failed: bool,
    pub projects: Vec<Project>,
    /// The plan's use ("Claude 5h · 62%"), "" = unknown.
    pub usage: String,
    /// "Quiet until 14:05" while notifications are held, else "".
    pub quiet: String,
}

impl Default for Snapshot {
    fn default() -> Self {
        Snapshot {
            mood: Mood::Idle,
            working: 0,
            needs: 0,
            ready: 0,
            bg: 0,
            failed: false,
            projects: Vec::new(),
            usage: String::new(),
            quiet: String::new(),
        }
    }
}

fn rank(g: Group) -> u8 {
    match g {
        Group::NeedsYou => 0,
        Group::Working => 1,
        Group::Ready => 2,
        Group::Idle => 3,
        Group::Done => 4,
    }
}

/// What the wolf shows, from the chats (merged ones left out): projects in the sidebar's order
/// (`looks`), the one with the most urgent chat first; each project's chats needs you → working
/// → ready → idle.
pub fn snapshot(ws: &[Ws], looks: &[ProjectLook], pulses: &HashMap<u64, Pulse>) -> Snapshot {
    let live: Vec<&Ws> = ws.iter().filter(|w| w.group != Group::Done).collect();
    let count = |g: Group| live.iter().filter(|w| w.group == g).count();
    let mut projects: Vec<Project> = Vec::new();
    for w in &live {
        let failed = w.why.contains("error");
        let doing = match w.group {
            Group::Working => pulses
                .get(&w.id)
                .map(|p| p.doing.clone())
                .unwrap_or_else(|| "working…".into()),
            Group::NeedsYou if !w.why.is_empty() => w.why.clone(),
            Group::NeedsYou => "your turn".into(),
            Group::Ready if w.files == 1 => "ready for review · 1 file".into(),
            Group::Ready => format!("ready for review · {} files", w.files),
            _ => String::new(),
        };
        let chat = Chat {
            id: w.id,
            title: w.title.clone(),
            group: w.group,
            failed,
            doing,
            secs: w.secs,
            can_allow: w.group == Group::NeedsYou && w.why.starts_with("asks to "),
            since: w.since,
        };
        match projects
            .iter_mut()
            .find(|p| crate::shell::model::same(&p.repo, &w.repo))
        {
            Some(p) => p.chats.push(chat),
            None => {
                let look = looks
                    .iter()
                    .find(|l| crate::shell::model::same(&l.0, &w.repo));
                projects.push(Project {
                    repo: w.repo.clone(),
                    name: look.map(|l| l.1.clone()).unwrap_or_else(|| {
                        w.repo
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    }),
                    color: look.map(|l| l.2).unwrap_or(Color32::GRAY),
                    chats: vec![chat],
                });
            }
        }
    }
    let order = |p: &Project| {
        looks
            .iter()
            .position(|l| crate::shell::model::same(&l.0, &p.repo))
            .unwrap_or(usize::MAX)
    };
    for p in &mut projects {
        p.chats.sort_by_key(|c| rank(c.group));
    }
    projects.sort_by_key(|p| {
        (
            p.chats.iter().map(|c| rank(c.group)).min().unwrap_or(9),
            order(p),
        )
    });
    Snapshot {
        mood: crate::menubar::mood(ws),
        working: count(Group::Working),
        needs: count(Group::NeedsYou),
        ready: count(Group::Ready),
        bg: ws.iter().map(|w| w.bg).sum(),
        failed: live
            .iter()
            .any(|w| w.group == Group::NeedsYou && w.why.contains("error")),
        projects,
        usage: String::new(),
        quiet: String::new(),
    }
}

/// "2 working · 1 needs you · 1 ready" ("Nothing running" when there's nothing).
pub fn summary(s: &Snapshot) -> String {
    let mut parts = Vec::new();
    if s.working > 0 {
        parts.push(format!("{} working", s.working));
    }
    if s.needs > 0 {
        parts.push(format!(
            "{} need{} you",
            s.needs,
            if s.needs == 1 { "s" } else { "" }
        ));
    }
    if s.ready > 0 {
        parts.push(format!("{} ready", s.ready));
    }
    if s.bg > 0 {
        parts.push(format!("{} in background", s.bg));
    }
    if parts.is_empty() {
        "Nothing running".into()
    } else {
        parts.join(" · ")
    }
}

/// What the capsule says, most urgent first — (group, count, words): "1 needs you",
/// "2 working", "1 ready". Nothing = just the mark.
pub fn parts(s: &Snapshot) -> Vec<(Group, usize, String)> {
    let mut v = Vec::new();
    if s.needs > 0 {
        v.push((
            Group::NeedsYou,
            s.needs,
            format!(
                "{} need{} you",
                s.needs,
                if s.needs == 1 { "s" } else { "" }
            ),
        ));
    }
    if s.working > 0 {
        v.push((Group::Working, s.working, format!("{} working", s.working)));
    }
    if s.ready > 0 {
        v.push((Group::Ready, s.ready, format!("{} ready", s.ready)));
    }
    v
}

// ---------------------------------------------------------------------------
// Where it goes
// ---------------------------------------------------------------------------

/// Seconds on a clock that also runs while FoxLayers' window is hidden: egui's `i.time` stands
/// still then (the app only gets logic passes, no ui pass reads the time), so the floating
/// status' timing — bubbles, "a click anywhere else", "just used" — goes by this one.
pub fn clock() -> f64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f64()
}

/// The screens' usable areas (no menu bar, no Dock) in points, with the top-left origin window
/// positions use — a screen left of / above the main one has negative coordinates. The main
/// screen (the one with the menu bar) comes first.
#[cfg(target_os = "macos")]
pub fn screens(zoom: f32) -> Vec<Rect> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSScreen;
    let Some(mtm) = MainThreadMarker::new() else {
        return Vec::new();
    };
    let all = NSScreen::screens(mtm);
    // AppKit's screen coordinates grow upwards from the main screen's bottom left (winit
    // flips them the same way)
    let Some(main_h) = all.iter().next().map(|s| s.frame().size.height) else {
        return Vec::new();
    };
    let zoom = if zoom > 0.0 { zoom } else { 1.0 };
    all.iter()
        .map(|s| {
            let f = s.visibleFrame();
            let top = main_h - (f.origin.y + f.size.height);
            Rect::from_min_size(
                pos2(f.origin.x as f32, top as f32),
                vec2(f.size.width as f32, f.size.height as f32),
            ) / zoom
        })
        .collect()
}

#[cfg(not(target_os = "macos"))]
pub fn screens(_zoom: f32) -> Vec<Rect> {
    Vec::new()
}

/// The screen a window at `r` is on: the one holding its centre, else the nearest one.
pub fn screen_of(r: Rect, screens: &[Rect]) -> Rect {
    let c = r.center();
    screens
        .iter()
        .find(|s| s.contains(c))
        .or_else(|| {
            screens
                .iter()
                .min_by(|a, b| a.distance_sq_to_pos(c).total_cmp(&b.distance_sq_to_pos(c)))
        })
        .copied()
        .unwrap_or_else(any_screen)
}

/// When no screen is known (tests, other systems): 1440 × 900 under a menu bar.
fn any_screen() -> Rect {
    Rect::from_min_size(pos2(0.0, 24.0), vec2(1440.0, 876.0))
}

/// Where it starts: the bottom right of the main screen, above the Dock (just the mark's width).
pub fn start_pos(screens: &[Rect]) -> Pos2 {
    let main = screens.first().copied().unwrap_or_else(any_screen);
    clamp_pos(
        pos2(main.right() - H - 16.0, main.bottom() - H - 16.0),
        H,
        &[main],
    )
}

/// Kept on the screen it's on (a place saved with another set of screens, a capsule that grew):
/// any screen, also one left of or above the main one.
pub fn clamp_pos(p: Pos2, width: f32, screens: &[Rect]) -> Pos2 {
    let s = screen_of(Rect::from_min_size(p, vec2(width, H)), screens);
    pos2(
        p.x.clamp(s.left(), (s.right() - width).max(s.left())),
        p.y.clamp(s.top(), (s.bottom() - H).max(s.top())),
    )
}

/// Where a window of `size` goes by the capsule at `at`: over it (under it when there's no
/// room above), lined up with its right edge when it's on the right half of its screen, else
/// with its left edge; on that screen.
pub fn above(at: Rect, size: Vec2, screens: &[Rect]) -> Pos2 {
    let s = screen_of(at, screens);
    let gap = 8.0;
    let x = if at.center().x > s.center().x {
        at.right() - size.x
    } else {
        at.left()
    };
    let y = if at.top() - gap - size.y >= s.top() {
        at.top() - gap - size.y
    } else {
        at.bottom() + gap
    };
    pos2(
        x.clamp(s.left(), (s.right() - size.x).max(s.left())),
        y.clamp(s.top(), (s.bottom() - size.y).max(s.top())),
    )
}

/// Where the capsule's window goes when its width changes from `old` to `new`: it stays put
/// at the edge it's nearer to (on the right half of its screen it grows to the left).
pub fn regrow(at: Pos2, old: f32, new: f32, screens: &[Rect]) -> Pos2 {
    let s = screen_of(Rect::from_min_size(at, vec2(old, H)), screens);
    if at.x + old / 2.0 > s.center().x {
        clamp_pos(pos2(at.x + old - new, at.y), new, screens)
    } else {
        clamp_pos(at, new, screens)
    }
}

// ---------------------------------------------------------------------------
// The capsule
// ---------------------------------------------------------------------------

/// What happened on the capsule this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OrbEv {
    Click,
    DoubleClick,
}

/// The ring's colour for what's going on.
fn ring_color(p: &theme::Palette, s: &Snapshot) -> Color32 {
    match s.mood {
        Mood::NeedsYou if s.failed && s.needs > 0 => p.red,
        Mood::NeedsYou => p.yellow,
        Mood::Working | Mood::Ready => p.accent_hover,
        Mood::Idle => p.faint,
    }
}

const PART_FONT: f32 = 12.5;
const PART_GAP: f32 = 14.0;
/// The status mark before a part's words.
const MARK_W: f32 = 14.0;

/// How wide the capsule is for what it says (the mark alone when nothing goes on).
pub fn capsule_width(ctx: &egui::Context, s: &Snapshot) -> f32 {
    let parts = parts(s);
    if parts.is_empty() {
        return H;
    }
    let words: f32 = parts
        .iter()
        .map(|(_, _, t)| {
            ctx.fonts_mut(|f| {
                f.layout_no_wrap(t.clone(), FontId::proportional(PART_FONT), Color32::WHITE)
                    .size()
                    .x
            })
        })
        .sum();
    (C * 2.0
        + 4.0
        + words
        + parts.len() as f32 * MARK_W
        + (parts.len() - 1) as f32 * PART_GAP
        + 16.0)
        .ceil()
}

/// The capsule in `rect`: its body, the mark in its ring of light, the parts in words. Asks for
/// its next frame itself (smooth while something works or waits).
pub fn paint_capsule(ui: &egui::Ui, rect: Rect, s: &Snapshot, hovered: bool) {
    let p = pal(ui);
    let painter = ui.painter_at(rect);
    let t = ui.input(|i| i.time) as f32;
    let body = rect.shrink(3.0);
    let r = body.height() / 2.0;
    // a soft shadow, the body, its edge
    for (k, a) in [(5.0, 0.04), (3.0, 0.07), (1.5, 0.10)] {
        painter.rect_filled(
            body.expand(k).translate(vec2(0.0, 1.5)),
            r + k,
            Color32::from_black_alpha((a * 255.0) as u8),
        );
    }
    painter.rect(
        body,
        r,
        p.base,
        Stroke::new(
            1.0,
            if hovered {
                p.accent_hover
            } else {
                p.border_strong
            },
        ),
        egui::StrokeKind::Inside,
    );
    // the mark: layers on a green disc, its ring of light
    let c = pos2(rect.left() + C, rect.center().y);
    let ring = ring_color(p, s);
    let rr = DISC + 4.0;
    match s.mood {
        Mood::Working => {
            painter.circle_stroke(c, rr, Stroke::new(2.0, theme::alpha(ring, 0.30)));
            for k in 0..2 {
                let a0 = t * 3.0 + k as f32 * std::f32::consts::PI;
                let arc: Vec<Pos2> = (0..12)
                    .map(|j| {
                        let b = a0 - j as f32 * 0.09;
                        c + vec2(b.cos(), b.sin()) * rr
                    })
                    .collect();
                painter.add(egui::Shape::line(arc, Stroke::new(2.5, ring)));
                painter.circle_filled(c + vec2(a0.cos(), a0.sin()) * rr, 2.6, Color32::WHITE);
            }
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(33));
        }
        Mood::NeedsYou => {
            let breath = (t * 2.6).sin() * 0.5 + 0.5;
            painter.circle_stroke(
                c,
                rr + 1.0,
                Stroke::new(4.0, theme::alpha(ring, 0.15 + 0.2 * breath)),
            );
            painter.circle_stroke(
                c,
                rr,
                Stroke::new(2.0, theme::alpha(ring, 0.5 + 0.5 * breath)),
            );
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(40));
        }
        Mood::Ready => {
            painter.circle_stroke(c, rr, Stroke::new(2.0, theme::alpha(ring, 0.8)));
        }
        Mood::Idle => {
            painter.circle_stroke(c, rr, Stroke::new(1.5, theme::alpha(ring, 0.35)));
        }
    }
    painter.circle_filled(c, DISC, p.accent);
    crate::icons::paint(&painter, "layers", c, DISC * 1.3, p.on_accent);
    // what's going on, in words
    let mut x = rect.left() + C * 2.0 + 4.0;
    for (g, _, words) in parts(s) {
        let mc = pos2(x + 5.0, rect.center().y);
        match g {
            Group::NeedsYou => {
                painter.circle_filled(mc, 4.5, if s.failed { p.red } else { p.yellow });
            }
            Group::Working => {
                painter.circle_stroke(mc, 4.5, Stroke::new(1.8, theme::alpha(p.accent_hover, 0.3)));
                let a0 = t * 5.0;
                let arc: Vec<Pos2> = (0..=8)
                    .map(|j| {
                        let b = a0 + j as f32 * 0.22;
                        mc + vec2(b.cos(), b.sin()) * 4.5
                    })
                    .collect();
                painter.add(egui::Shape::line(arc, Stroke::new(1.8, p.accent_hover)));
            }
            _ => crate::icons::paint(&painter, "check", mc, 12.0, p.accent_hover),
        }
        x += MARK_W;
        let color = match g {
            Group::NeedsYou => p.text_strong,
            _ => p.text,
        };
        let job = theme::weighted_job(&words, PART_FONT, theme::MEDIUM, color);
        let g = painter.layout_job(job);
        let w = g.size().x;
        painter.galley(pos2(x, rect.center().y - g.size().y / 2.0), g, color);
        x += w + PART_GAP;
    }
}

/// The capsule filling `ui` (its window): drag to move it (the system moves the window), click
/// (the panel) / double-click (FoxLayers). Returns whether the pointer is on it and what
/// happened.
pub fn capsule(ui: &mut egui::Ui, s: &Snapshot) -> (bool, Vec<OrbEv>) {
    let rect = ui.max_rect();
    let resp = ui.interact(
        rect.shrink(2.0),
        egui::Id::unique("floating_capsule"),
        Sense::click_and_drag(),
    );
    let hovered = resp.hovered();
    paint_capsule(ui, rect, s, hovered);
    let mut out = Vec::new();
    if resp.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if resp.double_clicked() {
        out.push(OrbEv::DoubleClick);
    } else if resp.clicked() || resp.secondary_clicked() {
        out.push(OrbEv::Click);
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    (hovered, out)
}

// ---------------------------------------------------------------------------
// The panel
// ---------------------------------------------------------------------------

/// What the panel asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum PanelEv {
    /// A chat clicked: its window.
    Chat(PathBuf, u64),
    /// Allow what it asks (its permission ask).
    Allow(PathBuf, u64),
    /// Stop its turn.
    Stop(u64),
    /// "Ask something new…": the New chat page with this in its box.
    Ask(String),
    /// Hold notifications and bubbles for an hour (true) / again now (false).
    Quiet(bool),
    /// FoxLayers itself (the Dashboard).
    OpenApp,
    /// Turn the floating status off.
    Hide,
    /// Close the panel.
    Close,
}

/// A small ✕ (the line icon — the text glyph isn't in every font); true = clicked.
fn close_x(ui: &mut egui::Ui) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
    let p = pal(ui);
    let c = if resp.hovered() { p.text } else { p.faint };
    if resp.hovered() {
        ui.painter().rect_filled(rect, 5.0, p.hover);
    }
    crate::icons::paint(ui.painter(), "x", rect.center(), 12.0, c);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// A status dot (the sidebar's): working spins, needs you yellow (red when it failed), ready
/// green, idle grey.
fn dot(ui: &egui::Ui, painter: &egui::Painter, at: Pos2, g: Group, failed: bool) {
    crate::nav::paint_group_dot(ui, painter, at, g, failed);
}

/// The status at a chat's right: its clock while it works, else what it is and how long it has
/// waited ("needs you · 3m 12s") — so a chat you forgot to answer stands out.
fn status_text(c: &Chat, now: i64) -> String {
    let what = match c.group {
        Group::Working => {
            return c
                .secs
                .map(crate::shell::model::clock)
                .unwrap_or_else(|| "working".into())
        }
        Group::NeedsYou if c.failed => "stopped",
        Group::NeedsYou => "needs you",
        Group::Ready => "done",
        _ => "idle",
    };
    match c.since {
        Some(t) => format!(
            "{what} · {}",
            crate::shell::model::ago_exact(t, now).trim_end_matches(" ago")
        ),
        None => what.to_string(),
    }
}

/// The panel above the capsule: what's going on, every project with a dot per chat, its chats
/// (status dot, title, what it does, how long), Open FoxLayers / Hide. Returns what was asked
/// for and the height it needs.
pub fn panel(
    ui: &mut egui::Ui,
    s: &Snapshot,
    pinned: bool,
    draft: &mut String,
) -> (Vec<PanelEv>, f32) {
    let p = pal(ui);
    let mut out = Vec::new();
    let r = egui::Frame::new()
        .fill(p.base)
        .stroke(Stroke::new(1.0, p.border_strong))
        .corner_radius(14.0)
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(PANEL_W - 26.0);
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("FoxLayers")
                        .size(14.0)
                        .strong()
                        .color(p.text_strong),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if pinned && close_x(ui) {
                        out.push(PanelEv::Close);
                    }
                });
            });
            ui.label(RichText::new(summary(s)).size(12.0).color(p.subtext));
            ui.add_space(4.0);
            if s.projects.is_empty() {
                ui.add_space(6.0);
                ui.label(
                    RichText::new("No chats yet — start one in FoxLayers and it shows up here.")
                        .size(12.0)
                        .color(p.faint),
                );
                ui.add_space(6.0);
            }
            let mut shown = 0;
            let total: usize = s.projects.iter().map(|x| x.chats.len()).sum();
            for proj in &s.projects {
                if shown >= MAX_CHATS {
                    break;
                }
                ui.add_space(4.0);
                // the project: its square, its name, a dot per chat
                let (row, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
                let painter = ui.painter();
                let sq =
                    Rect::from_min_size(pos2(row.left(), row.center().y - 9.0), vec2(18.0, 18.0));
                painter.rect_filled(sq, 4.0, crate::nav::model::square_color(proj.color));
                painter.text(
                    sq.center(),
                    egui::Align2::CENTER_CENTER,
                    crate::nav::model::initials(&proj.name),
                    FontId::proportional(9.0),
                    Color32::WHITE,
                );
                let name = painter.layout_no_wrap(
                    proj.name.clone(),
                    FontId::proportional(13.0),
                    p.text_strong,
                );
                painter.galley(
                    pos2(sq.right() + 8.0, row.center().y - name.size().y / 2.0),
                    name,
                    p.text_strong,
                );
                let mut x = row.right() - 4.0;
                for c in proj.chats.iter().rev().take(10) {
                    dot(ui, painter, pos2(x, row.center().y), c.group, c.failed);
                    x -= 12.0;
                }
                for c in &proj.chats {
                    if shown >= MAX_CHATS {
                        break;
                    }
                    shown += 1;
                    match chat_row(ui, p, c) {
                        Some(RowEv::Open) => out.push(PanelEv::Chat(proj.repo.clone(), c.id)),
                        Some(RowEv::Allow) => out.push(PanelEv::Allow(proj.repo.clone(), c.id)),
                        Some(RowEv::Stop) => out.push(PanelEv::Stop(c.id)),
                        None => {}
                    }
                }
            }
            if total > shown {
                ui.label(
                    RichText::new(format!("{} more in FoxLayers", total - shown))
                        .size(11.5)
                        .color(p.faint),
                );
            }
            ui.add_space(6.0);
            // a new chat from anywhere: what you type goes into FoxLayers' New chat page
            let field = ui.add(
                egui::TextEdit::singleline(draft)
                    .hint_text("Ask something new…  ⏎")
                    .desired_width(f32::INFINITY)
                    .font(FontId::proportional(12.5))
                    .margin(egui::Margin::symmetric(8, 5)),
            );
            if field.lost_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                && !draft.trim().is_empty()
            {
                out.push(PanelEv::Ask(std::mem::take(draft).trim().to_string()));
            }
            if !s.usage.is_empty() {
                ui.label(RichText::new(&s.usage).size(11.0).color(p.faint));
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new(
                        RichText::new("Open FoxLayers").size(12.0),
                    ))
                    .clicked()
                {
                    out.push(PanelEv::OpenApp);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Hide").size(11.5).color(p.subtext))
                                .frame(false),
                        )
                        .on_hover_text("Settings → General → Floating status brings it back")
                        .clicked()
                    {
                        out.push(PanelEv::Hide);
                    }
                    let (label, tip, on) = if s.quiet.is_empty() {
                        (
                            "Quiet 1 h".to_string(),
                            "No bubbles, notifications or sounds for an hour",
                            true,
                        )
                    } else {
                        (
                            format!("{} · Resume", s.quiet),
                            "Let them through again",
                            false,
                        )
                    };
                    if ui
                        .add(
                            egui::Button::new(RichText::new(label).size(11.5).color(if on {
                                p.subtext
                            } else {
                                p.yellow
                            }))
                            .frame(false),
                        )
                        .on_hover_text(tip)
                        .clicked()
                    {
                        out.push(PanelEv::Quiet(on));
                    }
                });
            });
        });
    (out, r.response.rect.height())
}

/// What a chat's row in the panel asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum RowEv {
    Open,
    Allow,
    Stop,
}

/// One chat in the panel: its dot, title and status, what it does under them, Allow (it asks)
/// or Stop (it works) at the right; a click elsewhere opens it.
fn chat_row(ui: &mut egui::Ui, p: &theme::Palette, c: &Chat) -> Option<RowEv> {
    let h = if c.doing.is_empty() { 26.0 } else { 40.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    // the hover tint first: the quick button goes over it
    if resp.hovered() || ui.rect_contains_pointer(rect) {
        ui.painter().rect_filled(rect, 8.0, p.hover);
    }
    // its quick button, over the row's right end (added after the row, so it gets the click)
    let quick = if c.can_allow {
        Some((
            "Allow",
            RowEv::Allow,
            "Allow what it asks — the chat goes on",
        ))
    } else if c.group == Group::Working {
        Some(("Stop", RowEv::Stop, "Stop its turn"))
    } else {
        None
    };
    let mut quick_w = 0.0;
    let mut quick_ev = None;
    if let Some((label, ev, tip)) = quick {
        let size = vec2(if label == "Allow" { 50.0 } else { 44.0 }, 20.0);
        let at = Rect::from_min_size(
            pos2(rect.right() - 8.0 - size.x, rect.bottom() - size.y - 3.0),
            size,
        );
        let b = egui::Button::new(
            RichText::new(label)
                .size(11.0)
                .color(if ev == RowEv::Allow {
                    Color32::WHITE
                } else {
                    p.text
                }),
        )
        .fill(if ev == RowEv::Allow {
            p.accent
        } else {
            p.input
        })
        .corner_radius(6.0);
        if ui.put(at, b).on_hover_text(tip).clicked() {
            quick_ev = Some(ev);
        }
        quick_w = size.x + 8.0;
    }
    let painter = ui.painter();
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let top = rect.top() + 13.0;
    dot(
        ui,
        painter,
        pos2(rect.left() + 15.0, top),
        c.group,
        c.failed,
    );
    let status = status_text(c, chrono::Utc::now().timestamp());
    if c.since.is_some() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
    }
    let sc = match c.group {
        Group::NeedsYou if c.failed => p.red,
        Group::NeedsYou => p.yellow,
        Group::Working | Group::Ready => p.accent_hover,
        _ => p.faint,
    };
    let sg = painter.layout_no_wrap(status, FontId::proportional(11.0), sc);
    let sw = sg.size().x;
    painter.galley(
        pos2(rect.right() - 8.0 - sw, top - sg.size().y / 2.0),
        sg,
        sc,
    );
    let left = rect.left() + 28.0;
    let max = rect.right() - 16.0 - sw - left;
    let mut job = egui::text::LayoutJob::simple_singleline(
        c.title.clone(),
        FontId::proportional(12.5),
        p.text,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(max.max(40.0));
    let tg = painter.layout_job(job);
    painter.galley(pos2(left, top - tg.size().y / 2.0), tg, p.text);
    if !c.doing.is_empty() {
        let mut job = egui::text::LayoutJob::simple_singleline(
            c.doing.clone(),
            FontId::proportional(11.0),
            p.subtext,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(
            (rect.right() - 8.0 - quick_w - left).max(40.0),
        );
        let g = painter.layout_job(job);
        painter.galley(pos2(left, top + 9.0), g, p.subtext);
    }
    if quick_ev.is_some() {
        return quick_ev;
    }
    resp.on_hover_text("Open this chat in a window")
        .clicked()
        .then_some(RowEv::Open)
}

// ---------------------------------------------------------------------------
// Speech bubbles
// ---------------------------------------------------------------------------

/// A notification shown as a speech bubble above the capsule (instead of the system's).
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub title: String,
    pub text: String,
    /// The chat it's about (a click opens its window).
    pub chat: Option<u64>,
    /// When it came (`ui.input(|i| i.time)` of the main window).
    pub at: f64,
}

/// How long a bubble stays (seconds).
pub const NOTE_SECS: f64 = 8.0;

/// What a bubble asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoteEv {
    Open,
    Dismiss,
}

/// The bubble: its title, text, a ✕; a click anywhere opens what it's about. Returns that and
/// the height it needs.
pub fn bubble(ui: &mut egui::Ui, n: &Note) -> (Option<NoteEv>, f32) {
    let p = pal(ui);
    let mut ev = None;
    let r = egui::Frame::new()
        .fill(p.base)
        .stroke(Stroke::new(1.0, p.border_strong))
        .corner_radius(14.0)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(NOTE_W - 26.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&n.title)
                        .size(12.5)
                        .strong()
                        .color(p.text_strong),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if close_x(ui) {
                        ev = Some(NoteEv::Dismiss);
                    }
                });
            });
            ui.add(
                egui::Label::new(RichText::new(&n.text).size(12.0).color(p.text))
                    .wrap()
                    .selectable(false),
            );
            if n.chat.is_some() {
                ui.label(
                    RichText::new("Click to open the chat")
                        .size(10.5)
                        .color(p.faint),
                );
            }
        });
    let whole = ui.interact(
        r.response.rect,
        egui::Id::unique("floating_note"),
        Sense::click(),
    );
    if ev.is_none() && whole.clicked() {
        ev = Some(NoteEv::Open);
    }
    if whole.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    (ev, r.response.rect.height())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AgentKind;

    fn ws(id: u64, repo: &str, group: Group, why: &str) -> Ws {
        Ws {
            id,
            repo: PathBuf::from(repo),
            title: format!("chat {id}"),
            said: String::new(),
            branch: String::new(),
            base: String::new(),
            kind: AgentKind::Claude,
            model: String::new(),
            group,
            why: why.into(),
            asks: false,
            secs: (group == Group::Working).then_some(75),
            step: None,
            files: 2,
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
    fn what_the_wolf_shows() {
        let looks: Vec<ProjectLook> = vec![
            (PathBuf::from("/a"), "shop-api".into(), Color32::RED),
            (PathBuf::from("/b"), "web-app".into(), Color32::BLUE),
        ];
        let mut pulses = HashMap::new();
        pulses.insert(
            1,
            Pulse {
                doing: "editing src/a.rs".into(),
                since_act: None,
            },
        );
        let all = vec![
            ws(1, "/a", Group::Working, ""),
            ws(2, "/a", Group::Done, ""),
            ws(3, "/b", Group::NeedsYou, "asks: may it run pnpm test?"),
            ws(4, "/a", Group::Ready, ""),
        ];
        let s = snapshot(&all, &looks, &pulses);
        assert_eq!((s.working, s.needs, s.ready), (1, 1, 1));
        // the project that needs you first, merged chats left out, urgent chats first
        assert_eq!(s.projects[0].name, "web-app");
        assert_eq!(s.projects[0].chats[0].doing, "asks: may it run pnpm test?");
        // a question can't be allowed; a permission ask can
        assert!(!s.projects[0].chats[0].can_allow);
        let asks = snapshot(
            &[ws(9, "/b", Group::NeedsYou, "asks to run: pnpm test")],
            &looks,
            &pulses,
        );
        assert!(asks.projects[0].chats[0].can_allow);
        let a = &s.projects[1];
        assert_eq!(a.chats.iter().map(|c| c.id).collect::<Vec<_>>(), [1, 4]);
        assert_eq!(a.chats[0].doing, "editing src/a.rs");
        assert_eq!(a.chats[1].doing, "ready for review · 2 files");
        assert_eq!(s.mood, Mood::NeedsYou);
        assert_eq!(
            parts(&s).iter().map(|p| p.2.as_str()).collect::<Vec<_>>(),
            ["1 needs you", "1 working", "1 ready"]
        );
        assert_eq!(summary(&s), "1 working · 1 needs you · 1 ready");
        assert_eq!(status_text(&a.chats[0], 0), "1:15");
        let waited = Chat {
            since: Some(100),
            ..a.chats[1].clone()
        };
        assert_eq!(status_text(&waited, 292), "done · 3m 12s");
        // nothing at all
        let none = snapshot(&[], &looks, &pulses);
        assert_eq!(summary(&none), "Nothing running");
        assert!(parts(&none).is_empty());
        assert_eq!(none.mood, Mood::Idle);
    }

    #[test]
    fn where_it_goes() {
        // one screen: 1440 × 900 with the menu bar and a Dock left out
        let main = Rect::from_min_max(pos2(0.0, 25.0), pos2(1440.0, 820.0));
        let m = [main];
        let p = start_pos(&m);
        assert!(
            p.x + H <= main.right() && p.x > main.right() - 120.0,
            "at the right: {p:?}"
        );
        assert!(p.y + H <= main.bottom(), "above the Dock: {p:?}");
        // a place saved on a bigger screen comes back onto this one
        assert_eq!(
            clamp_pos(pos2(3000.0, 2000.0), 200.0, &m),
            pos2(1440.0 - 200.0, 820.0 - H)
        );
        // on the right half it grows to the left, on the left half to the right
        assert_eq!(
            regrow(pos2(1376.0, 700.0), H, 260.0, &m),
            pos2(1376.0 + H - 260.0, 700.0)
        );
        assert_eq!(regrow(pos2(20.0, 700.0), H, 260.0, &m), pos2(20.0, 700.0));
        // the panel over the capsule, lined up with its right edge (left edge on the left)
        let cap = Rect::from_min_size(pos2(1200.0, 700.0), vec2(220.0, H));
        assert_eq!(
            above(cap, vec2(PANEL_W, 300.0), &m),
            pos2(1420.0 - PANEL_W, 700.0 - 8.0 - 300.0)
        );
        let left = Rect::from_min_size(pos2(10.0, 700.0), vec2(220.0, H));
        assert_eq!(above(left, vec2(PANEL_W, 300.0), &m).x, 10.0);
        // no room above: under it
        let top = Rect::from_min_size(pos2(1200.0, 40.0), vec2(220.0, H));
        assert_eq!(above(top, vec2(PANEL_W, 300.0), &m).y, 40.0 + H + 8.0);
    }

    #[test]
    fn it_stays_on_whichever_screen_it_was_put() {
        // this Mac: a wide main screen and a portrait one to its left, higher up — its
        // coordinates are negative
        let main = Rect::from_min_max(pos2(0.0, 33.0), pos2(3360.0, 1418.0));
        let side = Rect::from_min_max(pos2(-1080.0, -622.0), pos2(0.0, 1298.0));
        let both = [main, side];
        assert_eq!(
            screen_of(
                Rect::from_min_size(pos2(-500.0, 900.0), vec2(220.0, H)),
                &both
            ),
            side
        );
        // dragged onto the side screen: it stays there (it used to snap back to x = 0)
        assert_eq!(
            clamp_pos(pos2(-500.0, 900.0), 220.0, &both),
            pos2(-500.0, 900.0)
        );
        // half off the side screen's bottom: pulled up onto it, not onto the main screen
        assert_eq!(
            clamp_pos(pos2(-500.0, 1290.0), 220.0, &both),
            pos2(-500.0, 1298.0 - H)
        );
        // the side screen unplugged: back onto the nearest screen there is
        assert_eq!(
            clamp_pos(pos2(-500.0, 900.0), 220.0, &[main]),
            pos2(0.0, 900.0)
        );
        // growing on the side screen's right half goes left, the panel opens over it there
        let at = pos2(-300.0, 900.0);
        assert_eq!(regrow(at, H, 260.0, &both), pos2(-300.0 + H - 260.0, 900.0));
        let cap = Rect::from_min_size(pos2(-300.0, 900.0), vec2(220.0, H));
        assert_eq!(
            above(cap, vec2(PANEL_W, 300.0), &both),
            pos2(-80.0 - PANEL_W, 900.0 - 8.0 - 300.0)
        );
        // the first start puts it on the main screen whichever window is where
        let p = start_pos(&both);
        assert!(main.contains(p) && p.x > 3000.0, "{p:?}");
        // nothing known about the screens (other systems, tests): still somewhere sensible
        let q = clamp_pos(pos2(5000.0, 5000.0), 220.0, &[]);
        assert!(
            q.x >= 0.0 && q.y >= 24.0 && q.x <= 1440.0 && q.y <= 900.0,
            "{q:?}"
        );
    }
}
