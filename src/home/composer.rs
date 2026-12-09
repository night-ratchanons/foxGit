//! Home's big box: what to do, in which project, from which branch, with which agent and model,
//! Chat | Terminal, Plan first → Start (⌘↩) opens a new workspace with the agent working on it,
//! or Open empty chat.

use super::{HomeData, HomeEvent, Pickable, Start};
use crate::agents::overview::model_label;
use crate::agents::{AgentKind, StartMode};
use crate::theme::{self, pal};
use eframe::egui;
use egui::{vec2, Color32, RichText, Stroke};
use std::path::PathBuf;

#[derive(Default)]
pub struct Composer {
    pub text: String,
    /// The project picked (None = the current one).
    pub repo: Option<PathBuf>,
    /// The base branch picked for `repo` (None = its current branch).
    pub base: Option<(PathBuf, String)>,
    pub kind: Option<AgentKind>,
    /// The model picked for `kind` (None = the one used last).
    pub model: Option<(AgentKind, String)>,
    pub mode: Option<StartMode>,
    pub plan: bool,
    focus: bool,
}

impl Composer {
    /// Put a starting point in the box (idea chips).
    pub fn fill(&mut self, text: &str) {
        self.text = text.to_string();
        self.focus = true;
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
        let mut submit = false;
        let mut empty = false;
        let frame = egui::Frame::new()
            .fill(p.raised)
            .stroke(Stroke::new(1.0, theme::alpha(p.accent, 0.45)))
            .corner_radius(14.0)
            .inner_margin(egui::Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let r = ui.add(
                    egui::TextEdit::multiline(&mut self.text)
                        .hint_text(
                            "e.g. “Add a Settings page where users can change their password, with tests” · paste a screenshot with ⌘V",
                        )
                        .frame(egui::Frame::new())
                        .margin(egui::Margin::ZERO)
                        .font(egui::FontId::proportional(14.5))
                        .desired_rows(3)
                        .desired_width(f32::INFINITY),
                );
                if self.focus {
                    r.request_focus();
                    self.focus = false;
                }
                if r.has_focus()
                    && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter))
                {
                    submit = true;
                }
                // images: ⌘V / drop / 📷 (copied into the new copy when it starts)
                let take = r.has_focus() || ui.memory(|m| m.focused().is_none());
                if let Some(e) = crate::agents::attach::strip(ui, &mut self.text, None, take) {
                    ui.label(RichText::new(e).small().color(p.red));
                }
                ui.add_space(6.0);
                // one row when there's room, else the buttons go on a row of their own
                if ui.available_width() >= 860.0 {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        self.controls(ui, d, repo.as_ref(), &base, kind, mode);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let r = self.buttons(ui, repo.is_some(), kind.is_some(), mode);
                            submit |= r.0;
                            empty |= r.1;
                        });
                    });
                } else {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        self.controls(ui, d, repo.as_ref(), &base, kind, mode);
                    });
                    ui.add_space(4.0);
                    let w = ui.available_width();
                    let rtl = egui::Layout::right_to_left(egui::Align::Center);
                    ui.allocate_ui_with_layout(vec2(w, 30.0), rtl, |ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        let r = self.buttons(ui, repo.is_some(), kind.is_some(), mode);
                        submit |= r.0;
                        empty |= r.1;
                    });
                }
            });
        // a soft ring around the box
        ui.painter().rect_stroke(
            frame.response.rect.expand(3.0),
            16.0,
            Stroke::new(3.0, theme::alpha(p.accent, 0.07)),
            egui::StrokeKind::Inside,
        );
        let (Some(repo), Some(kind)) = (repo, kind) else {
            return;
        };
        let has_text = !self.text.trim().is_empty();
        if (submit && (has_text || mode == StartMode::Terminal)) || empty {
            out.push(HomeEvent::Start(Start {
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

    /// Project · base branch · agent + model · Chat | Terminal · Plan first.
    fn controls(
        &mut self,
        ui: &mut egui::Ui,
        d: &HomeData<'_>,
        repo: Option<&Pickable>,
        base: &str,
        kind: Option<AgentKind>,
        mode: StartMode,
    ) {
        self.project_pick(ui, d, repo);
        self.base_pick(ui, d, repo, base);
        self.agent_pick(ui, d, kind);
        let mut idx = usize::from(mode == StartMode::Terminal);
        if small_seg(ui, "home_mode", &["Chat", "Terminal"], &mut idx) {
            self.mode = Some(if idx == 1 {
                StartMode::Terminal
            } else {
                StartMode::Chat
            });
        }
        let plan = egui::Button::selectable(
            self.plan,
            RichText::new(if self.plan {
                "☑ Plan first"
            } else {
                "☐ Plan first"
            })
            .small(),
        )
        .min_size(vec2(0.0, 24.0));
        if ui
            .add(plan)
            .on_hover_text("It proposes a plan and waits before changing anything")
            .clicked()
        {
            self.plan = !self.plan;
        }
    }

    /// Start · Open empty chat (right to left). Returns (start, empty chat) clicked.
    fn buttons(
        &mut self,
        ui: &mut egui::Ui,
        has_repo: bool,
        has_agent: bool,
        mode: StartMode,
    ) -> (bool, bool) {
        let p = pal(ui);
        let (mut submit, mut empty) = (false, false);
        let has_text = !self.text.trim().is_empty();
        let ready = has_repo && has_agent;
        let can = ready && (has_text || mode == StartMode::Terminal);
        let label = format!("Start  {}", theme::shortcut("↩"));
        let start = egui::Button::new(RichText::new(label).strong().color(p.on_accent))
            .fill(p.accent)
            .stroke(Stroke::NONE)
            .corner_radius(8.0)
            .min_size(vec2(0.0, 28.0));
        let r = ui.add_enabled(can, start);
        let r = if !ready {
            r.on_disabled_hover_text(if !has_repo {
                "Open a project first"
            } else {
                "Install an agent CLI first (Claude Code, Codex …)"
            })
        } else {
            r.on_disabled_hover_text("Type what the agent should do")
        };
        if r.clicked() {
            submit = true;
        }
        if ui
            .add_enabled(
                ready,
                egui::Button::new(RichText::new("Open empty chat").small())
                    .fill(Color32::TRANSPARENT)
                    .min_size(vec2(0.0, 28.0)),
            )
            .on_hover_text("A new workspace with nothing sent yet — type your first message in it")
            .clicked()
        {
            empty = true;
        }
        (submit, empty)
    }

    fn project_pick(&mut self, ui: &mut egui::Ui, d: &HomeData<'_>, cur: Option<&Pickable>) {
        let p = pal(ui);
        let text = match cur {
            Some(c) => format!("in  {}  ⏷", c.name),
            None => "no project  ⏷".into(),
        };
        let r = pick_button(ui, &text);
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
    }

    fn base_pick(
        &mut self,
        ui: &mut egui::Ui,
        d: &HomeData<'_>,
        repo: Option<&Pickable>,
        base: &str,
    ) {
        let p = pal(ui);
        let r = pick_button(ui, &format!("from  {base}  ⏷"))
            .on_hover_text("The branch the new workspace starts from");
        let Some(repo) = repo else { return };
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(200.0);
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
    }

    fn agent_pick(&mut self, ui: &mut egui::Ui, d: &HomeData<'_>, kind: Option<AgentKind>) {
        let p = pal(ui);
        let text = match kind {
            Some(k) => {
                let m = model_label(k, &self.model(k, d));
                let name = crate::shell::model::short_name(k);
                if m.is_empty() {
                    format!("✨ {name}  ⏷")
                } else {
                    format!("✨ {name} · {m}  ⏷")
                }
            }
            None => "✨ No agent installed  ⏷".into(),
        };
        let r = pick_button(ui, &text).on_hover_text("Agent and model");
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
    }
}

/// A small dropdown-looking button.
fn pick_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let p = pal(ui);
    ui.add(
        egui::Button::new(RichText::new(text).small().color(p.text))
            .fill(p.surface0)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(7.0)
            .min_size(vec2(0.0, 24.0)),
    )
}

/// A compact two- or three-way switch (24 px high).
pub(crate) fn small_seg(
    ui: &mut egui::Ui,
    id: &str,
    options: &[&str],
    selected: &mut usize,
) -> bool {
    let p = pal(ui);
    let mut changed = false;
    ui.push_id(id, |ui| {
        egui::Frame::new()
            .fill(p.surface0)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(7.0)
            .inner_margin(egui::Margin::same(1))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (i, o) in options.iter().enumerate() {
                        let on = *selected == i;
                        let b = egui::Button::new(RichText::new(*o).small().color(if on {
                            p.text_strong
                        } else {
                            p.subtext
                        }))
                        .fill(if on { p.surface2 } else { Color32::TRANSPARENT })
                        .stroke(Stroke::NONE)
                        .corner_radius(6.0)
                        .min_size(vec2(0.0, 22.0));
                        if ui.add(b).clicked() && !on {
                            *selected = i;
                            changed = true;
                        }
                    }
                });
            });
    });
    changed
}
