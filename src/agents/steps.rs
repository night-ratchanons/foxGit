//! Steps of an agent chat: messages lined up in order, each sent when the agent finishes the one
//! before ("when that's done, tell it this"). A turn that fails, or Stop, pauses them so the next
//! step doesn't pile onto broken work; ▶ goes on.
//!
//! State lives in `Task::x.steps`; [`advance`] runs from `Agents::poll` every frame, [`body`]
//! is the editor (the chat inspector's Steps tab, the composer tray's "edit ▾"; the tray itself
//! is drawn by the workbench).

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
            // the first message counts as step 1
            let (n, of) = (st.sent.len() + 1, st.sent.len() + st.todo.len() + 1);
            t.say_via(step, format!("step {n} of {of} · sent automatically"), ctx);
        }
    }
}

impl Steps {
    /// The step that failed was sent again (the agent wasn't signed in): once it's done, the
    /// rest go on as before — unless you paused them yourself.
    pub fn resume_after_retry(&mut self) {
        if self.paused.take().is_some() {
            self.running = true;
            self.in_flight = true;
        }
    }

    /// ▶ / ⏸: send the steps (again, after a pause) or hold them.
    pub fn toggle_running(&mut self) {
        self.running = !self.running;
        self.paused = None;
        self.in_flight = false;
    }
}

/// The steps editor: the ones sent (✔, ● the one the agent is on), the ones waiting (↑ ↓ Edit
/// ×), ▶ Run steps / ⏸ Pause and a box for the next one. Shown in the chat inspector's Steps
/// tab and under the composer tray's "edit ▾".
pub fn body(ui: &mut egui::Ui, t: &mut Task) {
    let agent_busy = t.runner.is_some() || t.creating.is_some() || t.x.testing.is_some();
    let st = &mut t.x.steps;
    let p = pal(ui);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Steps").strong().color(p.text_strong));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !st.sent.is_empty()
                && ui
                    .small_button("Clear done")
                    .on_hover_text("Forget the steps already sent")
                    .clicked()
            {
                st.sent.clear();
            }
            let (label, tip) = if st.running {
                (
                    "⏸ Pause",
                    "Don't send the next step (the current one keeps going)",
                )
            } else {
                (
                    "▶ Run steps",
                    "Send the next step now (or when the agent is free)",
                )
            };
            if ui
                .add_enabled(
                    st.running || !st.todo.is_empty(),
                    egui::Button::new(label).min_size(vec2(0.0, 22.0)),
                )
                .on_hover_text(tip)
                .clicked()
            {
                st.toggle_running();
            }
        });
    });
    ui.label(
        RichText::new("Sent one by one, each when the agent finishes the one before.")
            .small()
            .color(p.subtext),
    );
    ui.add_space(4.0);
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
            ui.add(
                egui::Label::new(RichText::new(first_line(s, 100)).color(if current {
                    p.text
                } else {
                    p.faint
                }))
                .truncate(),
            )
            .on_hover_text(s.as_str());
        });
    }
    // waiting ones: number, text, ↑ ↓ Edit ×
    let mut act: Option<(usize, char)> = None;
    let len = st.todo.len();
    for (i, s) in st.todo.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{}.", n_sent + i + 2))
                    .monospace()
                    .color(p.faint),
            );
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
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(first_line(s, 90)).color(p.text)).truncate(),
                    )
                    .on_hover_text(s.as_str());
                });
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
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let editing = st.editing.is_some();
        let r = ui.add(
            egui::TextEdit::multiline(&mut st.draft)
                .hint_text(if editing {
                    "Edit the step…  (Enter saves)"
                } else {
                    "Next step…  (Enter adds)"
                })
                .desired_rows(1)
                .desired_width(ui.available_width() - 76.0)
                // plain Enter adds the step; Shift+Enter is a new line
                .return_key(egui::KeyboardShortcut::new(
                    egui::Modifiers::SHIFT,
                    egui::Key::Enter,
                )),
        );
        let enter =
            r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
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
}

/// Dev only (`FOXGIT_DEMO=agentsfake:steps`): a chat with two steps sent and three waiting.
#[cfg(debug_assertions)]
pub fn demo(t: &mut Task) {
    // shown paused: a running demo would send the next step to the real agent CLI
    let st = &mut t.x.steps;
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
    fn steps_go_on_after_a_step_is_sent_again() {
        // paused by a failed step (the agent wasn't signed in) …
        let mut st = steps(&["c"], false, false);
        st.paused = Some("Paused — the last step failed.".into());
        st.resume_after_retry();
        assert!(st.running && st.paused.is_none());
        // … the step sent again is the one in flight: when it went well, the next one goes
        assert_eq!(next(&st, true, Status::Running), Next::Wait);
        assert_eq!(next(&st, false, Status::Idle), Next::Send);
        // paused by you (no reason given by itself): stays paused
        let mut held = steps(&["c"], false, false);
        held.resume_after_retry();
        assert!(!held.running);
    }

    #[test]
    fn restored_steps_wait_for_you() {
        let st = Steps::restore(vec!["a".into()]);
        assert!(!st.running && st.todo.len() == 1);
        assert_eq!(next(&st, false, Status::Idle), Next::Wait);
    }
}
