//! Home's big box (inside the "Start a task" card) and the New chat page's: what to do, in which
//! project, on its current branch (ticked by default: right in the project's folder) or in its
//! own copy on a new branch from a base, with which agent and model, Chat | Terminal, Plan first
//! → Start (⌘↩) opens a new workspace with the agent working on it, or Open empty chat. Images:
//! ⌘V / drop / the camera button; idea chips fill the box.

use super::{HomeData, HomeEvent, Pickable, Start};
use crate::agents::attach;
use crate::agents::overview::model_label;
use crate::agents::{AgentKind, StartMode};
use crate::look;
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Id, RichText, Sense, Stroke};
use std::path::PathBuf;

#[derive(Default)]
pub struct Composer {
    pub text: String,
    /// The project picked (None = the current one).
    pub repo: Option<PathBuf>,
    /// The base branch picked for `repo` (None = its current branch).
    pub base: Option<(PathBuf, String)>,
    /// Current branch unticked for this project: the chat gets its own copy on a new branch.
    /// Otherwise (the default) the agent works right in the project's folder, on its current
    /// branch.
    pub copy: Option<PathBuf>,
    pub kind: Option<AgentKind>,
    /// The model picked for `kind` (None = the one used last).
    pub model: Option<(AgentKind, String)>,
    pub mode: Option<StartMode>,
    pub plan: bool,
    focus: bool,
}

impl Composer {
    /// Put the keyboard in the box (the New chat page just opened).
    pub fn focus_box(&mut self) {
        self.focus = true;
    }

    /// Put a starting point in the box (idea chips).
    pub fn fill(&mut self, text: &str) {
        self.text = text.to_string();
        self.focus = true;
    }

    /// The chat works right in `repo`'s folder on its current branch (Current branch ticked).
    pub fn here_for(&self, repo: &std::path::Path) -> bool {
        self.copy.as_deref() != Some(repo)
    }

    /// The project the box starts in: the one picked, else the first (= the current one).
    pub fn chosen<'a>(&self, list: &'a [Pickable]) -> Option<&'a Pickable> {
        self.repo
            .as_ref()
            .and_then(|r| list.iter().find(|p| &p.path == r))
            .or_else(|| list.first())
    }

    /// The agent picked (an installed one: the picked, the last used, else the first).
    pub fn pick_agent(
        &self,
        installed: &[(AgentKind, bool)],
        last_kind: AgentKind,
    ) -> Option<AgentKind> {
        let ok = |k: AgentKind| installed.iter().any(|(x, i)| *x == k && *i);
        self.kind
            .filter(|k| ok(*k))
            .or_else(|| ok(last_kind).then_some(last_kind))
            .or_else(|| installed.iter().find(|(_, i)| *i).map(|(k, _)| *k))
    }

    /// The model for `kind`: the one picked here, else the one used last.
    pub fn pick_model(&self, kind: AgentKind, last_models: &[(AgentKind, String)]) -> String {
        match &self.model {
            Some((k, m)) if *k == kind => m.clone(),
            _ => last_models
                .iter()
                .rev()
                .find(|(k, _)| *k == kind)
                .map(|(_, m)| m.clone())
                .unwrap_or_default(),
        }
    }

    fn agent(&self, d: &HomeData<'_>) -> Option<AgentKind> {
        self.pick_agent(&d.installed, d.last_kind)
    }

    fn model(&self, kind: AgentKind, d: &HomeData<'_>) -> String {
        self.pick_model(kind, d.last_models)
    }

    fn project_menu(&mut self, ui: &mut egui::Ui, d: &HomeData<'_>, cur: Option<&Pickable>) {
        let p = pal(ui);
        {
            ui.set_min_width(220.0);
            if d.pickable.is_empty() {
                ui.label(RichText::new("No projects yet — open a folder first.").color(p.faint));
            }
            let mut last_open = None;
            for pk in &d.pickable {
                if last_open != Some(pk.open) {
                    ui.label(
                        RichText::new(if pk.open { "OPEN" } else { "RECENT" })
                            .small()
                            .color(p.faint),
                    );
                    last_open = Some(pk.open);
                }
                let on = cur.is_some_and(|c| c.path == pk.path);
                if ui
                    .selectable_label(on, &pk.name)
                    .on_hover_text(pk.path.display().to_string())
                    .clicked()
                {
                    self.repo = Some(pk.path.clone());
                    ui.close();
                }
            }
        }
    }

    fn agent_menu(&mut self, ui: &mut egui::Ui, d: &HomeData<'_>, kind: Option<AgentKind>) {
        let p = pal(ui);
        {
            ui.set_min_width(240.0);
            ui.label(RichText::new("AGENT").small().color(p.faint));
            for (k, ok) in &d.installed {
                if !*ok && kind != Some(*k) {
                    continue;
                }
                if ui
                    .add_enabled(*ok, egui::Button::selectable(kind == Some(*k), k.name()))
                    .clicked()
                {
                    self.kind = Some(*k);
                }
            }
            if !d.installed.iter().any(|(_, ok)| *ok) {
                ui.label(
                    RichText::new("Install Claude Code, Codex or another agent CLI first.")
                        .small()
                        .color(p.faint),
                );
            }
            let Some(k) = kind else { return };
            let models = crate::prompts::models(k);
            if !models.is_empty() {
                ui.separator();
                ui.label(RichText::new("MODEL").small().color(p.faint));
                let cur = self.model(k, d);
                for (v, label) in models {
                    if ui.selectable_label(cur == *v, *label).clicked() {
                        self.model = Some((k, v.to_string()));
                        ui.close();
                    }
                }
            }
            ui.separator();
            ui.label(RichText::new("Other model id:").small().color(p.faint));
            let mut typed = self.model(k, d);
            if ui
                .add(egui::TextEdit::singleline(&mut typed).desired_width(200.0))
                .changed()
            {
                self.model = Some((k, typed));
            }
        }
    }
}

/// What the chat-style box asks of the page around it (its + menu).
#[derive(Default)]
pub struct BoxOut {
    /// More options… = the full New chat dialog.
    pub more: bool,
    /// Pick from Tasks….
    pub tasks: bool,
}

/// How the chat-style box is set up.
#[derive(Clone, Copy)]
pub struct BoxOpts {
    /// A project chip (Home picks among projects; a project's own page doesn't need it).
    pub project: bool,
    /// The + menu has Pick from Tasks… / More options….
    pub tasks: bool,
    pub more: bool,
    /// Idea chips under the box.
    pub ideas: bool,
}

impl Composer {
    /// The box like a chat's (Orca-like): the message on top, a row of small chips under it
    /// (the + menu: screenshot, Terminal, empty chat, tasks, more; project; where it works —
    /// right here on the branch, or its own copy on a new one; agent and model; Plan) and the
    /// send button. Enter sends, ⇧Enter is a new line.
    pub fn chat_ui(
        &mut self,
        ui: &mut egui::Ui,
        d: &HomeData<'_>,
        out: &mut Vec<HomeEvent>,
        opts: BoxOpts,
    ) -> BoxOut {
        let p = pal(ui);
        let mut res = BoxOut::default();
        let repo = self.chosen(&d.pickable).cloned();
        let kind = self.agent(d);
        let mode = self.mode.unwrap_or(d.last_mode);
        let base = match (&self.base, &repo, &d.branches) {
            (Some((r, b)), Some(cur), _) if *r == cur.path => b.clone(),
            (_, _, Some((_, head))) if !head.is_empty() => head.clone(),
            _ => "HEAD".to_string(),
        };
        let here = repo.as_ref().is_some_and(|r| self.here_for(&r.path));
        let head = d
            .branches
            .as_ref()
            .map(|(_, h)| h.clone())
            .filter(|h| !h.is_empty());
        let mut submit = false;
        let mut empty = false;
        let ctx = ui.ctx().clone();
        let shot = Id::unique("home_composer_shot");
        let text_id = Id::unique("home_composer_text");
        let focused = ctx.memory(|m| m.has_focus(text_id));
        let take = focused || ctx.memory(|m| m.focused().is_none());
        let mut err = None;
        if take {
            err = attach::take_images(&ctx, &mut self.text);
        }
        if let Some(e) = attach::poll_shot(&ctx, shot, &mut self.text) {
            err = Some(e);
        }
        let hovering = take && attach::hovering_images(&ctx);
        let edge = if focused {
            p.accent
        } else {
            look::mix(p.border_strong, p.accent, 0.15)
        };
        let card = egui::Frame::new()
            .fill(p.input)
            .stroke(Stroke::new(if focused { 1.5 } else { 1.0 }, edge))
            .corner_radius(16)
            .inner_margin(egui::Margin {
                left: 16,
                right: 10,
                top: 12,
                bottom: 8,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                if !attach::mentions(&self.text).is_empty() || hovering {
                    ui.horizontal_wrapped(|ui| {
                        attach::image_chips(ui, &mut self.text, None);
                        if hovering {
                            ui.label(
                                RichText::new("Drop to attach the image(s)")
                                    .size(12.5)
                                    .strong()
                                    .color(p.accent),
                            );
                        }
                    });
                }
                let hint = match (&repo, here) {
                    (Some(r), true) => format!(
                        "Ask anything or describe the work — right in {}, on {}",
                        r.name,
                        head.as_deref().unwrap_or("the current commit")
                    ),
                    (Some(r), false) => format!(
                        "Ask anything or describe the work — in its own copy of {}, on a new branch",
                        r.name
                    ),
                    (None, _) => "Open a project to start".into(),
                };
                let r = ui.add(
                    egui::TextEdit::multiline(&mut self.text)
                        .id(text_id)
                        .frame(egui::Frame::NONE)
                        .hint_text(RichText::new(hint).color(p.faint))
                        .font(egui::FontId::proportional(14.5))
                        .desired_rows(2)
                        .desired_width(f32::INFINITY)
                        .return_key(egui::KeyboardShortcut::new(
                            egui::Modifiers::SHIFT,
                            egui::Key::Enter,
                        )),
                );
                if self.focus {
                    r.request_focus();
                    self.focus = false;
                }
                if r.has_focus()
                    && ui.input(|i| {
                        i.key_pressed(egui::Key::Enter) && !i.modifiers.shift && !i.modifiers.alt
                    })
                {
                    submit = true;
                }
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    // + : screenshot, Terminal, empty chat, tasks, more options
                    let plus = chip(ui, Id::unique("home_box_plus"), "plus", "", false, false)
                        .on_hover_text("Attach a screenshot, start in a terminal, an empty chat …");
                    egui::Popup::menu(&plus).show(|ui| {
                        ui.set_min_width(230.0);
                        if cfg!(target_os = "macos") {
                            let busy = attach::shot_busy(ui.ctx(), shot);
                            if ui
                                .add_enabled(!busy, egui::Button::new("Screenshot of an area…"))
                                .on_hover_text("⌘V pastes an image too, or drop image files on the box")
                                .clicked()
                            {
                                attach::start_shot(ui.ctx(), shot);
                                ui.close();
                            }
                        }
                        let term = mode == StartMode::Terminal;
                        if ui
                            .checkbox(&mut term.clone(), "Start in its terminal")
                            .on_hover_text("The agent's own interface in a terminal instead of the chat")
                            .clicked()
                        {
                            self.mode = Some(if term {
                                StartMode::Chat
                            } else {
                                StartMode::Terminal
                            });
                        }
                        ui.separator();
                        if ui
                            .add_enabled(repo.is_some() && kind.is_some(), egui::Button::new("Open an empty chat"))
                            .on_hover_text("Nothing sent yet — type your first message in it")
                            .clicked()
                        {
                            empty = true;
                            ui.close();
                        }
                        if opts.tasks && ui.button("Pick from Tasks…").clicked() {
                            res.tasks = true;
                            ui.close();
                        }
                        if opts.more
                            && ui
                                .button("More options…")
                                .on_hover_text("Profiles, several agents at once, terminal setup …")
                                .clicked()
                        {
                            res.more = true;
                            ui.close();
                        }
                    });
                    if opts.project {
                        let label = repo.as_ref().map_or("no project".to_string(), |r| r.name.clone());
                        let c = chip(ui, Id::unique("home_box_project"), "", &label, false, true);
                        if let Some(r) = &repo {
                            // the project's square, where the icon goes
                            let sq = egui::Rect::from_center_size(
                                pos2(c.rect.left() + 16.0, c.rect.center().y),
                                vec2(16.0, 16.0),
                            );
                            let col = crate::nav::model::square_color(r.color);
                            ui.painter().rect_filled(sq, 4.0, col);
                            let g = ui.painter().layout_no_wrap(
                                crate::nav::model::initials(&r.name),
                                egui::FontId::proportional(8.0),
                                egui::Color32::WHITE,
                            );
                            ui.painter().galley(sq.center() - g.size() / 2.0, g, egui::Color32::WHITE);
                        }
                        let c = c.on_hover_text("The project");
                        egui::Popup::menu(&c).show(|ui| self.project_menu(ui, d, repo.as_ref()));
                    }
                    if let Some(rp) = &repo {
                        // where it works: right here on the branch, or its own copy
                        let label = if here {
                            head.clone().unwrap_or_else(|| "current commit".into())
                        } else {
                            format!("new branch from {base}")
                        };
                        let c = chip(ui, Id::unique("home_box_where"), "branch", &label, false, true)
                            .on_hover_text(if here {
                                "Right in the project's folder, on its current branch — no copy. Click to give the chat its own copy on a new branch."
                            } else {
                                "Its own copy of the project on a new branch — your folder isn't touched; review and merge when it's done."
                            });
                        egui::Popup::menu(&c).show(|ui| {
                            ui.set_min_width(260.0);
                            ui.label(RichText::new("WHERE IT WORKS").small().color(p.faint));
                            let cur = head.clone().unwrap_or_else(|| "the current commit".into());
                            if ui
                                .selectable_label(here, format!("Right here — on {cur}"))
                                .on_hover_text("In your folder; you commit when it's done")
                                .clicked()
                            {
                                self.copy = None;
                                ui.close();
                            }
                            if ui
                                .selectable_label(!here, "Its own copy, on a new branch")
                                .on_hover_text("Your folder isn't touched; review and merge when it's done")
                                .clicked()
                            {
                                self.copy = Some(rp.path.clone());
                            }
                            if !here {
                                ui.separator();
                                ui.label(RichText::new("NEW BRANCH FROM").small().color(p.faint));
                                match &d.branches {
                                    None => {
                                        ui.label(RichText::new("Reading branches…").color(p.faint));
                                    }
                                    Some((list, h)) => {
                                        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                                            for b in list {
                                                let l = if b == h { format!("{b}   (current)") } else { b.clone() };
                                                if ui.selectable_label(*b == base, l).clicked() {
                                                    self.base = Some((rp.path.clone(), b.clone()));
                                                    ui.close();
                                                }
                                            }
                                        });
                                    }
                                }
                            }
                        });
                    }
                    let agent = match kind {
                        Some(k) => {
                            let m = model_label(k, &self.model(k, d));
                            if m.is_empty() {
                                k.name().to_string()
                            } else {
                                format!("{} · {m}", k.name())
                            }
                        }
                        None => "No agent installed".into(),
                    };
                    let c = chip(ui, Id::unique("home_box_agent"), "bot", &agent, false, true)
                        .on_hover_text("Agent and model");
                    egui::Popup::menu(&c).show(|ui| self.agent_menu(ui, d, kind));
                    if chip(ui, Id::unique("home_box_plan"), "", "Plan", self.plan, false)
                        .on_hover_text("It proposes a plan and waits for your go before changing anything")
                        .clicked()
                    {
                        self.plan = !self.plan;
                    }
                    if mode == StartMode::Terminal
                        && chip(ui, Id::unique("home_box_term"), "term", "Terminal ×", true, false)
                            .on_hover_text("Starts in the agent's own interface — click to start as a chat")
                            .clicked()
                    {
                        self.mode = Some(StartMode::Chat);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let has_text = !self.text.trim().is_empty();
                        let can = repo.is_some()
                            && kind.is_some()
                            && (has_text || mode == StartMode::Terminal);
                        let r = send_button(ui, can).on_hover_text(if can {
                            format!("Start   ↩ · new line ⇧↩ · {}", theme::shortcut("↩"))
                        } else if repo.is_none() {
                            "Open a project first".into()
                        } else if kind.is_none() {
                            "Install an agent CLI first (Claude Code, Codex …)".into()
                        } else {
                            "Type what the agent should do".into()
                        });
                        if can && r.clicked() {
                            submit = true;
                        }
                    });
                });
            });
        let _ = card;
        if focused && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter)) {
            submit = true;
        }
        if let Some(e) = err {
            ui.label(RichText::new(e).size(12.5).color(p.red));
        }
        // another chat works right in this folder now: both would edit the same files
        if let Some((_, title)) = repo
            .as_ref()
            .filter(|_| here)
            .and_then(|r| d.here_busy.iter().find(|(p, _)| *p == r.path))
        {
            ui.label(
                RichText::new(format!(
                    "⚠ “{}” is working right in this folder now — both would edit the same files. Pick “Its own copy” under the branch to keep them apart.",
                    crate::agents::first_line(title, 50)
                ))
                .size(12.0)
                .color(p.orange),
            );
        }
        if let Some(k) = kind.filter(|k| d.signed_out.contains(k)) {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("⚠ {} isn't signed in on this computer.", k.name()))
                        .size(12.0)
                        .color(p.orange),
                );
                if look::link(ui, "Sign in…").clicked() {
                    out.push(HomeEvent::AgentSignIn(k));
                }
            });
        }
        if opts.ideas {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for (k, (label, text)) in super::ideas(d).into_iter().enumerate() {
                    if idea_chip(ui, Id::unique(("home_idea", k)), &label)
                        .on_hover_text(&text)
                        .clicked()
                    {
                        self.fill(&text);
                    }
                }
            });
        }
        let (Some(repo), Some(kind)) = (repo, kind) else {
            return res;
        };
        let has_text = !self.text.trim().is_empty();
        if (submit && (has_text || mode == StartMode::Terminal)) || empty {
            out.push(HomeEvent::Start(Start {
                here: self.here_for(&repo.path),
                repo: repo.path.clone(),
                base,
                prompt: if empty {
                    String::new()
                } else {
                    self.text.trim().to_string()
                },
                kind,
                model: self.model(kind, d),
                mode: if empty { StartMode::Chat } else { mode },
                plan: self.plan && !empty,
            }));
            if !empty {
                self.text.clear();
            }
        }
        res
    }
}

/// A small chip of the chat-style box: icon · text · caret; `on` = tinted (Plan, Terminal).
fn chip(
    ui: &mut egui::Ui,
    id: Id,
    icon: &str,
    text: &str,
    on: bool,
    caret: bool,
) -> egui::Response {
    let p = pal(ui);
    let font = egui::FontId::proportional(12.5);
    let g = (!text.is_empty()).then(|| {
        ui.painter()
            .layout_no_wrap(text.to_string(), font.clone(), egui::Color32::PLACEHOLDER)
    });
    // "" = no icon; a project chip leaves room for its square (painted by the caller)
    let icon_w = if icon.is_empty() && !caret { 0.0 } else { 16.0 };
    let text_w = g.as_ref().map_or(0.0, |g| g.size().x.min(220.0));
    let w = if text.is_empty() {
        28.0
    } else {
        10.0 + icon_w + text_w + if caret { 14.0 } else { 0.0 } + 10.0
    };
    let (rect, _) = ui.allocate_exact_size(vec2(w, 28.0), Sense::hover());
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let fg = if on {
        p.accent
    } else if resp.hovered() {
        p.text_strong
    } else {
        p.subtext
    };
    if on {
        ui.painter().rect(
            rect,
            14.0,
            theme::alpha(p.accent, 0.10),
            Stroke::new(1.0, theme::alpha(p.accent, 0.35)),
            egui::StrokeKind::Inside,
        );
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 14.0, p.hover);
    }
    let cy = rect.center().y;
    if text.is_empty() {
        crate::icons::paint(ui.painter(), icon, rect.center(), 15.0, fg);
        return resp;
    }
    let mut x = rect.left() + 10.0;
    if !icon.is_empty() {
        crate::icons::paint(ui.painter(), icon, pos2(x + 6.0, cy), 13.0, fg);
    }
    x += icon_w;
    if let Some(g) = g {
        let clip = egui::Rect::from_min_max(pos2(x, rect.top()), pos2(x + text_w, rect.bottom()));
        ui.painter()
            .with_clip_rect(clip)
            .galley(pos2(x, cy - g.size().y / 2.0), g, fg);
    }
    if caret {
        theme::paint_caret(ui.painter(), pos2(rect.right() - 14.0, cy), true, p.faint);
    }
    resp
}

/// The round send button (↑).
fn send_button(ui: &mut egui::Ui, enabled: bool) -> egui::Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    let fill = if !enabled {
        p.surface1
    } else if resp.hovered() {
        p.accent_hover
    } else {
        p.accent
    };
    ui.painter().circle_filled(rect.center(), 16.0, fill);
    crate::icons::paint(
        ui.painter(),
        "up",
        rect.center(),
        16.0,
        if enabled { p.on_accent } else { p.faint },
    );
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// A small white pill that fills the box with a starting point.
fn idea_chip(ui: &mut egui::Ui, id: Id, label: &str) -> egui::Response {
    let p = pal(ui);
    let g = ui.painter().layout_job(theme::weighted_job(
        label,
        12.0,
        theme::MEDIUM,
        egui::Color32::PLACEHOLDER,
    ));
    let (rect, _) = ui.allocate_exact_size(vec2(g.size().x + 22.0, 28.0), Sense::hover());
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let hover = resp.hovered();
    ui.painter().rect(
        rect,
        14.0,
        if hover { p.hover } else { p.input },
        Stroke::new(
            1.0,
            if hover {
                look::mix(p.border_strong, p.accent, 0.4)
            } else {
                p.border
            },
        ),
        egui::StrokeKind::Inside,
    );
    ui.painter().galley(
        pos2(rect.left() + 11.0, rect.center().y - g.size().y / 2.0),
        g,
        if hover { p.text_strong } else { p.subtext },
    );
    resp
}
