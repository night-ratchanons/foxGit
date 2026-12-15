//! What an agent runs in the background — Claude Code's `Bash` with `run_in_background`,
//! `Monitor`, a background agent … From its stream-json `system` events (seen with Claude Code
//! 2.1.330): `background_tasks_changed` (the whole set running now), `task_updated` (a status
//! patch) and `task_notification` (it ended, with a summary — the agent then carries on in the
//! same run). Claude Code keeps the run open while they work, after the turn's answer; FoxLayers
//! keeps its stdin open meanwhile, so a message typed then goes straight in as a new turn and
//! the tasks carry on (`spawn_run`, `Runner::idle_since`); stdin is closed once the last one
//! ended, or after `BG_IDLE` (then Claude Code stops what's left); a run that ends stops whatever
//! is left.
//!
//! `Background` = `Extra::bg` (for this run only, never saved): the strip over the message box
//! (`strip`), the live line ("waiting on 2 background tasks"), the Dashboard's cards and pulses.

use super::workbench::{self, Look};
use eframe::egui;
use egui::RichText;
use serde_json::Value;
use std::time::Instant;

/// What a stream line says about background tasks.
#[derive(Clone, Debug, PartialEq)]
pub enum BgEv {
    /// The tasks running in the background now — all of them.
    Running(Vec<Seen>),
    /// One ended (`completed` / `failed` / `killed` …), with what it says about it.
    Ended {
        id: String,
        status: String,
        summary: String,
    },
}

/// A background task as the agent lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub id: String,
    /// `local_bash`, `local_agent`, `monitor` …
    pub kind: String,
    pub what: String,
}

/// Claude Code's `system` lines about background tasks (None = not one of those).
pub fn parse_claude(v: &Value) -> Option<BgEv> {
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or("").trim().to_string();
    match v["subtype"].as_str()? {
        "background_tasks_changed" => Some(BgEv::Running(
            v["tasks"]
                .as_array()?
                .iter()
                .filter_map(|t| {
                    let id = s(t, "task_id");
                    (!id.is_empty()).then(|| Seen {
                        id,
                        kind: s(t, "task_type"),
                        what: s(t, "description"),
                    })
                })
                .collect(),
        )),
        "task_updated" => {
            let status = s(&v["patch"], "status");
            (!status.is_empty() && status != "running").then(|| BgEv::Ended {
                id: s(v, "task_id"),
                status,
                summary: String::new(),
            })
        }
        "task_notification" => Some(BgEv::Ended {
            id: s(v, "task_id"),
            status: s(v, "status"),
            summary: s(v, "summary"),
        }),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    Done,
    Failed,
    /// Killed — by the agent, by Stop, or because the run ended.
    Stopped,
}

impl State {
    fn of(status: &str) -> State {
        match status {
            "completed" | "done" | "success" => State::Done,
            "failed" | "error" => State::Failed,
            "running" | "pending" => State::Running,
            _ => State::Stopped,
        }
    }
}

#[derive(Clone, Debug)]
pub struct BgTask {
    pub id: String,
    pub kind: String,
    pub what: String,
    pub state: State,
    pub started: Instant,
    pub ended: Option<Instant>,
    pub summary: String,
}

impl BgTask {
    /// How long it ran (or runs).
    pub fn secs(&self, now: Instant) -> u64 {
        self.ended
            .unwrap_or(now)
            .saturating_duration_since(self.started)
            .as_secs()
    }
}

/// A chat's background tasks this run.
#[derive(Default)]
pub struct Background {
    pub tasks: Vec<BgTask>,
    /// The strip's list is unfolded.
    pub open: bool,
}

impl Background {
    pub fn apply(&mut self, ev: BgEv, now: Instant) {
        match ev {
            BgEv::Running(set) => {
                for s in &set {
                    match self.tasks.iter_mut().find(|t| t.id == s.id) {
                        Some(t) => {
                            if !s.what.is_empty() {
                                t.what.clone_from(&s.what);
                            }
                        }
                        None => self.tasks.push(BgTask {
                            id: s.id.clone(),
                            kind: s.kind.clone(),
                            what: s.what.clone(),
                            state: State::Running,
                            started: now,
                            ended: None,
                            summary: String::new(),
                        }),
                    }
                }
                // gone from the set without a word: it ended (how isn't known — done)
                for t in &mut self.tasks {
                    if t.state == State::Running && !set.iter().any(|s| s.id == t.id) {
                        t.state = State::Done;
                        t.ended = Some(now);
                    }
                }
            }
            BgEv::Ended {
                id,
                status,
                summary,
            } => {
                if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                    let state = State::of(&status);
                    if state != State::Running {
                        t.state = state;
                        t.ended.get_or_insert(now);
                    }
                    if !summary.is_empty() {
                        t.summary = summary;
                    }
                }
            }
        }
    }

    /// Working now.
    pub fn running(&self) -> usize {
        self.tasks
            .iter()
            .filter(|t| t.state == State::Running)
            .count()
    }

    /// The run ended (or was stopped): nothing of it runs any more.
    pub fn run_ended(&mut self, now: Instant) {
        for t in &mut self.tasks {
            if t.state == State::Running {
                t.state = State::Stopped;
                t.ended = Some(now);
                if t.summary.is_empty() {
                    t.summary = "Stopped when the agent's run ended".into();
                }
            }
        }
    }

    /// A new turn: last run's list goes.
    pub fn clear(&mut self) {
        self.tasks.clear();
        self.open = false;
    }
}

/// "Shell" for `local_bash` …
pub fn kind_label(kind: &str) -> String {
    let k = kind.to_ascii_lowercase();
    if k.contains("bash") || k.contains("shell") {
        "Shell".into()
    } else if k.contains("monitor") {
        "Monitor".into()
    } else if k.contains("agent") {
        "Agent".into()
    } else if k.contains("workflow") {
        "Workflow".into()
    } else if k.is_empty() {
        "Task".into()
    } else {
        let k = k.trim_start_matches("local_").replace('_', " ");
        let mut c = k.chars();
        c.next()
            .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
            .unwrap_or_default()
    }
}

/// "2 background tasks" / "1 background task".
pub fn count_text(n: usize) -> String {
    format!("{n} background task{}", if n == 1 { "" } else { "s" })
}

/// The live line while only background tasks keep the run going.
pub fn waiting_text(bg: &Background) -> Option<String> {
    let n = bg.running();
    (n > 0).then(|| {
        let first = bg
            .tasks
            .iter()
            .find(|t| t.state == State::Running && !t.what.is_empty())
            .map(|t| format!(" · {}", t.what))
            .unwrap_or_default();
        format!("waiting on {}{first}", count_text(n))
    })
}

impl super::Task {
    /// Its answer is in, but the run goes on for its background tasks: "waiting on 2 background
    /// tasks · Run the dev server" (the live line, the Dashboard's pulse).
    pub(in crate::agents) fn waiting_on_background(&self) -> Option<String> {
        self.runner
            .as_ref()
            .filter(|r| r.got_result)
            .and_then(|_| waiting_text(&self.x.bg))
    }

    /// Background tasks running now (only while its run is on).
    pub(in crate::agents) fn background_running(&self) -> usize {
        if self.runner.is_some() {
            self.x.bg.running()
        } else {
            0
        }
    }
}

impl super::Agents {
    /// Dev only (`FOXGIT_DEMO=…,agentsfake:workbench,background[:open]`): the open chat runs a
    /// Monitor and a dev server in the background, a test run there has finished, and its answer
    /// is in (the live line waits on them); `open` = the strip's list unfolded. Nothing runs.
    #[cfg(debug_assertions)]
    pub fn demo_background(&mut self, id: u64, open: bool) {
        let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let now = Instant::now();
        let ago = |s: u64| {
            now.checked_sub(std::time::Duration::from_secs(s))
                .unwrap_or(now)
        };
        let seen = |id: &str, kind: &str, what: &str| Seen {
            id: id.into(),
            kind: kind.into(),
            what: what.into(),
        };
        t.x.bg.clear();
        t.x.bg.apply(
            BgEv::Running(vec![
                seen("b1", "monitor", "Watch the v0.7.2 release build"),
                seen("b2", "local_bash", "pnpm dev"),
                seen("b3", "local_bash", "Run the test suite"),
            ]),
            ago(312),
        );
        t.x.bg.tasks[1].started = ago(95);
        t.x.bg.tasks[2].started = ago(140);
        t.apply(super::Ev::Bg(BgEv::Ended {
            id: "b3".into(),
            status: "completed".into(),
            summary: "Background command \"Run the test suite\" completed (exit code 0)".into(),
        }));
        if let Some(e) = t.x.bg.tasks[2].ended.as_mut() {
            *e = ago(20);
        }
        t.x.bg.open = open;
        if let Some(r) = t.runner.as_mut() {
            r.got_result = true;
        }
    }
}

/// "1:05" / "12s".
fn clock(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}:{:02}", secs / 60, secs % 60)
    } else {
        format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
    }
}

/// The strip over the message box: "⟳ 2 background tasks running · Run the dev server" with
/// the list under it when unfolded — each task's state, what it is, how long, and what it said
/// when it ended. Nothing when the run had none.
pub fn strip(ui: &mut egui::Ui, bg: &mut Background, lk: &Look) {
    if bg.tasks.is_empty() {
        return;
    }
    let p = lk.p;
    let now = Instant::now();
    let running = bg.running();
    if running > 0 {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(500));
    }
    let done = bg.tasks.len() - running;
    egui::Frame::new()
        .fill(lk.panel)
        .stroke(egui::Stroke::new(1.0, p.border))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut toggle = false;
            ui.horizontal(|ui| {
                if running > 0 {
                    ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                } else {
                    ui.label(RichText::new("✓").size(12.0).color(p.green));
                }
                let mut text = if running > 0 {
                    format!("{} running", count_text(running))
                } else {
                    format!("{} finished", count_text(done))
                };
                if running > 0 && done > 0 {
                    text.push_str(&format!(" · {done} finished"));
                }
                if let Some(t) = bg.tasks.iter().find(|t| t.state == State::Running) {
                    if !bg.open && !t.what.is_empty() {
                        text.push_str(&format!(" · {}", t.what));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let caret = if bg.open { "Hide ▴" } else { "Details ▾" };
                    toggle |= workbench::text_caret(ui, caret, p.subtext).clicked();
                    if running == 0 && ui.small_button("Clear").clicked() {
                        bg.tasks.clear();
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        toggle |= ui
                            .add(
                                egui::Label::new(RichText::new(text).size(12.5).color(p.text))
                                    .truncate()
                                    .sense(egui::Sense::click()),
                            )
                            .on_hover_text(
                                "What the agent runs in the background. It carries on with each \
                                 one's result when it ends; they stop when its run ends.",
                            )
                            .clicked();
                    });
                });
            });
            if toggle {
                bg.open = !bg.open;
            }
            if bg.tasks.is_empty() {
                return;
            }
            if !bg.open {
                return;
            }
            ui.add_space(4.0);
            for t in &bg.tasks {
                ui.horizontal(|ui| {
                    let (mark, color) = match t.state {
                        State::Running => ("●", p.accent),
                        State::Done => ("✓", p.green),
                        State::Failed => ("✗", p.red),
                        State::Stopped => ("■", p.faint),
                    };
                    ui.label(RichText::new(mark).size(11.0).color(color));
                    workbench::pill(ui, &kind_label(&t.kind), p.subtext, lk.raised, lk.line);
                    let what = if t.what.is_empty() { &t.id } else { &t.what };
                    let r = ui.add(
                        egui::Label::new(RichText::new(what).size(12.5).color(p.text)).truncate(),
                    );
                    if !t.summary.is_empty() {
                        r.on_hover_text(&t.summary);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let when = match t.state {
                            State::Running => clock(t.secs(now)),
                            State::Done => format!("done · {}", clock(t.secs(now))),
                            State::Failed => format!("failed · {}", clock(t.secs(now))),
                            State::Stopped => format!("stopped · {}", clock(t.secs(now))),
                        };
                        ui.label(RichText::new(when).size(11.5).color(p.faint));
                    });
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn line(s: &str) -> Value {
        serde_json::from_str(s).unwrap()
    }

    /// The lines Claude Code 2.1.330 printed for `sleep 4; echo bg-done` run in the background.
    #[test]
    fn claude_code_background_lines() {
        let changed = line(
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bv90146ir","run_id":"0mxnkjgsg-0ae1c52c","task_type":"local_bash","description":"Run delayed echo in background"}],"uuid":"f3","session_id":"e4"}"#,
        );
        assert_eq!(
            parse_claude(&changed),
            Some(BgEv::Running(vec![Seen {
                id: "bv90146ir".into(),
                kind: "local_bash".into(),
                what: "Run delayed echo in background".into(),
            }]))
        );
        let updated = line(
            r#"{"type":"system","subtype":"task_updated","task_id":"bv90146ir","run_id":"0mxnkjgsg-0ae1c52c","patch":{"status":"completed","end_time":1797270653802},"uuid":"71","session_id":"e4"}"#,
        );
        assert!(
            matches!(parse_claude(&updated), Some(BgEv::Ended { ref status, .. }) if status == "completed")
        );
        let note = line(
            r#"{"type":"system","subtype":"task_notification","task_id":"bv90146ir","run_id":"0mxnkjgsg-0ae1c52c","tool_use_id":"toolu_0117","status":"completed","output_file":"/private/tmp/x.output","summary":"Background command \"Run delayed echo in background\" completed (exit code 0)","uuid":"1e","session_id":"e4"}"#,
        );
        assert_eq!(
            parse_claude(&note),
            Some(BgEv::Ended {
                id: "bv90146ir".into(),
                status: "completed".into(),
                summary:
                    "Background command \"Run delayed echo in background\" completed (exit code 0)"
                        .into(),
            })
        );
        let empty = line(r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#);
        assert_eq!(parse_claude(&empty), Some(BgEv::Running(vec![])));
        // task_started only says what background_tasks_changed says too
        let started = line(
            r#"{"type":"system","subtype":"task_started","task_id":"bv90146ir","is_backgrounded":true,"task_type":"local_bash"}"#,
        );
        assert_eq!(parse_claude(&started), None);
    }

    #[test]
    fn a_run_s_background_tasks_come_and_go() {
        let t0 = Instant::now();
        let mut bg = Background::default();
        let seen = |id: &str, what: &str| Seen {
            id: id.into(),
            kind: "local_bash".into(),
            what: what.into(),
        };
        bg.apply(
            BgEv::Running(vec![seen("a", "dev server"), seen("b", "tests")]),
            t0,
        );
        assert_eq!(bg.running(), 2);
        assert_eq!(
            waiting_text(&bg).as_deref(),
            Some("waiting on 2 background tasks · dev server")
        );
        // b ends with a summary, then leaves the set
        let t1 = t0 + Duration::from_secs(75);
        bg.apply(
            BgEv::Ended {
                id: "b".into(),
                status: "failed".into(),
                summary: "exit code 1".into(),
            },
            t1,
        );
        bg.apply(BgEv::Running(vec![seen("a", "dev server")]), t1);
        assert_eq!(bg.running(), 1);
        let b = bg.tasks.iter().find(|t| t.id == "b").unwrap();
        assert_eq!(
            (b.state, b.summary.as_str()),
            (State::Failed, "exit code 1")
        );
        assert_eq!(b.secs(t1 + Duration::from_secs(30)), 75);
        // the run ends: what's left was stopped
        bg.run_ended(t1);
        assert_eq!(bg.running(), 0);
        assert_eq!(bg.tasks[0].state, State::Stopped);
        assert_eq!(waiting_text(&bg), None);
        // gone from the set without a notification: done
        let mut bg = Background::default();
        bg.apply(BgEv::Running(vec![seen("c", "")]), t0);
        bg.apply(BgEv::Running(vec![]), t1);
        assert_eq!(bg.tasks[0].state, State::Done);
        assert_eq!(waiting_text(&bg), None);
    }

    #[test]
    fn labels() {
        assert_eq!(kind_label("local_bash"), "Shell");
        assert_eq!(kind_label("local_agent"), "Agent");
        assert_eq!(kind_label("monitor"), "Monitor");
        assert_eq!(kind_label("remote_session"), "Remote session");
        assert_eq!(kind_label(""), "Task");
        assert_eq!(count_text(1), "1 background task");
        assert_eq!(clock(5), "5s");
        assert_eq!(clock(125), "2:05");
        assert_eq!(clock(3725), "1:02:05");
    }
}
