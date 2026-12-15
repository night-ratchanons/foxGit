//! What the app shell (workspace sidebar, status bar) and Home read about the agent chats, and
//! the few things they start: a chat from Home's composer, several chats for ticked tasks (one
//! by one = one chat + Steps, side by side = a chat each), Merge / PR / Discard of a chat.
//!
//! Every chat is a "workspace" (its own worktree + `agent/…` branch). [`classify`] puts it in one
//! of the groups the shell shows (needs you · working · ready for review · idle · done) — pure,
//! so the rules are unit-tested.

use super::{first_line, hooks, AgentKind, Agents, NewTask, Pane, Role, StartMode, Status, Task};
use std::path::PathBuf;

/// `git ls-files` of a folder (the jump bar's "go to file").
pub use super::files::list_files;
/// The Files explorer (tree + preview) — a project's Code → Files uses it on its own folder.
pub use super::files::{Files, FilesAction};

/// Where a chat stands, for the sidebar dots, Home's columns and the status bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    /// Waiting for you: a permission / question from its hooks, an error, or it answered and
    /// waits for your reply.
    NeedsYou,
    /// A turn (or its copy, its tests, its own terminal interface) is running.
    Working,
    /// Finished with changes: review, merge or open a pull request.
    Ready,
    /// Nothing to do: an empty chat, stopped without changes.
    Idle,
    /// Merged.
    Done,
}

/// What [`classify`] looks at (plain values, so tests don't need a running agent).
#[derive(Clone, Copy, Debug, Default)]
pub struct Signals {
    pub merged: bool,
    pub working: bool,
    /// Its hooks say it waits for you.
    pub asks: bool,
    pub failed: bool,
    /// Files changed + commits on its branch.
    pub changes: usize,
    /// Idle after a turn: the agent answered and waits for your reply.
    pub replied: bool,
}

/// The group for a chat. Order matters: merged → working → asks → failed → changes → replied.
pub fn classify(s: Signals) -> Group {
    if s.merged {
        Group::Done
    } else if s.working {
        Group::Working
    } else if s.asks || s.failed {
        Group::NeedsYou
    } else if s.changes > 0 {
        Group::Ready
    } else if s.replied {
        Group::NeedsYou
    } else {
        Group::Idle
    }
}

/// Step n of m when the chat has steps (its first message counts as step 1).
pub fn step_of(sent: usize, todo: usize) -> Option<(usize, usize)> {
    (sent + todo > 0).then(|| (sent + 1, sent + todo + 1))
}

/// One chat as the shell shows it.
#[derive(Clone, Debug)]
pub struct Ws {
    pub id: u64,
    pub repo: PathBuf,
    pub title: String,
    /// The latest message you sent it, on one line (`last_said`; the title when there's none) —
    /// what the Dashboard's cards lead with: it says what the chat is on now.
    pub said: String,
    pub branch: String,
    pub base: String,
    pub kind: AgentKind,
    pub model: String,
    pub group: Group,
    /// Why it needs you ("asks: …", "stopped with an error", "answered — your turn").
    pub why: String,
    /// It asks (its hooks) or failed — needs you more than "answered — your turn".
    pub asks: bool,
    /// Seconds into the running turn.
    pub secs: Option<u64>,
    pub step: Option<(usize, usize)>,
    pub files: usize,
    pub commits: usize,
    pub cost: f64,
    /// Started in Terminal mode.
    pub terminal: bool,
    pub queued: usize,
    /// Merge / PR make sense (not running, its copy exists, has changes).
    pub can_merge: bool,
    /// Tasks it runs in the background now (`background.rs`).
    pub bg: usize,
    /// Since when it has waited on you or been done (Unix seconds: its last ask, else the end of
    /// its last turn); None while it works.
    pub since: Option<i64>,
}

impl Ws {
    /// "Opus 5.5" for a known model id, else the id (empty = the agent's default).
    pub fn model_label(&self) -> String {
        model_label(self.kind, &self.model)
    }
}

/// Display name of a model id ("" = nothing).
pub fn model_label(kind: AgentKind, model: &str) -> String {
    if model.is_empty() {
        return String::new();
    }
    crate::prompts::models(kind)
        .iter()
        .find(|m| m.0 == model)
        .map(|m| m.1.to_string())
        .unwrap_or_else(|| model.to_string())
}

/// What Home's composer (or the Tasks panel) starts.
#[derive(Clone, Debug)]
pub struct StartReq {
    pub repo: PathBuf,
    pub repo_name: String,
    pub base: String,
    pub prompt: String,
    pub kind: AgentKind,
    pub model: String,
    pub mode: StartMode,
    pub plan: bool,
    /// Right in the project's folder on its current branch (no copy, no new branch).
    pub here: bool,
}

/// Merge / PR / Discard asked from Home.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WsAct {
    Merge,
    Pr,
    Discard,
}

impl Task {
    pub(super) fn signals(&self) -> Signals {
        // it asks something (a permission, a question) and waits: that's you, not it
        let waiting = !self.x.asks.is_empty();
        let working = !waiting
            && (self.runner.is_some()
                || self.creating.is_some()
                || self.x.testing.is_some()
                || (self.x.hook == hooks::State::Working && self.runner.is_none()));
        let you = self.log.iter().rposition(|l| l.role == Role::You);
        let replied = self.status == Status::Idle
            && you.is_some_and(|i| self.log[i..].iter().any(|l| l.role == Role::Agent));
        Signals {
            merged: self.status == Status::Merged,
            working,
            asks: waiting || matches!(self.x.hook, hooks::State::NeedsInput(_)),
            failed: self.status == Status::Failed,
            changes: self.changes.0 + self.changes.1,
            replied,
        }
    }

    fn overview(&self) -> Ws {
        let s = self.signals();
        let group = classify(s);
        let why = match (&self.x.hook, self.x.asks.first()) {
            (_, Some(a)) if a.is_question() => format!(
                "asks: {}",
                first_line(a.questions.first().map_or("", |q| q.question.as_str()), 70)
            ),
            (_, Some(a)) => format!("asks to {}: {}", a.verb(), first_line(&a.what(), 60)),
            (hooks::State::NeedsInput(w), _) if group == Group::NeedsYou => {
                format!("asks: {}", first_line(w, 70))
            }
            _ if s.failed && self.x.resume_at.is_some() => "paused on a usage limit".into(),
            _ if s.failed => "stopped with an error".into(),
            _ if group == Group::NeedsYou => "answered — your turn".into(),
            _ => String::new(),
        };
        Ws {
            id: self.id,
            repo: self.repo.clone(),
            title: self.title.clone(),
            said: last_said(&self.log).unwrap_or_else(|| self.title.clone()),
            branch: self.branch.clone(),
            base: self.base.clone(),
            kind: self.kind,
            model: self.model.clone(),
            group,
            why,
            asks: s.asks || s.failed,
            secs: self
                .runner
                .as_ref()
                .and(self.started)
                .map(|t| t.elapsed().as_secs()),
            step: step_of(self.x.steps.sent.len(), self.x.steps.todo.len()),
            files: self.changes.0,
            commits: self.changes.1,
            cost: self.cost,
            terminal: self.mode == StartMode::Terminal,
            queued: self.queue.len(),
            can_merge: self.runner.is_none()
                && !self.x.here
                && self.worktree_ready
                && s.changes > 0
                && self.status != Status::Merged,
            bg: self.background_running(),
            since: if !self.x.asks.is_empty() {
                self.x.asked_at
            } else if self.runner.is_some() {
                None
            } else {
                self.x.ended_at
            },
        }
    }
}

/// The latest message you sent a chat, on one line: picture mentions left out, a ClickUp task
/// handed over as "CU-12 · its name". None = nothing said yet (or only pictures).
pub fn last_said(log: &[super::Line]) -> Option<String> {
    let line = log.iter().rev().find(|l| l.role == Role::You)?;
    if let Some(card) = super::workbench::model::task_card(&line.text) {
        return Some(format!("{} · {}", card.key, card.name));
    }
    let attachments = format!("@{}/", super::attach::DIR);
    let words: Vec<&str> = line
        .text
        .split_whitespace()
        .filter(|w| !w.starts_with(&attachments))
        .collect();
    let said = first_line(&words.join(" "), 200);
    (!said.is_empty()).then_some(said)
}

/// A batch of tasks to start in one repository (Home → Tasks → ▶ One by one / ⚡ Side by side).
pub struct BatchStart {
    pub repo: PathBuf,
    pub repo_name: String,
    pub base: String,
    pub kind: AgentKind,
    pub exe: PathBuf,
    pub model: String,
    pub one_by_one: bool,
    /// The tasks, in order.
    pub tasks: Vec<BatchTask>,
}

/// One task of a [`BatchStart`].
#[derive(Clone, Debug)]
pub struct BatchTask {
    pub title: String,
    pub prompt: String,
    /// (issue key, branch) — the chat's branch name (Linear's `branchName`).
    pub hint: Option<(String, String)>,
}

impl Agents {
    /// Every chat of every repository, newest first.
    pub fn workspaces(&self) -> Vec<Ws> {
        self.tasks.iter().rev().map(Task::overview).collect()
    }

    /// Show a chat's Changes / Files / Terminal tab (Home → View diff).
    pub fn show_pane(&mut self, id: u64, pane: Pane) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.pane = pane;
        }
    }

    /// Merge / Push & PR / Discard of a chat, as the board would ask the app.
    pub fn ws_action(&self, id: u64, act: WsAct) -> Option<super::TaskAction> {
        let t = self.tasks.iter().find(|t| t.id == id)?;
        match act {
            WsAct::Merge => Some(t.merge_action(false)),
            WsAct::Pr => t.push_action(),
            WsAct::Discard => Some(super::TaskAction::Discard {
                task: t.id,
                repo: t.repo.clone(),
                worktree: t.worktree.clone(),
                branch: t.branch.clone(),
            }),
        }
    }

    /// What each working chat is doing right now, for the Dashboard's live map.
    pub fn pulses(&self) -> std::collections::HashMap<u64, crate::mission::Pulse> {
        self.tasks
            .iter()
            .filter(|t| t.runner.is_some())
            .map(|t| {
                let l = super::workbench::model::live(&t.log);
                let doing = if let Some(w) = t.waiting_on_background() {
                    first_line(&w, 80)
                } else if l.target.is_empty() {
                    l.verb.to_string()
                } else {
                    format!("{} {}", l.verb, first_line(&l.target, 60))
                };
                (
                    t.id,
                    crate::mission::Pulse {
                        doing,
                        since_act: t.x.wb.last_act.map(|i| i.elapsed().as_secs_f32()),
                    },
                )
            })
            .collect()
    }

    /// Chats working right in a project's folder now (project, title).
    pub fn here_working(&self) -> Vec<(PathBuf, String)> {
        self.tasks
            .iter()
            .filter(|t| t.x.here && t.status != Status::Merged && t.signals().working)
            .map(|t| (t.repo.clone(), t.title.clone()))
            .collect()
    }

    /// Start a chat right away (Home's composer: Start, or Open empty chat with no prompt).
    /// `exe` = the agent's program (found by the caller, so tests can pass a fake one).
    pub fn start_chat(&mut self, r: StartReq, exe: PathBuf) -> u64 {
        self.last_kind = r.kind;
        self.last_mode = r.mode;
        self.last_models.retain(|(k, _)| *k != r.kind);
        self.last_models.push((r.kind, r.model.clone()));
        let repo = r.repo.clone();
        let id = self.create(
            NewTask {
                here: r.here,
                repo: r.repo,
                repo_name: r.repo_name,
                base: r.base,
                prompt: r.prompt.trim().to_string(),
                kind: r.kind,
                also: Vec::new(),
                copies: 1,
                mode: r.mode,
                run_commands: true,
                model: r.model,
                plan: r.plan,
                profile: None,
                auto_pr: false,
                installed: Vec::new(),
                focus: false,
                target: None,
            },
            exe,
        );
        self.opened = Some((repo, id));
        id
    }

    /// Start chats for ticked tasks: one chat working through them as Steps, or a chat each.
    /// Returns the new chats' ids.
    pub fn start_batch(&mut self, s: BatchStart) -> Vec<u64> {
        let Some(first) = s.tasks.first().cloned() else {
            return Vec::new();
        };
        let req = |prompt: &str| StartReq {
            here: false,
            repo: s.repo.clone(),
            repo_name: s.repo_name.clone(),
            base: s.base.clone(),
            prompt: prompt.to_string(),
            kind: s.kind,
            model: s.model.clone(),
            mode: StartMode::Chat,
            plan: false,
        };
        let mut ids = Vec::new();
        if s.one_by_one {
            if let Some((key, branch)) = &first.hint {
                self.hint_branch(&s.repo, key, branch);
            }
            let id = self.start_chat(req(&first.prompt), s.exe.clone());
            if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                if s.tasks.len() > 1 {
                    t.title = format!("{} tasks: {}", s.tasks.len(), first_line(&first.title, 40));
                    let st = &mut t.x.steps;
                    st.todo = s.tasks[1..].iter().map(|b| b.prompt.clone()).collect();
                    st.running = true;
                } else {
                    t.title = first_line(&first.title, 60);
                }
            }
            ids.push(id);
        } else {
            for b in &s.tasks {
                if let Some((key, branch)) = &b.hint {
                    self.hint_branch(&s.repo, key, branch);
                }
                let id = self.start_chat(req(&b.prompt), s.exe.clone());
                if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                    t.title = first_line(&b.title, 60);
                }
                ids.push(id);
            }
            self.show_board = ids.len() > 1;
        }
        self.opened = Some((s.repo, ids[0]));
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig() -> Signals {
        Signals::default()
    }

    #[test]
    fn cards_lead_with_the_latest_message() {
        use crate::agents::Line;
        let you = |t: &str| Line::new(Role::You, t.into());
        let agent = |t: &str| Line::new(Role::Agent, t.into());
        assert_eq!(last_said(&[agent("hi")]), None);
        let log = [
            you("Write tests for the orders API"),
            agent("Done."),
            you("ทำไมตอนสมัคร google\nขึ้นว่ามีบัญชีอยู่แล้ว @.foxgit/attachments/shot-1.png"),
            agent("Because …"),
        ];
        assert_eq!(
            last_said(&log).as_deref(),
            Some("ทำไมตอนสมัคร google ขึ้นว่ามีบัญชีอยู่แล้ว")
        );
        // only a picture: nothing to show (the card keeps its title)
        assert_eq!(last_said(&[you("@.foxgit/attachments/a.png")]), None);
        // a ClickUp task handed over: its key and name, not the whole brief
        let task = "Work on ClickUp task CU-12: Fix the login page\nLink: https://app.clickup.com/t/12\nStatus: open";
        assert_eq!(
            last_said(&[you(task)]).as_deref(),
            Some("CU-12 · Fix the login page")
        );
    }

    #[test]
    fn groups_follow_the_rules_in_order() {
        assert_eq!(classify(sig()), Group::Idle, "an empty chat is idle");
        let merged = Signals {
            merged: true,
            working: true,
            changes: 3,
            ..sig()
        };
        assert_eq!(classify(merged), Group::Done, "merged wins");
        let working = Signals {
            working: true,
            asks: true,
            changes: 2,
            ..sig()
        };
        assert_eq!(classify(working), Group::Working);
        let asks = Signals {
            asks: true,
            changes: 2,
            ..sig()
        };
        assert_eq!(classify(asks), Group::NeedsYou, "a question beats review");
        let failed = Signals {
            failed: true,
            changes: 5,
            ..sig()
        };
        assert_eq!(classify(failed), Group::NeedsYou, "an error needs you");
        let ready = Signals {
            changes: 1,
            replied: true,
            ..sig()
        };
        assert_eq!(classify(ready), Group::Ready, "changes = ready for review");
        let replied = Signals {
            replied: true,
            ..sig()
        };
        assert_eq!(classify(replied), Group::NeedsYou, "it answered: your turn");
    }

    #[test]
    fn steps_count_the_first_message_as_step_one() {
        assert_eq!(step_of(0, 0), None, "no steps");
        assert_eq!(
            step_of(0, 3),
            Some((1, 4)),
            "started: first message + 3 waiting"
        );
        assert_eq!(step_of(1, 2), Some((2, 4)));
        assert_eq!(step_of(3, 0), Some((4, 4)), "on the last one");
    }

    /// Home's Start and the Tasks panel's batches, with a fake agent that answers at once.
    /// "Right here": no copy and no new branch — the agent works in the project's folder on its
    /// current branch; its Changes count from the commit it started on; it can't be merged, and
    /// forgetting it leaves the folder as it is.
    #[test]
    #[cfg(unix)]
    fn right_here_chats_work_in_the_projects_folder() {
        use std::os::unix::fs::PermissionsExt;
        let repo = tempfile::tempdir().unwrap();
        let r = repo.path();
        let git = |args: &[&str]| {
            let out = crate::git::run_git(
                r,
                &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
                None,
            );
            assert!(out.ok, "{}", out.text);
            out.text
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.com"]);
        std::fs::write(r.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        git(&["checkout", "-q", "-b", "feature/core"]);
        let start = git(&["rev-parse", "HEAD"]);
        // the fake agent writes a file where it runs
        let bin = tempfile::tempdir().unwrap();
        let exe = bin.path().join("claude");
        std::fs::write(&exe, "#!/bin/sh\nIFS= read -r line\necho made > made.txt\necho '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"ok\"}'\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ctx = eframe::egui::Context::default();
        let mut a = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            Default::default(),
            Vec::new(),
        );
        let wt = tempfile::tempdir().unwrap();
        a.worktree_root = wt.path().to_path_buf();
        let id = a.start_chat(
            StartReq {
                here: true,
                repo: r.to_path_buf(),
                repo_name: "demo".into(),
                base: "main".into(),
                prompt: "make a file".into(),
                kind: AgentKind::Claude,
                model: String::new(),
                mode: StartMode::Chat,
                plan: false,
            },
            exe,
        );
        for _ in 0..400 {
            a.poll();
            if !a.any_running() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let t = a.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.worktree, r, "no copy: the project's folder");
        assert_eq!(
            t.branch, "feature/core",
            "its current branch, not a new one"
        );
        assert!(t.x.here && t.worktree_ready);
        assert_eq!(
            t.review_base(),
            start,
            "Changes count from where it started"
        );
        assert_eq!(
            std::fs::read_to_string(r.join("made.txt")).unwrap(),
            "made\n"
        );
        assert_eq!(
            std::fs::read_dir(wt.path()).unwrap().count(),
            0,
            "no worktree made"
        );
        assert!(git(&["branch", "--list", "agent/*"]).trim().is_empty());
        let w = a.workspaces();
        assert!(!w.iter().find(|w| w.id == id).unwrap().can_merge);
        // saved and loaded again: still right here
        let saved = a.saved();
        let back: Vec<crate::agents::SavedTask> =
            serde_json::from_value(serde_json::to_value(&saved).unwrap()).unwrap();
        assert!(back[0].here && back[0].here_start.as_deref() == Some(start.as_str()));
        // forgotten: the folder and its work stay
        a.remove(id);
        assert!(r.join("made.txt").exists() && r.join(".git").is_dir());
    }

    #[test]
    #[cfg(unix)]
    fn home_starts_chats_and_batches() {
        use std::os::unix::fs::PermissionsExt;
        let repo = tempfile::tempdir().unwrap();
        let r = repo.path();
        let git = |args: &[&str]| {
            let out = crate::git::run_git(
                r,
                &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
                None,
            );
            assert!(out.ok, "{}", out.text);
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.com"]);
        std::fs::write(r.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        let bin = tempfile::tempdir().unwrap();
        let exe = bin.path().join("claude");
        std::fs::write(&exe, "#!/bin/sh\nIFS= read -r line\necho '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"ok\"}'\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ctx = eframe::egui::Context::default();
        let mut a = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            Default::default(),
            Vec::new(),
        );
        let wt = tempfile::tempdir().unwrap();
        a.worktree_root = wt.path().to_path_buf();
        let req = |prompt: &str, mode| StartReq {
            here: false,
            repo: r.to_path_buf(),
            repo_name: "demo".into(),
            base: "main".into(),
            prompt: prompt.into(),
            kind: AgentKind::Claude,
            model: "claude-opus-5-5".into(),
            mode,
            plan: false,
        };
        // Start: a working chat, shown at once; the model is remembered
        let id = a.start_chat(req("Fix the login", StartMode::Chat), exe.clone());
        assert_eq!(a.opened, Some((r.to_path_buf(), id)));
        assert_eq!(
            a.last_models,
            [(AgentKind::Claude, "claude-opus-5-5".into())]
        );
        let w = a.workspaces();
        assert_eq!(w[0].group, Group::Working);
        assert_eq!(w[0].model_label(), "Opus 5.5");
        // Open empty chat: idle, waiting for its first message
        let empty = a.start_chat(req("", StartMode::Chat), exe.clone());
        let w = a.workspaces();
        let e = w.iter().find(|x| x.id == empty).unwrap();
        assert_eq!(e.title, super::super::NEW_CHAT);
        // one by one: one chat, the rest as steps (step 1 of 3)
        let task = |t: &str| BatchTask {
            title: t.into(),
            prompt: format!("do {t}"),
            hint: None,
        };
        let batch = |one_by_one| BatchStart {
            repo: r.to_path_buf(),
            repo_name: "demo".into(),
            base: "main".into(),
            kind: AgentKind::Claude,
            exe: exe.clone(),
            model: String::new(),
            one_by_one,
            tasks: vec![task("a"), task("b"), task("c")],
        };
        let ids = a.start_batch(batch(true));
        assert_eq!(ids.len(), 1);
        let w = a.workspaces();
        let one = w.iter().find(|x| x.id == ids[0]).unwrap();
        assert_eq!(one.step, Some((1, 3)));
        assert_eq!(one.title, "3 tasks: a");
        // side by side: a chat each, the board shows them
        let ids = a.start_batch(batch(false));
        assert_eq!(ids.len(), 3);
        assert!(a.show_board);
        // they all finish (the fake agent answers "ok")
        for _ in 0..400 {
            a.poll();
            if !a.any_running() && a.workspaces().iter().all(|w| w.group != Group::Working) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let w = a.workspaces();
        let first = w.iter().find(|x| x.id == id).unwrap();
        assert_eq!(first.group, Group::NeedsYou, "it answered: your turn");
        assert_eq!(first.why, "answered — your turn");
        // Merge / Discard of a chat go through the app like the board's
        assert!(matches!(
            a.ws_action(id, WsAct::Discard),
            Some(super::super::TaskAction::Discard { .. })
        ));
        assert!(a.ws_action(id, WsAct::Pr).is_none(), "no remote: no PR");
    }

    #[test]
    fn model_labels() {
        assert_eq!(model_label(AgentKind::Claude, ""), "");
        assert_eq!(
            model_label(AgentKind::Claude, "claude-opus-5-5"),
            "Opus 5.5"
        );
        assert_eq!(model_label(AgentKind::Codex, "my-model"), "my-model");
    }
}
