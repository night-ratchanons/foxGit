//! ClickUp tasks an agent chat works on (`Task::x.links`, saved in `SavedTask::clickup`): one
//! per chat ("side by side", ✨ Ask an agent) or one per step ("one by one" — the first task is
//! the first message, the others are Steps). Each task's message carries its tag line
//! (`clickup::work::tag`), so the task a turn belongs to is the one tagged in the latest message
//! that has a tag; untagged follow-ups (yours, auto-test failures) stay with it.
//!
//! [`observe`] (every frame from `Agents::poll`) reports a task's turn starting, [`finished`] a
//! good turn ending, [`pr_opened`] a pull request for the chat's branch — as
//! `clickup::ChatEvent`s the app hands to `ClickUp::on_chat_event`, which writes back only what
//! was allowed when the chat started. The chat header's "ClickUp CU-12 ↗" pills are drawn by the
//! workbench (`workbench/header.rs`).

use super::{AgentKind, Agents, Line, NewTask, Role, StartMode, Task};
use crate::clickup::work::{self, LinkState};
use crate::clickup::work::{MergeChoice, PrChoice};
use crate::clickup::{ChatEvent, ChatState, InChat, Link, Prepared};
use std::path::{Path, PathBuf};

/// Ticked ClickUp tasks to start in one repository.
pub struct LinkedStart {
    pub repo: PathBuf,
    pub repo_name: String,
    pub base: String,
    pub kind: AgentKind,
    pub exe: PathBuf,
    pub model: String,
    /// One chat doing them in order (the rest as Steps), else a chat per task.
    pub one_by_one: bool,
    pub tasks: Vec<Prepared>,
    /// Open a pull request when done: one by one after the last step went well, side by side
    /// per chat (Auto PR with this base / draft flag).
    pub pr: Option<PrChoice>,
    /// "Work right on [branch]": the chats start from it and their commits go onto it when
    /// they're done (a pull request is then opened from it).
    pub land: Option<String>,
    /// "Merge into [branch]" when done (not with `pr`).
    pub merge: Option<MergeChoice>,
}

impl Agents {
    /// Start chats for ClickUp tasks right away (no New chat dialog). Returns their ids.
    pub fn start_linked(&mut self, s: LinkedStart) -> Vec<u64> {
        if s.tasks.is_empty() {
            return Vec::new();
        }
        self.last_kind = s.kind;
        self.last_models.retain(|(k, _)| *k != s.kind);
        self.last_models.push((s.kind, s.model.clone()));
        let new = |prompt: &str| NewTask {
            here: false,
            repo: s.repo.clone(),
            repo_name: s.repo_name.clone(),
            base: s.base.clone(),
            prompt: prompt.to_string(),
            kind: s.kind,
            also: Vec::new(),
            copies: 1,
            mode: StartMode::Chat,
            run_commands: true,
            model: s.model.clone(),
            plan: false,
            profile: None,
            auto_pr: s.pr.is_some(),
            installed: Vec::new(),
            focus: false,
            target: None,
        };
        let mut ids = Vec::new();
        if s.one_by_one {
            let links: Vec<Link> = s.tasks.iter().map(|p| p.link.clone()).collect();
            let refs: Vec<&Link> = links.iter().collect();
            let first = &s.tasks[0];
            self.hint_task(
                &s.repo,
                &work::tag(&first.link.id),
                &work::batch_branch(&refs),
                links.clone(),
            );
            let id = self.create(new(&first.prompt), s.exe.clone());
            if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                set_finish(t, &s);
                t.title = work::batch_title(&refs);
                if s.tasks.len() > 1 {
                    let st = &mut t.x.steps;
                    st.todo = s.tasks[1..].iter().map(|p| p.prompt.clone()).collect();
                    st.running = true;
                }
            }
            ids.push(id);
        } else {
            for p in &s.tasks {
                self.hint_task(
                    &s.repo,
                    &work::tag(&p.link.id),
                    &p.branch,
                    vec![p.link.clone()],
                );
                let id = self.create(new(&p.prompt), s.exe.clone());
                if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                    set_finish(t, &s);
                    t.title = work::batch_title(&[&p.link]);
                }
                ids.push(id);
            }
            // several at once: the board shows them all
            self.show_board = ids.len() > 1;
        }
        self.opened = Some((s.repo.clone(), ids[0]));
        ids
    }

    /// Add ClickUp tasks to a chat that's already there: their links join the chat's (so the
    /// write-back works as for a start) and their prompts become its next steps — sent one by
    /// one once it's free. Returns the chat's title.
    pub fn add_linked(&mut self, chat: u64, tasks: Vec<Prepared>) -> Option<String> {
        let t = self.tasks.iter_mut().find(|t| t.id == chat)?;
        for p in &tasks {
            if !t.x.links.iter().any(|l| l.id == p.link.id) {
                t.x.links.push(p.link.clone());
            }
        }
        let st = &mut t.x.steps;
        st.todo.extend(tasks.into_iter().map(|p| p.prompt));
        st.running = true;
        Some(t.title.clone())
    }

    /// What chats linked to ClickUp tasks reported since the last call.
    pub fn take_link_events(&mut self) -> Vec<ChatEvent> {
        std::mem::take(&mut self.link_events)
    }

    /// A line in a chat (ClickUp write-back results …).
    pub fn chat_note(&mut self, id: u64, text: String) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.push(Role::Info, text);
        }
    }

    /// A pull request was opened for `head` in `repo`: the ClickUp write-back it allows (and
    /// no second one from Auto PR).
    pub fn pr_opened(&mut self, repo: &Path, head: &str, url: &str) -> Vec<ChatEvent> {
        let mut out = Vec::new();
        for t in self
            .tasks
            .iter_mut()
            .filter(|t| t.repo == repo && (t.branch == head || t.x.land.as_deref() == Some(head)))
        {
            t.x.pr_opened = true;
            pr_opened(t, url, &mut out);
        }
        out
    }

    /// Agents and whether they're installed (checked again every few seconds).
    pub fn installed_kinds(&mut self) -> Vec<(AgentKind, bool)> {
        self.installed()
    }
}

/// What a chat started from the ClickUp start bar does when it's done: work right on a
/// branch (`land`), then Auto PR into the picked branch ("" = the chat's base; draft or ready
/// for review) or a merge into one (pushed or not).
fn set_finish(t: &mut Task, s: &LinkedStart) {
    t.x.land = s.land.clone().filter(|b| !b.trim().is_empty());
    if let Some(pr) = &s.pr {
        t.x.auto_pr = true;
        t.x.pr_base = Some(pr.base.trim().to_string()).filter(|b| !b.is_empty());
        t.x.pr_ready = !pr.draft;
    } else if let Some(m) = &s.merge {
        t.x.merge_into = Some(m.into.trim().to_string()).filter(|b| !b.is_empty());
        t.x.merge_push = m.push;
    }
}

/// The link the chat is on: tagged in the latest message that has any tag (a chat with one task:
/// that one).
pub fn current(log: &[Line], links: &[Link]) -> Option<usize> {
    if links.len() == 1 {
        return Some(0);
    }
    log.iter()
        .rev()
        .filter(|l| l.role == Role::You)
        .find_map(|l| {
            links
                .iter()
                .position(|k| l.text.contains(&work::tag(&k.id)))
        })
}

/// What the agent said in the last turn (its lines after your last message).
pub fn turn_text(log: &[Line]) -> String {
    let start = log
        .iter()
        .rposition(|l| l.role == Role::You)
        .map(|i| i + 1)
        .unwrap_or(0);
    log[start..]
        .iter()
        .filter(|l| l.role == Role::Agent)
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn started(t: &mut Task, i: usize, out: &mut Vec<ChatEvent>) {
    let l = &mut t.x.links[i];
    if l.state == LinkState::Waiting {
        out.push(ChatEvent::Started {
            chat: t.id,
            link: l.clone(),
        });
    }
    l.state = LinkState::Working;
}

/// A task's turn began (called every frame).
pub fn observe(t: &mut Task, out: &mut Vec<ChatEvent>) {
    if t.x.links.is_empty() || t.runner.is_none() {
        return;
    }
    if let Some(i) = current(&t.log, &t.x.links) {
        if matches!(t.x.links[i].state, LinkState::Waiting | LinkState::Failed) {
            started(t, i, out);
        }
    }
}

/// A turn ended well (after its tests passed, with Auto-test).
pub fn finished(t: &mut Task, out: &mut Vec<ChatEvent>) {
    let Some(i) = current(&t.log, &t.x.links) else {
        return;
    };
    // a turn quicker than one frame: it started too
    if t.x.links[i].state == LinkState::Waiting {
        started(t, i, out);
    }
    let text = turn_text(&t.log);
    let l = &mut t.x.links[i];
    // a follow-up turn on a finished task matters only if it lists more done items
    if l.state == LinkState::Done && work::parse_done(&text).is_none() {
        return;
    }
    // without a pull request to wait for: the done status and the comment now
    let after = work::on_finished(l);
    // the plan sees the task as it was before this turn
    let link = l.clone();
    l.commented |= after.comment;
    l.done_moved |= after.move_done;
    l.state = LinkState::Done;
    // remember what the plan ticks, so a later turn doesn't tick it again
    if l.tick {
        if let Some(done) = work::parse_done(&text) {
            let items: Vec<crate::clickup::CheckItem> = l
                .items
                .iter()
                .map(|it| crate::clickup::CheckItem {
                    resolved: it.resolved || l.ticked.contains(&it.id),
                    ..it.clone()
                })
                .collect();
            for i in work::match_items(&done, &items).tick {
                l.ticked.push(items[i].id.clone());
            }
        }
    }
    out.push(ChatEvent::Finished {
        chat: t.id,
        link,
        text,
        after,
        worktree: t.worktree.clone(),
        base: t.base.clone(),
        branch: t.branch.clone(),
        agent: t.kind.name().to_string(),
    });
}

/// A turn failed or was stopped: its task shows that (a later turn picks it up again).
pub fn failed(t: &mut Task) {
    if let Some(i) = current(&t.log, &t.x.links) {
        let l = &mut t.x.links[i];
        if l.state == LinkState::Working {
            l.state = LinkState::Failed;
        }
    }
}

/// A pull request was opened for this chat's branch: its link once per task, and — when the
/// start asked for the PR — the done status of every task whose turn went well.
pub fn pr_opened(t: &mut Task, url: &str, out: &mut Vec<ChatEvent>) {
    for l in &mut t.x.links {
        let after = work::on_pr(l);
        if !after.comment && !after.move_done {
            continue;
        }
        let link = l.clone();
        l.pr_commented |= after.comment;
        l.done_moved |= after.move_done;
        out.push(ChatEvent::PrOpened {
            chat: t.id,
            link,
            url: url.to_string(),
            after,
        });
    }
}

/// Dev only (`FOXGIT_DEMO=clickup:chat`): a chat doing two ClickUp tasks one by one — the
/// first done and written back, the second being worked on. Nothing is sent anywhere.
#[cfg(debug_assertions)]
impl Agents {
    pub fn demo_links(&mut self, id: u64) {
        let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let link = |id: &str, key: &str, name: &str, state: LinkState| Link {
            id: id.into(),
            key: key.into(),
            name: name.into(),
            url: crate::clickup::task_url(id),
            status_to: "in progress".into(),
            tick: true,
            comment: true,
            state,
            ..Default::default()
        };
        t.x.links = vec![
            link(
                "86c1a2b3e",
                "SHOP-139",
                "Rate limit the public API",
                LinkState::Done,
            ),
            link(
                "86c1a2b3d",
                "SHOP-142",
                "Checkout fails with an empty cart",
                LinkState::Working,
            ),
        ];
        let refs: Vec<&Link> = t.x.links.iter().collect();
        t.title = work::batch_title(&refs);
        t.branch = "cu/SHOP-139-SHOP-142".into();
        t.input.clear();
        t.x.wb.attached.clear();
        t.log = vec![
            Line::new(Role::You, "Work on ClickUp task SHOP-139: Rate limit the public API\nClickUp task id: 86c1a2b3e\n…".into()),
            Line::new(Role::Info, "ClickUp SHOP-139: moved to “in progress”".into()),
            Line::new(Role::Tool, "Edit src/main.rs".into()),
            Line::new(Role::Tool, "Run cargo test".into()),
            Line::new(Role::Agent, "Done — requests are limited per API key (RATE, default 100/min); tests pass.\n\n```clickup-done\nAdd a limit per API key\nTests for the limit\n```".into()),
            Line::new(Role::Info, "ClickUp SHOP-139: ticked “Add a limit per API key”, “Tests for the limit”".into()),
            Line::new(Role::Info, "ClickUp SHOP-139: commented that it's done".into()),
            Line::new(Role::You, "Work on ClickUp task SHOP-142: Checkout fails with an empty cart\nClickUp task id: 86c1a2b3d\n…".into()),
            Line::new(Role::Info, "ClickUp SHOP-142: moved to “in progress”".into()),
            Line::new(Role::Tool, "Read src/cart.rs".into()),
        ];
        let st = &mut t.x.steps;
        st.sent = vec![
            "Work on ClickUp task SHOP-139: Rate limit the public API".into(),
            "Work on ClickUp task SHOP-142: Checkout fails with an empty cart".into(),
        ];
    }
}

/// What a chat (its overview `group`) is doing with its task `i` of `n` (`cur` = the task its
/// latest tagged message is about); None = nothing to show (the chat is merged). Pure.
pub fn chat_state(
    state: LinkState,
    i: usize,
    n: usize,
    cur: Option<usize>,
    group: super::overview::Group,
) -> Option<ChatState> {
    use super::overview::Group as G;
    if group == G::Done {
        return None;
    }
    let is_cur = cur == Some(i);
    Some(match state {
        _ if is_cur && group == G::Working => ChatState::Working,
        // the first message is still on its way (the copy is being made)
        LinkState::Waiting if group == G::Working && cur.is_none() && i == 0 => ChatState::Working,
        LinkState::Waiting => ChatState::Queued(i + 1, n),
        LinkState::Working => match group {
            G::Working => ChatState::Working,
            G::Ready => ChatState::Review,
            _ => ChatState::NeedsYou,
        },
        LinkState::Failed => ChatState::NeedsYou,
        LinkState::Done => match group {
            G::Ready => ChatState::Review,
            G::NeedsYou if is_cur => ChatState::NeedsYou,
            _ => ChatState::Done,
        },
    })
}

impl Agents {
    /// ClickUp task id → the chat working on it and how far it is (chats not merged or
    /// discarded). The ClickUp page shows it on the task's row and won't hand the task out twice.
    pub fn clickup_activity(&self) -> std::collections::HashMap<String, InChat> {
        let mut out = std::collections::HashMap::new();
        if !self.tasks.iter().any(|t| !t.x.links.is_empty()) {
            return out;
        }
        let groups: std::collections::HashMap<u64, super::overview::Group> = self
            .workspaces()
            .into_iter()
            .map(|w| (w.id, w.group))
            .collect();
        for t in self.tasks.iter().filter(|t| !t.x.links.is_empty()) {
            let Some(group) = groups.get(&t.id).copied() else {
                continue;
            };
            let cur = current(&t.log, &t.x.links);
            let n = t.x.links.len();
            for (i, l) in t.x.links.iter().enumerate() {
                if let Some(state) = chat_state(l.state, i, n, cur, group) {
                    out.insert(
                        l.id.clone(),
                        InChat {
                            repo: t.repo.clone(),
                            chat: t.id,
                            title: t.title.clone(),
                            state,
                        },
                    );
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_in_a_chat_shows_how_far_it_is() {
        use crate::agents::overview::Group as G;
        use LinkState::*;
        // one by one, 3 tasks: the second one works, the third waits, the first is done
        assert_eq!(
            chat_state(Done, 0, 3, Some(1), G::Working),
            Some(ChatState::Done)
        );
        assert_eq!(
            chat_state(Working, 1, 3, Some(1), G::Working),
            Some(ChatState::Working)
        );
        assert_eq!(
            chat_state(Waiting, 2, 3, Some(1), G::Working),
            Some(ChatState::Queued(3, 3))
        );
        // the copy is still being made: the first task counts as working already
        assert_eq!(
            chat_state(Waiting, 0, 2, None, G::Working),
            Some(ChatState::Working)
        );
        assert_eq!(
            chat_state(Waiting, 1, 2, None, G::Working),
            Some(ChatState::Queued(2, 2))
        );
        // the chat stopped / asks / failed on it
        assert_eq!(
            chat_state(Working, 0, 1, Some(0), G::NeedsYou),
            Some(ChatState::NeedsYou)
        );
        assert_eq!(
            chat_state(Failed, 0, 1, Some(0), G::Idle),
            Some(ChatState::NeedsYou)
        );
        // finished with changes → review; answered → your turn
        assert_eq!(
            chat_state(Done, 0, 1, Some(0), G::Ready),
            Some(ChatState::Review)
        );
        assert_eq!(
            chat_state(Done, 0, 1, Some(0), G::NeedsYou),
            Some(ChatState::NeedsYou)
        );
        // merged: nothing to show (the task can be handed out again)
        assert_eq!(chat_state(Done, 0, 1, Some(0), G::Done), None);
        assert_eq!(chat_state(Waiting, 1, 2, Some(0), G::Done), None);
    }

    fn line(role: Role, text: &str) -> Line {
        Line::new(role, text.into())
    }

    fn link(id: &str) -> Link {
        Link {
            id: id.into(),
            key: format!("#{id}"),
            ..Default::default()
        }
    }

    #[test]
    fn the_current_task_is_the_latest_tagged_message() {
        let tag = |id: &str| work::tag(id);
        let links = vec![link("a1"), link("b2")];
        let mut log = vec![line(Role::You, &format!("Work on #a1\n{}", tag("a1")))];
        assert_eq!(current(&log, &links), Some(0));
        log.push(line(Role::Agent, "done"));
        log.push(line(Role::You, "also fix the typo"));
        assert_eq!(current(&log, &links), Some(0), "untagged follow-up");
        log.push(line(Role::You, &format!("Work on #b2\n{}", tag("b2"))));
        assert_eq!(current(&log, &links), Some(1));
        assert_eq!(current(&[], &links), None);
        // a prefix of another id isn't a match
        let links = vec![link("ab"), link("abc")];
        let log = vec![line(Role::You, &tag("abc"))];
        assert_eq!(current(&log, &links), Some(1));
        assert_eq!(current(&[], &[link("x")]), Some(0), "one task: always it");
    }

    #[cfg(unix)]
    fn detail(
        id: &str,
        key: &str,
        name: &str,
        cl: &str,
        items: &[(&str, &str)],
    ) -> crate::clickup::Detail {
        use crate::clickup::*;
        Detail {
            task: Task {
                id: id.into(),
                custom_id: Some(key.into()),
                name: name.into(),
                status: Status {
                    name: "to do".into(),
                    kind: "open".into(),
                    ..Default::default()
                },
                url: task_url(id),
                ..Default::default()
            },
            markdown: format!("Please do {name}."),
            checklists: vec![Checklist {
                id: cl.into(),
                name: "Done when".into(),
                items: items
                    .iter()
                    .map(|(i, n)| CheckItem {
                        checklist: cl.into(),
                        id: (*i).into(),
                        name: (*n).into(),
                        resolved: false,
                        depth: 0,
                    })
                    .collect(),
            }],
            subtasks: Vec::new(),
            comments: Vec::new(),
        }
    }

    /// A repository with one commit, a stand-in `claude` that answers with the task id it got,
    /// a clickup-done block and a file it wrote, and `Agents` making copies in a temp folder.
    #[cfg(unix)]
    struct Fake {
        repo: tempfile::TempDir,
        _bin: tempfile::TempDir,
        _wt: tempfile::TempDir,
        exe: PathBuf,
        agents: Agents,
    }

    #[cfg(unix)]
    fn fake() -> Fake {
        use std::collections::HashMap;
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
        // answers with the task id it got and a clickup-done block; t3 fails
        let bin = tempfile::tempdir().unwrap();
        let exe = bin.path().join("claude");
        std::fs::write(
            &exe,
            r#"#!/bin/sh
IFS= read -r line
prompt=$(printf '%s' "$line" | sed -e 's/^.*"text":"//' -e 's/","type":"text".*$//' -e 's/\\n/\
/g' -e 's/\\"/"/g')
id=$(printf '%s\n' "$prompt" | sed -n 's/^ClickUp task id: //p' | head -n 1)
echo "$id" >> ../order.txt
echo "$id" > "done-$id.txt"
echo '{"type":"system","subtype":"init","session_id":"sess-cu"}'
case "$id" in
  t1) done='Add tests' ;;
  t3) exit 1 ;;
  *) done='Write the docs\nSomething else' ;;
esac
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"Did %s\\n```clickup-done\\n%s\\n```"}]}}\n' "$id" "$done"
echo '{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"sess-cu"}'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ctx = egui::Context::default();
        let mut agents = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            Vec::new(),
        );
        let wt = tempfile::tempdir().unwrap();
        agents.worktree_root = wt.path().to_path_buf();
        Fake {
            repo,
            _bin: bin,
            _wt: wt,
            exe,
            agents,
        }
    }

    /// Poll until chat `id` has no step left and nothing runs; `each` sees every poll.
    #[cfg(unix)]
    fn run_steps(agents: &mut Agents, id: u64, mut each: impl FnMut(&mut Agents)) {
        for _ in 0..1200 {
            agents.poll();
            each(agents);
            let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
            let settled = t.x.steps.todo.is_empty() || t.x.steps.paused.is_some();
            if settled && !t.x.steps.running && t.runner.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        each(agents);
    }

    /// The calls a plan would make, as "METHOD path body".
    #[cfg(unix)]
    fn record(planned: Vec<crate::clickup::work::Planned>, calls: &mut Vec<String>) {
        crate::clickup::work::execute(planned, |c| {
            calls.push(format!(
                "{} {} {}",
                c.method,
                c.path,
                c.body.clone().unwrap_or_default()
            ));
            Ok(())
        });
    }

    #[cfg(unix)]
    fn report(e: &ChatEvent) -> String {
        match e {
            ChatEvent::Started { link, .. } => format!("started {}", link.id),
            ChatEvent::Finished { link, .. } => format!("finished {}", link.id),
            ChatEvent::PrOpened { link, .. } => format!("pr {}", link.id),
        }
    }

    /// Tick two tasks → "Do them one by one": one chat, the second task a step; both prompts go
    /// to the (fake) agent in order, and each task's write-back is planned from what it said —
    /// without a pull request, the done status moves right after each good turn.
    #[test]
    #[cfg(unix)]
    fn one_by_one_sends_both_tasks_in_order_and_plans_the_write_back() {
        use crate::clickup::work::{execute, plan_finished, plan_started, prepare, WriteOpts};
        let mut f = fake();
        let r = f.repo.path().to_path_buf();
        let r = r.as_path();
        let exe = f.exe.clone();
        let agents = &mut f.agents;
        let all = WriteOpts {
            move_status: true,
            tick: true,
            comment: true,
            pr: false,
        };
        let tasks = vec![
            prepare(
                &detail("t1", "DEV-1", "First thing", "c1", &[("a", "Add tests")]),
                Some("in progress"),
                None,
                all,
            ),
            prepare(
                &detail(
                    "t2",
                    "DEV-2",
                    "Second thing",
                    "c2",
                    &[("b", "Write the docs")],
                ),
                Some("doing"),
                Some("ready to test"),
                all,
            ),
        ];
        let ids = agents.start_linked(LinkedStart {
            repo: r.to_path_buf(),
            repo_name: "demo".into(),
            base: "main".into(),
            kind: AgentKind::Claude,
            exe: exe.clone(),
            model: String::new(),
            one_by_one: true,
            tasks,
            pr: None,
            land: None,
            merge: None,
        });
        assert_eq!(ids.len(), 1, "one chat");
        let id = ids[0];
        let mut events = Vec::new();
        run_steps(agents, id, |a| events.extend(a.take_link_events()));
        let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
        let (worktree, branch) = (t.worktree.clone(), t.branch.clone());
        assert_eq!(t.branch, "cu/DEV-1-DEV-2");
        assert_eq!(t.title, "DEV-1 First thing (+1 more)");
        let order = std::fs::read_to_string(t.worktree.join("../order.txt")).unwrap();
        assert_eq!(order, "t1\nt2\n", "both prompts, in the order ticked");
        assert!(t.x.links.iter().all(|l| l.state == LinkState::Done));
        // the reports, in order
        let seq: Vec<(&str, &str)> = events
            .iter()
            .map(|e| match e {
                ChatEvent::Started { link, .. } => ("started", link.id.as_str()),
                ChatEvent::Finished { link, .. } => ("finished", link.id.as_str()),
                ChatEvent::PrOpened { link, .. } => ("pr", link.id.as_str()),
            })
            .collect();
        assert_eq!(
            seq,
            [
                ("started", "t1"),
                ("finished", "t1"),
                ("started", "t2"),
                ("finished", "t2")
            ]
        );
        // the calls that would be made
        let mut calls: Vec<String> = Vec::new();
        let mut lines = Vec::new();
        for e in &events {
            let planned = match e {
                ChatEvent::Started { link, .. } => plan_started(link).into_iter().collect(),
                ChatEvent::Finished {
                    link,
                    text,
                    after,
                    branch,
                    agent,
                    ..
                } => {
                    let plan = plan_finished(link, text, *after, Some(1), branch, agent);
                    lines.extend(plan.notes);
                    plan.calls
                }
                ChatEvent::PrOpened { .. } => Vec::new(),
            };
            lines.extend(execute(planned, |c| {
                calls.push(format!(
                    "{} {} {}",
                    c.method,
                    c.path,
                    c.body.clone().unwrap_or_default()
                ));
                Ok(())
            }));
        }
        assert_eq!(calls.len(), 7, "{calls:#?}");
        assert_eq!(calls[0], r#"PUT /task/t1 {"status":"in progress"}"#);
        assert_eq!(
            calls[1],
            r#"PUT /checklist/c1/checklist_item/a {"resolved":true}"#
        );
        assert!(
            calls[2].starts_with("POST /task/t1/comment "),
            "{}",
            calls[2]
        );
        assert!(calls[2].contains("Branch: cu/DEV-1-DEV-2"));
        assert_eq!(calls[3], r#"PUT /task/t2 {"status":"doing"}"#);
        assert_eq!(
            calls[4],
            r#"PUT /checklist/c2/checklist_item/b {"resolved":true}"#
        );
        // no pull request asked for: the done status right after the good turn, then the comment
        assert_eq!(calls[5], r#"PUT /task/t2 {"status":"ready to test"}"#);
        assert!(calls[6].starts_with("POST /task/t2/comment "));
        assert!(agents.take_actions().is_empty(), "no Auto PR");
        assert!(lines
            .iter()
            .any(|(l, _)| l == "ClickUp DEV-1: ticked “Add tests”"));
        assert!(lines.iter().any(|(l, _)| l.contains("“Something else”")));
        // a pull request for the branch: its link once per task
        let pr = agents.pr_opened(r, "cu/DEV-1-DEV-2", "https://github.com/o/r/pull/3");
        assert_eq!(pr.len(), 2);
        assert!(agents
            .pr_opened(r, "cu/DEV-1-DEV-2", "https://github.com/o/r/pull/3")
            .is_empty());
        // saved and loaded again with its links
        let saved = agents.saved();
        let back: Vec<super::super::SavedTask> =
            serde_json::from_value(serde_json::to_value(&saved).unwrap()).unwrap();
        assert_eq!(back[0].clickup.len(), 2);
        assert!(back[0].clickup[0].commented && back[0].clickup[0].pr_commented);
        let _ = crate::git::Op::AgentCleanup {
            worktree: worktree.display().to_string(),
            branch,
            delete_branch: true,
        }
        .run(r);
    }

    /// "One by one" with "Open a pull request into develop" (not a draft) and a done status:
    /// the turns only tick checklist items; one pull request after the last step — into
    /// develop, ready for review, every task in its body —; only then does every task move to
    /// its done status and get the PR's link.
    #[test]
    #[cfg(unix)]
    fn one_by_one_with_a_pull_request_moves_the_tasks_after_it() {
        use crate::clickup::work::{plan_finished, plan_pr, prepare, AfterDone, WriteOpts};
        let mut f = fake();
        let r = f.repo.path().to_path_buf();
        let opts = WriteOpts {
            move_status: false,
            tick: true,
            comment: true,
            pr: true,
        };
        let tasks = vec![
            prepare(
                &detail("t1", "DEV-1", "First thing", "c1", &[("a", "Add tests")]),
                None,
                Some("ready to test"),
                opts,
            ),
            prepare(
                &detail(
                    "t2",
                    "DEV-2",
                    "Second thing",
                    "c2",
                    &[("b", "Write the docs")],
                ),
                None,
                Some("ready to test"),
                opts,
            ),
        ];
        let ids = f.agents.start_linked(LinkedStart {
            repo: r.clone(),
            repo_name: "demo".into(),
            base: "main".into(),
            kind: AgentKind::Claude,
            exe: f.exe.clone(),
            model: String::new(),
            one_by_one: true,
            tasks,
            pr: Some(PrChoice {
                base: "develop".into(),
                draft: false,
            }),
            land: None,
            merge: None,
        });
        let id = ids[0];
        // what happened, in order: the chat's reports and what it asked the app to do
        let mut seq: Vec<String> = Vec::new();
        let mut events = Vec::new();
        let mut actions = Vec::new();
        run_steps(&mut f.agents, id, |a| {
            for e in a.take_link_events() {
                seq.push(report(&e));
                events.push(e);
            }
            for act in a.take_actions() {
                seq.push("auto pr".into());
                actions.push(act);
            }
        });
        assert_eq!(
            seq,
            [
                "started t1",
                "finished t1",
                "started t2",
                "finished t2",
                "auto pr"
            ],
            "one pull request, after the last step"
        );
        let [super::super::TaskAction::AutoPr {
            base,
            draft,
            title,
            body,
            branch,
            ..
        }] = actions.as_slice()
        else {
            panic!("one Auto PR");
        };
        assert_eq!((base.as_str(), *draft), ("develop", false));
        assert_eq!(title, "ClickUp: 2 tasks (DEV-1, DEV-2)");
        assert!(
            body.contains("- [First thing](https://app.clickup.com/t/t1) (DEV-1)"),
            "{body}"
        );
        assert!(body.contains("- [Second thing](https://app.clickup.com/t/t2) (DEV-2)"));
        assert!(
            body.contains("## Summary") && !body.contains("clickup-done"),
            "{body}"
        );
        let branch = branch.clone();
        // the turns: checklist ticks only — the done status and the comment wait for the PR
        let mut calls: Vec<String> = Vec::new();
        for e in &events {
            if let ChatEvent::Finished {
                link,
                text,
                after,
                branch,
                agent,
                ..
            } = e
            {
                assert_eq!(*after, AfterDone::default(), "{} waits", link.id);
                record(
                    plan_finished(link, text, *after, Some(1), branch, agent).calls,
                    &mut calls,
                );
            }
        }
        assert_eq!(
            calls,
            [
                r#"PUT /checklist/c1/checklist_item/a {"resolved":true}"#,
                r#"PUT /checklist/c2/checklist_item/b {"resolved":true}"#,
            ]
        );
        // the app opened it: now each task moves to its done status, then gets the link
        calls.clear();
        let pr = f
            .agents
            .pr_opened(&r, &branch, "https://github.com/o/r/pull/9");
        assert_eq!(pr.len(), 2);
        for e in &pr {
            if let ChatEvent::PrOpened {
                link, url, after, ..
            } = e
            {
                record(plan_pr(link, url, *after), &mut calls);
            }
        }
        assert_eq!(calls.len(), 4, "{calls:#?}");
        assert_eq!(calls[0], r#"PUT /task/t1 {"status":"ready to test"}"#);
        assert!(calls[1].starts_with("POST /task/t1/comment ") && calls[1].contains("pull/9"));
        assert_eq!(calls[2], r#"PUT /task/t2 {"status":"ready to test"}"#);
        assert!(calls[3].starts_with("POST /task/t2/comment "));
        assert!(
            f.agents
                .pr_opened(&r, &branch, "https://github.com/o/r/pull/9")
                .is_empty(),
            "once"
        );
        // saved and loaded again: the PR choice stays with the chat
        let saved = f.agents.saved();
        let back: Vec<super::super::SavedTask> =
            serde_json::from_value(serde_json::to_value(&saved).unwrap()).unwrap();
        assert_eq!(back[0].pr_base.as_deref(), Some("develop"));
        assert!(back[0].pr_ready && back[0].pr_opened);
        assert!(back[0].clickup.iter().all(|l| l.pr && l.done_moved));
        let wt = f.agents.tasks[0].worktree.display().to_string();
        let _ = crate::git::Op::AgentCleanup {
            worktree: wt,
            branch,
            delete_branch: true,
        }
        .run(&r);
    }

    /// "Work right on main", "Merge into release" + Push: one finish after the last step,
    /// which puts the commits on main (a fast-forward) and merges main into release; the chat
    /// is then merged, and its choice survives a restart.
    #[test]
    #[cfg(unix)]
    fn one_by_one_on_a_branch_lands_then_merges_once() {
        use crate::clickup::work::{prepare, WriteOpts};
        let mut f = fake();
        let r = f.repo.path().to_path_buf();
        let opts = WriteOpts {
            move_status: false,
            tick: true,
            comment: true,
            pr: false,
        };
        let tasks = vec![
            prepare(&detail("t1", "DEV-1", "One", "c1", &[]), None, None, opts),
            prepare(&detail("t2", "DEV-2", "Two", "c2", &[]), None, None, opts),
        ];
        let run = |args: &[&str]| {
            let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            crate::git::run_git(&r, &a, None)
        };
        assert!(run(&["branch", "release"]).ok);
        let ids = f.agents.start_linked(LinkedStart {
            repo: r.clone(),
            repo_name: "demo".into(),
            base: "main".into(),
            kind: AgentKind::Claude,
            exe: f.exe.clone(),
            model: String::new(),
            one_by_one: true,
            tasks,
            pr: None,
            land: Some("main".into()),
            merge: Some(MergeChoice {
                into: "release".into(),
                push: false,
            }),
        });
        let id = ids[0];
        let mut actions = Vec::new();
        let mut seq = Vec::new();
        run_steps(&mut f.agents, id, |a| {
            for e in a.take_link_events() {
                seq.push(report(&e));
            }
            for act in a.take_actions() {
                seq.push("finish".into());
                actions.push(act);
            }
        });
        assert_eq!(
            seq,
            [
                "started t1",
                "finished t1",
                "started t2",
                "finished t2",
                "finish"
            ]
        );
        let [super::super::TaskAction::Finish {
            task,
            worktree,
            branch,
            message,
            land,
            merge,
            push,
            ..
        }] = actions.as_slice()
        else {
            panic!("one finish: {}", actions.len());
        };
        assert_eq!(*task, id);
        assert_eq!(land.as_deref(), Some("main"));
        assert_eq!(merge.as_deref(), Some("release"));
        assert!(!push);
        // what the app runs for it
        let out = crate::git::Op::AgentFinish {
            worktree: worktree.display().to_string(),
            branch: branch.clone(),
            message: message.clone(),
            land: land.clone(),
            merge: merge.clone(),
            push: *push,
        }
        .run(&r);
        assert!(out.ok, "{}", out.text);
        assert_eq!(
            run(&["rev-parse", "main"]).text,
            run(&["rev-parse", branch]).text,
            "main has the agent's commits as they are"
        );
        assert!(crate::git::branch_contains(&r, "release", branch));
        f.agents.mark_finished(id, Some("release"), true, &out.text);
        let t = f.agents.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.status, super::super::Status::Merged);
        // saved and loaded again: done once, never again
        let saved = f.agents.saved();
        let back: Vec<super::super::SavedTask> =
            serde_json::from_value(serde_json::to_value(&saved).unwrap()).unwrap();
        assert_eq!(back[0].land.as_deref(), Some("main"));
        assert_eq!(back[0].merge_into.as_deref(), Some("release"));
        assert!(back[0].finish_started);
        let wt = worktree.display().to_string();
        let _ = crate::git::Op::AgentCleanup {
            worktree: wt,
            branch: branch.clone(),
            delete_branch: true,
        }
        .run(&r);
    }

    /// A step that fails pauses the rest: its task never moves to the done status, and no pull
    /// request is opened (one by one opens it only after the last step went well).
    #[test]
    #[cfg(unix)]
    fn a_failed_step_never_moves_its_task_and_holds_the_pull_request() {
        use crate::clickup::work::{prepare, WriteOpts};
        let mut f = fake();
        let r = f.repo.path().to_path_buf();
        let opts = WriteOpts {
            move_status: false,
            tick: true,
            comment: true,
            pr: true,
        };
        let task = |id: &str, key: &str| {
            prepare(
                &detail(id, key, "Thing", &format!("c-{id}"), &[("x", "Do it")]),
                None,
                Some("ready to test"),
                opts,
            )
        };
        let ids = f.agents.start_linked(LinkedStart {
            repo: r.clone(),
            repo_name: "demo".into(),
            base: "main".into(),
            kind: AgentKind::Claude,
            exe: f.exe.clone(),
            model: String::new(),
            one_by_one: true,
            // t3 fails (the fake agent exits with an error)
            tasks: vec![
                task("t1", "DEV-1"),
                task("t3", "DEV-3"),
                task("t2", "DEV-2"),
            ],
            pr: Some(PrChoice {
                base: "develop".into(),
                draft: true,
            }),
            land: None,
            merge: None,
        });
        let id = ids[0];
        let mut seq: Vec<String> = Vec::new();
        let mut actions = 0;
        run_steps(&mut f.agents, id, |a| {
            seq.extend(a.take_link_events().iter().map(report));
            actions += a.take_actions().len();
        });
        assert_eq!(seq[..2], ["started t1", "finished t1"]);
        assert!(!seq.iter().any(|x| x == "finished t3"), "{seq:?}");
        assert_eq!(actions, 0, "no pull request while a step waits");
        let t = f.agents.tasks.iter().find(|t| t.id == id).unwrap();
        assert!(t.x.steps.paused.is_some());
        assert_eq!(t.x.steps.todo.len(), 1, "t2 waits");
        let state = |id: &str| t.x.links.iter().find(|l| l.id == id).unwrap().state;
        assert_eq!(state("t1"), LinkState::Done);
        assert_ne!(state("t3"), LinkState::Done);
        assert_eq!(state("t2"), LinkState::Waiting);
        let branch = t.branch.clone();
        let wt = t.worktree.display().to_string();
        // a pull request opened by hand anyway: only the task whose turn went well moves
        let pr = f
            .agents
            .pr_opened(&r, &branch, "https://github.com/o/r/pull/4");
        let moved: Vec<&str> = pr
            .iter()
            .filter_map(|e| match e {
                ChatEvent::PrOpened { link, after, .. } if after.move_done => {
                    Some(link.id.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(moved, ["t1"]);
        let _ = crate::git::Op::AgentCleanup {
            worktree: wt,
            branch,
            delete_branch: true,
        }
        .run(&r);
    }

    #[test]
    fn turn_text_is_what_the_agent_said_after_the_last_message() {
        let log = vec![
            line(Role::You, "one"),
            line(Role::Agent, "old"),
            line(Role::You, "two"),
            line(Role::Tool, "Edit a.rs"),
            line(Role::Agent, "first part"),
            line(Role::Agent, "```clickup-done\nA\n```"),
        ];
        assert_eq!(turn_text(&log), "first part\n\n```clickup-done\nA\n```");
        assert_eq!(turn_text(&[]), "");
    }
}
