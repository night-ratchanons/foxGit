//! The chat header: one row — the title, the status pill (+ Chat | Terminal for a terminal
//! chat) and, on the right, the main button that follows the state ([`model::primary`]) and the
//! ⋯ menu with everything else. The chat's context (branch ← base, model, ClickUp tasks,
//! profile, cost) is a line under the message box ([`context_line`]; under the title while the
//! terminal is the main area).

use super::model::{self, Primary, Tone};
use super::{button, button_parts, button_width, pill, Btn, Cx, Look, Tab};
use crate::agents::overview::{self, classify};
use crate::agents::{instructions_action, AgentKind, Pane, Role, StartMode, Task, TaskAction};
use crate::clickup::work::LinkState;
use crate::theme;
use eframe::egui;
use egui::{vec2, Align, Color32, Layout, RichText};

pub(super) fn show(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look, inspector: bool) {
    let running = t.runner.is_some();
    let group = classify(t.signals());
    let signin = !running && model::sign_in_pending(&t.log).is_some();
    let prim = if signin {
        Primary::SignIn
    } else {
        model::primary(running, group)
    };
    egui::Panel::top("agent_wb_header")
        .frame(egui::Frame::new().fill(lk.bg).inner_margin(egui::Margin {
            left: 16,
            right: 14,
            top: 10,
            bottom: 8,
        }))
        .show(ui, |ui| {
            // what the right side takes
            let mut right_w = button_width(ui, "⋯", Btn::Icon) + 8.0;
            right_w += match prim {
                Primary::Stop => button_width(ui, "■ Stop  Esc", Btn::Stop),
                Primary::Review => button_width(ui, "Review & merge ▾", Btn::Primary) + 14.0,
                Primary::Answer => button_width(ui, "Answer", Btn::Primary),
                Primary::SignIn => button_width(ui, "Sign in…", Btn::Primary),
                Primary::None => 0.0,
            } + 8.0;
            // the inspector is closed: its button says what's in it
            let changed = t.review.count().unwrap_or(t.changes.0);
            let show_label = match changed {
                0 => "⇤".to_string(),
                1 => "1 file changed ⇤".to_string(),
                n => format!("{n} files changed ⇤"),
            };
            let show_btn = if changed > 0 { Btn::Plain } else { Btn::Icon };
            if !inspector {
                right_w += button_width(ui, &show_label, show_btn) + 6.0;
            }
            let terminal_main = t.pane == Pane::Terminal;
            ui.horizontal_top(|ui| {
                let left_w = (ui.available_width() - right_w - 10.0).max(150.0);
                ui.allocate_ui_with_layout(vec2(left_w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(left_w);
                    title_row(ui, t, cx, lk, running, group);
                    if terminal_main {
                        // no message box under the terminal: the context goes here
                        ui.add_space(4.0);
                        context_line(ui, t, lk);
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    more_menu(ui, t, cx, running, inspector);
                    primary(ui, t, cx, lk, prim);
                    if !inspector
                        && button(ui, &show_label, show_btn, true)
                            .on_hover_text(format!(
                                "Show the inspector — Changes, Files, Preview, PR & CI, Steps, Info ({})",
                                theme::shortcut("B")
                            ))
                            .clicked()
                    {
                        if changed > 0 {
                            cx.show(super::Tab::Changes);
                        } else {
                            cx.toggle_inspector = true;
                        }
                    }
                });
            });
        });
}

fn title_row(
    ui: &mut egui::Ui,
    t: &mut Task,
    cx: &mut Cx,
    lk: &Look,
    running: bool,
    group: overview::Group,
) {
    let p = lk.p;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        match &mut t.renaming {
            Some(name) => {
                let r = ui.add(
                    egui::TextEdit::singleline(name)
                        .font(egui::FontId::proportional(15.0))
                        .desired_width((ui.available_width() - 20.0).min(420.0)),
                );
                r.request_focus();
                if r.lost_focus() {
                    let n = name.trim().to_string();
                    if !n.is_empty() && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        t.title = n;
                    }
                    t.renaming = None;
                }
            }
            None => {
                let terminal = t.mode == StartMode::Terminal || t.pane == Pane::Terminal;
                let extra = (cx.group_size > 1) as u8 as f32 * 150.0
                    + (t.x.undo.is_some() && !running) as u8 as f32 * 120.0
                    + 140.0
                    + terminal as u8 as f32 * 150.0;
                let title_w = ui
                    .painter()
                    .layout_no_wrap(
                        t.title.clone(),
                        egui::FontId::proportional(15.0),
                        p.text_strong,
                    )
                    .size()
                    .x;
                let w = (ui.available_width() - extra).max(80.0).min(title_w + 2.0);
                let r = ui
                    .allocate_ui(vec2(w, 22.0), |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&t.title).size(15.0).color(p.text_strong),
                            )
                            .sense(egui::Sense::click())
                            .truncate(),
                        )
                    })
                    .inner;
                if r.on_hover_text(format!("{}\n\nDouble-click to rename", t.title))
                    .double_clicked()
                {
                    t.renaming = Some(t.title.clone());
                }
            }
        }
        status_pill(ui, t, lk, group, running);
        // a terminal chat: its terminal or the chat log
        if t.mode == StartMode::Terminal || t.pane == Pane::Terminal {
            let on = (t.pane == Pane::Terminal) as usize;
            if let Some(k) = super::segmented(ui, &["Chat", "⌨ Terminal"], on, lk) {
                t.pane = if k == 1 { Pane::Terminal } else { Pane::Chat };
            }
        }
        if cx.group_size > 1
            && ui
                .link(
                    RichText::new(format!("1 of {} runs · compare", cx.group_size))
                        .small()
                        .color(p.accent_hover),
                )
                .clicked()
        {
            cx.out.push(TaskAction::Board);
        }
        if let Some(u) = t.x.undo.clone() {
            if !running
                && ui
                    .small_button("↶ Undo restore")
                    .on_hover_text("Put the files back to how they were before the last restore")
                    .clicked()
            {
                t.x.undo = None;
                cx.out.push(TaskAction::Restore {
                    task: t.id,
                    repo: t.repo.clone(),
                    worktree: t.worktree.clone(),
                    head: u.head,
                    snapshot: u.snapshot,
                    note: "The last restore was undone; the files are back to how they were."
                        .into(),
                });
            }
        }
    });
}

/// Colours of a status pill.
fn tone_colors(tone: Tone, lk: &Look) -> (Color32, Color32, Color32) {
    let p = lk.p;
    let tint = |c: Color32| (c, theme::alpha(c, 0.10), theme::alpha(c, 0.38));
    match tone {
        Tone::Working => (p.accent_hover, lk.run_fill, lk.acc_line),
        Tone::Attention => tint(p.yellow),
        Tone::Ready => tint(p.green),
        Tone::Failed => tint(p.red),
        Tone::Done => tint(p.purple),
        Tone::Quiet => (p.subtext, lk.panel, lk.line),
    }
}

/// The status pill: what the chat is doing, with its running time.
fn status_pill(ui: &mut egui::Ui, t: &Task, lk: &Look, group: overview::Group, running: bool) {
    let doing = model::Doing {
        secs: t
            .runner
            .as_ref()
            .and(t.started)
            .map(|s| s.elapsed().as_secs()),
        testing: t.x.testing.is_some(),
        creating: t.creating.is_some(),
    };
    let (text, tone) = if t.runner.is_none() && model::sign_in_pending(&t.log).is_some() {
        ("Not signed in".to_string(), model::Tone::Attention)
    } else {
        model::status(group, t.status, doing)
    };
    let (fg, fill, line) = tone_colors(tone, lk);
    let r = pill(ui, &text, fg, fill, line);
    let why = match &t.x.hook {
        crate::agents::hooks::State::NeedsInput(w) => Some(w.clone()),
        _ => None,
    };
    r.on_hover_text(match (why, running) {
        (Some(w), false) => format!("It asks: {w}"),
        (_, true) => format!("{} is working — Esc stops it", t.kind.name()),
        _ => match group {
            overview::Group::NeedsYou => "It answered — your turn".into(),
            overview::Group::Ready => {
                "Finished with changes: review them, merge or open a pull request".into()
            }
            _ => "No turn running".into(),
        },
    });
}

/// A small clickable text of the context line.
fn ctx_item(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    ui.add(
        egui::Label::new(RichText::new(text).size(12.0).color(color)).sense(egui::Sense::click()),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The chat's context, one quiet line: ⎇ its branch ← the base, the model (click: pick the
/// next message's model), its ClickUp tasks, the profile and what it cost so far.
pub(super) fn context_line(ui: &mut egui::Ui, t: &mut Task, lk: &Look) {
    let p = lk.p;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(12.0, 2.0);
        // ⎇ branch ← base
        let r = ctx_item(
            ui,
            &format!("{} {}", theme::BRANCH, super::super::first_line(&t.branch, 40)),
            p.subtext,
        )
        .on_hover_text(format!(
            "The chat's own branch, in its own copy of the repository:\n{}\n\nClick to copy the branch name",
            t.worktree.display()
        ));
        if r.clicked() {
            ui.ctx().copy_text(t.branch.clone());
        }
        ui.add_space(-8.0);
        ui.label(RichText::new(format!("← {}", t.base)).size(12.0).color(p.faint))
            .on_hover_text(format!("It started from {}; Merge brings the work there", t.base));
        // ✨ model
        let label = overview::model_label(t.kind, &t.model);
        let mut label = if label.is_empty() {
            t.kind.name().to_string()
        } else {
            label
        };
        if !t.x.effort.is_empty() {
            label.push_str(&format!(" · {}", t.x.effort));
        }
        let r = ctx_item(ui, &format!("✨ {label}"), p.subtext).on_hover_text(format!(
            "{} · {} — click to pick the model for the next message",
            t.kind.name(),
            if t.model.is_empty() {
                "its default model"
            } else {
                t.model.as_str()
            }
        ));
        egui::Popup::menu(&r).show(|ui| model_menu(ui, t));
        // how full its context window is (Claude Code)
        context_meter(ui, t, lk);
        // ClickUp tasks
        for (i, l) in t.x.links.iter().take(4).enumerate() {
            let mark = match l.state {
                LinkState::Done => "✔ ",
                LinkState::Working => "● ",
                LinkState::Failed => "✗ ",
                LinkState::Waiting => "",
            };
            let text = if i == 0 {
                format!("{mark}ClickUp {} ↗", l.key)
            } else {
                format!("{mark}{} ↗", l.key)
            };
            let fg = if l.state == LinkState::Failed {
                p.red
            } else {
                p.purple
            };
            let state = match l.state {
                LinkState::Done => "done",
                LinkState::Working => "working on it",
                LinkState::Failed => "the last turn failed",
                LinkState::Waiting => "waiting",
            };
            if ctx_item(ui, &text, fg)
                .on_hover_text(format!("{} — {state}\nOpen the task in ClickUp", l.name))
                .clicked()
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(&l.url));
            }
        }
        if t.x.links.len() > 4 {
            ctx_item(ui, &format!("+{}", t.x.links.len() - 4), p.purple).on_hover_text(
                t.x.links[4..]
                    .iter()
                    .map(|l| format!("{} {}", l.key, l.name))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        if let Some(pr) = &t.profile {
            ui.label(RichText::new(format!("profile {pr}")).size(12.0).color(p.faint))
                .on_hover_text("The agent's account / config folder for this chat");
        }
        // $ cost (hover: tokens)
        let tokens = t.x.tokens;
        let text = if t.cost >= 0.005 {
            Some(format!("${:.2}", t.cost))
        } else if !tokens.is_empty() {
            Some(format!("{} tokens", crate::usage::short(tokens.total())))
        } else {
            None
        };
        if let Some(text) = text {
            let r = ctx_item(ui, &text, p.faint).on_hover_ui(|ui| t.usage_tip(ui));
            if r.clicked() {
                crate::usage::request_open();
            }
        }
    });
}

/// The models of the chat's agent, and any other id.
pub(super) fn model_menu(ui: &mut egui::Ui, t: &mut Task) {
    ui.set_min_width(220.0);
    for (v, label) in crate::prompts::models(t.kind) {
        if ui
            .add(egui::Button::selectable(t.model == *v, *label))
            .clicked()
        {
            t.model = v.to_string();
            ui.close();
        }
    }
    ui.separator();
    ui.label(RichText::new("Other model id:").small().weak());
    ui.text_edit_singleline(&mut t.model);
    // effort, for the agents that take one
    let efforts = crate::agents::clis::efforts(t.kind);
    if !efforts.is_empty() {
        ui.separator();
        ui.label(RichText::new("Effort (next messages):").small().weak());
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(egui::Button::selectable(t.x.effort.is_empty(), "Default"))
                .clicked()
            {
                t.x.effort.clear();
            }
            for e in efforts {
                if ui
                    .add(egui::Button::selectable(t.x.effort == *e, *e))
                    .on_hover_text("More effort: it thinks longer and costs more")
                    .clicked()
                {
                    t.x.effort = e.to_string();
                }
            }
        });
    }
}

/// "◔ 34%" — how much of the model's context window the conversation fills (Claude Code tells
/// after every call; the window comes with each turn's result). A click: Compact now, What fills
/// it (`/context`).
fn context_meter(ui: &mut egui::Ui, t: &mut Task, lk: &Look) {
    let p = lk.p;
    let (used, window) = t.x.context;
    if used == 0 {
        return;
    }
    let window = if window == 0 { 200_000 } else { window };
    let frac = (used as f32 / window as f32).clamp(0.0, 1.0);
    let color = if frac >= 0.85 {
        p.red
    } else if frac >= 0.6 {
        p.yellow
    } else {
        p.faint
    };
    let text = format!("{}%", (frac * 100.0).round() as u32);
    let g =
        ui.painter()
            .layout_no_wrap(text, egui::FontId::proportional(12.0), Color32::PLACEHOLDER);
    let (rect, r) = ui.allocate_exact_size(vec2(g.size().x + 18.0, 18.0), egui::Sense::click());
    let c = egui::pos2(rect.left() + 7.0, rect.center().y);
    ring(ui.painter(), c, 5.5, frac, color, lk.line);
    ui.painter().galley(
        egui::pos2(rect.left() + 16.0, rect.center().y - g.size().y / 2.0),
        g,
        color,
    );
    let k = |n: u64| crate::usage::short(n);
    let r = r
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!(
            "Context: {} of {} tokens in use — long chats get vaguer as it fills; Compact shortens what came before\n\nClick for Compact now / What fills it",
            k(used),
            k(window)
        ));
    let running = t.runner.is_some();
    egui::Popup::menu(&r).show(|ui| {
        ui.set_min_width(240.0);
        ui.label(
            RichText::new(format!("{} of {} tokens in use", k(used), k(window)))
                .small()
                .weak(),
        );
        let ctx = ui.ctx().clone();
        if ui
            .add_enabled(!running, egui::Button::new("Compact now"))
            .on_hover_text("Summarize the conversation so far, so there's room again (/compact)")
            .on_disabled_hover_text("Once this turn is done")
            .clicked()
        {
            t.say_via("/compact".into(), "compact".into(), &ctx);
            ui.close();
        }
        if ui
            .add_enabled(!running, egui::Button::new("What fills it"))
            .on_hover_text("The agent lists what takes the room (/context)")
            .on_disabled_hover_text("Once this turn is done")
            .clicked()
        {
            t.say_via("/context".into(), "context".into(), &ctx);
            ui.close();
        }
    });
}

/// A ring with `frac` of it drawn (from 12 o'clock, clockwise).
fn ring(painter: &egui::Painter, c: egui::Pos2, r: f32, frac: f32, color: Color32, bg: Color32) {
    painter.circle_stroke(c, r, egui::Stroke::new(2.0, bg));
    if frac <= 0.0 {
        return;
    }
    let n = (frac * 40.0).ceil().max(2.0) as usize;
    let pts: Vec<egui::Pos2> = (0..=n)
        .map(|i| {
            let a =
                -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * frac * i as f32 / n as f32;
            egui::pos2(c.x + r * a.cos(), c.y + r * a.sin())
        })
        .collect();
    painter.add(egui::Shape::line(pts, egui::Stroke::new(2.0, color)));
}

fn primary(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look, prim: Primary) {
    match prim {
        Primary::Stop => {
            let r = button_parts(
                ui,
                &[
                    ("■ Stop", lk.stop_text),
                    ("  Esc", lk.stop_text.gamma_multiply(0.6)),
                ],
                Btn::Stop,
                true,
            )
            .on_hover_text("Stop the agent (the messages you queued are dropped)");
            if r.clicked() {
                t.stop();
                t.queue.clear();
            }
        }
        Primary::Review => {
            let label = if t.x.push_to.is_some() {
                "Review & push"
            } else if t.x.here {
                // right in your folder: nothing to merge, commit it from Git → Changes
                "Review changes"
            } else {
                "Review & merge"
            };
            let (main, more) = super::split_button(ui, label, t.worktree_ready);
            if main
                .on_hover_text("Look through the changes in the inspector")
                .clicked()
            {
                cx.show(Tab::Changes);
            }
            let more = more.on_hover_text("Merge, push, open, discard");
            egui::Popup::menu(&more).show(|ui| merge_menu(ui, t, cx, true));
        }
        Primary::SignIn => {
            if button(ui, "Sign in…", Btn::Primary, true)
                .on_hover_text(format!(
                    "{} isn't signed in — sign in, and your message goes again",
                    t.kind.name()
                ))
                .clicked()
            {
                cx.signin = Some(super::SignInAct::Open);
            }
        }
        Primary::Answer => {
            if button(ui, "Answer", Btn::Primary, true)
                .on_hover_text("It waits for you — reply")
                .clicked()
            {
                if t.mode == StartMode::Terminal {
                    t.pane = Pane::Terminal;
                } else {
                    t.pane = Pane::Chat;
                    t.x.wb.focus_input = true;
                }
            }
        }
        Primary::None => {}
    }
}

/// Merge / push / open / discard — the header's Review ▾ and the inspector footer's ▾.
pub(super) fn merge_menu(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, with_merge: bool) {
    ui.set_min_width(230.0);
    let running = t.runner.is_some();
    let (files, commits) = t.changes;
    let has_work = t.worktree_ready && files + commits > 0;
    let can = !running && has_work && t.status != crate::agents::Status::Merged;
    if let Some(target) = t.x.push_to.clone() {
        if ui
            .add_enabled(
                !running && has_work,
                egui::Button::new(format!("⬆ {}", target.label())),
            )
            .on_hover_text(format!(
                "Commit the agent's work and push it onto {}/{}",
                target.remote, target.branch
            ))
            .clicked()
        {
            cx.out.push(t.push_to_action(target));
            ui.close();
        }
    } else {
        if with_merge
            && !t.x.here
            && ui
                .add_enabled(can, egui::Button::new(format!("Merge into {}", t.base)))
                .on_hover_text("Commit the agent's changes on its branch, then merge the branch")
                .clicked()
        {
            cx.out.push(t.merge_action(false));
            ui.close();
        }
        if !t.x.here
            && ui
                .add_enabled(can, egui::Button::new("Squash into staged changes"))
                .on_hover_text(format!(
                    "Bring the changes into {} as staged changes, without a merge commit",
                    t.base
                ))
                .clicked()
        {
            cx.out.push(t.merge_action(true));
            ui.close();
        }
        if with_merge {
            let push = t.push_action();
            if ui
                .add_enabled(
                    !running && has_work && push.is_some(),
                    egui::Button::new("Push & PR"),
                )
                .on_hover_text("Commit the agent's work, push its branch and open a pull request")
                .on_disabled_hover_text("Add a remote to this repository first")
                .clicked()
            {
                if let Some(a) = push {
                    cx.out.push(a);
                }
                ui.close();
            }
        }
    }
    ui.separator();
    if ui
        .add_enabled(t.worktree_ready, egui::Button::new("Open as tab"))
        .on_hover_text(
            "Open the agent's copy as a repository tab — stage, discard or edit like any repository",
        )
        .clicked()
    {
        cx.out.push(TaskAction::Review(t.worktree.clone()));
        ui.close();
    }
    if ui
        .add_enabled(!running && t.worktree_ready, egui::Button::new("Discard…"))
        .on_hover_text("Delete the agent's copy and its branch")
        .clicked()
    {
        cx.out.push(TaskAction::Discard {
            task: t.id,
            repo: t.repo.clone(),
            worktree: t.worktree.clone(),
            branch: t.branch.clone(),
        });
        ui.close();
    }
}

fn more_menu(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, running: bool, inspector: bool) {
    let ctx = ui.ctx().clone();
    let more = button(ui, "⋯", Btn::Icon, true).on_hover_text("More");
    let ready = t.worktree_ready;
    egui::Popup::menu(&more).show(|ui| {
        ui.set_min_width(250.0);
        if ui.button("Rename").clicked() {
            t.renaming = Some(t.title.clone());
            ui.close();
        }
        if ui
            .add_enabled(ready && !running, egui::Button::new("Fork chat"))
            .on_hover_text("A new chat from this one's files right now (and, with Claude Code, its conversation) — try another direction without losing this one")
            .clicked()
        {
            cx.fork = true;
            ui.close();
        }
        // the latest answer: copy it, quote part of it, or run its plan's steps as parallel
        // agents (read only while the menu is open)
        let answer = t.log.iter().rposition(|l| l.role == Role::Agent);
        if let Some(i) = answer {
            if ui
                .button("Copy the latest answer")
                .on_hover_text(format!("As Markdown — or select text in the chat and press {}", crate::theme::shortcut("C")))
                .clicked()
            {
                ctx.copy_text(t.log[i].text.clone());
                ui.close();
            }
            if ui
                .button("Quote from the latest answer…")
                .on_hover_text(format!(
                    "Pick part of it to put in your message — or select text in the chat and press {}",
                    crate::theme::shortcut("L")
                ))
                .clicked()
            {
                t.x.wb.quote = Some(super::quote::Quote::answer(t.kind.name(), &t.log[i].text));
                ui.close();
            }
        }
        let steps = answer
            .map(|i| crate::agents::plan_steps(&t.log[i].text))
            .unwrap_or_default();
        if steps.len() >= 2
            && ui
                .add_enabled(
                    !running,
                    egui::Button::new(format!("Run the plan's {} steps as parallel agents", steps.len())),
                )
                .on_hover_text(
                    "One chat per step of the latest answer, each in its own copy — compare and merge them on the board",
                )
                .clicked()
        {
            cx.fan = Some(steps);
            ui.close();
        }
        ui.menu_button("Review with…", |ui| {
            for k in AgentKind::all() {
                if ui
                    .add_enabled(k.find().is_some(), egui::Button::new(k.name()))
                    .clicked()
                {
                    match t.start_review(k, &ctx) {
                        Ok(()) => cx.show(Tab::Changes),
                        Err(e) => cx.notify(e),
                    }
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text("A second agent reads the changes and lists real problems (it doesn't edit anything)");
        ui.menu_button("Retry with another agent", |ui| {
            for k in AgentKind::all() {
                if ui.button(k.name()).clicked() {
                    let first = t
                        .log
                        .iter()
                        .find(|l| l.role == Role::You)
                        .map(|l| l.text.clone())
                        .unwrap_or_default();
                    cx.retry = Some((t.repo.clone(), t.base.clone(), first, k));
                    ui.close();
                }
            }
        });
        ui.separator();
        if !t.x.here
            && ui
            .add_enabled(ready && !running, egui::Button::new(format!("Update from {}", t.base)))
            .on_hover_text(format!("Merge {}'s new commits into the agent's copy", t.base))
            .clicked()
        {
            cx.out.push(TaskAction::Sync {
                repo: t.repo.clone(),
                worktree: t.worktree.clone(),
                base: t.base.clone(),
            });
            ui.close();
        }
        if ui.add_enabled(ready, egui::Button::new("Run tests")).clicked() {
            if let Err(e) = t.run_tests(&ctx) {
                cx.notify(e);
            }
            ui.close();
        }
        let resume = t.kind.can_resume() && t.session.is_some();
        let label = if resume {
            format!("Continue in {} (terminal)", t.kind.name())
        } else {
            format!("Start {} in the terminal", t.kind.name())
        };
        if ui
            .add_enabled(ready && !running && t.exe().is_some(), egui::Button::new(label))
            .on_hover_text("The agent's own full-screen interface, in its copy of the repository")
            .clicked()
        {
            if let Err(e) = t.open_agent_terminal(&ctx, None) {
                cx.notify(e);
            }
            ui.close();
        }
        ui.separator();
        let editor = crate::desktop::editor();
        let label = match &editor {
            Some((name, _)) => format!("Open in {name}"),
            None => "Open in editor".to_string(),
        };
        if ui
            .add_enabled(ready, egui::Button::new(label))
            .on_hover_text("Open the agent's copy of the repository in your code editor")
            .clicked()
        {
            if let Err(e) = crate::desktop::open_in_editor(&t.worktree, None, None) {
                cx.notify(e);
            }
            ui.close();
        }
        if ui.add_enabled(ready, egui::Button::new("Open in Terminal app")).clicked() {
            if let Err(e) = crate::desktop::open_terminal_app(&t.worktree) {
                cx.notify(e);
            }
            ui.close();
        }
        if ui.add_enabled(ready, egui::Button::new("Show in file manager")).clicked() {
            crate::tabs::reveal_in_file_manager(&t.worktree);
            ui.close();
        }
        if ui.button("Copy folder path").clicked() {
            ui.ctx().copy_text(t.worktree.display().to_string());
            ui.close();
        }
        ui.separator();
        if ui
            .button("Workspace setup…")
            .on_hover_text("Files to copy, install, run and test commands for every agent copy")
            .clicked()
        {
            cx.workspace_for = Some(t.repo.clone());
            ui.close();
        }
        if ui
            .button("Agent instructions (CLAUDE.md)…")
            .on_hover_text("CLAUDE.md / AGENTS.md — what every agent should know about this project")
            .clicked()
        {
            cx.out.push(instructions_action(&t.repo));
            ui.close();
        }
        ui.separator();
        let label = if inspector {
            "Hide the inspector"
        } else {
            "Show the inspector"
        };
        if ui
            .add(egui::Button::new(label).shortcut_text(theme::shortcut("B")))
            .clicked()
        {
            cx.toggle_inspector = true;
            ui.close();
        }
    });
}
