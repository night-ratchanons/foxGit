//! The floating wolf from the app's side (`crate::floating` draws it): its own round window —
//! a deferred viewport, so its ring of light animates without the whole app being drawn again —
//! shown while FoxLayers' main window isn't the one in front, from `logic()` (which runs while
//! the window is hidden too); the panel beside it (hover, or a click to keep it open); speech
//! bubbles instead of system notifications while it's shown (`Floating::note`, from `os_notify`);
//! and a chat clicked in the panel in a window of its own — the chat page without its inspector
//! (`Agents::task_peek`), to answer and carry on without opening FoxLayers. Its place and on / off
//! are saved (`Saved::floating`); Settings → General → Floating wolf and the app menu turn it on
//! and off, the panel's Hide the wolf turns it off.

use super::FoxGitApp;
use crate::floating::{self as fl, Note, NoteEv, OrbEv, PanelEv, Snapshot};
use eframe::egui;
use egui::{vec2, Pos2, Rect, ViewportId};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Saved (`Saved::floating`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FloatSaved {
    pub on: bool,
    /// Where the user left it (points, top left of its window); None = the bottom right.
    pub pos: Option<[f32; 2]>,
}

impl Default for FloatSaved {
    fn default() -> Self {
        FloatSaved {
            on: true,
            pos: None,
        }
    }
}

/// What the wolf's own window shares with the app (it draws between the app's frames).
#[derive(Default)]
struct Shared {
    snap: Snapshot,
    hovered: bool,
    events: Vec<OrbEv>,
    /// Its window on the screen (moved by a drag).
    outer: Option<Rect>,
}

#[derive(Default)]
pub(super) struct Floating {
    pub saved: FloatSaved,
    shared: Arc<Mutex<Shared>>,
    /// Shown last frame (FoxLayers' main window wasn't in front).
    showing: bool,
    panel_open: bool,
    /// Opened by a click: stays until closed (hover only: closes when the pointer leaves).
    pinned: bool,
    panel_h: f32,
    panel_hovered: bool,
    hover_since: Option<f64>,
    away_since: Option<f64>,
    /// Since when the main window has been in front (it hides the wolf after a moment — the
    /// focus moves about for a split second whenever one of these windows opens or closes).
    front_since: Option<f64>,
    /// The last time the wolf or its panel was used (it doesn't hide right after).
    touched: f64,
    /// A chat in its own window: its project, id, where the window opened.
    chat: Option<(PathBuf, u64, Pos2)>,
    /// Bubbles waiting / shown (newest last).
    notes: Vec<Note>,
    /// The panel's "Ask something new…" text.
    draft: String,
    /// Notifications, bubbles and sounds held until then (the panel's Quiet 1 h).
    quiet_until: Option<(std::time::Instant, String)>,
    note_h: f32,
    /// Dev only (`FOXGIT_DEMO=…,floating[:panel|note]`): drawn inside the main window.
    #[cfg(debug_assertions)]
    pub demo: Option<String>,
    /// Dev only (`floatopen`): open the panel once the wolf shows.
    #[cfg(debug_assertions)]
    demo_panel: bool,
}

const WOLF: &str = "FoxLayers wolf";
const PANEL: &str = "FoxLayers wolf panel";
const NOTE: &str = "FoxLayers note";

fn wolf_id() -> ViewportId {
    ViewportId::from_hash_of("foxlayers_floating_wolf")
}

/// The floating wolf exists here: macOS (its window floats over every Space and full-screen
/// app), never in tests or scripted screenshots.
pub fn supported() -> bool {
    cfg!(target_os = "macos") && !cfg!(test) && std::env::var_os("FOXGIT_SHOT").is_none()
}

impl Floating {
    pub fn new(saved: FloatSaved) -> Self {
        Floating {
            saved,
            ..Default::default()
        }
    }

    /// While it's shown a notification is a bubble beside it instead of the system's
    /// (`os_notify`): true = taken.
    pub fn note(&mut self, title: &str, text: &str, chat: Option<u64>, now: f64) -> bool {
        // Quiet: nothing at all
        if self.quiet() {
            return true;
        }
        if !self.showing {
            return false;
        }
        self.notes.push(Note {
            title: title.to_string(),
            text: text.to_string(),
            chat,
            at: now,
        });
        let excess = self.notes.len().saturating_sub(3);
        self.notes.drain(..excess);
        true
    }

    /// Dev only (`FOXGIT_DEMO=…,floatopen[:chat]`): the real panel open (pinned), or the first
    /// chat in its window — `screencapture` them with `FOXGIT_FLOAT_SHAREABLE=1`.
    #[cfg(debug_assertions)]
    pub fn demo_open(&mut self, chat: Option<(PathBuf, u64)>) {
        match chat {
            Some((repo, id)) => self.chat = Some((repo, id, Pos2::new(300.0, 120.0))),
            None => self.demo_panel = true,
        }
    }

    /// Quiet now (the panel's Quiet 1 h): no bubbles, notifications or sounds.
    pub fn quiet(&mut self) -> bool {
        match &self.quiet_until {
            Some((until, _)) if std::time::Instant::now() < *until => true,
            Some(_) => {
                self.quiet_until = None;
                false
            }
            None => false,
        }
    }

    fn close_panel(&mut self) {
        self.panel_open = false;
        self.pinned = false;
        self.hover_since = None;
        self.away_since = None;
    }
}

impl FoxGitApp {
    /// Every pass (from `logic`): the wolf, its panel, the bubble, the chat window.
    pub(super) fn floating_logic(&mut self, ctx: &egui::Context) {
        let on = self.floating.saved.on && supported();
        let now = ctx.input(|i| i.time);
        let focused = ctx.input(|i| i.viewport().focused).unwrap_or(false) && !self.menubar.hidden;
        if !focused {
            self.floating.front_since = None;
        }
        let busy = self.floating.panel_open
            || self.floating.panel_hovered
            || now - self.floating.touched < 1.5;
        let main_in_front = focused && {
            let since = *self.floating.front_since.get_or_insert(now);
            let settled = now - since >= 0.8;
            if !settled {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
            settled && !busy
        };
        #[cfg(debug_assertions)]
        if std::env::var_os("FOXGIT_FLOAT_SHOT").is_some()
            && self.floating.showing != (on && !main_in_front)
        {
            eprintln!(
                "floating: showing {} (main in front {main_in_front}) at {:.1}s, panel {}",
                on && !main_in_front,
                ctx.input(|i| i.time),
                self.floating.panel_open
            );
        }
        self.floating.showing = on && !main_in_front;
        // the chat window stays while FoxLayers is in front too
        self.floating_chat_window(ctx);
        if !self.floating.showing {
            self.floating.close_panel();
            self.floating.notes.clear();
            return;
        }
        #[cfg(debug_assertions)]
        if std::mem::take(&mut self.floating.demo_panel) {
            self.floating.panel_open = true;
            self.floating.pinned = true;
        }
        #[cfg(debug_assertions)]
        if std::env::var_os("FOXGIT_FLOAT_SHOT").is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        let monitor = ctx
            .input(|i| i.viewport().monitor_size)
            .unwrap_or(vec2(1440.0, 900.0));
        // what it shows, handed to its window when it changes
        let mut snap = self.floating_snapshot();
        snap.usage = self
            .usage
            .chip_parts(true)
            .into_iter()
            .map(|p| p.0)
            .collect::<Vec<_>>()
            .join(" · ");
        if self.floating.quiet() {
            snap.quiet = self
                .floating
                .quiet_until
                .as_ref()
                .map(|q| q.1.clone())
                .unwrap_or_default();
        }
        let orb_rect = {
            let mut sh = self
                .floating
                .shared
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if sh.snap != snap {
                sh.snap = snap.clone();
                ctx.request_repaint_of(wolf_id());
            }
            sh.outer
        };
        let pos = self
            .floating
            .saved
            .pos
            .map(|[x, y]| fl::clamp_pos(Pos2::new(x, y), monitor))
            .unwrap_or_else(|| fl::start_pos(monitor));
        let shared = self.floating.shared.clone();
        ctx.show_viewport_deferred(
            wolf_id(),
            egui::ViewportBuilder::default()
                .with_title(WOLF)
                .with_decorations(false)
                .with_transparent(true)
                .with_resizable(false)
                .with_always_on_top()
                .with_taskbar(false)
                .with_has_shadow(false)
                .with_active(false)
                .with_inner_size(vec2(fl::ORB, fl::ORB))
                .with_position(pos),
            move |ui, _| {
                let snap = shared.lock().map(|s| s.snap.clone()).unwrap_or_default();
                let mut hovered = false;
                let mut evs = Vec::new();
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        (hovered, evs) = fl::orb(ui, &snap);
                    });
                #[cfg(debug_assertions)]
                probe(ui, "orb");
                let outer = ui.input(|i| i.viewport().outer_rect);
                if let Ok(mut sh) = shared.lock() {
                    let changed = sh.hovered != hovered || !evs.is_empty() || sh.outer != outer;
                    sh.hovered = hovered;
                    sh.events.extend(evs);
                    sh.outer = outer;
                    if changed {
                        ui.ctx().request_repaint_of(ViewportId::ROOT);
                    }
                }
            },
        );
        let (hovered, events) = {
            let mut sh = self
                .floating
                .shared
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            (sh.hovered, std::mem::take(&mut sh.events))
        };
        let orb = orb_rect.unwrap_or_else(|| Rect::from_min_size(pos, vec2(fl::ORB, fl::ORB)));
        // a drag moved it: remember where (once the drag is over)
        if !hovered || !ctx.input(|i| i.pointer.any_down()) {
            let at = [orb.min.x, orb.min.y];
            if orb_rect.is_some() && self.floating.saved.pos != Some(at) {
                self.floating.saved.pos = Some(at);
            }
        }
        if hovered {
            self.floating.touched = now;
        }
        for e in events {
            self.floating.touched = now;
            match e {
                OrbEv::Click => {
                    if self.floating.panel_open && self.floating.pinned {
                        self.floating.close_panel();
                    } else {
                        self.floating.panel_open = true;
                        self.floating.pinned = true;
                    }
                }
                OrbEv::DoubleClick => {
                    self.floating.close_panel();
                    self.floating_open_app(ctx);
                }
            }
        }
        // hover opens the panel; leaving the wolf and the panel closes it (unless clicked open)
        if hovered {
            let since = *self.floating.hover_since.get_or_insert(now);
            if now - since > 0.18 {
                self.floating.panel_open = true;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(60));
            }
        } else {
            self.floating.hover_since = None;
        }
        if self.floating.panel_open && !self.floating.pinned {
            if hovered || self.floating.panel_hovered {
                self.floating.away_since = None;
            } else {
                let since = *self.floating.away_since.get_or_insert(now);
                if now - since > 0.5 {
                    self.floating.close_panel();
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_millis(80));
                }
            }
        }
        if self.floating.panel_open {
            // its "needs you · 3m 12s" go on counting
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
            self.floating_panel(ctx, &snap, orb, monitor);
        } else {
            self.floating.panel_hovered = false;
            self.floating_note(ctx, orb, monitor, now);
        }
        #[cfg(target_os = "macos")]
        mac::over_every_space(&[WOLF, PANEL, NOTE]);
    }

    /// What the wolf shows now.
    fn floating_snapshot(&self) -> Snapshot {
        #[allow(unused_mut)]
        let mut ws = self.agents.workspaces();
        #[cfg(debug_assertions)]
        self.navui.patch_demo(&mut ws);
        #[allow(unused_mut)]
        let mut pulses = self.agents.pulses();
        #[cfg(debug_assertions)]
        for d in self.navui.demo_chats.iter().filter(|d| d.bg > 0) {
            pulses.insert(
                d.id,
                crate::mission::Pulse {
                    doing: format!("waiting on {} background tasks · Watch the CI run", d.bg),
                    since_act: Some(4.0),
                },
            );
        }
        fl::snapshot(&ws, &self.project_looks(), &pulses)
    }

    /// FoxLayers itself, on the Dashboard.
    fn floating_open_app(&mut self, ctx: &egui::Context) {
        self.menubar.show_window(ctx);
        ctx.send_viewport_cmd_to(ViewportId::ROOT, egui::ViewportCommand::Focus);
        self.go(
            crate::nav::model::Place::Home(crate::nav::model::HomeItem::Dashboard),
            ctx,
        );
    }

    fn floating_panel(
        &mut self,
        ctx: &egui::Context,
        snap: &Snapshot,
        orb: Rect,
        monitor: egui::Vec2,
    ) {
        let size = vec2(fl::PANEL_W, self.floating.panel_h.clamp(120.0, 640.0));
        let at = fl::beside(orb, size, monitor);
        let pinned = self.floating.pinned;
        let mut evs = Vec::new();
        let mut h = self.floating.panel_h;
        let mut over = false;
        let mut esc = false;
        let mut draft = std::mem::take(&mut self.floating.draft);
        ctx.show_viewport_immediate(
            ViewportId::from_hash_of("foxlayers_floating_panel"),
            egui::ViewportBuilder::default()
                .with_title(PANEL)
                .with_decorations(false)
                .with_transparent(true)
                .with_resizable(false)
                .with_always_on_top()
                .with_taskbar(false)
                .with_has_shadow(true)
                .with_active(false)
                .with_inner_size(size)
                .with_position(at),
            |ui, _| {
                over = ui.input(|i| i.pointer.hover_pos().is_some());
                esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        let (e, measured) = fl::panel(ui, snap, pinned, &mut draft);
                        evs = e;
                        h = measured;
                    });
                #[cfg(debug_assertions)]
                probe(ui, "panel");
            },
        );
        self.floating.draft = draft;
        if !evs.is_empty() || over {
            self.floating.touched = ctx.input(|i| i.time);
        }
        self.floating.panel_hovered = over;
        if (h - self.floating.panel_h).abs() > 1.0 {
            self.floating.panel_h = h;
            ctx.request_repaint();
        }
        if esc {
            self.floating.close_panel();
        }
        for e in evs {
            match e {
                PanelEv::Chat(repo, id) => {
                    self.floating.close_panel();
                    self.floating_open_chat(repo, id, orb, monitor);
                }
                PanelEv::OpenApp => {
                    self.floating.close_panel();
                    self.floating_open_app(ctx);
                }
                PanelEv::Hide => {
                    self.floating.close_panel();
                    self.floating.saved.on = false;
                    self.notify(
                        "The floating wolf is hidden — Settings → General brings it back".into(),
                        true,
                    );
                }
                PanelEv::Close => self.floating.close_panel(),
                PanelEv::Allow(repo, id) => {
                    // nothing to allow any more (it moved on): its window
                    if !self.agents.quick_allow(id) {
                        self.floating.close_panel();
                        self.floating_open_chat(repo, id, orb, monitor);
                    }
                }
                PanelEv::Stop(id) => self.agents.quick_stop(id),
                PanelEv::Ask(text) => {
                    self.floating.close_panel();
                    let repo = self.tabs.get(self.active).map(|t| t.path.clone());
                    self.floating_open_app(ctx);
                    self.new_workspace(repo);
                    self.navui.new_chat.fill(&text);
                }
                PanelEv::Quiet(on) => {
                    self.floating.quiet_until = on.then(|| {
                        let until = chrono::Local::now() + chrono::Duration::hours(1);
                        (
                            std::time::Instant::now() + std::time::Duration::from_secs(3600),
                            format!("Quiet until {}", until.format("%H:%M")),
                        )
                    });
                }
            }
        }
    }

    /// A chat in its own window, beside the wolf (one at a time: another chat takes it over).
    fn floating_open_chat(&mut self, repo: PathBuf, id: u64, orb: Rect, monitor: egui::Vec2) {
        let at = match &self.floating.chat {
            Some((_, _, at)) => *at,
            None => fl::beside(orb, vec2(680.0, 760.0), monitor),
        };
        self.floating.chat = Some((repo, id, at));
    }

    /// The newest bubble beside the wolf for `NOTE_SECS`; a click opens its chat.
    fn floating_note(&mut self, ctx: &egui::Context, orb: Rect, monitor: egui::Vec2, now: f64) {
        self.floating.notes.retain(|n| now - n.at < fl::NOTE_SECS);
        let Some(note) = self.floating.notes.last().cloned() else {
            return;
        };
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(
            (fl::NOTE_SECS - (now - note.at)).max(0.1),
        ));
        let size = vec2(fl::NOTE_W, self.floating.note_h.clamp(60.0, 240.0));
        let at = fl::beside(orb, size, monitor);
        let mut ev = None;
        let mut h = self.floating.note_h;
        ctx.show_viewport_immediate(
            ViewportId::from_hash_of("foxlayers_floating_note"),
            egui::ViewportBuilder::default()
                .with_title(NOTE)
                .with_decorations(false)
                .with_transparent(true)
                .with_resizable(false)
                .with_always_on_top()
                .with_taskbar(false)
                .with_has_shadow(true)
                .with_active(false)
                .with_inner_size(size)
                .with_position(at),
            |ui, _| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        let (e, measured) = fl::bubble(ui, &note);
                        ev = e;
                        h = measured;
                    });
                #[cfg(debug_assertions)]
                probe(ui, "note");
            },
        );
        if (h - self.floating.note_h).abs() > 1.0 {
            self.floating.note_h = h;
            ctx.request_repaint();
        }
        match ev {
            Some(NoteEv::Dismiss) => {
                self.floating.notes.clear();
            }
            Some(NoteEv::Open) => {
                self.floating.notes.clear();
                let target = note.chat.and_then(|id| {
                    self.agents
                        .workspaces()
                        .into_iter()
                        .find(|w| w.id == id)
                        .map(|w| (w.repo, id))
                });
                match target {
                    Some((repo, id)) => self.floating_open_chat(repo, id, orb, monitor),
                    None => self.floating_open_app(ctx),
                }
            }
            None => {}
        }
    }

    /// The chat window: the chat page without its inspector (`Agents::task_peek`) — answer it,
    /// Stop / Review from its header; what needs the inspector or the terminal opens it in
    /// FoxLayers. Closes with its close button or ⌘W.
    fn floating_chat_window(&mut self, ctx: &egui::Context) {
        let Some((repo, id, at)) = self.floating.chat.clone() else {
            return;
        };
        if !self.agents.has(id) {
            self.floating.chat = None;
            return;
        }
        let tab = self
            .tabs
            .iter()
            .position(|t| crate::shell::model::same(&t.path, &repo));
        let picks = match tab {
            Some(i) if self.agents.wants_tasks(id) => self.task_picks(i),
            _ => Vec::new(),
        };
        crate::agents::workbench::set_task_picks(ctx, picks);
        let title = self.agents.title_of(id).unwrap_or_default();
        let name = repo
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut close = false;
        let mut page = false;
        let mut acts = Vec::new();
        ctx.show_viewport_immediate(
            ViewportId::from_hash_of("foxlayers_floating_chat"),
            egui::ViewportBuilder::default()
                .with_title(format!("{title} — {name}"))
                .with_inner_size(vec2(680.0, 760.0))
                .with_min_inner_size(vec2(420.0, 360.0))
                .with_position(at)
                .with_transparent(false)
                .with_active(true),
            |ui, _| {
                if ui.input(|i| i.viewport().close_requested())
                    || ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::W))
                {
                    close = true;
                }
                let p = crate::theme::pal(ui);
                egui::Panel::top("floating_chat_bar")
                    .frame(
                        egui::Frame::new()
                            .fill(p.base)
                            .inner_margin(egui::Margin::symmetric(14, 6)),
                    )
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(&name).size(11.5).color(p.faint));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if crate::look::button(
                                        ui,
                                        "upright",
                                        "Open in FoxLayers",
                                        crate::look::Kind::Secondary,
                                        true,
                                        true,
                                    )
                                    .on_hover_text(
                                        "The chat's page — Changes, Files, Preview, its terminal",
                                    )
                                    .clicked()
                                    {
                                        page = true;
                                    }
                                },
                            );
                        });
                    });
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(p.base))
                    .show(ui, |ui| {
                        let (a, full) = self.agents.task_peek(ui, id);
                        acts = a;
                        page |= full;
                    });
                #[cfg(debug_assertions)]
                probe(ui, "chat");
            },
        );
        self.apply_agent_actions(acts);
        if page {
            self.floating.chat = None;
            self.menubar.show_window(ctx);
            ctx.send_viewport_cmd_to(ViewportId::ROOT, egui::ViewportCommand::Focus);
            self.go_chat(&repo, id, ctx);
        } else if close {
            self.floating.chat = None;
        }
    }

    /// Dev only (`FOXGIT_DEMO=…,floating[:panel|note]`): the wolf (and its panel / a bubble)
    /// drawn inside the main window at its right, for a screenshot.
    #[cfg(debug_assertions)]
    pub(super) fn floating_demo(&mut self, ctx: &egui::Context) {
        let Some(what) = self.floating.demo.clone() else {
            return;
        };
        let snap = self.floating_snapshot();
        let screen = ctx.content_rect();
        let orb = Rect::from_min_size(
            Pos2::new(
                screen.right() - fl::ORB - 24.0,
                screen.bottom() - fl::ORB - 60.0,
            ),
            vec2(fl::ORB, fl::ORB),
        );
        egui::Area::new(egui::Id::unique("floating_demo_orb"))
            .fixed_pos(orb.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (r, _) = ui.allocate_exact_size(orb.size(), egui::Sense::hover());
                fl::paint_orb(ui, r, &snap, false);
            });
        let monitor = screen.size();
        match what.as_str() {
            "panel" => {
                let h = self.floating.panel_h.max(300.0);
                let at = fl::beside(orb, vec2(fl::PANEL_W, h), monitor);
                egui::Area::new(egui::Id::unique("floating_demo_panel"))
                    .fixed_pos(at)
                    .order(egui::Order::Foreground)
                    .show(ctx, |ui| {
                        let mut draft = String::new();
                        let (_, measured) = fl::panel(ui, &snap, true, &mut draft);
                        self.floating.panel_h = measured;
                    });
            }
            "note" => {
                let note = Note {
                    title: "Claude Code needs you".into(),
                    text:
                        "“Why is checkout slow on mobile?” needs your input — may it run pnpm test?"
                            .into(),
                    chat: Some(1),
                    at: 0.0,
                };
                let h = self.floating.note_h.max(80.0);
                let at = fl::beside(orb, vec2(fl::NOTE_W, h), monitor);
                egui::Area::new(egui::Id::unique("floating_demo_note"))
                    .fixed_pos(at)
                    .order(egui::Order::Foreground)
                    .show(ctx, |ui| {
                        let (_, measured) = fl::bubble(ui, &note);
                        self.floating.note_h = measured;
                    });
            }
            _ => {}
        }
    }
}

/// Dev only: `FOXGIT_FLOAT_SHOT=<dir>` saves a picture of each floating window 3 s after it
/// shows (`orb.png`, `panel.png`, `note.png`, `chat.png` — their alpha says whether they're see-
/// through) and prints the windows macOS has (title, frame, opaque, level, Spaces) — checks
/// without a screen recorder (`screencapture` needs a permission FoxLayers may not have).
#[cfg(debug_assertions)]
fn probe(ui: &egui::Ui, name: &'static str) {
    use std::sync::Mutex as M;
    static DONE: M<Vec<&'static str>> = M::new(Vec::new());
    let Some(dir) = std::env::var_os("FOXGIT_FLOAT_SHOT") else {
        return;
    };
    if ui.input(|i| i.time) < 3.0 {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
        return;
    }
    let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
    if done.contains(&name) {
        return;
    }
    done.push(name);
    let path = std::path::Path::new(&dir).join(format!("{name}.png"));
    ui.ctx().request_screenshot(move |image| {
        let path = path.to_string_lossy().into_owned();
        match super::commands::save_png(&path, &image) {
            Ok(()) => eprintln!("FOXGIT_FLOAT_SHOT: wrote {path}"),
            Err(e) => eprintln!("FOXGIT_FLOAT_SHOT: {e}"),
        }
    });
    ui.ctx().request_repaint();
}

/// macOS: the wolf, its panel and bubbles float over every Space and full-screen app, and stay
/// out of screen sharing / recording (chat titles don't leak into a meeting).
#[cfg(target_os = "macos")]
mod mac {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSWindowCollectionBehavior, NSWindowSharingType};

    pub fn over_every_space(titles: &[&str]) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        // dev: what macOS has, once, 4 s in (`FOXGIT_FLOAT_SHOT`)
        #[cfg(debug_assertions)]
        {
            use std::sync::atomic::{AtomicBool, Ordering};
            static SAID: AtomicBool = AtomicBool::new(false);
            static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            let t0 = *T0.get_or_init(std::time::Instant::now);
            if std::env::var_os("FOXGIT_FLOAT_SHOT").is_some()
                && t0.elapsed().as_secs() >= 4
                && !SAID.swap(true, Ordering::Relaxed)
            {
                for w in app.windows().iter() {
                    let f = w.frame();
                    eprintln!(
                        "window {:?}: frame ({:.0},{:.0} {:.0}×{:.0}) visible {} opaque {} level {} spaces {:?}",
                        w.title().to_string(),
                        f.origin.x,
                        f.origin.y,
                        f.size.width,
                        f.size.height,
                        w.isVisible(),
                        w.isOpaque(),
                        w.level(),
                        w.collectionBehavior()
                    );
                }
            }
        }
        let want = NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle;
        for w in app.windows().iter() {
            let title = w.title().to_string();
            if !titles.contains(&title.as_str()) {
                continue;
            }
            if !w.collectionBehavior().contains(want) {
                w.setCollectionBehavior(w.collectionBehavior() | want);
                // dev: `FOXGIT_FLOAT_SHAREABLE=1` keeps them in screenshots (`screencapture`)
                let shareable =
                    cfg!(debug_assertions) && std::env::var_os("FOXGIT_FLOAT_SHAREABLE").is_some();
                if !shareable {
                    w.setSharingType(NSWindowSharingType::None);
                }
            }
        }
    }
}
