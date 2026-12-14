//! The composer: one card at the bottom of the chat. On top of it the Steps tray (next steps as
//! chips, ⏸ Pause / ▶ Run, edit ▾ = the full steps editor); in it the attachments (files
//! mentioned with `@`, pasted / dropped / 📷 images), the text (Enter sends, Shift+Enter is a
//! new line, `@` opens the file menu, `/` the snippet menu) and a row of controls: model,
//! Chat | Plan, ⚙ options (run commands, Auto-test, Auto PR, profile), 📎, 📷, ⤢ and Send ⌘↩
//! (Queue while the agent works). The text grows with what's typed up to about a third of the
//! chat's height, then scrolls; ⤢ makes it most of the height, for a long brief (its lines and
//! characters counted beside Send).

use super::model;
use super::{button, button_parts, chip, input_id, segmented, Btn, Cx, Look};
use crate::agents::{attach, steps, Task, TaskAction};
use crate::theme;
use eframe::egui;
use egui::{pos2, vec2, CornerRadius, Margin, RichText, Stroke};

/// What the menu over the composer offers.
enum Menu {
    Files(String),
    Snippets(String),
    /// `#`: a task (ClickUp, GitHub, Linear) for the chat.
    Tasks(String),
}

fn menu(t: &Task) -> Option<Menu> {
    if t.x.wb.menu_closed.as_deref() == Some(t.input.as_str()) {
        return None;
    }
    if let Some(q) = model::trailing(&t.input, '/') {
        return Some(Menu::Snippets(q.to_string()));
    }
    if let Some(q) = model::trailing(&t.input, '#') {
        return Some(Menu::Tasks(q.to_string()));
    }
    model::trailing(&t.input, '@').map(|q| Menu::Files(q.to_string()))
}

/// The `@` / `/` menu is open (Esc closes it instead of stopping the agent): something to offer
/// and the keyboard in the composer.
pub(super) fn menu_open(ctx: &egui::Context, t: &Task) -> bool {
    menu(t).is_some() && ctx.memory(|m| m.has_focus(input_id(t.id)))
}

pub(super) fn shot_id(task: u64) -> egui::Id {
    egui::Id::unique(("agent_wb_shot", task))
}

/// How tall the text may grow in a chat area `avail` high (then it scrolls).
pub(super) fn text_max_height(avail: f32, big: bool) -> f32 {
    if big {
        (avail * 0.68).max(160.0)
    } else {
        (avail * 0.34).clamp(90.0, 340.0)
    }
}

pub(super) fn show(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look) {
    let text_max = text_max_height(ui.available_height(), t.x.wb.big_input);
    egui::Panel::bottom(("agent_wb_composer", t.id))
        .frame(egui::Frame::new().fill(lk.bg).inner_margin(Margin {
            left: 16,
            right: 16,
            top: 6,
            bottom: 12,
        }))
        .show_separator_line(false)
        .show(ui, |ui| {
            super::column(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                dev_server_pill(ui, t, cx, lk);
                // what it runs in the background this run (`background.rs`)
                if !t.x.bg.tasks.is_empty() {
                    crate::agents::background::strip(ui, &mut t.x.bg, lk);
                    ui.add_space(6.0);
                }
                if t.x.btw.open {
                    btw_panel(ui, t, lk);
                }
                let tray = tray(ui, t, lk);
                let card = egui::Frame::new()
                    .fill(lk.panel)
                    .stroke(Stroke::new(1.0, lk.card_line))
                    .corner_radius(if tray {
                        CornerRadius {
                            nw: 0,
                            ne: 0,
                            sw: 12,
                            se: 12,
                        }
                    } else {
                        CornerRadius::same(12)
                    })
                    .inner_margin(Margin {
                        left: 10,
                        right: 10,
                        top: 8,
                        bottom: 7,
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 6.0;
                        card_body(ui, t, cx, lk, text_max);
                    })
                    .response;
                if let (Some(m), true) = (menu(t), menu_open(ui.ctx(), t)) {
                    menu_popup(ui, t, cx, lk, m, card.rect);
                }
                // the chat's context under the box: branch ← base, model, tasks, cost
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    super::header::context_line(ui, t, lk);
                });
            })
        });
}

/// "● pnpm dev · :5173  Preview" over the box while one of the chat's runs serves a page:
/// a click shows it in the Preview tab.
fn dev_server_pill(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look) {
    let p = lk.p;
    let Some(s) = t
        .run
        .sessions()
        .into_iter()
        .find(|s| s.alive && s.url.is_some())
    else {
        return;
    };
    let url = s.url.clone().unwrap_or_default();
    let short = url
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_end_matches('/')
        .replace("localhost", "")
        .replace("127.0.0.1", "");
    ui.horizontal(|ui| {
        let text = format!("{} · {short}", s.title);
        let font = egui::FontId::proportional(12.0);
        let g = ui
            .painter()
            .layout_no_wrap(text.clone(), font.clone(), egui::Color32::PLACEHOLDER);
        let w = g.size().x + 26.0 + 64.0;
        let avail = ui.available_width();
        ui.add_space(((avail - w) / 2.0).max(0.0));
        let (rect, r) = ui.allocate_exact_size(vec2(w, 26.0), egui::Sense::click());
        let painter = ui.painter();
        painter.rect(
            rect,
            13.0,
            if r.hovered() { lk.panel } else { lk.bg },
            Stroke::new(1.0, lk.line),
            egui::StrokeKind::Inside,
        );
        painter.circle_filled(pos2(rect.left() + 13.0, rect.center().y), 3.5, p.green);
        painter.galley(
            pos2(rect.left() + 22.0, rect.center().y - g.size().y / 2.0),
            g,
            p.subtext,
        );
        painter.text(
            pos2(rect.right() - 12.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            "Preview",
            font,
            p.accent_hover,
        );
        if r.on_hover_text(format!("{url} — show it in the Preview tab"))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            cx.show(super::Tab::Preview);
        }
    });
    ui.add_space(8.0);
}

fn card_body(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look, text_max: f32) {
    let p = lk.p;
    let ctx = ui.ctx().clone();
    let id = input_id(t.id);
    let running = t.runner.is_some();
    // ---- attachments: files (@path) and images
    let shot = shot_id(t.id);
    if let Some(e) = attach::poll_shot(&ctx, shot, &mut t.input) {
        cx.notify(e);
    }
    let focused = ctx.memory(|m| m.has_focus(id));
    let take = !cx.modal && (focused || !ctx.egui_wants_keyboard_input());
    if take {
        if let Some(e) = attach::take_images(&ctx, &mut t.input) {
            cx.notify(e);
        }
    }
    // pasted / dropped / shot images come in as mentions: they become chips
    for m in attach::mentions(&t.input) {
        attach::remove_mention(&mut t.input, &m);
        if !t.x.wb.attached.contains(&m) {
            t.x.wb.attached.push(m);
        }
    }
    let hovering = take && attach::hovering_images(&ctx);
    if !t.x.wb.attached.is_empty() || hovering {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
            let (images, files): (Vec<String>, Vec<String>) =
                t.x.wb
                    .attached
                    .iter()
                    .cloned()
                    .partition(|m| m.starts_with(attach::DIR));
            let mut remove = None;
            for f in &files {
                let text = format!("@{f}");
                if chip(ui, &[(text.as_str(), p.text), ("  ×", p.faint)], lk)
                    .on_hover_text("The agent reads this file — click to take it out")
                    .clicked()
                {
                    remove = Some(f.clone());
                }
            }
            if let Some(f) = remove {
                t.x.wb.attached.retain(|x| *x != f);
            }
            // the image chips work on mentions in a text
            let mut text = String::new();
            for m in &images {
                attach::add_mention(&mut text, m);
            }
            let wt = t.worktree.clone();
            if let Some(m) = attach::image_chips_with(ui, &mut text, Some(&wt), true) {
                crate::agents::markup::open_chip(t, &m);
            }
            let left = attach::mentions(&text);
            t.x.wb
                .attached
                .retain(|m| !m.starts_with(attach::DIR) || left.contains(m));
            if hovering {
                ui.label(
                    RichText::new("Drop to attach the image(s)")
                        .small()
                        .color(p.accent_hover),
                );
            }
        });
    }

    // ---- keys the menu takes before the text field sees them
    let menu_now = menu(t);
    let mut pick = false;
    if let (Some(m), true) = (&menu_now, focused) {
        let n = menu_len(t, cx, m);
        let (up, down, enter, esc) = ctx.input_mut(|i| {
            use egui::{Key, Modifiers as M};
            (
                i.consume_key(M::NONE, Key::ArrowUp),
                i.consume_key(M::NONE, Key::ArrowDown),
                i.consume_key(M::NONE, Key::Enter) || i.consume_key(M::NONE, Key::Tab),
                i.consume_key(M::NONE, Key::Escape),
            )
        });
        let sel = &mut t.x.wb.menu_sel;
        if up {
            *sel = sel.saturating_sub(1);
        }
        if down && *sel + 1 < n {
            *sel += 1;
        }
        if esc {
            t.x.wb.menu_closed = Some(t.input.clone());
        }
        pick = enter && n > 0;
    }
    if pick {
        if let Some(m) = &menu_now {
            let k = t.x.wb.menu_sel;
            pick_item(t, cx, m, k, &ctx);
        }
    }

    // ---- the text
    let steer = running && t.can_steer();
    // the suggested next message: shown in the empty box, Tab takes it
    let suggestion = (!running && t.input.is_empty())
        .then(|| t.x.suggest.for_len(t.log.len()).map(str::to_string))
        .flatten();
    if let Some(sg) = &suggestion {
        if focused && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)) {
            t.input = sg.clone();
            t.x.wb.focus_input = true;
        }
    }
    let hint = if let Some(sg) = &suggestion {
        format!("{sg}      ⇥ Tab")
    } else if steer {
        format!(
            "Message {} — it reads it at its next step  ·  @ a file  ·  /btw a side question",
            t.kind.name()
        )
    } else if running {
        format!(
            "Message {} — queued until this step finishes  ·  @ a file  ·  / commands",
            t.kind.name()
        )
    } else if t.creating.is_some() {
        "Type your message — it's sent once its copy of the repository is ready".into()
    } else {
        format!(
            "Message {}…  ·  @ attach a file  ·  / commands & snippets  ·  paste images",
            t.kind.name()
        )
    };
    let before = t.input.clone();
    // as tall as the text up to `text_max`, then it scrolls (the cursor stays in view); ⤢ = a
    // big box from the start
    let big = t.x.wb.big_input;
    let rows = if big {
        (text_max / 18.0).floor().max(4.0) as usize
    } else {
        2
    };
    let r = egui::ScrollArea::vertical()
        .id_salt(("agent_wb_input_scroll", t.id))
        .max_height(text_max)
        .min_scrolled_height(text_max.min(if big { text_max } else { 40.0 }))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut t.input)
                    .id(id)
                    .frame(egui::Frame::NONE)
                    .hint_text(RichText::new(hint).color(p.faint))
                    .font(egui::FontId::proportional(13.0))
                    .desired_rows(rows)
                    .desired_width(f32::INFINITY)
                    .return_key(egui::KeyboardShortcut::new(
                        egui::Modifiers::SHIFT,
                        egui::Key::Enter,
                    )),
            )
        })
        .inner;
    if t.input != before {
        t.x.wb.menu_sel = 0;
        if t.x.wb.menu_closed.as_deref() != Some(t.input.as_str()) {
            t.x.wb.menu_closed = None;
        }
    }
    // with a menu open, Esc closes it: keep the keyboard here (egui would drop the focus on Esc
    // before anyone sees the key, and the chat's Esc would stop the agent)
    if r.has_focus() {
        let filter = egui::EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            tab: false,
            escape: menu(t).is_some(),
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
    }
    if std::mem::take(&mut t.x.wb.focus_input) {
        r.request_focus();
        cursor_to_end(&ctx, id, &t.input);
    }
    let enter = r.has_focus()
        && !pick
        && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
    // ⌘↩ with the keyboard elsewhere (nothing focused)
    let cmd_enter = !r.has_focus()
        && !cx.modal
        && ctx.memory(|m| m.focused().is_none())
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));

    // ---- controls
    let mut send = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        // ✨ model
        let label = crate::agents::overview::model_label(t.kind, &t.model);
        let label = if label.is_empty() {
            "Default model".to_string()
        } else {
            label
        };
        let r = button(ui, &format!("✨ {label} ▾"), Btn::Sel, true)
            .on_hover_text(format!("{}'s model for the next message", t.kind.name()));
        egui::Popup::menu(&r).show(|ui| super::header::model_menu(ui, t));
        // Chat | Plan
        ui.push_id("wb_plan", |ui| {
            if let Some(k) = segmented(ui, &["Chat", "Plan"], t.plan as usize, lk) {
                t.plan = k == 1;
            }
        })
        .response
        .on_hover_text("Plan: it proposes a plan first and changes nothing until you say go");
        options(ui, t, cx, lk);
        if button(ui, "📎", Btn::Icon, true)
            .on_hover_text("Attach a file of the agent's copy (@)")
            .clicked()
        {
            if !t.input.is_empty() && !t.input.ends_with([' ', '\n']) {
                t.input.push(' ');
            }
            t.input.push('@');
            t.x.wb.menu_closed = None;
            t.x.wb.focus_input = true;
        }
        if cfg!(target_os = "macos") {
            let busy = attach::shot_busy(&ui.ctx().clone(), shot);
            if button(ui, "📷", Btn::Icon, !busy)
                .on_hover_text(
                    "Take a screenshot of an area of the screen and attach it (⌘V pastes an image too, or drop image files here)",
                )
                .clicked()
            {
                attach::start_shot(ui.ctx(), shot);
            }
        }
        // ⤢ a big box for a long brief / ⤡ back to the small one
        if button(ui, if big { "⤡" } else { "⤢" }, Btn::Icon, true)
            .on_hover_text(if big {
                "A smaller message box"
            } else {
                "A big message box — for a long brief (Shift+Enter starts a new line)"
            })
            .clicked()
        {
            t.x.wb.big_input = !big;
            t.x.wb.focus_input = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let can = !t.input.trim().is_empty() || !t.x.wb.attached.is_empty();
            let label = if running && !steer {
                "Queue ▸"
            } else {
                "Send ▸"
            };
            let c = if can {
                p.on_accent
            } else {
                theme::alpha(p.on_accent, 0.55)
            };
            if button_parts(ui, &[(label, c)], Btn::Primary, can)
                .on_hover_text(if steer {
                    "Goes in now — it reads it at its next step (Enter)"
                } else if running {
                    "Sent when the agent finishes this step"
                } else {
                    "Send (Enter)"
                })
                .clicked()
            {
                send = true;
            }
            ui.label(
                RichText::new(format!("{}↩", theme::shortcut("")))
                    .size(11.0)
                    .color(p.faint),
            );
            // a long brief: how long it is
            if let Some(n) = model::length_note(&t.input) {
                ui.label(RichText::new(n).size(11.0).color(p.faint));
            }
        });
    });
    if (send || enter || cmd_enter) && (!t.input.trim().is_empty() || !t.x.wb.attached.is_empty()) {
        // `/btw …`: a side question, not part of the conversation
        if let Some(q) = crate::agents::btw::parse(&t.input).map(str::to_string) {
            t.input.clear();
            t.btw_ask(&q, &ctx);
            return;
        }
        let msg = model::message(&t.input, &t.x.wb.attached);
        t.input.clear();
        t.x.wb.attached.clear();
        t.say(msg, &ctx);
        t.x.wb.focus_input = true;
    }
}

/// The side chat (`/btw`) over the message box: its questions and answers, its own box,
/// Add to message, ×. Nothing here goes into the conversation.
fn btw_panel(ui: &mut egui::Ui, t: &mut Task, lk: &Look) {
    use crate::agents::btw::State;
    let p = lk.p;
    let ctx = ui.ctx().clone();
    let busy = t.x.btw.busy();
    if busy {
        ctx.request_repaint_after(std::time::Duration::from_millis(400));
    }
    let mut close = false;
    let mut ask: Option<String> = None;
    let mut add: Option<String> = None;
    let max_h = (ui.ctx().content_rect().height() * 0.4).max(160.0);
    egui::Frame::new()
        .fill(lk.tray)
        .stroke(Stroke::new(1.0, lk.card_line))
        .corner_radius(12)
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Side chat")
                        .size(12.5)
                        .strong()
                        .color(p.text_strong),
                );
                ui.label(
                    RichText::new("· doesn't go into the conversation")
                        .size(11.5)
                        .color(p.faint),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if button(ui, "×", Btn::Icon, true)
                        .on_hover_text("Close the side chat")
                        .clicked()
                    {
                        close = true;
                    }
                });
            });
            egui::ScrollArea::vertical()
                .id_salt(("agent_btw_scroll", t.id))
                .max_height(max_h)
                .stick_to_bottom(true)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for it in &t.x.btw.items {
                        ui.label(
                            RichText::new(format!("You: {}", it.q))
                                .size(12.5)
                                .color(p.subtext),
                        );
                        match &it.state {
                            State::Running if it.a.is_empty() => {
                                ui.horizontal(|ui| {
                                    ui.add(egui::Spinner::new().size(12.0));
                                    ui.label(RichText::new("Thinking…").size(12.0).color(p.faint));
                                });
                            }
                            State::Failed(e) if it.a.is_empty() => {
                                ui.label(RichText::new(format!("⚠ {e}")).size(12.0).color(p.red));
                            }
                            _ => {
                                crate::markdown::show(ui, &it.a);
                                if !matches!(it.state, State::Running)
                                    && ui
                                        .small_button("Add to message")
                                        .on_hover_text("Quote this answer in the message box")
                                        .clicked()
                                {
                                    add = Some(it.a.clone());
                                }
                            }
                        }
                        ui.add_space(4.0);
                    }
                });
            let id = egui::Id::unique(("agent_btw_input", t.id));
            let r = ui.add(
                egui::TextEdit::singleline(&mut t.x.btw.input)
                    .id(id)
                    .hint_text(if busy {
                        "Answering…"
                    } else {
                        "Ask another side question — Enter"
                    })
                    .desired_width(f32::INFINITY),
            );
            if std::mem::take(&mut t.x.btw.focus) {
                r.request_focus();
            }
            if r.lost_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                && !busy
                && !t.x.btw.input.trim().is_empty()
            {
                ask = Some(std::mem::take(&mut t.x.btw.input));
                t.x.btw.focus = true;
            }
        });
    ui.add_space(8.0);
    if let Some(q) = ask {
        t.btw_ask(&q, &ctx);
    }
    if let Some(a) = add {
        super::quote::append(
            &mut t.input,
            &super::quote::snippet(&a, false, "the side chat"),
        );
        t.x.wb.focus_input = true;
    }
    if close {
        t.btw_clear();
    }
}

/// ⚙ — what the next messages run with.
fn options(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look) {
    let p = lk.p;
    let mut on = Vec::new();
    if t.x.auto_test {
        on.push("Auto-test ✓");
    }
    if t.x.auto_pr {
        on.push("Auto PR");
    }
    if !t.run_commands {
        on.push("read-only");
    }
    let text = if t.x.testing.is_some() {
        "⚙ testing…".to_string()
    } else if on.is_empty() {
        "⚙ Options".to_string()
    } else {
        format!("⚙ {}", on.join(" · "))
    };
    let r = button(ui, &text, Btn::Sel, true).on_hover_text("Run commands, Auto-test, Auto PR");
    egui::Popup::menu(&r)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(300.0);
            ui.label(
                RichText::new("For the next messages")
                    .small()
                    .color(p.faint),
            );
            ui.checkbox(&mut t.run_commands, "Let it run commands (tests, builds …)")
                .on_hover_text("Off: it only reads and edits files");
            let has_tests = !t.x.test_cmd.trim().is_empty();
            let label = if has_tests {
                format!("Auto-test — run `{}` after every turn", t.x.test_cmd)
            } else {
                "Auto-test".to_string()
            };
            ui.add_enabled(has_tests, egui::Checkbox::new(&mut t.x.auto_test, label))
                .on_hover_text("Failures go back to the agent (up to 3 times)")
                .on_disabled_hover_text("Set a test command in Workspace setup first");
            // the ClickUp start bar may have asked for a ready one into another branch
            let label = format!(
                "Auto PR — open a {}pull request{} when it's done",
                if t.x.pr_ready { "" } else { "draft " },
                t.x.pr_base
                    .as_deref()
                    .map(|b| format!(" into {b}"))
                    .unwrap_or_default()
            );
            ui.add_enabled(!t.x.pr_opened, egui::Checkbox::new(&mut t.x.auto_pr, label))
                .on_disabled_hover_text("The pull request is open already");
            let mut sg = super::suggest_on(ui.ctx());
            if ui
                .checkbox(&mut sg, "Suggest my next message (Tab takes it)")
                .on_hover_text("After a turn, Claude Haiku guesses what you'd say next — a tiny call, under a thousand tokens. All chats.")
                .changed()
            {
                super::set_suggest(ui.ctx(), sg);
                if !sg {
                    t.x.suggest.clear();
                }
            }
            ui.separator();
            ui.label(
                RichText::new(match &t.profile {
                    Some(pr) => format!("Profile: {pr} (chosen when the chat started)"),
                    None => "Profile: the agent's default account".into(),
                })
                .small()
                .color(p.subtext),
            );
            if ui
                .button("Workspace setup…")
                .on_hover_text("Files to copy, install, run and test commands")
                .clicked()
            {
                cx.workspace_for = Some(t.repo.clone());
                ui.close();
            }
        });
}

/// The Steps tray on top of the card: next steps as chips, ⏸ / ▶, edit ▾.
fn tray(ui: &mut egui::Ui, t: &mut Task, lk: &Look) -> bool {
    let p = lk.p;
    {
        let st = &t.x.steps;
        if st.todo.is_empty() && !st.running && st.paused.is_none() {
            return false;
        }
    }
    egui::Frame::new()
        .fill(lk.tray)
        .stroke(Stroke::new(1.0, lk.line))
        .corner_radius(CornerRadius {
            nw: 10,
            ne: 10,
            sw: 0,
            se: 0,
        })
        .inner_margin(Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new("☰").size(12.0).color(p.subtext));
                ui.label(RichText::new("Steps").size(12.0).color(p.text_strong));
                let right_w = 150.0;
                let st = &t.x.steps;
                if let Some(why) = &st.paused {
                    ui.label(RichText::new("· paused").size(12.0).color(p.yellow))
                        .on_hover_text(why.as_str());
                }
                if !st.todo.is_empty() {
                    ui.label(RichText::new("· next:").size(12.0).color(p.subtext));
                }
                let n_sent = st.sent.len();
                let mut shown = 0;
                for (i, s) in st.todo.iter().enumerate() {
                    let text = format!("{}. {}", n_sent + 2 + i, super::super::first_line(s, 40));
                    let w = ui
                        .painter()
                        .layout_no_wrap(text.clone(), egui::FontId::proportional(12.0), p.text)
                        .size()
                        .x
                        + 14.0;
                    if ui.available_width() - w < right_w {
                        break;
                    }
                    let (rect, r) = ui.allocate_exact_size(vec2(w, 18.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 5.0, lk.raised);
                    ui.painter().text(
                        pos2(rect.left() + 7.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        text,
                        egui::FontId::proportional(12.0),
                        p.text,
                    );
                    r.on_hover_text(s.as_str());
                    shown += 1;
                }
                if shown < st.todo.len() {
                    ui.label(
                        RichText::new(format!("+{}", st.todo.len() - shown))
                            .size(12.0)
                            .color(p.faint),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let edit = super::text_caret(ui, "edit ▾", p.subtext)
                        .on_hover_text("Add, reorder, edit or remove steps");
                    egui::Popup::menu(&edit)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .show(|ui| {
                            ui.set_width(440.0);
                            steps::body(ui, t);
                        });
                    let st = &mut t.x.steps;
                    let (label, tip) = if st.running {
                        (
                            "⏸ Pause",
                            "Don't send the next step (the current one keeps going)",
                        )
                    } else {
                        (
                            "▶ Run",
                            "Send the next step now (or when the agent is free)",
                        )
                    };
                    if ui
                        .add_enabled(
                            st.running || !st.todo.is_empty(),
                            egui::Label::new(RichText::new(label).size(12.0).color(p.subtext))
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_text(tip)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        st.toggle_running();
                    }
                });
            });
        });
    true
}

fn menu_len(t: &Task, cx: &Cx, m: &Menu) -> usize {
    match m {
        Menu::Snippets(q) => model::snippet_hits(&cx.snippets, q).len(),
        Menu::Files(q) => {
            let _ = t;
            model::file_hits(&cx.files, q, 10).len()
        }
        Menu::Tasks(q) => model::task_hits(&cx.tasks, q, 10).len(),
    }
}

fn pick_item(t: &mut Task, cx: &mut Cx, m: &Menu, k: usize, ctx: &egui::Context) {
    match m {
        Menu::Snippets(q) => {
            let hits = model::snippet_hits(&cx.snippets, q);
            if let Some(s) = hits.get(k) {
                let cut = t.input.len() - q.len() - 1;
                t.input.truncate(cut);
                t.input.push_str(&s.text);
            }
        }
        Menu::Files(q) => {
            let hits = model::file_hits(&cx.files, q, 10);
            if let Some(f) = hits.get(k) {
                // the "@q" typed goes; the file becomes a chip
                let cut = t.input.len() - q.len() - 1;
                t.input.truncate(cut);
                let f = f.to_string();
                if !t.x.wb.attached.contains(&f) {
                    t.x.wb.attached.push(f);
                }
            }
        }
        Menu::Tasks(q) => {
            let hits = model::task_hits(&cx.tasks, q, 10);
            if let Some(pick) = hits.get(k).map(|x| (*x).clone()) {
                // the "#q" typed goes
                let cut = t.input.len() - q.len() - 1;
                t.input.truncate(cut);
                match pick.act {
                    model::PickAct::ClickUp(id) => cx.out.push(TaskAction::AddClickUpTask {
                        task: t.id,
                        repo: t.repo.clone(),
                        clickup: id,
                    }),
                    model::PickAct::Text(text) => {
                        if !t.input.is_empty() && !t.input.ends_with(char::is_whitespace) {
                            t.input.push(' ');
                        }
                        t.input.push_str(&text);
                    }
                }
            }
        }
    }
    t.x.wb.menu_sel = 0;
    t.x.wb.focus_input = true;
    cursor_to_end(ctx, input_id(t.id), &t.input);
}

/// Put the text cursor at the end (after a menu inserted text).
fn cursor_to_end(ctx: &egui::Context, id: egui::Id, text: &str) {
    let mut s = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let n = text.chars().count();
    s.cursor.set_char_range(Some(egui::text::CCursorRange::one(
        egui::text::CCursor::new(n),
    )));
    egui::TextEdit::store_state(ctx, id, s);
}

/// The `@` / `/` menu, over the card.
fn menu_popup(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look, m: Menu, card: egui::Rect) {
    let p = lk.p;
    let ctx = ui.ctx().clone();
    let mut clicked = None;
    let sel = t.x.wb.menu_sel;
    let (title, items): (&str, Vec<(String, String)>) = match &m {
        Menu::Snippets(q) => {
            let notes = crate::agents::signin::commands(t.kind);
            (
                "Commands and snippets",
                model::snippet_hits(&cx.snippets, q)
                    .into_iter()
                    .map(|s| {
                        let note = notes
                            .iter()
                            .find(|(c, _)| *c == s.name)
                            .map(|(_, n)| n.clone());
                        (
                            s.name.clone(),
                            note.unwrap_or_else(|| super::super::first_line(&s.text, 70)),
                        )
                    })
                    .collect(),
            )
        }
        Menu::Files(q) => (
            "Files in the agent's copy",
            model::file_hits(&cx.files, q, 10)
                .into_iter()
                .map(|f| (f.to_string(), String::new()))
                .collect(),
        ),
        Menu::Tasks(q) => (
            "Tasks — ClickUp ones join the chat and are sent as its next step",
            model::task_hits(&cx.tasks, q, 10)
                .into_iter()
                .map(|t| (format!("{}  {}", t.key, t.name), t.detail.clone()))
                .collect(),
        ),
    };
    if items.is_empty() && matches!(m, Menu::Snippets(_)) {
        return; // "/usr…" — not a snippet
    }
    let tasks = matches!(m, Menu::Tasks(_));
    egui::Area::new(egui::Id::unique(("agent_wb_menu", t.id)))
        .order(egui::Order::Foreground)
        .fixed_pos(pos2(card.left() + 8.0, card.top() - 4.0))
        .pivot(egui::Align2::LEFT_BOTTOM)
        .show(&ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(380.0_f32.min(card.width() - 16.0));
                ui.label(RichText::new(title).small().color(p.faint));
                if items.is_empty() {
                    ui.label(
                        RichText::new(if tasks {
                            "No task matches — open Tasks to load your ClickUp tasks"
                        } else if t.worktree_ready {
                            "No file matches"
                        } else {
                            "No files yet — the agent's copy is made with the first message"
                        })
                        .small()
                        .color(p.faint),
                    );
                }
                for (k, (name, detail)) in items.iter().enumerate() {
                    let text = if detail.is_empty() && !tasks {
                        RichText::new(name).monospace().size(12.0)
                    } else {
                        RichText::new(name).size(12.5)
                    };
                    let r = ui.add(
                        egui::Button::selectable(k == sel, text)
                            .min_size(vec2(ui.available_width(), 22.0)),
                    );
                    let r = if detail.is_empty() {
                        r
                    } else {
                        r.on_hover_text(detail.as_str())
                    };
                    if r.clicked() {
                        clicked = Some(k);
                    }
                }
                ui.label(
                    RichText::new("↑ ↓ choose  ·  Enter insert  ·  Esc close")
                        .small()
                        .color(p.faint),
                );
            });
        });
    if let Some(k) = clicked {
        pick_item(t, cx, &m, k, &ctx);
    }
}
