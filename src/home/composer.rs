//! Home's big box (inside the "Start a task" card) and the New chat page's: what to do, in which
//! project, on its current branch (ticked by default: right in the project's folder) or in its
//! own copy on a new branch from a base, with which agent and model, Chat | Terminal, Plan first
//! → Start (⌘↩) opens a new workspace with the agent working on it, or Open empty chat. Images:
//! ⌘V / drop / the camera button; idea chips fill the box.

use super::{HomeData, HomeEvent, Pickable, Start};
use crate::agents::attach;
use crate::agents::overview::model_label;
use crate::agents::{AgentKind, StartMode};
use crate::look::{self, Kind, Lead};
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
    /// Width of the pickers row last frame (decides whether Open empty chat fits next to it).
    controls_w: f32,
}

/// Width of "Open empty chat" and the gap before it.
const EMPTY_W: f32 = 150.0;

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

    pub fn ui(&mut self, ui: &mut egui::Ui, d: &HomeData<'_>, out: &mut Vec<HomeEvent>) {
        let p = pal(ui);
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
        ui.spacing_mut().item_spacing = vec2(7.0, 8.0);
        // the text box
        let edge = look::mix(p.border_strong, p.accent, 0.18);
        let r = ui.add(
            egui::TextEdit::multiline(&mut self.text)
                .id(Id::unique("home_composer_text"))
                .hint_text(if here {
                    format!(
                        "Describe the work — it runs right in your folder, on {}… (paste a screenshot with {})",
                        head.as_deref().unwrap_or("the current commit"),
                        theme::shortcut("V")
                    )
                } else {
                    format!(
                        "Describe the work — it runs in its own copy of the project, on a new branch… (paste a screenshot with {})",
                        theme::shortcut("V")
                    )
                })
                .frame(
                    egui::Frame::new()
                        .fill(p.input)
                        .stroke(Stroke::new(1.0, edge))
                        .corner_radius(11)
                        .inner_margin(egui::Margin::symmetric(14, 12)),
                )
                .font(egui::FontId::proportional(14.0))
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        );
        if r.has_focus() {
            ui.painter().rect_stroke(
                r.rect,
                11.0,
                Stroke::new(1.5, p.accent),
                egui::StrokeKind::Inside,
            );
            ui.painter().rect_stroke(
                r.rect.expand(3.0),
                14.0,
                Stroke::new(3.0, theme::alpha(p.accent, 0.12)),
                egui::StrokeKind::Inside,
            );
        }
        if self.focus {
            r.request_focus();
            self.focus = false;
        }
        if r.has_focus() && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter)) {
            submit = true;
        }
        // images: ⌘V / drop / the camera button (copied into the new copy when it starts)
        let ctx = ui.ctx().clone();
        let shot = Id::unique("home_composer_shot");
        let take = r.has_focus() || ui.memory(|m| m.focused().is_none());
        let mut err = None;
        if take {
            err = attach::take_images(&ctx, &mut self.text);
        }
        if let Some(e) = attach::poll_shot(&ctx, shot, &mut self.text) {
            err = Some(e);
        }
        let hovering = take && attach::hovering_images(&ctx);
        if !attach::mentions(&self.text).is_empty() || hovering {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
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
        if let Some(e) = err {
            ui.label(RichText::new(e).size(12.5).color(p.red));
        }
        ui.add_space(4.0);
        // the pickers, then Open empty chat at the right when it fits
        let ready = repo.is_some() && kind.is_some();
        let one_row = ui.available_width() >= self.controls_w + EMPTY_W;
        if one_row {
            ui.horizontal(|ui| {
                self.controls(ui, d, repo.as_ref(), &base, kind, mode, shot);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    empty |= empty_button(ui, ready);
                });
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                self.controls(ui, d, repo.as_ref(), &base, kind, mode, shot);
            });
        }
        // another chat works right in this folder now: both would edit the same files
        if let Some((_, title)) = repo
            .as_ref()
            .filter(|_| here)
            .and_then(|r| d.here_busy.iter().find(|(p, _)| *p == r.path))
        {
            ui.label(
                RichText::new(format!(
                    "⚠ “{}” is working right in this folder now — both would edit the same files. Untick Current branch to give this chat its own copy.",
                    crate::agents::first_line(title, 50)
                ))
                .size(12.5)
                .color(p.orange),
            );
        }
        // the agent can't work until it's signed in: say so before it starts
        if let Some(k) = kind.filter(|k| d.signed_out.contains(k)) {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "⚠ {} isn't signed in on this computer — it can't work until it is.",
                        k.name()
                    ))
                    .size(12.5)
                    .color(p.orange),
                );
                if look::link(ui, "Sign in…")
                    .on_hover_text(format!("{}'s own sign-in, in a window", k.name()))
                    .clicked()
                {
                    out.push(HomeEvent::AgentSignIn(k));
                }
            });
        }
        // Start, then idea chips
        ui.horizontal_wrapped(|ui| {
            let has_text = !self.text.trim().is_empty();
            let can = ready && (has_text || mode == StartMode::Terminal);
            let label = format!("Start  {}", theme::shortcut("↩"));
            let r = look::button(ui, "play", &label, Kind::Primary, true, can);
            if !can {
                r.on_hover_text(if repo.is_none() {
                    "Open a project first"
                } else if kind.is_none() {
                    "Install an agent CLI first (Claude Code, Codex …)"
                } else {
                    "Type what the agent should do"
                });
            } else if r.clicked() {
                submit = true;
            }
            if !one_row {
                empty |= empty_button(ui, ready);
            }
            ui.add_space(6.0);
            ui.label(RichText::new("or try").size(12.0).color(p.faint));
            for (k, (label, text)) in super::ideas(d).into_iter().enumerate() {
                if idea_chip(ui, Id::unique(("home_idea", k)), &label)
                    .on_hover_text(&text)
                    .clicked()
                {
                    self.fill(&text);
                }
            }
        });
        let (Some(repo), Some(kind)) = (repo, kind) else {
            return;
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
    }

    /// Project · base branch · agent + model · Chat | Terminal · Plan first · screenshot.
    #[allow(clippy::too_many_arguments)]
    fn controls(
        &mut self,
        ui: &mut egui::Ui,
        d: &HomeData<'_>,
        repo: Option<&Pickable>,
        base: &str,
        kind: Option<AgentKind>,
        mode: StartMode,
        shot: Id,
    ) {
        let gap = ui.spacing().item_spacing.x;
        let mut w = 0.0;
        w += self.project_pick(ui, d, repo).rect.width() + gap;
        if let Some(repo) = repo {
            w += self.here_check(ui, d, repo).rect.width() + gap;
            if !self.here_for(&repo.path) {
                w += self.base_pick(ui, d, repo, base).rect.width() + gap;
            }
        }
        w += self.agent_pick(ui, d, kind).rect.width() + gap;
        let mut idx = usize::from(mode == StartMode::Terminal);
        let before = ui.cursor().left();
        if look::seg(ui, Id::unique("home_mode"), &["Chat", "Terminal"], &mut idx) {
            self.mode = Some(if idx == 1 {
                StartMode::Terminal
            } else {
                StartMode::Chat
            });
        }
        w += (ui.cursor().left() - before).max(120.0);
        let r = look::check(ui, Id::unique("home_plan"), self.plan, "Plan first")
            .on_hover_text("It proposes a plan and waits before changing anything");
        if r.clicked() {
            self.plan = !self.plan;
        }
        w += r.rect.width() + gap;
        if cfg!(target_os = "macos") {
            let busy = attach::shot_busy(ui.ctx(), shot);
            let r = look::button(ui, "camera", "", Kind::Secondary, true, !busy).on_hover_text(
                if busy {
                    "Select an area of the screen…"
                } else {
                    "Take a screenshot of an area of the screen and attach it (⌘V pastes an image too, or drop image files here)"
                },
            );
            if r.clicked() {
                attach::start_shot(ui.ctx(), shot);
            }
            w += r.rect.width() + gap;
        }
        self.controls_w = w;
    }

    fn project_pick(
        &mut self,
        ui: &mut egui::Ui,
        d: &HomeData<'_>,
        cur: Option<&Pickable>,
    ) -> egui::Response {
        let p = pal(ui);
        let id = Id::unique("home_pick_project");
        let r = match cur {
            Some(c) => {
                let initials = crate::nav::model::initials(&c.name);
                let color = crate::nav::model::square_color(c.color);
                look::picker(ui, id, Lead::Square(&initials, color), &c.name)
            }
            None => look::picker(ui, id, Lead::Icon("folder"), "no project"),
        }
        .on_hover_text("The project the new workspace is made from");
        egui::Popup::menu(&r).show(|ui| {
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
        });
        r
    }

    /// ☑ Current branch · main — the agent works right in the project's folder (the default);
    /// unticked, the chat gets its own copy on a new branch (the base picker follows).
    fn here_check(
        &mut self,
        ui: &mut egui::Ui,
        d: &HomeData<'_>,
        repo: &Pickable,
    ) -> egui::Response {
        let here = self.here_for(&repo.path);
        let head = d
            .branches
            .as_ref()
            .map(|(_, h)| h.clone())
            .filter(|h| !h.is_empty());
        let label = match (&head, here) {
            (Some(h), true) => format!("Current branch · {h}"),
            (None, true) => "Current commit".to_string(),
            _ => "Current branch".to_string(),
        };
        let r = look::check(ui, Id::unique("home_here"), here, &label).on_hover_text(if here {
            "Ticked: the agent works right in the project's folder, on its current branch — no copy, no new branch (commit from Git → Changes). Untick to give the chat its own copy on a new branch."
        } else {
            "Unticked: the chat gets its own copy of the project on a new branch — your folder isn't touched; review and merge when it's done. Tick to work right on the current branch."
        });
        if r.clicked() {
            self.copy = if here { Some(repo.path.clone()) } else { None };
        }
        r
    }

    /// "new branch from main ▾": the branch the chat's own copy starts from.
    fn base_pick(
        &mut self,
        ui: &mut egui::Ui,
        d: &HomeData<'_>,
        repo: &Pickable,
        base: &str,
    ) -> egui::Response {
        let p = pal(ui);
        let r = look::picker(
            ui,
            Id::unique("home_pick_base"),
            Lead::Icon("branch"),
            &format!("new branch from {base}"),
        )
        .on_hover_text("The chat's own copy starts on a new branch from this one");
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(240.0);
            ui.label(RichText::new("A new branch from:").small().color(p.faint));
            match &d.branches {
                None => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(12.0));
                        ui.label(RichText::new("Reading branches…").color(p.faint));
                    });
                }
                Some((list, head)) => {
                    egui::ScrollArea::vertical()
                        .max_height(300.0)
                        .show(ui, |ui| {
                            for b in list {
                                let label = if b == head {
                                    format!("{b}   (current)")
                                } else {
                                    b.clone()
                                };
                                if ui.selectable_label(b == base, label).clicked() {
                                    self.base = Some((repo.path.clone(), b.clone()));
                                    ui.close();
                                }
                            }
                        });
                }
            }
        });
        r
    }

    fn agent_pick(
        &mut self,
        ui: &mut egui::Ui,
        d: &HomeData<'_>,
        kind: Option<AgentKind>,
    ) -> egui::Response {
        let p = pal(ui);
        let text = match kind {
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
        let r = look::picker(ui, Id::unique("home_pick_agent"), Lead::Icon("bot"), &text)
            .on_hover_text("Agent and model");
        egui::Popup::menu(&r).show(|ui| {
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
        });
        r
    }
}

/// Open empty chat. Returns true when clicked.
fn empty_button(ui: &mut egui::Ui, ready: bool) -> bool {
    let r = look::button(ui, "", "Open empty chat", Kind::Secondary, true, ready);
    if ready {
        r.on_hover_text("A new workspace with nothing sent yet — type your first message in it")
            .clicked()
    } else {
        r.on_hover_text("Open a project and install an agent CLI first");
        false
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
