//! Cards at the end of the conversation for what the agent waits on:
//! - a permission (Claude Code wants to run a command, edit a file …): Allow · Always allow
//!   <rule> · Deny (with a note for it);
//! - a question (AskUserQuestion): its options as buttons (several for a multi-select), Other…,
//!   Send answer;
//! - a usage limit it stopped on: when it carries on by itself, Carry on now / Don't.
//!
//! With nothing else holding the keyboard, 1 / 2 / 3 pick Allow / Always / Deny (or an option).

use super::{button, Btn, Cx, Look};
use crate::agents::host::{self, Ask, Reply};
use crate::agents::Task;
use eframe::egui;
use egui::{vec2, Margin, RichText, Stroke};

/// What the cards collected this frame (answers go to the agent after drawing).
enum Out {
    Reply(String, Reply),
    ResumeNow,
    ResumeCancel,
}

pub(super) fn cards(ui: &mut egui::Ui, t: &mut Task, _cx: &mut Cx, lk: &Look) {
    let mut out: Vec<Out> = Vec::new();
    let keys_free = ui.ctx().memory(|m| m.focused().is_none());
    let asks = t.x.asks.clone();
    for (k, a) in asks.iter().enumerate() {
        // keys go to the first card only
        let keys = keys_free && k == 0;
        if a.is_question() {
            question_card(ui, t, a, lk, keys, &mut out);
        } else {
            permission_card(ui, t, a, lk, keys, &mut out);
        }
    }
    if let Some((at, _)) = &t.x.resume_at {
        resume_card(ui, t.kind.name(), *at, lk, &mut out);
    }
    for o in out {
        match o {
            Out::Reply(id, r) => {
                t.x.wb.ask_note.remove(&id);
                t.x.wb.ask_picks.retain(|(i, _), _| *i != id);
                t.answer(&id, r);
            }
            Out::ResumeNow => {
                if let Some(r) = t.x.resume_at.as_mut() {
                    r.0 = 0;
                }
            }
            Out::ResumeCancel => t.x.resume_at = None,
        }
    }
}

fn frame(lk: &Look) -> egui::Frame {
    egui::Frame::new()
        .fill(lk.panel)
        .stroke(Stroke::new(1.5, lk.p.yellow))
        .corner_radius(10.0)
        .inner_margin(Margin::symmetric(14, 11))
}

fn title(ui: &mut egui::Ui, lk: &Look, text: &str) {
    ui.horizontal(|ui| {
        crate::icons::paint(
            ui.painter(),
            "shield",
            ui.cursor().min + vec2(8.0, 9.0),
            15.0,
            lk.p.yellow,
        );
        ui.add_space(20.0);
        ui.label(
            RichText::new(text)
                .size(13.5)
                .color(lk.p.text_strong)
                .strong(),
        );
    });
}

fn permission_card(
    ui: &mut egui::Ui,
    t: &mut Task,
    a: &Ask,
    lk: &Look,
    keys: bool,
    out: &mut Vec<Out>,
) {
    let p = lk.p;
    let rule = host::suggested_rule(a);
    let name = t.kind.name();
    frame(lk).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 7.0;
        title(ui, lk, &format!("{name} wants to {}", a.verb()));
        let what = a.what();
        if !what.is_empty() {
            egui::Frame::new()
                .fill(lk.term_bg)
                .stroke(Stroke::new(1.0, lk.line))
                .corner_radius(6.0)
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let shown: String = what.chars().take(1200).collect();
                    ui.add(
                        egui::Label::new(RichText::new(shown).monospace().size(12.0).color(p.text))
                            .wrap()
                            .selectable(true),
                    );
                });
        }
        if !a.description.is_empty() && a.description != what {
            ui.label(RichText::new(&a.description).size(12.0).color(p.subtext));
        }
        let denying = t.x.wb.ask_note.contains_key(&a.id);
        if denying {
            let note = t.x.wb.ask_note.entry(a.id.clone()).or_default();
            let r = ui.add(
                egui::TextEdit::singleline(note)
                    .hint_text("Tell it what to do instead (optional) — Enter says no")
                    .desired_width(f32::INFINITY),
            );
            if !r.has_focus() && note.is_empty() {
                r.request_focus();
            }
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let note = note.clone();
            let mut back = false;
            ui.horizontal(|ui| {
                if button(ui, "Say no", Btn::Stop, true).clicked() || enter {
                    out.push(Out::Reply(a.id.clone(), Reply::Deny(note.clone())));
                }
                back = button(ui, "Back", Btn::Plain, true).clicked();
            });
            if back {
                t.x.wb.ask_note.remove(&a.id);
            }
            return;
        }
        let (k1, k2, k3) = if keys {
            ui.ctx().input_mut(|i| {
                use egui::{Key, Modifiers as M};
                (
                    i.consume_key(M::NONE, Key::Num1),
                    i.consume_key(M::NONE, Key::Num2),
                    i.consume_key(M::NONE, Key::Num3),
                )
            })
        } else {
            (false, false, false)
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let hint = |s: &str| {
                if keys {
                    format!("{s}  ·  ")
                } else {
                    String::new()
                }
            };
            if button(ui, &format!("{}Allow", hint("1")), Btn::Primary, true)
                .on_hover_text("Yes, this once")
                .clicked()
                || k1
            {
                out.push(Out::Reply(a.id.clone(), Reply::Allow(None)));
            }
            if button(
                ui,
                &format!("{}Always allow {rule}", hint("2")),
                Btn::Plain,
                true,
            )
            .on_hover_text("Yes — and don't ask again for this in this chat")
            .clicked()
                || k2
            {
                out.push(Out::Reply(a.id.clone(), Reply::Allow(Some(rule.clone()))));
            }
            if button(ui, &format!("{}Deny…", hint("3")), Btn::Plain, true)
                .on_hover_text("No — you can tell it what to do instead")
                .clicked()
                || k3
            {
                t.x.wb.ask_note.insert(a.id.clone(), String::new());
            }
        });
    });
}

fn question_card(
    ui: &mut egui::Ui,
    t: &mut Task,
    a: &Ask,
    lk: &Look,
    keys: bool,
    out: &mut Vec<Out>,
) {
    let p = lk.p;
    let name = t.kind.name();
    frame(lk).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 7.0;
        title(ui, lk, &format!("{name} asks"));
        let single = a.questions.len() == 1 && !a.questions[0].multi;
        for (qi, q) in a.questions.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                if !q.header.is_empty() {
                    super::chip(ui, &[(q.header.as_str(), p.accent_hover)], lk);
                }
                ui.label(RichText::new(&q.question).size(13.5).color(p.text_strong));
            });
            let key = (a.id.clone(), qi);
            let picked = t.x.wb.ask_picks.get(&key).cloned().unwrap_or_default();
            // 1–9 pick an option of a single question
            let pressed = if keys && single {
                ui.ctx().input_mut(|i| {
                    use egui::Key::*;
                    [Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9]
                        .iter()
                        .position(|k| i.consume_key(egui::Modifiers::NONE, *k))
                })
            } else {
                None
            };
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for (oi, (label, desc)) in q.options.iter().enumerate() {
                    let on = picked.0.contains(&oi);
                    let text = if keys && single && oi < 9 {
                        format!("{}  {label}", oi + 1)
                    } else {
                        label.clone()
                    };
                    let mut r = button(ui, &text, if on { Btn::Primary } else { Btn::Plain }, true);
                    if !desc.is_empty() {
                        r = r.on_hover_text(desc);
                    }
                    if r.clicked() || pressed == Some(oi) {
                        let e = t.x.wb.ask_picks.entry(key.clone()).or_default();
                        if q.multi {
                            if !e.0.remove(&oi) {
                                e.0.insert(oi);
                            }
                        } else {
                            e.0.clear();
                            e.0.insert(oi);
                            e.1.clear();
                        }
                    }
                }
            });
            let e = t.x.wb.ask_picks.entry(key.clone()).or_default();
            let r = ui.add(
                egui::TextEdit::singleline(&mut e.1)
                    .hint_text("Other — type your own answer")
                    .desired_width(f32::INFINITY),
            );
            if r.changed() && !e.1.is_empty() && !q.multi {
                e.0.clear();
            }
        }
        let answers: Vec<(String, String)> = a
            .questions
            .iter()
            .enumerate()
            .filter_map(|(qi, q)| {
                let (picks, other) =
                    t.x.wb
                        .ask_picks
                        .get(&(a.id.clone(), qi))
                        .cloned()
                        .unwrap_or_default();
                let mut v: Vec<String> = q
                    .options
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| picks.contains(i))
                    .map(|(_, o)| o.0.clone())
                    .collect();
                if !other.trim().is_empty() {
                    v.push(other.trim().to_string());
                }
                (!v.is_empty()).then(|| (q.question.clone(), v.join(", ")))
            })
            .collect();
        let ready = answers.len() == a.questions.len();
        ui.horizontal(|ui| {
            if button(ui, "Send answer", Btn::Primary, ready)
                .on_disabled_hover_text("Answer every question first")
                .clicked()
            {
                out.push(Out::Reply(a.id.clone(), Reply::Answers(answers.clone())));
            }
            if button(ui, "Skip", Btn::Plain, true)
                .on_hover_text("Don't answer — it carries on without")
                .clicked()
            {
                out.push(Out::Reply(
                    a.id.clone(),
                    Reply::Deny(
                        "The user skipped the question — carry on as you think best.".into(),
                    ),
                ));
            }
        });
    });
}

fn resume_card(ui: &mut egui::Ui, name: &str, at: i64, lk: &Look, out: &mut Vec<Out>) {
    let p = lk.p;
    let now = chrono::Utc::now().timestamp();
    let when = chrono::DateTime::from_timestamp(at, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default();
    let left = (at - now).max(0);
    let left = if left >= 3600 {
        format!("{}h {:02}m", left / 3600, (left % 3600) / 60)
    } else {
        format!("{} min", (left / 60).max(1))
    };
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(30));
    egui::Frame::new()
        .fill(lk.panel)
        .stroke(Stroke::new(1.0, lk.line))
        .corner_radius(10.0)
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "⏸ {name} hit its usage limit — it carries on by itself at {when} (in {left})"
                    ))
                    .size(13.0)
                    .color(p.yellow),
                );
                if button(ui, "Carry on now", Btn::Plain, true)
                    .on_hover_text("Try now (another profile or a reset may have freed it)")
                    .clicked()
                {
                    out.push(Out::ResumeNow);
                }
                if button(ui, "Don't", Btn::Plain, true)
                    .on_hover_text("Leave it stopped")
                    .clicked()
                {
                    out.push(Out::ResumeCancel);
                }
            });
        });
}
