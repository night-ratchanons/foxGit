//! The conversation: your messages as right-aligned bubbles (with how they were sent), the
//! agent's words (Markdown), each run of tool calls folded into one activity row with file
//! chips (a click opens the file in the inspector), a summary card after every turn, info and
//! error lines, the plan buttons, and a live status line while the agent works.
//!
//! Long chats are drawn only around what's on screen: rows off screen take their measured
//! height (`ChatState::heights`).

use super::model::{self, Activity, Meta, Outcome, Row, TurnStats};
use super::{button, chip, Btn, Cx, Look, SignInAct};
use crate::agents::{attach, overview, plan_steps, signin, Role, Task};
use eframe::egui;
use egui::{pos2, vec2, Align, Color32, CornerRadius, FontId, Layout, Margin, RichText, Stroke};

/// Rows past which off-screen ones are skipped (their height is remembered).
const CULL_FROM: usize = 120;
/// Your messages longer than this show folded (their first lines, Show all ▾).
const FOLD_LINES: usize = 12;
const FOLD_CHARS: usize = 1200;

pub(super) fn show(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look) {
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(lk.bg).inner_margin(Margin {
            left: 18,
            right: 18,
            top: 12,
            bottom: 4,
        }))
        .show(ui, |ui| {
            super::find::bar(ui, t, lk);
            egui::ScrollArea::vertical()
                .id_salt(("agent_wb_log", t.id))
                .stick_to_bottom(true)
                .auto_shrink(false)
                .show_viewport(ui, |ui, viewport| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 14.0;
                    // a reading column, centred however wide the window is
                    super::column(ui, |ui| log_rows(ui, t, cx, lk, viewport));
                });
        });
}

fn log_rows(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look, viewport: egui::Rect) {
    let rows = model::rows(&t.log);
    let running = t.runner.is_some();
    let width = ui.available_width();
    if (t.x.wb.heights_w - width).abs() > 1.0 {
        t.x.wb.heights.clear();
        t.x.wb.heights_w = width;
    }
    let cull = rows.len() > CULL_FROM;
    let top0 = ui.cursor().top();
    let last_agent = t.log.iter().rposition(|l| l.role == Role::Agent);
    let n = rows.len();
    let mut who_due = false;
    let mut approve = false;
    // find (⌘F): rows with a match are tinted, the current one scrolled to
    let marks = super::find::Marks::of(t);
    let mut scrolled = false;
    for (k, row) in rows.iter().enumerate() {
        let key = row.first();
        let first_role = t.log[key].role;
        let is_you = matches!(row, Row::Line(_)) && first_role == Role::You;
        let wants_who = matches!(row, Row::Activity(_)) || first_role == Role::Agent;
        // off screen (long chats): just its height
        if cull && k + 3 < n {
            if let Some(h) = t.x.wb.heights.get(&key).copied() {
                let y = ui.cursor().top() - top0;
                if y + h < viewport.top() - 400.0 || y > viewport.bottom() + 400.0 {
                    let (_, rect) = ui.allocate_space(vec2(width, h));
                    if let Some(m) = &marks {
                        scrolled |= m.mark(ui, row, rect, None, lk);
                    }
                    if is_you {
                        who_due = true;
                    } else if wants_who {
                        who_due = false;
                    }
                    continue;
                }
            }
        }
        let bg = marks.as_ref().map(|_| super::find::Marks::under(ui));
        let r = ui
            .scope(|ui| {
                if wants_who && who_due {
                    who_line(ui, t, lk);
                }
                match row {
                    Row::Activity(a) => activity(ui, t, cx, lk, a),
                    Row::Line(i) => line(ui, t, cx, lk, *i, running),
                }
                // the plan in the latest answer: approve it, or split it into parallel agents
                if let Row::Line(i) = row {
                    if Some(*i) == last_agent && !running {
                        plan_buttons(ui, t, cx, lk, *i, &mut approve);
                    }
                }
            })
            .response;
        if let Some(m) = &marks {
            scrolled |= m.mark(ui, row, r.rect, bg, lk);
        }
        t.x.wb.heights.insert(key, r.rect.height());
        if is_you {
            who_due = true;
        } else if wants_who {
            who_due = false;
        }
    }
    if scrolled {
        super::find::scrolled(t, ui.ctx());
    }
    if approve {
        t.plan = false;
        let ctx = ui.ctx().clone();
        t.say("Looks good — go ahead and implement the plan.".into(), &ctx);
    }
    // what it waits on: a permission, a question, a usage limit
    super::asks::cards(ui, t, cx, lk);
    live_line(ui, t, lk);
    ui.add_space(4.0);
}

/// "Claude Code · Opus 5.5" over the agent's first row after your message.
fn who_line(ui: &mut egui::Ui, t: &Task, lk: &Look) {
    let model = overview::model_label(t.kind, &t.model);
    let text = if model.is_empty() {
        t.kind.name().to_string()
    } else {
        format!("{} · {model}", t.kind.name())
    };
    ui.label(RichText::new(text).size(11.0).color(lk.p.faint));
    ui.add_space(-6.0);
}

fn line(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look, i: usize, running: bool) {
    let p = lk.p;
    let l = &t.log[i];
    match l.role {
        Role::You => you(ui, t, cx, lk, i, running),
        Role::Agent => {
            let text = l.text.clone();
            let terminal_only = signin::terminal_only(&text);
            let max = ui.available_width();
            let r = ui
                .scope(|ui| {
                    ui.set_max_width(max);
                    // shell blocks get ▶ Run, their output under them
                    crate::markdown::show_hooked(
                        ui,
                        &text,
                        crate::markdown::Style::CHAT,
                        &mut |ui, code| super::coderun::hook(ui, t, lk, i, code),
                    );
                })
                .response;
            if ui.rect_contains_pointer(r.rect.expand(4.0)) {
                let b = egui::Rect::from_min_size(
                    pos2(r.rect.right() - 46.0, r.rect.top() - 2.0),
                    vec2(46.0, 18.0),
                );
                if ui
                    .put(b, egui::Button::new(RichText::new("Copy").small()))
                    .on_hover_text("Copy the message (Markdown)")
                    .clicked()
                {
                    ui.ctx().copy_text(text.clone());
                }
                let q = egui::Rect::from_min_size(
                    pos2(r.rect.right() - 104.0, r.rect.top() - 2.0),
                    vec2(54.0, 18.0),
                );
                if ui
                    .put(q, egui::Button::new(RichText::new("Quote…").small()))
                    .on_hover_text(format!(
                        "Pick part of this answer to put in your message ({})",
                        crate::theme::shortcut("L")
                    ))
                    .clicked()
                {
                    t.x.wb.quote = Some(super::quote::Quote::answer(t.kind.name(), &text));
                }
            }
            // the pictures / pages it names (`mockups/desktop.png`), there to click
            let pics = answer_pics(t, i, &text);
            if !pics.is_empty() {
                ui.add_space(-4.0);
                pictures(ui, cx, lk, &pics, vec2(232.0, 148.0), true);
            }
            // "/status isn't available in this environment." — its own interface has it
            if let Some(cmd) = terminal_only {
                let name = t.kind.name();
                let label = if cmd == "/login" {
                    "Sign in…".to_string()
                } else {
                    format!("Open {cmd} in {name}'s own interface")
                };
                if button(ui, &label, Btn::Plain, !running)
                    .on_hover_text(if cmd == "/login" {
                        format!("{name}'s own sign-in, in a window")
                    } else {
                        format!("{name} in the terminal, on this chat's conversation, with {cmd}")
                    })
                    .on_disabled_hover_text("Once the agent finishes")
                    .clicked()
                {
                    if cmd == "/login" {
                        cx.signin = Some(SignInAct::Open);
                    } else if let Err(e) = t.open_agent_terminal(&ui.ctx().clone(), Some(&cmd)) {
                        cx.notify(e);
                    }
                }
            }
        }
        Role::Tool => {
            // a lone tool line outside an activity (doesn't happen with `rows`)
            ui.label(RichText::new(&l.text).monospace().small().color(p.subtext));
        }
        Role::Info => match &l.meta {
            Some(Meta::Turn(s)) => {
                let s = s.clone();
                turn_card(ui, t, cx, lk, i, &s, running);
            }
            _ => {
                let c = if l.text.starts_with("⏸ ") {
                    p.yellow
                } else if l.text.starts_with("✔ ") {
                    p.green
                } else if l.text.starts_with("✗ ") {
                    p.red
                } else {
                    p.faint
                };
                ui.add(egui::Label::new(RichText::new(&l.text).size(11.5).color(c)).wrap());
            }
        },
        Role::Error if matches!(l.meta, Some(Meta::SignIn)) => signin_card(ui, t, cx, lk, i),
        Role::Error => {
            ui.add(
                egui::Label::new(RichText::new(format!("⚠ {}", l.text)).color(p.red))
                    .wrap()
                    .selectable(true),
            );
        }
    }
}

/// "Claude Code isn't signed in": what it said, which settings FoxLayers runs it with, whether
/// it's signed in now, and Sign in / a sign-in already on this computer / Send it again. Only the
/// latest one, before a turn went well, has buttons.
fn signin_card(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look, i: usize) {
    let p = lk.p;
    let name = t.kind.name();
    let text = t.log[i].text.clone();
    let pending = model::sign_in_pending(&t.log);
    if pending.as_ref().map(|(k, _)| *k) != Some(i) {
        ui.label(
            RichText::new(format!("⚠ {name} wasn't signed in — {text}"))
                .size(11.5)
                .color(p.faint),
        );
        return;
    }
    let ctx = ui.ctx().clone();
    let exe = t.exe();
    let state = exe
        .as_deref()
        .map(|e| signin::state(t.kind, e, &t.envs, &ctx))
        .unwrap_or(signin::State::Unknown);
    let current = signin::config_of(t.kind, &t.envs);
    let place = signin::place_of(t.kind, t.profile.as_deref());
    let running = t.runner.is_some();
    egui::Frame::new()
        .fill(lk.panel)
        .stroke(Stroke::new(1.0, lk.card_line))
        .corner_radius(10.0)
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(crate::theme::weighted_job(
                &format!("{name} isn't signed in"),
                14.5,
                crate::theme::SEMIBOLD,
                p.text_strong,
            ));
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    RichText::new(format!("It said “{}”.", text.trim().trim_end_matches('.')))
                        .size(12.0)
                        .color(p.subtext),
                )
                .wrap(),
            );
            let where_ = if current.is_empty() {
                format!("FoxLayers runs it with {place}.")
            } else {
                format!("FoxLayers runs it with {place} ({current}).")
            };
            ui.add(
                egui::Label::new(RichText::new(where_).size(12.0).color(p.subtext)).wrap(),
            );
            ui.add_space(8.0);
            let signed_in = matches!(state, signin::State::In(_));
            match &state {
                signin::State::Checking => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(12.0));
                        ui.label(RichText::new("Checking…").size(12.0).color(p.faint));
                    });
                }
                signin::State::In(who) => {
                    let who = if who.is_empty() {
                        String::new()
                    } else {
                        format!(" as {who}")
                    };
                    ui.label(
                        RichText::new(format!("✔ Signed in now{who}."))
                            .size(12.5)
                            .color(p.green),
                    );
                }
                _ => {}
            }
            let others = match (&exe, signed_in) {
                (Some(e), false) => signin::found(t.kind, e, &cx.profiles, &current, &ctx),
                _ => Vec::new(),
            };
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let retry = pending.as_ref().is_some_and(|(_, m)| !m.is_empty());
                if signed_in {
                    if retry
                        && button(ui, "Send it again", Btn::Primary, !running)
                            .on_hover_text("Send the message that failed again")
                            .clicked()
                    {
                        cx.signin = Some(SignInAct::Retry);
                    }
                    // its status says yes, but the sign-in may have run out on the server
                    if button(ui, "Sign in again…", Btn::Plain, true)
                        .on_hover_text(format!(
                            "If {name} still says it isn't signed in, its sign-in may have expired"
                        ))
                        .clicked()
                    {
                        cx.signin = Some(SignInAct::Open);
                    }
                } else {
                    if button(ui, "Sign in…", Btn::Primary, true)
                        .on_hover_text(format!(
                            "{name}'s own sign-in, in a window — your message goes again once you're in"
                        ))
                        .clicked()
                    {
                        cx.signin = Some(SignInAct::Open);
                    }
                    let ready: Vec<&signin::Found> = others
                        .iter()
                        .filter(|f| matches!(f.state, signin::State::In(_)))
                        .collect();
                    if !ready.is_empty() {
                        let r = button(ui, "Use a sign-in from this computer ▾", Btn::Plain, true)
                            .on_hover_text(format!(
                                "{name} is signed in elsewhere on this computer — run it with those settings"
                            ));
                        egui::Popup::menu(&r).show(|ui| {
                            ui.set_min_width(280.0);
                            for f in &ready {
                                let hover = if f.dir.is_empty() {
                                    format!("{name}'s own settings")
                                } else {
                                    f.dir.clone()
                                };
                                if ui.button(f.label()).on_hover_text(hover).clicked() {
                                    cx.signin = Some(SignInAct::Use((*f).clone()));
                                    ui.close();
                                }
                            }
                            ui.separator();
                            ui.label(
                                RichText::new(format!(
                                    "New {name} chats use it too (Settings → Agents → Profiles)."
                                ))
                                .small()
                                .color(p.faint),
                            );
                        });
                    } else if others.iter().any(|f| f.state == signin::State::Checking) {
                        ui.add(egui::Spinner::new().size(12.0));
                        ui.label(
                            RichText::new("Looking for a sign-in on this computer…")
                                .size(11.5)
                                .color(p.faint),
                        );
                    }
                    if retry
                        && button(ui, "Send it again", Btn::Plain, !running)
                            .on_hover_text("Send the message that failed again")
                            .clicked()
                    {
                        cx.signin = Some(SignInAct::Retry);
                    }
                }
            });
        });
}

/// One of your messages: a bubble on the right, with how it was sent over the text.
fn you(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look, i: usize, running: bool) {
    let p = lk.p;
    let l = &t.log[i];
    let (body, queued) = model::split_queued(&l.text);
    let mut meta = "You".to_string();
    if let Some(v) = model::via(l) {
        meta.push_str(&format!(" · {v}"));
    }
    if let Some(q) = queued {
        meta.push_str(&format!(" · {q}"));
    }
    let body = body.to_string();
    // a ClickUp task handed to the chat: a card, its whole text on request
    let card = model::task_card(&body);
    let unfolded = t.x.wb.expanded.contains(&i);
    // a long brief: its first lines, the whole of it on request
    let long = card.is_none() && model::folded(&body, FOLD_LINES, FOLD_CHARS).is_some();
    let shown = match (long, unfolded) {
        (true, false) => model::folded(&body, FOLD_LINES, FOLD_CHARS).unwrap_or_default(),
        _ => body.clone(),
    };
    let avail = ui.available_width();
    let max = (avail * 0.8).max(160.0);
    let font = FontId::proportional(14.0);
    let measured = match (&card, unfolded) {
        (Some(c), false) => format!("{}  {}", c.key, c.name),
        _ => shown.clone(),
    };
    let tg = ui.painter().layout(measured, font, p.text_strong, max);
    let mg = ui
        .painter()
        .layout_no_wrap(meta.clone(), FontId::proportional(10.5), p.faint);
    let images = !attach::mentions(&body).is_empty();
    let w = tg
        .size()
        .x
        .max(mg.size().x)
        .max(if images { 180.0 } else { 0.0 })
        .min(max)
        .ceil();
    let mut fold = false;
    let r = ui
        .horizontal(|ui| {
            ui.add_space((avail - w - 26.0).max(0.0));
            egui::Frame::new()
                .fill(lk.you_fill)
                .stroke(Stroke::new(1.0, lk.you_line))
                .corner_radius(CornerRadius {
                    nw: 12,
                    ne: 12,
                    sw: 12,
                    se: 4,
                })
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(w);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.label(RichText::new(&meta).size(10.5).color(p.faint));
                        if let Some(c) = &card {
                            task_card(ui, lk, c);
                        }
                        if card.is_none() || unfolded {
                            ui.add(
                                egui::Label::new(RichText::new(&shown).color(p.text_strong))
                                    .wrap()
                                    .selectable(true),
                            );
                        }
                        if card.is_some() || long {
                            let label = match (card.is_some(), unfolded) {
                                (true, true) => "Hide the task's text ▴".to_string(),
                                (true, false) => "The whole task ▾".to_string(),
                                (false, true) => "Show less ▴".to_string(),
                                (false, false) => format!(
                                    "Show all · {} ▾",
                                    model::plural(body.lines().count(), "line")
                                ),
                            };
                            if ui
                                .add(
                                    egui::Label::new(
                                        RichText::new(label).size(11.5).color(p.accent_hover),
                                    )
                                    .sense(egui::Sense::click()),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                fold = true;
                            }
                        }
                        if images {
                            attach::thumbs(ui, &body);
                        }
                    });
                })
                .response
        })
        .inner;
    if fold && !t.x.wb.expanded.remove(&i) {
        t.x.wb.expanded.insert(i);
    }
    // ↶ restore the files to before this message
    if !running && ui.rect_contains_pointer(r.rect.expand2(vec2(190.0, 0.0))) {
        if let Some(k) = t.x.checkpoints.iter().position(|c| c.log_len == i) {
            let b = egui::Rect::from_min_size(
                pos2(r.rect.left() - 176.0, r.rect.top()),
                vec2(170.0, 20.0),
            );
            if !t.x.here
                && ui
                    .put(
                        b,
                        egui::Button::new(RichText::new("↶ Restore files to here").small()),
                    )
                    .on_hover_text("Put the agent's copy back to how it was before this message")
                    .clicked()
            {
                cx.restore = Some(k);
            }
        }
    }
}

/// A ClickUp task in your message: its key and name, the facts line; the key opens it.
fn task_card(ui: &mut egui::Ui, lk: &Look, c: &model::TaskCard) {
    let p = lk.p;
    egui::Frame::new()
        .fill(lk.bg)
        .stroke(Stroke::new(1.0, lk.line))
        .corner_radius(8.0)
        .inner_margin(Margin::symmetric(9, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (sq, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                ui.painter()
                    .rect_filled(sq, 4.0, egui::Color32::from_rgb(123, 104, 238));
                let r = ui
                    .add(
                        egui::Label::new(
                            RichText::new(&c.key)
                                .monospace()
                                .size(11.5)
                                .color(p.subtext),
                        )
                        .sense(egui::Sense::click()),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Open the task in ClickUp");
                if r.clicked() && !c.url.is_empty() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(c.url.clone()));
                }
                ui.add(
                    egui::Label::new(RichText::new(&c.name).size(13.5).color(p.text_strong)).wrap(),
                );
            });
            if !c.facts.is_empty() {
                ui.label(RichText::new(&c.facts).size(11.5).color(p.faint));
            }
        });
}

/// Tool calls in a row as one line: "▸ 6 actions · Read a.rs b.rs · Edited a.rs +32 −4 · Ran …".
fn activity(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look, a: &Activity) {
    let p = lk.p;
    let open = t.x.wb.expanded.contains(&a.first);
    if !a.edits.is_empty() && t.worktree_ready {
        let (wt, base) = (t.worktree.clone(), t.review_base());
        t.review.ensure(ui.ctx(), &wt, &base);
    }
    let max = ui.available_width() * 0.94;
    let mut toggle = false;
    egui::Frame::new()
        .fill(lk.panel)
        .stroke(Stroke::new(1.0, lk.line))
        .corner_radius(8.0)
        .inner_margin(Margin::symmetric(9, 5))
        .show(ui, |ui| {
            ui.set_max_width(max);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(5.0, 4.0);
                // ▸ 6 actions
                let label = model::plural(a.calls.max(1), "action");
                let g = ui
                    .painter()
                    .layout_no_wrap(label, FontId::proportional(12.0), p.faint);
                let (rect, r) = ui.allocate_exact_size(
                    vec2(g.size().x + 14.0, g.size().y.max(18.0)),
                    egui::Sense::click(),
                );
                let c = if r.hovered() { p.text } else { p.faint };
                crate::theme::paint_caret(
                    ui.painter(),
                    pos2(rect.left() + 4.0, rect.center().y),
                    open,
                    c,
                );
                ui.painter().galley(
                    pos2(rect.left() + 13.0, rect.center().y - g.size().y / 2.0),
                    g,
                    c,
                );
                if r.on_hover_text(if open {
                    "Fold the tool calls"
                } else {
                    "Show every tool call"
                })
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
                {
                    toggle = true;
                }
                let sep = |ui: &mut egui::Ui, word: &str| {
                    ui.label(
                        RichText::new(format!("· {word}"))
                            .size(12.0)
                            .color(p.subtext),
                    );
                };
                if !a.reads.is_empty() {
                    sep(ui, "Read");
                    files(ui, cx, lk, &a.reads, None);
                }
                if !a.edits.is_empty() {
                    sep(ui, "Edited");
                    files(ui, cx, lk, &a.edits, Some(t));
                }
                if !a.runs.is_empty() {
                    sep(ui, "Ran");
                    for c in a.runs.iter().take(3) {
                        let short = super::super::first_line(c, 36);
                        chip(ui, &[(short.as_str(), p.text)], lk).on_hover_text(c.as_str());
                    }
                    if a.runs.len() > 3 {
                        ui.label(
                            RichText::new(format!("+{}", a.runs.len() - 3))
                                .size(11.5)
                                .color(p.faint),
                        );
                    }
                }
                if !a.searches.is_empty() {
                    sep(ui, "Searched");
                    for q in a.searches.iter().take(2) {
                        let short = super::super::first_line(q, 28);
                        chip(ui, &[(short.as_str(), p.text)], lk).on_hover_text(q.as_str());
                    }
                }
                if !a.other.is_empty() {
                    let text = super::super::first_line(&a.other.join(", "), 60);
                    ui.label(
                        RichText::new(format!("· {text}"))
                            .size(12.0)
                            .color(p.subtext),
                    )
                    .on_hover_text(a.other.join("\n"));
                }
                if a.errors > 0 {
                    ui.label(
                        RichText::new(format!("· ✗ {}", model::plural(a.errors, "error")))
                            .size(12.0)
                            .color(p.red),
                    );
                }
            });
            if open {
                ui.add_space(2.0);
                for &i in &a.lines {
                    let l = &t.log[i];
                    let (text, c) = if l.role == Role::Tool {
                        (format!("⚙ {}", l.text), p.subtext)
                    } else {
                        (l.text.clone(), p.red)
                    };
                    ui.add(
                        egui::Label::new(RichText::new(text).monospace().size(11.5).color(c))
                            .wrap()
                            .selectable(true),
                    );
                }
            }
        });
    // the images / pages it made or changed, as pictures (a click opens it in the inspector)
    let pics: Vec<(String, std::path::PathBuf)> = a
        .edits
        .iter()
        .filter(|f| crate::preview::pictured(f) || crate::preview::is_live_page(f))
        .map(|f| {
            let path = std::path::Path::new(f);
            let abs = if path.is_absolute() {
                path.to_path_buf()
            } else {
                t.worktree.join(path)
            };
            (f.clone(), abs)
        })
        .filter(|(_, abs)| abs.is_file())
        .take(4)
        .collect();
    if !pics.is_empty() {
        pictures(ui, cx, lk, &pics, vec2(168.0, 112.0), false);
    }
    if toggle {
        let e = &mut t.x.wb.expanded;
        if !e.remove(&a.first) {
            e.insert(a.first);
        }
    }
}

/// The files an answer names that can be shown and are there (looked at again every few
/// seconds, not every frame).
fn answer_pics(t: &mut Task, i: usize, text: &str) -> Vec<(String, std::path::PathBuf)> {
    if let Some((at, len, v)) = t.x.wb.pics.get(&i) {
        if *len == text.len() && at.elapsed().as_secs() < 4 {
            return v.clone();
        }
    }
    let v: Vec<(String, std::path::PathBuf)> = model::mentioned_files(text)
        .into_iter()
        .filter_map(|f| {
            let p = std::path::Path::new(&f);
            let abs = if p.is_absolute() {
                p.to_path_buf()
            } else {
                t.worktree.join(p)
            };
            abs.is_file().then_some((f, abs))
        })
        .take(8)
        .collect();
    t.x.wb
        .pics
        .insert(i, (std::time::Instant::now(), text.len(), v.clone()));
    v
}

/// Pictures of files (images, and pages / SVG / PDF as they look): a click shows a picture big
/// (‹ › between them), a page live in the Preview tab. Pages without a picture (not macOS) are
/// a chip. `names` = the file name under each.
fn pictures(
    ui: &mut egui::Ui,
    cx: &mut Cx,
    lk: &Look,
    files: &[(String, std::path::PathBuf)],
    size: egui::Vec2,
    names: bool,
) {
    let p = lk.p;
    let size = if ui.available_width() < size.x {
        size * (ui.available_width() / size.x).max(0.3)
    } else {
        size
    };
    let shown: Vec<(String, std::path::PathBuf)> = files
        .iter()
        .filter(|(f, _)| crate::preview::pictured(f))
        .cloned()
        .collect();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
        for (f, abs) in files {
            let page = crate::preview::is_live_page(f);
            let at = shown.iter().position(|(x, _)| x == f);
            let clicked = match at {
                Some(_) => {
                    // a box of known size, so the row wraps before it
                    let h = size.y + if names { 17.0 } else { 0.0 };
                    ui.allocate_ui_with_layout(
                        vec2(size.x, h),
                        Layout::top_down(Align::Center),
                        |ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        let r = crate::preview::thumb(ui, abs, size).on_hover_text(if page {
                            format!("{f}\nClick for a live preview — links and scripts work, and it reloads by itself")
                        } else {
                            format!("{f}\nClick to see it big")
                        });
                        if names {
                            let name = f.rsplit('/').next().unwrap_or(f);
                            ui.add_sized(
                                vec2(size.x, 14.0),
                                egui::Label::new(
                                    RichText::new(if page {
                                        format!("▶ {name}")
                                    } else {
                                        name.to_string()
                                    })
                                    .size(11.5)
                                    .color(p.subtext),
                                )
                                .truncate(),
                            );
                        }
                        r.clicked()
                        },
                    )
                    .inner
                }
                None if page => chip(ui, &[("▶ ", p.accent), (short_file(f).as_str(), p.text)], lk)
                    .on_hover_text(format!("{f}\nA live preview — it reloads by itself when the page changes"))
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked(),
                None => false,
            };
            if clicked {
                if page {
                    cx.preview_file = Some(f.clone());
                } else if let Some(at) = at {
                    let only_pictures: Vec<_> = shown
                        .iter()
                        .filter(|(x, _)| !crate::preview::is_live_page(x))
                        .cloned()
                        .collect();
                    let at = only_pictures.iter().position(|(x, _)| x == f).unwrap_or(at);
                    cx.view = Some(crate::preview::Viewer {
                        files: only_pictures,
                        at,
                    });
                }
            }
        }
    });
}

/// File chips (≤ 3, then "+n"); edited ones show their +/− from the Changes tab.
fn files(ui: &mut egui::Ui, cx: &mut Cx, lk: &Look, paths: &[String], t: Option<&Task>) {
    let p = lk.p;
    for f in paths.iter().take(3) {
        let stat = t.and_then(|t| t.review.stat(f));
        let (plus, minus) = stat
            .map(|(a, r)| {
                (
                    format!(" +{a}"),
                    if r > 0 {
                        format!(" −{r}")
                    } else {
                        String::new()
                    },
                )
            })
            .unwrap_or_default();
        let name = short_file(f);
        let mut parts: Vec<(&str, Color32)> = vec![(name.as_str(), p.text)];
        if stat.is_some() {
            parts.push((plus.as_str(), p.green));
            parts.push((minus.as_str(), p.red));
        }
        if chip(ui, &parts, lk)
            .on_hover_text(format!("{f}\nClick to open it in the inspector"))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            cx.show_file = Some(f.clone());
        }
    }
    if paths.len() > 3 {
        ui.label(
            RichText::new(format!("+{}", paths.len() - 3))
                .size(11.5)
                .color(p.faint),
        )
        .on_hover_text(paths[3..].join("\n"));
    }
}

/// A long path cut to its last parts ("…/handlers/orders.rs").
fn short_file(path: &str) -> String {
    if path.chars().count() <= 34 {
        return path.to_string();
    }
    let parts: Vec<&str> = path.split('/').collect();
    let mut out = parts.last().copied().unwrap_or(path).to_string();
    for part in parts.iter().rev().skip(1) {
        if out.chars().count() + part.chars().count() + 1 > 30 {
            break;
        }
        out = format!("{part}/{out}");
    }
    format!("…/{out}")
}

/// The card after a turn: what it did, the tests, time, cost, and ↶ the checkpoint.
fn turn_card(
    ui: &mut egui::Ui,
    t: &mut Task,
    cx: &mut Cx,
    lk: &Look,
    i: usize,
    s: &TurnStats,
    running: bool,
) {
    let p = lk.p;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 1.0), egui::Sense::hover());
    ui.painter().extend(egui::Shape::dashed_line(
        &[rect.left_center(), rect.right_center()],
        Stroke::new(1.0, lk.line),
        4.0,
        3.0,
    ));
    ui.add_space(-4.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (title, tc) = match s.outcome {
            Outcome::Done => ("Turn done", p.text_strong),
            Outcome::Failed => ("Turn failed", p.red),
            Outcome::Stopped => ("Stopped", p.subtext),
        };
        let small = |ui: &mut egui::Ui, text: String, c: Color32| {
            ui.label(RichText::new(text).size(11.5).color(c));
        };
        small(ui, title.into(), tc);
        if s.files > 0 {
            small(
                ui,
                format!("  ·  {}", model::plural(s.files, "file")),
                p.subtext,
            );
        }
        if let Some(ts) = &s.tests {
            small(ui, "  ·  tests ".into(), p.subtext);
            let text = model::tests_text(ts);
            let text = text.trim_start_matches("tests ").to_string();
            small(ui, text, if ts.ok { p.green } else { p.red });
        }
        small(ui, format!("  ·  {}", model::duration(s.secs)), p.subtext);
        if s.cost >= 0.005 {
            small(ui, format!("  ·  ${:.2}", s.cost), p.subtext);
        }
        // ↶ back to before the message that started this turn
        let you = t.log[..i].iter().rposition(|l| l.role == Role::You);
        let k = you.and_then(|y| t.x.checkpoints.iter().position(|c| c.log_len == y));
        if let Some(k) = k {
            small(ui, "  ·  ".into(), p.subtext);
            let c = if running {
                crate::theme::alpha(p.accent_hover, 0.55)
            } else {
                p.accent_hover
            };
            let r = ui
                .add_enabled(
                    !running,
                    egui::Label::new(RichText::new("checkpoint ↶").size(11.5).color(c))
                        .sense(egui::Sense::click()),
                )
                .on_hover_text("Put the agent's copy back to how it was before this turn")
                .on_disabled_hover_text("Restoring works once the agent isn't working (or stop it)")
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if r.clicked() {
                cx.restore = Some(k);
            }
        }
    });
    // the last turn left work: what to do with it, right here
    let last = !t.log[i + 1..]
        .iter()
        .any(|l| matches!(l.meta, Some(Meta::Turn(_))));
    let (files, commits) = t.changes;
    let has_work = t.worktree_ready
        && files + commits > 0
        && t.status != crate::agents::Status::Merged
        && t.worktree != t.repo;
    if last && !running && has_work && s.outcome == Outcome::Done {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if super::button(ui, "Review changes", super::Btn::Plain, true)
                .on_hover_text(
                    "The changes of this chat, file by file — comment on lines for the agent",
                )
                .clicked()
            {
                cx.show(super::Tab::Changes);
            }
            let r = super::button(ui, "Merge or open a PR ▾", super::Btn::Primary, true)
                .on_hover_text(
                    "Merge into the branch it started from, push & open a pull request …",
                );
            egui::Popup::menu(&r).show(|ui| super::header::merge_menu(ui, t, cx, true));
        });
    }
}

fn plan_buttons(
    ui: &mut egui::Ui,
    t: &mut Task,
    cx: &mut Cx,
    lk: &Look,
    i: usize,
    approve: &mut bool,
) {
    let p = lk.p;
    let steps = plan_steps(&t.log[i].text);
    if !(t.plan || steps.len() >= 2) {
        return;
    }
    ui.horizontal(|ui| {
        if t.plan
            && ui
                .add(
                    egui::Button::new(RichText::new("✔ Approve plan & go").color(p.on_accent))
                        .fill(p.green)
                        .stroke(Stroke::NONE),
                )
                .on_hover_text("Turn Plan mode off and tell it to go ahead")
                .clicked()
        {
            *approve = true;
        }
        if steps.len() >= 2
            && ui
                .button(format!(
                    "⚡ Run the {} steps as parallel agents",
                    steps.len()
                ))
                .on_hover_text(
                    "One chat per step, each in its own copy — compare and merge them on the board",
                )
                .clicked()
        {
            cx.fan = Some(steps.clone());
        }
    });
}

/// "● editing tests/orders.rs · 0:42 · Esc to stop" while the agent works.
fn live_line(ui: &mut egui::Ui, t: &Task, lk: &Look) {
    let p = lk.p;
    let (verb, target, secs, stop) = if t.runner.is_some() {
        let live = model::live(&t.log);
        let since = t.x.wb.last_act.or(t.started);
        let secs = since.map(|s| s.elapsed().as_secs()).unwrap_or(0);
        match t.waiting_on_background() {
            // its answer is in; the run goes on for what it left in the background
            Some(w) => (w, String::new(), secs, true),
            None => (live.verb.to_string(), live.target, secs, true),
        }
    } else if t.creating.is_some() {
        (
            "making its copy of the repository…".into(),
            String::new(),
            0,
            false,
        )
    } else if t.x.testing.is_some() {
        ("running the tests".into(), t.x.test_cmd.clone(), 0, false)
    } else {
        return;
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let t0 = ui.input(|i| i.time);
        let a = 0.55 + 0.45 * ((t0 * 3.0).sin() as f32).abs();
        let (r, _) = ui.allocate_exact_size(vec2(8.0, 14.0), egui::Sense::hover());
        ui.painter()
            .circle_filled(r.center(), 3.5, crate::theme::alpha(p.accent_hover, a));
        ui.label(RichText::new(verb).size(12.0).color(p.accent_hover));
        if !target.is_empty() {
            let short = super::super::first_line(&target, 60);
            ui.label(
                RichText::new(short)
                    .monospace()
                    .size(11.5)
                    .color(p.accent_hover),
            )
            .on_hover_text(target.as_str());
        }
        if stop {
            ui.label(
                RichText::new(format!("·  {}  ·  Esc to stop", model::clock(secs)))
                    .size(11.5)
                    .color(p.faint),
            );
        }
    });
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(120));
    let _ = Align::Min;
    let _ = Layout::top_down(Align::Min);
}
