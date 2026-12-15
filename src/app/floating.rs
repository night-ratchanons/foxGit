//! The floating status from the app's side (`crate::floating` draws it): a capsule in its own
//! window — a deferred viewport, so its ring of light animates without the whole app being drawn
//! again — always on screen while it's on, from `logic()` (which runs while the window is hidden
//! too): with FoxLayers in front, in another app, closed into the menu bar (its windows can't be
//! hidden with the app — `mac::over_every_space`). It's made once and never hidden in between:
//! each hide / show was a new window, and macOS fades a closing one out — a ghost beside the new
//! one. Its width follows what it says and it grows away from the screen edge it's near
//! (`fl::regrow`), on whichever screen it's on (`fl::screens`); a drag only moves the window —
//! the place is read back from it, never pushed against the drag. Only clicks: a click opens the
//! panel above it, another click, Esc, × or a click anywhere else closes it. Speech bubbles
//! instead of system notifications (`Floating::note`, from `os_notify`); and a chat clicked in
//! the panel in a window of its own — the chat page without its inspector (`Agents::task_peek`),
//! to answer and carry on without opening FoxLayers (Esc, ⌘W or a click anywhere else closes
//! it). Timing goes by `fl::clock` (egui's time stands still while the main window is hidden).
//! Its place and on / off are saved (`Saved::floating`); Settings → General → Floating status
//! turns it on and off, the panel's Hide turns it off.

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
    /// Its window has the keyboard (it was just clicked).
    focused: bool,
}

#[derive(Default)]
pub(super) struct Floating {
    pub saved: FloatSaved,
    shared: Arc<Mutex<Shared>>,
    /// Shown (on, on this system).
    showing: bool,
    panel_open: bool,
    /// Opened by a click: stays until closed (hover only: closes when the pointer leaves).
    pinned: bool,
    panel_h: f32,
    /// The panel's window has the keyboard; one of the two had it since the panel opened (a
    /// click anywhere else then closes it).
    panel_focused: bool,
    had_focus: bool,
    /// The capsule's width now (it follows what it says).
    width: f32,
    /// Where it was last put (its window's position as asked for — a drag moves the window
    /// without changing this, so the drag isn't fought); None = not shown yet.
    placed: Option<Pos2>,
    /// Until then its window may still be on its way to `placed` (not a drag).
    settle_until: f64,
    /// The screens last pass (when they change it's kept on one).
    screens: Vec<Rect>,
    /// What `floating_windows` draws the panel / bubble from: what it shows, the capsule's
    /// rect, the screens (set by `floating_logic`).
    drawn: Option<(Snapshot, Rect, Vec<Rect>)>,
    /// When `ui` last ran a pass (`fl::clock`).
    ui_at: f64,
    /// The chat window had the keyboard (a click anywhere else then closes it).
    chat_had_focus: bool,
    /// Since when none of the capsule / panel (`.0`) or the chat window (`.1`) has had the
    /// keyboard — the focus moves between our own windows in two steps, so a click elsewhere
    /// only counts after a moment.
    away: (Option<f64>, Option<f64>),
    /// The last time the capsule or its panel was used (`fl::clock`): FoxLayers becoming the
    /// active app right after isn't "opened again" (`holds_app`).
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

const WOLF: &str = "FoxLayers status";
/// How long the focus must stay away from our windows before that counts as a click elsewhere.
const AWAY_SECS: f64 = 0.3;
const PANEL: &str = "FoxLayers status panel";
const NOTE: &str = "FoxLayers note";

fn wolf_id() -> ViewportId {
    ViewportId::from_hash_of("foxlayers_floating_wolf")
}

/// The floating status exists here: macOS (its window floats over every Space and full-screen
/// app), never in tests or scripted screenshots.
pub fn supported() -> bool {
    cfg!(target_os = "macos") && !cfg!(test) && std::env::var_os("FOXGIT_SHOT").is_none()
}

impl Floating {
    pub fn new(saved: FloatSaved) -> Self {
        Floating {
            saved,
            touched: f64::NEG_INFINITY,
            ..Default::default()
        }
    }

    /// While it's shown a notification is a bubble beside it instead of the system's
    /// (`os_notify`): true = taken.
    pub fn note(&mut self, title: &str, text: &str, chat: Option<u64>) -> bool {
        let now = fl::clock();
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

    /// One of its windows is in use (the panel, the chat window, the pointer on the capsule, a
    /// click just now): FoxLayers became the active app because of it — the menu bar mustn't
    /// take that for "opened again" and bring the main window back.
    pub fn holds_app(&self) -> bool {
        let on_it = self
            .shared
            .lock()
            .map(|s| s.hovered || !s.events.is_empty())
            .unwrap_or(false);
        self.panel_open || self.chat.is_some() || on_it || fl::clock() - self.touched < 2.0
    }

    fn close_panel(&mut self) {
        self.panel_open = false;
        self.pinned = false;
        self.had_focus = false;
        self.panel_focused = false;
        self.away.0 = None;
    }
}

impl FoxGitApp {
    /// Every pass (from `logic`): the wolf, its panel, the bubble, the chat window.
    pub(super) fn floating_logic(&mut self, ctx: &egui::Context) {
        let on = self.floating.saved.on && supported();
        let now = fl::clock();
        // always there while it's on — never hidden because FoxLayers came in front (each
        // hide / show was a new window, flickering with the old one fading out)
        self.floating.showing = on;
        if !on {
            self.floating.close_panel();
            self.floating.notes.clear();
            // put again (and on a screen there is) when it's turned back on
            self.floating.placed = None;
            if let Ok(mut sh) = self.floating.shared.lock() {
                sh.outer = None;
                sh.hovered = false;
            }
            self.floating.drawn = None;
            self.floating_ask_for_pass(ctx);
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
        // the screens as they are now: the capsule (and what opens by it) stays on the one it's
        // on — also one left of / above the main screen
        let screens = {
            let s = fl::screens(ctx.zoom_factor());
            if s.is_empty() {
                let m = ctx
                    .input(|i| i.viewport().monitor_size)
                    .unwrap_or(vec2(1440.0, 900.0));
                vec![Rect::from_min_size(
                    Pos2::new(0.0, 24.0),
                    m - vec2(0.0, 24.0),
                )]
            } else {
                s
            }
        };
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
        let width = fl::capsule_width(ctx, &snap);
        // where its window is: a drag moves it (the system does) — remembered as its place,
        // never pushed back against the drag (that made it jump to and fro)
        let here = orb_rect.filter(|r| (r.width() - self.floating.width).abs() < 2.0);
        if let (Some(r), Some(p)) = (here, self.floating.placed) {
            if (r.min - p).length() <= 2.0 || now > self.floating.settle_until {
                self.floating.saved.pos = Some([r.min.x, r.min.y]);
            }
        }
        let cur = self.floating.saved.pos.map(|[x, y]| Pos2::new(x, y));
        // it's only put somewhere when it first shows (where it was left, on a screen there
        // is), when its width changes (it grows away from the screen edge it's near) and when a
        // screen comes or goes
        let put = match self.floating.placed {
            None => Some(fl::clamp_pos(
                cur.unwrap_or_else(|| fl::start_pos(&screens)),
                width,
                &screens,
            )),
            Some(p) if (width - self.floating.width).abs() > 0.5 => Some(fl::regrow(
                cur.unwrap_or(p),
                self.floating.width,
                width,
                &screens,
            )),
            Some(p) if screens != self.floating.screens => {
                Some(fl::clamp_pos(cur.unwrap_or(p), width, &screens))
            }
            Some(_) => None,
        };
        self.floating.screens = screens.clone();
        if let Some(q) = put {
            if self.floating.placed.is_some() {
                // its window is there already: told directly (the builder only tells it when
                // its position differs from last time's)
                ctx.send_viewport_cmd_to(wolf_id(), egui::ViewportCommand::OuterPosition(q));
            }
            self.floating.placed = Some(q);
            self.floating.width = width;
            self.floating.saved.pos = Some([q.x, q.y]);
            self.floating.settle_until = now + 0.5;
        }
        let pos = self.floating.placed.unwrap_or_default();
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
                .with_inner_size(vec2(width, fl::H))
                .with_position(pos),
            move |ui, _| {
                let snap = shared.lock().map(|s| s.snap.clone()).unwrap_or_default();
                let mut hovered = false;
                let mut evs = Vec::new();
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        (hovered, evs) = fl::capsule(ui, &snap);
                    });
                #[cfg(debug_assertions)]
                probe(ui, "orb");
                let outer = ui.input(|i| i.viewport().outer_rect);
                let focused = ui.input(|i| i.viewport().focused).unwrap_or(false);
                if let Ok(mut sh) = shared.lock() {
                    let changed = sh.hovered != hovered
                        || !evs.is_empty()
                        || sh.outer != outer
                        || sh.focused != focused;
                    sh.hovered = hovered;
                    sh.events.extend(evs);
                    sh.outer = outer;
                    sh.focused = focused;
                    if changed {
                        ui.ctx().request_repaint_of(ViewportId::ROOT);
                    }
                }
            },
        );
        let (hovered, events, cap_focused) = {
            let mut sh = self
                .floating
                .shared
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            (sh.hovered, std::mem::take(&mut sh.events), sh.focused)
        };
        let orb = here
            .filter(|_| put.is_none())
            .unwrap_or_else(|| Rect::from_min_size(pos, vec2(width, fl::H)));
        if hovered {
            self.floating.touched = now;
        }
        for e in events {
            self.floating.touched = now;
            match e {
                // a click opens the panel, another closes it (no hover: only clicks)
                OrbEv::Click => {
                    if self.floating.panel_open {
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
        // a click anywhere else (another app, FoxLayers' main window) closes the panel — once
        // the capsule or the panel had the keyboard (a window that never got it can't tell)
        if self.floating.panel_open {
            let ours = cap_focused || self.floating.panel_focused;
            if ours {
                self.floating.had_focus = true;
                self.floating.away.0 = None;
            } else if self.floating.had_focus {
                let since = *self.floating.away.0.get_or_insert(now);
                if now - since > AWAY_SECS {
                    #[cfg(debug_assertions)]
                    if std::env::var_os("FOXGIT_FLOAT_SHOT").is_some() {
                        eprintln!("floating: panel closed — focus went elsewhere");
                    }
                    self.floating.close_panel();
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_millis(60));
                }
            }
        }
        // the panel / bubble are drawn by `floating_windows` (from `ui`)
        self.floating.drawn = Some((snap, orb, screens));
        self.floating_ask_for_pass(ctx);
        #[cfg(target_os = "macos")]
        mac::over_every_space(&[WOLF, PANEL, NOTE]);
    }

    /// The panel, a bubble or the chat window is wanted: they're windows egui makes and draws
    /// in a pass — `ui` runs one, `logic` alone doesn't (while the main window is hidden or
    /// covered only `logic` runs, and making a window there crashed FoxLayers: "the user
    /// callback was never called"). So they're drawn from `ui`, and while one is wanted a pass
    /// is asked for even with the main window hidden (like the menu bar's quick panel).
    fn floating_ask_for_pass(&mut self, ctx: &egui::Context) {
        let f = &self.floating;
        let wanted = f.chat.is_some() || (f.showing && (f.panel_open || !f.notes.is_empty()));
        if !wanted {
            return;
        }
        ctx.send_viewport_cmd_to(
            ViewportId::ROOT,
            egui::ViewportCommand::RequestPaintWhileHidden,
        );
        // no pass ran lately (only `logic`): one now
        if fl::clock() - f.ui_at > 0.2 {
            ctx.request_repaint();
        }
    }

    /// From `ui` (a real pass): the chat window, the panel or the newest bubble.
    pub(super) fn floating_windows(&mut self, ctx: &egui::Context) {
        let now = fl::clock();
        self.floating.ui_at = now;
        // the chat window stays while FoxLayers is in front too
        self.floating_chat_window(ctx);
        if !self.floating.showing {
            return;
        }
        let Some((snap, orb, screens)) = self.floating.drawn.clone() else {
            return;
        };
        if self.floating.panel_open {
            // its "needs you · 3m 12s" go on counting
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
            self.floating_panel(ctx, &snap, orb, &screens);
        } else {
            self.floating_note(ctx, orb, &screens, now);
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
        screens: &[Rect],
    ) {
        let size = vec2(fl::PANEL_W, self.floating.panel_h.clamp(120.0, 640.0));
        let at = fl::above(orb, size, screens);
        let pinned = self.floating.pinned;
        let mut evs = Vec::new();
        let mut h = self.floating.panel_h;
        let mut over = false;
        let mut esc = false;
        let mut focused = false;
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
                focused = ui.input(|i| i.viewport().focused).unwrap_or(false);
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
            self.floating.touched = fl::clock();
        }
        self.floating.panel_focused = focused;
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
                    self.floating_open_chat(repo, id, orb, screens);
                }
                PanelEv::OpenApp => {
                    self.floating.close_panel();
                    self.floating_open_app(ctx);
                }
                PanelEv::Hide => {
                    self.floating.close_panel();
                    self.floating.saved.on = false;
                    self.notify(
                        "The floating status is hidden — Settings → General brings it back".into(),
                        true,
                    );
                }
                PanelEv::Close => self.floating.close_panel(),
                PanelEv::Allow(repo, id) => {
                    // nothing to allow any more (it moved on): its window
                    if !self.agents.quick_allow(id) {
                        self.floating.close_panel();
                        self.floating_open_chat(repo, id, orb, screens);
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
    fn floating_open_chat(&mut self, repo: PathBuf, id: u64, orb: Rect, screens: &[Rect]) {
        let at = match &self.floating.chat {
            Some((_, _, at)) => *at,
            None => fl::above(orb, vec2(680.0, 760.0), screens),
        };
        self.floating.chat = Some((repo, id, at));
        self.floating.chat_had_focus = false;
        self.floating.away.1 = None;
    }

    /// The newest bubble beside the wolf for `NOTE_SECS`; a click opens its chat.
    fn floating_note(&mut self, ctx: &egui::Context, orb: Rect, screens: &[Rect], now: f64) {
        self.floating.notes.retain(|n| now - n.at < fl::NOTE_SECS);
        let Some(note) = self.floating.notes.last().cloned() else {
            return;
        };
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(
            (fl::NOTE_SECS - (now - note.at)).max(0.1),
        ));
        let size = vec2(fl::NOTE_W, self.floating.note_h.clamp(60.0, 240.0));
        let at = fl::above(orb, size, screens);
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
                    Some((repo, id)) => self.floating_open_chat(repo, id, orb, screens),
                    None => self.floating_open_app(ctx),
                }
            }
            None => {}
        }
    }

    /// The chat window: the chat page without its inspector (`Agents::task_peek`) — answer it,
    /// Stop / Review from its header; what needs the inspector or the terminal opens it in
    /// FoxLayers. Closes with Esc, ⌘W, its close button, or a click anywhere else (once it had
    /// the keyboard; what was typed stays in the chat).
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
        let mut focused = false;
        let mut esc = false;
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
                // Esc closes it — unless a popup / menu wants it or it only clears selected text
                // (checked again after drawing: the find bar takes it to close itself)
                let esc_now = ui.input(|i| i.key_pressed(egui::Key::Escape))
                    && !egui::Popup::is_any_open(ui.ctx())
                    && crate::markdown::selected_text(ui.ctx()).is_none();
                focused = ui.input(|i| i.viewport().focused).unwrap_or(false);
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
                esc = esc_now && ui.input(|i| i.key_pressed(egui::Key::Escape));
                #[cfg(debug_assertions)]
                probe(ui, "chat");
            },
        );
        // a click anywhere else: another app, FoxLayers' window, the desktop (not while a
        // screenshot for the message box is being taken)
        let now = fl::clock();
        if focused || crate::agents::workbench::taking_shot(ctx, id) {
            self.floating.chat_had_focus |= focused;
            self.floating.away.1 = None;
        } else if self.floating.chat_had_focus {
            let since = *self.floating.away.1.get_or_insert(now);
            if now - since > AWAY_SECS {
                close = true;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(60));
            }
        }
        close |= esc;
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

    /// Dev only (`FOXGIT_DEMO=…,floating[:panel|note]`): the status capsule (and its panel / a
    /// bubble) drawn inside the main window at its bottom right, for a screenshot.
    #[cfg(debug_assertions)]
    pub(super) fn floating_demo(&mut self, ctx: &egui::Context) {
        let Some(what) = self.floating.demo.clone() else {
            return;
        };
        let snap = self.floating_snapshot();
        let screen = ctx.content_rect();
        let w = fl::capsule_width(ctx, &snap);
        let orb = Rect::from_min_size(
            Pos2::new(screen.right() - w - 24.0, screen.bottom() - fl::H - 48.0),
            vec2(w, fl::H),
        );
        egui::Area::new(egui::Id::unique("floating_demo_orb"))
            .fixed_pos(orb.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (r, _) = ui.allocate_exact_size(orb.size(), egui::Sense::hover());
                fl::paint_capsule(ui, r, &snap, false);
            });
        let screens = [screen];
        match what.as_str() {
            "panel" => {
                let h = self.floating.panel_h.max(300.0);
                let at = fl::above(orb, vec2(fl::PANEL_W, h), &screens);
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
                let at = fl::above(orb, vec2(fl::NOTE_W, h), &screens);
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

/// macOS: the capsule, its panel and bubbles float over every Space and full-screen app, stay
/// out of screen sharing / recording (chat titles don't leak into a meeting), stay on screen
/// when FoxLayers is closed into the menu bar (`NSApp.hide` hides every window that can hide —
/// one made while it's hidden is brought out), and go without the fade macOS gives a closing
/// window (it looked like a second capsule beside the first).
#[cfg(target_os = "macos")]
mod mac {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSApplication, NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowSharingType,
    };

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
            // once per window, when it's new (never later: a window egui is closing would
            // come back)
            if w.canHide() {
                w.setCanHide(false);
                w.setAnimationBehavior(NSWindowAnimationBehavior::None);
                if !w.isVisible() {
                    w.orderFrontRegardless();
                }
            }
        }
    }
}
