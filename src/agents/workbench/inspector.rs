//! The inspector on the right of a chat: tabs Changes (the diff since the base, comments to the
//! agent; the file it's editing right now marked "● editing"), Files (the copy's files),
//! Steps (the full steps editor) and Info (branch, copy, agent, tokens, ClickUp, checkpoints);
//! under them the chat's terminals (▶ Run app, shells, the agent's own interface); in the
//! footer "n files · ahead m", Push & PR and Merge into <base> ▾.

use super::{button, button_width, Btn, Cx, Look, Prefs, Tab};
use crate::agent_review::ReviewAction;
use crate::agents::{steps, workspace, AgentKind, Role, StartMode, Status, Task};
use crate::theme;
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Margin, RichText, Sense, Stroke};

pub(super) fn show(
    ui: &mut egui::Ui,
    t: &mut Task,
    cx: &mut Cx,
    lk: &Look,
    pr: &mut Prefs,
    with_term: bool,
    running: bool,
) {
    tab_strip(ui, t, cx, lk, pr);
    footer(ui, t, cx, lk);
    if with_term && t.mode == StartMode::Chat {
        terminal(ui, t, cx, lk, pr, running);
    }
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(lk.bg))
        .show(ui, |ui| match pr.tab {
            Tab::Changes => changes(ui, t, cx, lk, running),
            Tab::Files => files(ui, t, cx, running),
            Tab::Preview => super::preview::show(ui, t, cx, lk),
            Tab::Pr => super::prci::show(ui, t, cx, lk),
            Tab::Steps => {
                egui::ScrollArea::vertical()
                    .id_salt(("agent_wb_steps", t.id))
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(Margin::symmetric(12, 10))
                            .show(ui, |ui| steps::body(ui, t));
                    });
            }
            Tab::Info => info(ui, t, cx, lk, running),
        });
}

// ---------------------------------------------------------------------------
// Tab strip
// ---------------------------------------------------------------------------

fn tab_strip(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look, pr: &mut Prefs) {
    let p = lk.p;
    egui::Panel::top(("agent_wb_itabs", t.id))
        .frame(egui::Frame::new().fill(lk.panel).inner_margin(Margin {
            left: 8,
            right: 8,
            top: 7,
            bottom: 0,
        }))
        .show_separator_line(false)
        .show(ui, |ui| {
            let changes = t.review.count().unwrap_or(t.changes.0);
            let todo = t.x.steps.todo.len();
            let tabs = [
                (Tab::Changes, "Changes", changes),
                (Tab::Files, "Files", 0),
                (Tab::Preview, "Preview", 0),
                (Tab::Pr, "PR & CI", 0),
                (Tab::Steps, "Steps", todo),
                (Tab::Info, "Info", 0),
            ];
            let row = ui
                .horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let mut active = None;
                    for (i, (tab, name, n)) in tabs.iter().enumerate() {
                        let on = pr.tab == *tab;
                        let font = FontId::proportional(12.0);
                        let g = ui.painter().layout_no_wrap(
                            name.to_string(),
                            font,
                            Color32::PLACEHOLDER,
                        );
                        let badge = (*n > 0).then(|| {
                            ui.painter().layout_no_wrap(
                                n.to_string(),
                                FontId::proportional(10.0),
                                p.subtext,
                            )
                        });
                        let bw = badge.as_ref().map_or(0.0, |b| b.size().x + 10.0 + 5.0);
                        let (rect, r) = ui.allocate_exact_size(
                            vec2(g.size().x + 16.0 + bw, 27.0),
                            Sense::click(),
                        );
                        let painter = ui.painter();
                        if on {
                            let rr = rect.expand2(vec2(0.0, 0.5)).translate(vec2(0.0, 0.5));
                            painter.rect_filled(
                                rr,
                                egui::CornerRadius {
                                    nw: 7,
                                    ne: 7,
                                    sw: 0,
                                    se: 0,
                                },
                                lk.bg,
                            );
                            let s = Stroke::new(1.0, lk.line);
                            painter.line_segment(
                                [rr.left_bottom(), pos2(rr.left(), rr.top() + 6.0)],
                                s,
                            );
                            painter.line_segment(
                                [rr.right_bottom(), pos2(rr.right(), rr.top() + 6.0)],
                                s,
                            );
                            painter.line_segment(
                                [
                                    pos2(rr.left() + 6.0, rr.top()),
                                    pos2(rr.right() - 6.0, rr.top()),
                                ],
                                s,
                            );
                            painter.add(egui::Shape::Path(egui::epaint::PathShape::line(
                                arc(pos2(rr.left() + 7.0, rr.top() + 7.0), 7.0, 180.0, 270.0),
                                s,
                            )));
                            painter.add(egui::Shape::Path(egui::epaint::PathShape::line(
                                arc(pos2(rr.right() - 7.0, rr.top() + 7.0), 7.0, 270.0, 360.0),
                                s,
                            )));
                            active = Some(rect);
                        } else if r.hovered() {
                            painter.rect_filled(rect.shrink2(vec2(0.0, 2.0)), 6.0, lk.raised);
                        }
                        let c = if on { p.text_strong } else { p.subtext };
                        let gx = rect.left() + 8.0;
                        let gw = g.size().x;
                        painter.galley(pos2(gx, rect.center().y - g.size().y / 2.0), g, c);
                        if let Some(b) = badge {
                            let br = egui::Rect::from_min_size(
                                pos2(gx + gw + 5.0, rect.center().y - 7.5),
                                vec2(b.size().x + 10.0, 15.0),
                            );
                            painter.rect_filled(br, 6.0, lk.raised2);
                            painter.galley(
                                pos2(br.left() + 5.0, br.center().y - b.size().y / 2.0),
                                b,
                                p.subtext,
                            );
                        }
                        let keys = format!("{}⌥{}", theme::shortcut(""), i + 1);
                        if r.on_hover_text(keys).clicked() && !on {
                            cx.show(*tab);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if button(ui, "⇥", Btn::Icon, true)
                            .on_hover_text(format!("Hide the inspector ({})", theme::shortcut("B")))
                            .clicked()
                        {
                            cx.toggle_inspector = true;
                        }
                    });
                    active
                })
                .inner;
            // the line under the strip, open under the active tab
            let strip = ui.min_rect();
            let y = strip.bottom() - 0.5;
            let s = Stroke::new(1.0, lk.line);
            let full = ui.max_rect();
            let (l, r) = (full.left() - 8.0, full.right() + 8.0);
            match row {
                Some(a) => {
                    ui.painter()
                        .line_segment([pos2(l, y), pos2(a.left(), y)], s);
                    ui.painter()
                        .line_segment([pos2(a.right(), y), pos2(r, y)], s);
                }
                None => {
                    ui.painter().line_segment([pos2(l, y), pos2(r, y)], s);
                }
            }
        });
}

/// Points on a circle arc (degrees, 0 = right, clockwise on screen).
fn arc(c: egui::Pos2, r: f32, from: f32, to: f32) -> Vec<egui::Pos2> {
    (0..=6)
        .map(|i| {
            let a = (from + (to - from) * i as f32 / 6.0).to_radians();
            pos2(c.x + r * a.cos(), c.y + r * a.sin())
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Changes
// ---------------------------------------------------------------------------

fn changes(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look, running: bool) {
    let p = lk.p;
    let ctx = ui.ctx().clone();
    // a second agent's review of these changes
    let reviewing = t.x.reviewer.is_some();
    if reviewing || !t.x.review_text.is_empty() {
        let rk = t.x.review_kind.unwrap_or(AgentKind::Claude);
        egui::Frame::new()
            .inner_margin(Margin {
                left: 10,
                right: 10,
                top: 8,
                bottom: 0,
            })
            .show(ui, |ui| {
                egui::Frame::new()
                    .fill(lk.panel)
                    .stroke(Stroke::new(1.0, theme::alpha(p.purple, 0.5)))
                    .corner_radius(8.0)
                    .inner_margin(Margin::same(9))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("🔍 Review by {}", rk.name()))
                                    .color(p.purple),
                            );
                            if reviewing {
                                ui.add(egui::Spinner::new().size(12.0));
                                let secs = t
                                    .x
                                    .review_busy_since
                                    .map(|s| s.elapsed().as_secs())
                                    .unwrap_or(0);
                                ui.label(
                                    RichText::new(format!("reading… {secs}s"))
                                        .small()
                                        .color(p.faint),
                                );
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if !reviewing && ui.small_button("Dismiss").clicked() {
                                    t.x.review_text.clear();
                                }
                                let lgtm = t.x.review_text.trim().eq_ignore_ascii_case("LGTM");
                                if !reviewing
                                    && !lgtm
                                    && !t.x.review_text.trim().is_empty()
                                    && ui
                                        .small_button(format!("Send to {}", t.kind.name()))
                                        .on_hover_text("Ask the agent to fix what the reviewer found")
                                        .clicked()
                                {
                                    let msg = format!(
                                        "A reviewer ({}) looked at your changes and found these issues. Fix the real ones and tell me which you skipped and why:\n\n{}",
                                        rk.name(),
                                        t.x.review_text
                                    );
                                    t.x.review_text.clear();
                                    t.say_via(msg, format!("from the reviewer ({})", rk.name()), &ctx);
                                }
                            });
                        });
                        if t.x.review_text.trim().eq_ignore_ascii_case("LGTM") {
                            ui.label(RichText::new("✔ LGTM — nothing worth fixing").color(p.green));
                        } else if !t.x.review_text.is_empty() {
                            egui::ScrollArea::vertical()
                                .id_salt("agent_review_text")
                                .max_height(180.0)
                                .show(ui, |ui| crate::markdown::show(ui, &t.x.review_text));
                        }
                    });
            });
    }
    let (wt, base, ready) = (t.worktree.clone(), t.review_base(), t.worktree_ready);
    let editing = t.editing_now();
    for a in t
        .review
        .ui(ui, &wt, &base, ready, running, editing.as_deref())
    {
        match a {
            ReviewAction::Send(msg) => t.say(msg, &ctx),
            ReviewAction::Quote(snippet) => {
                super::quote::append(&mut t.input, &snippet);
                t.x.wb.focus_input = true;
            }
            ReviewAction::Open(path, line) => {
                if let Err(e) = crate::desktop::open_in_editor(
                    &wt,
                    Some(&wt.join(path)),
                    line.map(|l| l as usize),
                ) {
                    cx.notify(e);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

fn files(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, running: bool) {
    egui::Frame::new()
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            t.x.files.live_tab = true;
            match t.x.files.ui(ui, &t.worktree, t.worktree_ready, running) {
                Some(crate::agents::files::FilesAction::Preview(path)) => {
                    cx.preview_file = Some(path);
                }
                Some(crate::agents::files::FilesAction::Mention(path)) => {
                    if !t.x.wb.attached.contains(&path) {
                        t.x.wb.attached.push(path);
                    }
                    t.x.wb.focus_input = true;
                    t.pane = crate::agents::Pane::Chat;
                }
                Some(crate::agents::files::FilesAction::Notify(e)) => cx.notify(e),
                Some(crate::agents::files::FilesAction::Saved(_)) => {
                    // edited by hand: the Changes tab reads the copy again
                    t.refresh_changes();
                    t.review.invalidate();
                }
                None => {}
            }
        });
}

// ---------------------------------------------------------------------------
// Info
// ---------------------------------------------------------------------------

fn info(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look, running: bool) {
    let p = lk.p;
    egui::ScrollArea::vertical()
        .id_salt(("agent_wb_info", t.id))
        .auto_shrink(false)
        .show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let key = |ui: &mut egui::Ui, k: &str| {
                        ui.label(RichText::new(k).size(11.5).color(p.faint));
                    };
                    egui::Grid::new(("agent_wb_info_grid", t.id))
                        .num_columns(2)
                        .spacing([14.0, 6.0])
                        .show(ui, |ui| {
                            key(ui, "Branch");
                            if ui
                                .link(RichText::new(&t.branch).monospace().size(11.5))
                                .on_hover_text("Click to copy")
                                .clicked()
                            {
                                ui.ctx().copy_text(t.branch.clone());
                            }
                            ui.end_row();
                            key(ui, "From");
                            ui.label(RichText::new(&t.base).monospace().size(11.5));
                            ui.end_row();
                            if let Some(target) = &t.x.push_to {
                                key(ui, "Pushes to");
                                ui.label(format!("{}/{}", target.remote, target.branch));
                                ui.end_row();
                            }
                            key(ui, "Its copy");
                            let path = t.worktree.display().to_string();
                            if ui
                                .add(
                                    egui::Label::new(RichText::new(&path).monospace().size(11.0))
                                        .wrap()
                                        .sense(Sense::click()),
                                )
                                .on_hover_text("Click to copy the folder path")
                                .clicked()
                            {
                                ui.ctx().copy_text(path);
                            }
                            ui.end_row();
                            key(ui, "Agent");
                            let mut who = t.kind.name().to_string();
                            if t.mode == StartMode::Terminal {
                                who.push_str(" · in the terminal");
                            }
                            ui.label(who);
                            ui.end_row();
                            key(ui, "Model");
                            let m = crate::agents::overview::model_label(t.kind, &t.model);
                            ui.label(if m.is_empty() { "its default".to_string() } else { m });
                            ui.end_row();
                            key(ui, "Profile");
                            ui.label(t.profile.clone().unwrap_or_else(|| "default".into()));
                            ui.end_row();
                            let tk = t.x.tokens;
                            key(ui, "Tokens");
                            ui.label(if tk.is_empty() {
                                "—".to_string()
                            } else {
                                format!(
                                    "{} in · {} out · {} cached",
                                    crate::usage::short(tk.input),
                                    crate::usage::short(tk.output),
                                    crate::usage::short(tk.cache_read + tk.cache_write)
                                )
                            });
                            ui.end_row();
                            key(ui, "Cost");
                            ui.label(if t.cost > 0.0 {
                                format!("≈ ${:.2} at API prices", t.cost)
                            } else {
                                "—".into()
                            });
                            ui.end_row();
                            if !t.x.run_cmd.trim().is_empty() {
                                key(ui, "Port");
                                ui.label(format!("$FOXGIT_PORT = {}", workspace::port_for(t.id)));
                                ui.end_row();
                            }
                        });
                    if !t.x.links.is_empty() {
                        ui.add_space(10.0);
                        ui.label(RichText::new("ClickUp").size(11.5).color(p.faint));
                        for l in &t.x.links {
                            let r = ui.link(
                                RichText::new(format!("{} — {} ↗", l.key, l.name)).color(p.purple),
                            );
                            if r.clicked() {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(&l.url));
                            }
                        }
                    }
                    ui.add_space(10.0);
                    ui.label(RichText::new("Checkpoints").size(11.5).color(p.faint));
                    if t.x.checkpoints.is_empty() {
                        ui.label(
                            RichText::new("One is taken before every message you send.")
                                .small()
                                .color(p.faint),
                        );
                    }
                    for (k, c) in t.x.checkpoints.iter().enumerate().rev() {
                        let msg = t
                            .log
                            .get(c.log_len)
                            .filter(|l| l.role == Role::You)
                            .map(|l| super::super::first_line(&l.text, 48))
                            .unwrap_or_else(|| "an earlier message".into());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("↶").color(p.faint));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("before “{msg}”")).size(12.0),
                                )
                                .truncate(),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if !t.x.here
                                    && ui
                                    .add_enabled(!running, egui::Button::new("Restore").small())
                                    .on_hover_text("Put the agent's copy back to how it was then (asks first)")
                                    .clicked()
                                {
                                    cx.restore = Some(k);
                                }
                            });
                        });
                    }
                });
        });
}

// ---------------------------------------------------------------------------
// Terminal
// ---------------------------------------------------------------------------

fn terminal(
    ui: &mut egui::Ui,
    t: &mut Task,
    cx: &mut Cx,
    lk: &Look,
    pr: &mut Prefs,
    running: bool,
) {
    let p = lk.p;
    let ctx = ui.ctx().clone();
    let run_cmd = t.x.run_cmd.clone();
    let can_agent = t.worktree_ready && !running && t.exe_ok();
    let resume = t.kind.can_resume() && t.session.is_some();
    let agent_label = if resume {
        format!("Continue in {}", t.kind.name())
    } else {
        format!("Start {} here", t.kind.name())
    };
    let ready = t.worktree_ready;
    let port = workspace::port_for(t.id);
    use std::cell::Cell;
    let (w_app, w_shell, w_agent, w_main, w_toggle) = (
        Cell::new(false),
        Cell::new(false),
        Cell::new(false),
        Cell::new(false),
        Cell::new(false),
    );
    let w_quote = Cell::new(false);
    let has_term = !t.run.is_empty();
    // the buttons on the right of the terminal strip (right to left)
    let extra = |ui: &mut egui::Ui, open: bool| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let caret = if open { "▾" } else { "▴" };
        if button(ui, caret, Btn::Icon, true)
            .on_hover_text(if open {
                "Fold the terminal"
            } else {
                "Show the terminal"
            })
            .clicked()
        {
            w_toggle.set(true);
        }
        if open
            && button(ui, "⤢", Btn::Icon, true)
                .on_hover_text("Show the terminal in place of the chat")
                .clicked()
        {
            w_main.set(true);
        }
        let more = button(ui, "⋯", Btn::Icon, true).on_hover_text("More");
        egui::Popup::menu(&more).show(|ui| {
            ui.set_min_width(220.0);
            if ui
                .add_enabled(can_agent, egui::Button::new(&agent_label))
                .on_hover_text(
                    "The agent's own full-screen interface, in its copy of the repository",
                )
                .on_disabled_hover_text("Wait until the chat run finishes (or stop it)")
                .clicked()
            {
                w_agent.set(true);
                ui.close();
            }
            if ui
                .add_enabled(ready, egui::Button::new("New shell"))
                .clicked()
            {
                w_shell.set(true);
                ui.close();
            }
            if ui
                .add_enabled(has_term, egui::Button::new("Add terminal text to chat…"))
                .on_hover_text("Pick part of what the terminal shows and put it in the message")
                .clicked()
            {
                w_quote.set(true);
                ui.close();
            }
        });
        ui.add_space(4.0);
        if link(ui, "▶ Run app", ready && !run_cmd.trim().is_empty(), p)
            .on_hover_text(format!(
                "{run_cmd}\n(port for this chat: $FOXGIT_PORT = {port})"
            ))
            .on_disabled_hover_text("Set the run command in ⋯ → Workspace setup")
            .clicked()
        {
            w_app.set(true);
        }
    };
    let empty = t.run.is_empty();
    if w_quote.get() {
        if let Some(text) = t.run.active_contents() {
            t.x.wb.quote = Some(super::quote::Quote::terminal(t.kind.name(), &text));
        }
    }
    if empty || !pr.term_open {
        // one row: what runs, and how to start something
        let alive = t.run.alive();
        egui::Panel::bottom(("agent_wb_iterm_row", t.id))
            .frame(
                egui::Frame::new()
                    .fill(lk.term_bg)
                    .inner_margin(Margin::symmetric(10, 6)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Terminal")
                            .size(11.5)
                            .strong()
                            .color(p.text_strong),
                    );
                    ui.label(
                        RichText::new(if empty {
                            "nothing running".to_string()
                        } else {
                            format!("{alive} running")
                        })
                        .size(11.5)
                        .color(p.faint),
                    );
                    if empty
                        && link(ui, "+ Shell", ready, p)
                            .on_hover_text("A shell in the agent's copy")
                            .clicked()
                    {
                        w_shell.set(true);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        extra(ui, false);
                    });
                });
            });
        if w_toggle.get() && !empty {
            pr.term_open = true;
        }
    } else {
        let max = (ui.available_height() * 0.7).max(140.0);
        egui::Panel::bottom(("agent_wb_iterm", t.id))
            .resizable(true)
            .default_size(180.0)
            .size_range(110.0..=max)
            .frame(egui::Frame::new().fill(lk.term_bg).inner_margin(Margin {
                left: 8,
                right: 8,
                top: 5,
                bottom: 4,
            }))
            .show(ui, |ui| {
                let dir = t.worktree.clone();
                t.run.ui_with(ui, &dir, true, &mut |ui| extra(ui, true));
            });
        if w_toggle.get() {
            pr.term_open = false;
        }
    }
    struct Want {
        app: bool,
        shell: bool,
        agent: bool,
        main: bool,
    }
    let want = Want {
        app: w_app.get(),
        shell: w_shell.get(),
        agent: w_agent.get(),
        main: w_main.get(),
    };
    let wt = t.worktree.clone();
    if want.shell {
        t.run.envs = t.envs.clone();
        match t.run.start(&wt, &ctx, "Shell", None) {
            Ok(()) => pr.term_open = true,
            Err(e) => cx.notify(e),
        }
    }
    if want.app {
        t.run.envs = t.envs.clone();
        match t.run.focus_or_start(&wt, &ctx, "App", &run_cmd) {
            Ok(()) => pr.term_open = true,
            Err(e) => cx.notify(e),
        }
    }
    if want.agent {
        if let Err(e) = t.open_agent_terminal(&ctx, None) {
            cx.notify(e);
        }
    }
    if want.main {
        t.pane = crate::agents::Pane::Terminal;
    }
}

// ---------------------------------------------------------------------------
// Footer
// ---------------------------------------------------------------------------

fn footer(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look) {
    let p = lk.p;
    egui::Panel::bottom(("agent_wb_ifoot", t.id))
        .frame(
            egui::Frame::new()
                .fill(lk.panel)
                .inner_margin(Margin::symmetric(10, 8)),
        )
        .show(ui, |ui| {
            let running = t.runner.is_some();
            let (files, commits) = t.changes;
            let has_work = t.worktree_ready && files + commits > 0;
            let merged = t.status == Status::Merged;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let what = if merged {
                    format!("merged into {}", t.base)
                } else if files + commits == 0 {
                    "no changes yet".to_string()
                } else {
                    format!("{} · ahead {commits}", super::model::plural(files, "file"))
                };
                ui.label(RichText::new(what).size(11.5).color(p.subtext));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let enabled = !running && has_work && !merged;
                    let avail = ui.available_width();
                    if let Some(target) = t.x.push_to.clone() {
                        let label = format!("⬆ {}", target.label());
                        let (main, more) = super::split_button(ui, &label, enabled);
                        if main
                            .on_hover_text(format!(
                                "Commit the agent's work and push it onto {}/{}",
                                target.remote, target.branch
                            ))
                            .clicked()
                        {
                            cx.out.push(t.push_to_action(target));
                        }
                        let more = more.on_hover_text("Open as tab, discard");
                        egui::Popup::menu(&more)
                            .show(|ui| super::header::merge_menu(ui, t, cx, false));
                    } else {
                        let long = format!("Merge into {}", t.base);
                        let label = if button_width(ui, &long, Btn::Primary)
                            + button_width(ui, "Push & PR", Btn::Plain)
                            + 40.0
                            < avail
                        {
                            long
                        } else {
                            "Merge".to_string()
                        };
                        let (main, more) = super::split_button(ui, &label, enabled);
                        if main
                            .on_hover_text(format!(
                                "Commit the agent's changes on its branch, then merge it into {}",
                                t.base
                            ))
                            .clicked()
                        {
                            cx.out.push(t.merge_action(false));
                        }
                        let more = more.on_hover_text("Squash, open as tab, discard");
                        egui::Popup::menu(&more)
                            .show(|ui| super::header::merge_menu(ui, t, cx, false));
                        let push = t.has_remote();
                        if button(ui, "Push & PR", Btn::Plain, enabled && push)
                            .on_hover_text(if push {
                                "Commit the agent's work, push its branch and open a pull request"
                            } else {
                                "Add a remote to this repository first"
                            })
                            .clicked()
                        {
                            if let Some(a) = t.push_action() {
                                cx.out.push(a);
                            }
                        }
                    }
                });
            });
        });
}

/// A small text button (terminal strip).
fn link(ui: &mut egui::Ui, text: &str, enabled: bool, p: &theme::Palette) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Label::new(RichText::new(text).size(11.5).color(p.subtext)).sense(Sense::click()),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}
