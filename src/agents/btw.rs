//! Side questions (`/btw <question>` in a chat's message box): asked of the chat's agent without
//! going into its conversation. Claude Code forks the chat's session (`--resume <id>
//! --fork-session`), so it knows everything the chat knows; follow-ups continue that fork. The
//! other agents get the end of the conversation in the prompt. Read-only: they run in plan mode
//! (commands off), and anything Claude Code asks permission for is said no to. The answers show
//! in a panel over the message box (`workbench/composer.rs`), with "Add to message".

use super::{host, spawn_run, AgentKind, Ev, Line, Msg, Role, RunOpts, RunSpec, Runner, Task};
use eframe::egui;

/// A chat's side questions (not saved).
#[derive(Default)]
pub struct Btw {
    /// The panel is shown.
    pub open: bool,
    pub items: Vec<Item>,
    /// The fork's session (follow-ups continue it).
    session: Option<String>,
    run: Option<Runner>,
    /// The panel's own message box.
    pub input: String,
    /// Put the keyboard in the panel's box next frame.
    pub focus: bool,
}

pub struct Item {
    pub q: String,
    pub a: String,
    pub state: State,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Running,
    Done,
    Failed(String),
}

impl Btw {
    pub fn busy(&self) -> bool {
        self.run.is_some()
    }
}

/// `/btw what does X do?` → the question (None = not a side question; "" = just `/btw`).
pub fn parse(msg: &str) -> Option<&str> {
    let m = msg.trim_start();
    let rest = m.strip_prefix("/btw")?;
    if !(rest.is_empty() || rest.starts_with(char::is_whitespace)) {
        return None;
    }
    Some(rest.trim())
}

/// The prompt for an agent that can't fork the chat: the end of the conversation, then the
/// question.
pub fn context_prompt(log: &[Line], q: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut total = 0;
    for l in log.iter().rev() {
        let who = match l.role {
            Role::You => "User",
            Role::Agent => "Agent",
            _ => continue,
        };
        let text: String = l.text.chars().take(1500).collect();
        total += text.len();
        if total > 8000 || parts.len() >= 10 {
            break;
        }
        parts.push(format!("{who}: {text}"));
    }
    parts.reverse();
    format!(
        "A side question about the conversation below. Answer it briefly. Don't change any files and don't run commands that change anything.\n\nThe conversation so far:\n{}\n\nThe side question: {q}",
        parts.join("\n\n")
    )
}

impl Task {
    /// Ask a side question (opens the panel).
    pub(in crate::agents) fn btw_ask(&mut self, q: &str, ctx: &egui::Context) {
        self.x.btw.open = true;
        let q = q.trim();
        if q.is_empty() {
            self.x.btw.focus = true;
            return;
        }
        if self.x.btw.busy() {
            return;
        }
        let Some(exe) = self.exe() else {
            self.x.btw.items.push(Item {
                q: q.to_string(),
                a: String::new(),
                state: State::Failed(format!("{} isn't installed", self.kind.name())),
            });
            return;
        };
        let claude = self.kind == AgentKind::Claude;
        let (prompt, resume, fork) = if claude {
            match (&self.x.btw.session, &self.session) {
                (Some(s), _) => (q.to_string(), Some(s.clone()), false),
                (None, Some(s)) => (q.to_string(), Some(s.clone()), true),
                (None, None) => (context_prompt(&self.log, q), None, false),
            }
        } else {
            (context_prompt(&self.log, q), None, false)
        };
        let spec = RunSpec {
            kind: self.kind,
            exe,
            repo: self.repo.clone(),
            worktree: self.worktree.clone(),
            branch: self.branch.clone(),
            base: self.base.clone(),
            create: false,
            prompt,
            resume,
            opts: RunOpts {
                run_commands: false,
                model: self.model.clone(),
                plan: true,
                effort: String::new(),
            },
            envs: self.envs.clone(),
            setup: None,
            checkpoint: None,
            fork,
        };
        self.x.btw.items.push(Item {
            q: q.to_string(),
            a: String::new(),
            state: State::Running,
        });
        self.x.btw.run = Some(spawn_run(spec, ctx.clone()));
    }

    /// Read the side question's run.
    pub(in crate::agents) fn poll_btw(&mut self) {
        let msgs: Vec<Msg> = match &self.x.btw.run {
            Some(r) => r.rx.try_iter().collect(),
            None => return,
        };
        let claude = self.kind == AgentKind::Claude;
        for m in msgs {
            let item = self.x.btw.items.last_mut();
            match m {
                Msg::Ev(Ev::Say(t)) => {
                    if let Some(it) = item {
                        if !it.a.is_empty() {
                            it.a.push_str("\n\n");
                        }
                        it.a.push_str(&t);
                    }
                }
                Msg::Ev(Ev::SayDelta(d)) => {
                    if let Some(it) = item {
                        it.a.push_str(&d);
                    }
                }
                Msg::Ev(Ev::Session(id)) if claude => self.x.btw.session = Some(id),
                Msg::Ev(Ev::Result { ok, text, .. }) => {
                    if let Some(it) = item {
                        if it.a.trim().is_empty() {
                            it.a = text.unwrap_or_default();
                        }
                        if !ok && it.state == State::Running {
                            it.state = State::Failed("The agent stopped with an error".into());
                        }
                    }
                }
                // read-only: whatever it asks permission for is a no
                Msg::Ev(Ev::Ask(a)) => {
                    let line = if a.is_question() {
                        host::deny_line(&a, "This is a side question — answer it without asking.")
                    } else {
                        host::deny_line(
                            &a,
                            "This is a side question: answer it from what you know and can read, without running or changing anything.",
                        )
                    };
                    if let Some(r) = &self.x.btw.run {
                        r.with_io(|io| io.write(&line));
                    }
                }
                Msg::Ev(Ev::Usage(u)) => self.add_usage(u),
                Msg::Ev(Ev::Fail(e)) | Msg::Failed(e) => {
                    if let Some(it) = item {
                        it.state = State::Failed(e);
                    }
                }
                Msg::Exited(_) => {
                    self.x.btw.run = None;
                    if let Some(it) = self.x.btw.items.last_mut() {
                        if it.state == State::Running {
                            it.state = if it.a.trim().is_empty() {
                                State::Failed("No answer".into())
                            } else {
                                State::Done
                            };
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Stop the side question running now.
    pub(in crate::agents) fn btw_stop(&mut self) {
        if let Some(r) = self.x.btw.run.take() {
            if let Ok(mut c) = r.child.lock() {
                if let Some(child) = c.as_mut() {
                    let _ = child.kill();
                }
            }
            if let Some(it) = self.x.btw.items.last_mut() {
                if it.state == State::Running {
                    it.state = State::Failed("Stopped".into());
                }
            }
        }
    }

    /// Close the panel and forget its questions (the fork stays unused).
    pub(in crate::agents) fn btw_clear(&mut self) {
        self.btw_stop();
        self.x.btw = Btw::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_questions_are_read() {
        assert_eq!(parse("/btw what does foo do?"), Some("what does foo do?"));
        assert_eq!(parse("  /btw\nmulti\nline"), Some("multi\nline"));
        assert_eq!(parse("/btw"), Some(""));
        assert_eq!(parse("/btwx"), None);
        assert_eq!(parse("fix it /btw"), None);
        let log = vec![
            Line::new(Role::You, "Add a rate limit".into()),
            Line::new(Role::Tool, "Edit src/api.rs".into()),
            Line::new(Role::Agent, "Done — RATE defaults to 100/min.".into()),
        ];
        let p = context_prompt(&log, "why 100?");
        assert!(p.contains("User: Add a rate limit\n\nAgent: Done"));
        assert!(!p.contains("Edit src/api.rs"), "tool lines stay out");
        assert!(p.ends_with("The side question: why 100?"));
    }
}
