//! Steps of an agent chat: messages lined up in order, each sent when the agent finishes the one
//! before ("when that's done, tell it this"). A turn that fails, or Stop, pauses them so the next
//! step doesn't pile onto broken work; ▶ goes on.
//!
//! State lives in `Task::x.steps`; [`advance`] runs from `Agents::poll` every frame, [`panel`]
//! is drawn above the chat's message box and [`toggle_button`] sits in the row under it.

use super::{first_line, Status, Task};
use crate::theme::pal;
use eframe::egui;
use egui::{vec2, RichText};

#[derive(Clone, Debug, Default)]
pub struct Steps {
    /// Waiting to be sent, in order.
    pub todo: Vec<String>,
    /// Sent already, oldest first (shown ticked).
    pub sent: Vec<String>,
    /// Send the next step whenever the agent is free.
    pub running: bool,
    /// Why they paused by themselves (the last step failed / was stopped).
    pub paused: Option<String>,
    /// The panel is shown.
    pub open: bool,
    /// The "next step" box.
    pub draft: String,
    /// The step being edited (its text is in `draft`), with its place in `todo`.
    editing: Option<usize>,
    /// A step sent by [`advance`] whose turn hasn't been looked at yet.
    in_flight: bool,
}

impl Steps {
    /// Steps restored from a saved chat (paused: nothing runs by itself after a restart).
    pub fn restore(todo: Vec<String>) -> Self {
        Self {
            open: !todo.is_empty(),
            todo,
            ..Default::default()
        }
    }
}

/// What to do now that the agent may be free (pure, so it's testable without a running agent).
#[derive(Debug, PartialEq)]
enum Next {
    Wait,
    /// The step that was sent failed / was stopped: pause with this reason.
    Pause(&'static str),
    /// Send `todo[0]`.
    Send,
    /// Everything was sent and finished.
    AllDone,
}

fn next(st: &Steps, busy: bool, status: Status) -> Next {
    if busy {
        return Next::Wait;
    }
    if st.in_flight && st.running {
        match status {
            Status::Failed => {
                return Next::Pause(
                    "Paused — the last step failed. Sort it out (or tell the agent), then press ▶ to go on.",
                )
            }
            Status::Stopped => return Next::Pause("Paused — you stopped the last step. ▶ goes on."),
            _ => {}
        }
    }
    if !st.running {
        return Next::Wait;
    }
    if st.todo.is_empty() {
        Next::AllDone
    } else {
        Next::Send
    }
}

/// Send the next step when the agent has finished (called every frame from `Agents::poll`).
pub fn advance(t: &mut Task, ctx: &egui::Context) {
    // a turn, the copy being made, the auto-tests, or messages you queued go first
    let busy =
        t.runner.is_some() || t.creating.is_some() || t.x.testing.is_some() || !t.queue.is_empty();
    match next(&t.x.steps, busy, t.status) {
        Next::Wait => {}
        Next::Pause(why) => {
            let st = &mut t.x.steps;
            st.in_flight = false;
            st.running = false;
            st.paused = Some(why.into());
        }
        Next::AllDone => {
            let st = &mut t.x.steps;
            st.in_flight = false;
            st.running = false;
        }
        Next::Send => {
            let st = &mut t.x.steps;
            let step = st.todo.remove(0);
            st.sent.push(step.clone());
            st.in_flight = true;
            t.say(step, ctx);
        }
    }
}

/// "☰ Steps" in the row under the message box: show / hide the panel.
pub fn toggle_button(ui: &mut egui::Ui, t: &mut Task) {
    let st = &mut t.x.steps;
    let label = if st.todo.is_empty() {
        "☰ Steps".to_string()
    } else {
        format!("☰ Steps ({})", st.todo.len())
    };
    if ui
        .add(egui::Button::selectable(
            st.open,
            RichText::new(label).small(),
        ))
        .on_hover_text("Line up messages: each one is sent when the agent finishes the one before")
        .clicked()
    {
        st.open = !st.open;
    }
}

/// The steps panel above the message box.
pub fn panel(ui: &mut egui::Ui, t: &mut Task) {
    let agent_busy = t.runner.is_some() || t.creating.is_some() || t.x.testing.is_some();
    let st = &mut t.x.steps;
    if !st.open {
        return;
    }
    let p = pal(ui);
    egui::Frame::new()
        .fill(p.raised)
        .stroke(egui::Stroke::new(1.0, p.border))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Steps").strong().color(p.text_strong));
                ui.label(
                    RichText::new("sent one by one, each when the agent finishes the one before")
                        .small()
                        .color(p.subtext),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button("×")
                        .on_hover_text("Hide the panel (the steps stay)")
                        .clicked()
                    {
                        st.open = false;
                    }
                    if !st.sent.is_empty()
                        && ui
                            .small_button("Clear done")
                            .on_hover_text("Forget the steps already sent")
                            .clicked()
                    {
                        st.sent.clear();
                    }
                    let (label, tip) = if st.running {
                        ("⏸ Pause", "Don't send the next step (the current one keeps going)")
                    } else {
                        ("▶ Run steps", "Send the next step now (or when the agent is free)")
                    };
                    if ui
                        .add_enabled(
                            st.running || !st.todo.is_empty(),
                            egui::Button::new(label).min_size(vec2(0.0, 22.0)),
                        )
                        .on_hover_text(tip)
                        .clicked()
                    {
                        st.running = !st.running;
                        st.paused = None;
                        st.in_flight = false;
                    }
                });
            });
            if let Some(why) = &st.paused {
                ui.label(RichText::new(format!("⏸ {why}")).small().color(p.yellow));
            }
            // sent ones: ✔, the one the agent is on: ●
            let n_sent = st.sent.len();
            for (i, s) in st.sent.iter().enumerate() {
                let current = i + 1 == n_sent && st.in_flight && agent_busy;
                ui.horizontal(|ui| {
                    let (mark, color) = if current {
                        ("●", p.accent_hover)
                    } else {
                        ("✔", p.green)
                    };
                    ui.label(RichText::new(mark).color(color));
                    ui.label(
                        RichText::new(first_line(s, 100))
                            .color(if current { p.text } else { p.faint }),
                    )
                    .on_hover_text(s.as_str());
                });
            }
            // waiting ones: number, text, ↑ ↓ ✎ ✕
            let mut act: Option<(usize, char)> = None;
            let len = st.todo.len();
            for (i, s) in st.todo.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{}.", n_sent + i + 1))
                            .monospace()
                            .color(p.faint),
                    );
                    ui.label(RichText::new(first_line(s, 90)).color(p.text))
                        .on_hover_text(s.as_str());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("×").on_hover_text("Remove").clicked() {
                            act = Some((i, 'x'));
                        }
                        if ui.small_button("Edit").clicked() {
                            act = Some((i, 'e'));
                        }
                        if ui
                            .add_enabled(i + 1 < len, egui::Button::new("↓").small())
                            .on_hover_text("Later")
                            .clicked()
                        {
                            act = Some((i, 'd'));
                        }
                        if ui
                            .add_enabled(i > 0, egui::Button::new("↑").small())
                            .on_hover_text("Sooner")
                            .clicked()
                        {
                            act = Some((i, 'u'));
                        }
                    });
                });
            }
            if let Some((i, a)) = act {
                match a {
                    'x' => {
                        st.todo.remove(i);
                    }
                    'e' => {
                        // back into the box; Save puts it where it was
                        st.draft = st.todo.remove(i);
                        st.editing = Some(i);
                    }
                    'u' => st.todo.swap(i, i - 1),
                    'd' => st.todo.swap(i, i + 1),
                    _ => {}
                }
            }
            if st.todo.is_empty() && st.sent.is_empty() {
                ui.label(
                    RichText::new(
                        "Add what the agent should do next, in order — e.g. “Now write tests for it”, \
                         then “Run the tests and fix what fails”, then “Commit with a clear message”.",
                    )
                    .small()
                    .color(p.faint),
                );
            }
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let editing = st.editing.is_some();
                let r = ui.add(
                    egui::TextEdit::multiline(&mut st.draft)
                        .hint_text(if editing {
                            "Edit the step…  (Enter saves)"
                        } else {
                            "Next step…  (Enter adds · Shift+Enter new line)"
                        })
                        .desired_rows(1)
                        .desired_width(ui.available_width() - 76.0)
                        // plain Enter adds the step; Shift+Enter is a new line
                        .return_key(egui::KeyboardShortcut::new(
                            egui::Modifiers::SHIFT,
                            egui::Key::Enter,
                        )),
                );
                let enter = r.has_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
                let add = ui
                    .add_enabled(
                        !st.draft.trim().is_empty(),
                        egui::Button::new(if editing { "Save" } else { "+ Add" })
                            .min_size(vec2(64.0, 24.0)),
                    )
                    .clicked();
                if (add || enter) && !st.draft.trim().is_empty() {
                    let text = st.draft.trim().to_string();
                    match st.editing.take() {
                        Some(i) => st.todo.insert(i.min(st.todo.len()), text),
                        None => st.todo.push(text),
                    }
                    st.draft.clear();
                    r.request_focus();
                }
            });
        });
    ui.add_space(4.0);
}

/// Dev only (`FOXGIT_DEMO=agentsfake:steps`): a chat with two steps sent and three waiting.
#[cfg(debug_assertions)]
pub fn demo(t: &mut Task) {
    // shown paused: a running demo would send the next step to the real agent CLI
    let st = &mut t.x.steps;
    st.open = true;
    st.sent = vec![
        "Write tests for the orders API".into(),
        "Run the tests and fix what fails".into(),
    ];
    st.todo = vec![
        "Add pagination to GET /orders (page, per_page) with tests".into(),
        "Update the README's API section".into(),
        "Commit with a clear message".into(),
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(todo: &[&str], running: bool, in_flight: bool) -> Steps {
        Steps {
            todo: todo.iter().map(|s| s.to_string()).collect(),
            running,
            in_flight,
            ..Default::default()
        }
    }

    #[test]
    fn sends_the_next_step_only_when_the_agent_is_free() {
        let st = steps(&["b", "c"], true, true);
        assert_eq!(next(&st, true, Status::Running), Next::Wait);
        assert_eq!(next(&st, false, Status::Idle), Next::Send);
        assert_eq!(
            next(&steps(&[], true, true), false, Status::Idle),
            Next::AllDone
        );
        assert_eq!(
            next(&steps(&["b"], false, false), false, Status::Idle),
            Next::Wait,
            "paused"
        );
    }

    #[test]
    fn a_failed_or_stopped_step_pauses_the_rest() {
        let st = steps(&["c"], true, true);
        assert!(matches!(next(&st, false, Status::Failed), Next::Pause(_)));
        assert!(matches!(next(&st, false, Status::Stopped), Next::Pause(_)));
        // ▶ again after a failure (in_flight cleared): goes on even though the status says Failed
        assert_eq!(
            next(&steps(&["c"], true, false), false, Status::Failed),
            Next::Send
        );
    }

    #[test]
    fn restored_steps_wait_for_you() {
        let st = Steps::restore(vec!["a".into()]);
        assert!(st.open && !st.running);
        assert_eq!(next(&st, false, Status::Idle), Next::Wait);
    }
}
