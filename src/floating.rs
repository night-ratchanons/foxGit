//! The floating wolf: FoxLayers on your screen while you're in another app (macOS). A round
//! window of its own over everything — the menu bar wolf (`menubar::frame_at`, bigger copies in
//! `assets/floating/`) on a green disc in a ring of light: light runs round it while an agent
//! works, it breathes yellow while a chat needs you, a steady green when work is ready, a count
//! on it. Hover or click → the panel beside it: every project's chats with a status dot (working ·
//! needs you · ready · idle); a chat clicked opens in a chat window of its own
//! (`app/floating.rs`). While it's shown, a notification is a speech bubble beside it instead of
//! the system's (`Note`).
//!
//! Here: what it shows (`Snapshot`, pure), how it's drawn (`orb`, `panel`, `bubble` — also
//! inside the main window for demos), where it goes (`start_pos`, `clamp_pos`, `beside`).

use crate::agents::overview::{Group, Ws};
use crate::menubar::Mood;
use crate::mission::Pulse;
use crate::nav::board::ProjectLook;
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use std::collections::HashMap;
use std::path::PathBuf;

/// The wolf's window (square, transparent around the disc and its ring).
pub const ORB: f32 = 76.0;
/// The disc's radius.
const DISC: f32 = 23.0;
pub const PANEL_W: f32 = 340.0;
pub const NOTE_W: f32 = 300.0;
/// Chats the panel lists at most.
const MAX_CHATS: usize = 12;

/// One chat as the floating wolf shows it.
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

/// The count on the wolf and its colour: what needs you first, else what works, else what's
/// ready.
pub fn badge(s: &Snapshot) -> Option<(usize, Group)> {
    if s.needs > 0 {
        Some((s.needs, Group::NeedsYou))
    } else if s.working > 0 {
        Some((s.working, Group::Working))
    } else if s.ready > 0 {
        Some((s.ready, Group::Ready))
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Where it goes
// ---------------------------------------------------------------------------

/// Where it starts: the bottom right of the screen, above the Dock.
pub fn start_pos(monitor: Vec2) -> Pos2 {
    clamp_pos(
        pos2(monitor.x - ORB - 14.0, monitor.y - ORB - 110.0),
        monitor,
    )
}

/// Kept on the screen (a saved place on a screen that's smaller now).
pub fn clamp_pos(p: Pos2, monitor: Vec2) -> Pos2 {
    pos2(
        p.x.clamp(0.0, (monitor.x - ORB).max(0.0)),
        p.y.clamp(24.0, (monitor.y - ORB).max(24.0)),
    )
}

/// Where a window of `size` goes beside the wolf at `orb`: on its left (on its right when the
/// wolf is near the left edge), its bottom level with the wolf's bottom, on the screen.
pub fn beside(orb: Rect, size: Vec2, monitor: Vec2) -> Pos2 {
    let gap = 6.0;
    let x = if orb.left() - gap - size.x >= 0.0 {
        orb.left() - gap - size.x
    } else {
        orb.right() + gap
    };
    let y = orb.bottom() - size.y;
    pos2(
        x.clamp(0.0, (monitor.x - size.x).max(0.0)),
        y.clamp(24.0, (monitor.y - size.y).max(24.0)),
    )
}

// ---------------------------------------------------------------------------
// The wolf
// ---------------------------------------------------------------------------

/// What happened on the wolf this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OrbEv {
    Click,
    DoubleClick,
}

/// The menu bar wolf's frame as a white picture, 144 px (cached per frame).
fn wolf(ctx: &egui::Context, name: &str) -> Option<egui::TextureHandle> {
    let id = egui::Id::unique(("floating_wolf", name.to_string()));
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return Some(t);
    }
    let bytes: &[u8] = match name {
        "sleep1" => include_bytes!("../assets/floating/sleep1.png"),
        "sleep2" => include_bytes!("../assets/floating/sleep2.png"),
        "run1" => include_bytes!("../assets/floating/run1.png"),
        "run2" => include_bytes!("../assets/floating/run2.png"),
        "run3" => include_bytes!("../assets/floating/run3.png"),
        "run4" => include_bytes!("../assets/floating/run4.png"),
        "howl1" => include_bytes!("../assets/floating/howl1.png"),
        "howl2" => include_bytes!("../assets/floating/howl2.png"),
        "sit1" => include_bytes!("../assets/floating/sit1.png"),
        "sit2" => include_bytes!("../assets/floating/sit2.png"),
        _ => return None,
    };
    let mut img = image::load_from_memory(bytes).ok()?.to_rgba8();
    // a template picture: only its alpha counts — white, tinted when drawn
    for px in img.pixels_mut() {
        px.0[0] = 255;
        px.0[1] = 255;
        px.0[2] = 255;
    }
    let (w, h) = img.dimensions();
    let tex = ctx.load_texture(
        format!("floating-wolf-{name}"),
        egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw()),
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    Some(tex)
}

/// Dark text on a light fill (yellow), white on a dark one.
fn ink_on(fill: Color32) -> Color32 {
    let lum = 0.2126 * fill.r() as f32 + 0.7152 * fill.g() as f32 + 0.0722 * fill.b() as f32;
    if lum > 150.0 {
        Color32::from_rgb(28, 30, 28)
    } else {
        Color32::WHITE
    }
}

/// The ring's colour for what the wolf shows.
fn ring_color(p: &theme::Palette, s: &Snapshot) -> Color32 {
    match s.mood {
        Mood::NeedsYou if s.failed && s.needs > 0 => p.red,
        Mood::NeedsYou => p.yellow,
        Mood::Working | Mood::Ready => p.accent_hover,
        Mood::Idle => p.faint,
    }
}

/// The wolf on its disc in its ring of light, centred in `rect`; the count on it. Asks for its
/// next frame itself (smooth while something works or waits, else at the wolf's own pace).
pub fn paint_orb(ui: &egui::Ui, rect: Rect, s: &Snapshot, hovered: bool) {
    let p = pal(ui);
    let painter = ui.painter_at(rect);
    let c = rect.center();
    let t = ui.input(|i| i.time);
    let tf = t as f32;
    let ring = ring_color(p, s);
    let disc = if hovered { DISC + 1.5 } else { DISC };
    // a soft shadow so it reads on any background
    for (k, a) in [(7.0, 0.05), (4.5, 0.08), (2.5, 0.12)] {
        painter.circle_filled(
            c + vec2(0.0, 2.0),
            disc + k,
            Color32::from_black_alpha((a * 255.0) as u8),
        );
    }
    let r = disc + 6.0;
    match s.mood {
        Mood::Working => {
            // the ring glows and lights run round it (like the Dashboard's lines)
            let breath = (tf * 2.0).sin() * 0.5 + 0.5;
            painter.circle_stroke(
                c,
                r + 2.0 * breath,
                Stroke::new(5.0, theme::alpha(ring, 0.12)),
            );
            painter.circle_stroke(c, r, Stroke::new(2.5, theme::alpha(ring, 0.45)));
            let speed = 2.4;
            for k in 0..3 {
                let a = tf * speed + k as f32 * std::f32::consts::TAU / 3.0;
                let at = c + vec2(a.cos(), a.sin()) * r;
                painter.circle_filled(at, 6.0, theme::alpha(ring, 0.18));
                painter.circle_filled(at, 3.2, theme::alpha(Color32::WHITE, 0.9));
                // a short tail behind each light
                let tail: Vec<Pos2> = (0..8)
                    .map(|j| {
                        let b = a - j as f32 * 0.07;
                        c + vec2(b.cos(), b.sin()) * r
                    })
                    .collect();
                painter.add(egui::Shape::line(
                    tail,
                    Stroke::new(2.5, theme::alpha(ring, 0.8)),
                ));
            }
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(33));
        }
        Mood::NeedsYou => {
            let breath = (tf * 2.6).sin() * 0.5 + 0.5;
            painter.circle_stroke(
                c,
                r + 1.5 * breath,
                Stroke::new(7.0, theme::alpha(ring, 0.10 + 0.18 * breath)),
            );
            painter.circle_stroke(
                c,
                r,
                Stroke::new(3.0, theme::alpha(ring, 0.45 + 0.5 * breath)),
            );
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(40));
        }
        Mood::Ready => {
            painter.circle_stroke(c, r, Stroke::new(2.5, theme::alpha(ring, 0.75)));
        }
        Mood::Idle => {
            painter.circle_stroke(c, r, Stroke::new(1.5, theme::alpha(ring, 0.35)));
        }
    }
    painter.circle_filled(c, disc, p.accent);
    painter.circle_stroke(
        c,
        disc,
        Stroke::new(1.0, theme::alpha(Color32::WHITE, 0.18)),
    );
    let (name, next) = crate::menubar::frame_at(s.mood, t);
    if let Some(tex) = wolf(ui.ctx(), name) {
        let side = disc * 1.5;
        painter.image(
            tex.id(),
            Rect::from_center_size(c + vec2(0.0, 1.0), vec2(side, side)),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            p.on_accent,
        );
    }
    if !matches!(s.mood, Mood::Working | Mood::NeedsYou) {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(next.max(0.05)));
    }
    if let Some((n, g)) = badge(s) {
        let fill = match g {
            Group::NeedsYou if s.failed => p.red,
            Group::NeedsYou => p.yellow,
            _ => p.accent_hover,
        };
        let at = c + vec2(disc * 0.78, -disc * 0.78);
        let text = if n > 9 {
            "9+".to_string()
        } else {
            n.to_string()
        };
        let g = painter.layout_no_wrap(text, FontId::proportional(11.0), ink_on(fill));
        let rr = (g.size().x / 2.0 + 5.0).max(9.0);
        painter.circle_filled(at, rr + 1.5, p.base);
        painter.circle_filled(at, rr, fill);
        painter.galley(at - g.size() / 2.0, g, ink_on(fill));
    }
}

/// The wolf filling `ui` (its window): drag to move it (the system moves the window), click /
/// double-click. `hovered` = the pointer is over it.
pub fn orb(ui: &mut egui::Ui, s: &Snapshot) -> (bool, Vec<OrbEv>) {
    let rect = ui.max_rect();
    let hit = Rect::from_center_size(rect.center(), vec2(DISC * 2.0 + 10.0, DISC * 2.0 + 10.0));
    let resp = ui.interact(
        hit,
        egui::Id::unique("floating_orb"),
        Sense::click_and_drag(),
    );
    let hovered = resp.hovered();
    paint_orb(ui, rect, s, hovered);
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
    /// Turn the floating wolf off.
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

/// The panel beside the wolf: what's going on, every project with a dot per chat, its chats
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
                            egui::Button::new(
                                RichText::new("Hide the wolf").size(11.5).color(p.subtext),
                            )
                            .frame(false),
                        )
                        .on_hover_text("Settings → General → Floating wolf brings it back")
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

/// A notification shown as a speech bubble beside the wolf (instead of the system's).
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
        assert_eq!(badge(&s), Some((1, Group::NeedsYou)));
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
        assert_eq!(badge(&none), None);
        assert_eq!(none.mood, Mood::Idle);
    }

    #[test]
    fn where_it_goes() {
        let m = vec2(1440.0, 900.0);
        let p = start_pos(m);
        assert!(p.x + ORB <= m.x && p.x > m.x - 120.0, "at the right: {p:?}");
        assert!(p.y + ORB <= m.y - 100.0, "above the Dock: {p:?}");
        // a place saved on a bigger screen comes back onto this one
        assert_eq!(
            clamp_pos(pos2(3000.0, 2000.0), m),
            pos2(m.x - ORB, m.y - ORB)
        );
        // the panel on the wolf's left, level with its bottom; on its right near the left edge
        let orb = Rect::from_min_size(pos2(1300.0, 700.0), vec2(ORB, ORB));
        let at = beside(orb, vec2(PANEL_W, 300.0), m);
        assert_eq!(at, pos2(1300.0 - 6.0 - PANEL_W, 700.0 + ORB - 300.0));
        let left = Rect::from_min_size(pos2(10.0, 700.0), vec2(ORB, ORB));
        assert_eq!(beside(left, vec2(PANEL_W, 300.0), m).x, 10.0 + ORB + 6.0);
        // a tall panel stays on the screen
        let tall = beside(orb, vec2(PANEL_W, 2000.0), m);
        assert_eq!(tall.y, 24.0);
    }
}
