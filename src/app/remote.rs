//! Work that comes from outside the window: answers to the `foxlayers` command-line tool
//! (`cli.rs` — requests arrive from the single-instance listener and are answered between
//! frames, from `logic()`), Linear's "Ask an agent" (`linear.rs`), and ClickUp's Ask an agent /
//! Start plus its write-back plumbing (`clickup.rs`).

use super::{Action, FoxGitApp, View};
use crate::cli::{Reply, Request};
use eframe::egui;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

impl FoxGitApp {
    /// Open projects for Linear's "Ask an agent" (the active tab first).
    pub(super) fn linear_repos(&self) -> Vec<(PathBuf, String)> {
        let mut v: Vec<(PathBuf, String)> = self
            .tabs
            .iter()
            .map(|t| (t.path.clone(), t.name.clone()))
            .collect();
        if self.active < v.len() {
            let a = v.remove(self.active);
            v.insert(0, a);
        }
        v
    }

    /// Linear → ✨ Ask an agent: the New chat dialog in that repository's tab, with the issue
    /// as the first message and Linear's branch name for the chat's branch.
    pub(super) fn apply_linear_events(&mut self, events: Vec<crate::linear::Event>) {
        for e in events {
            let crate::linear::Event::AskAgent {
                repo,
                prompt,
                identifier,
                branch,
            } = e;
            let Some(i) = self.tabs.iter().position(|t| t.path == repo) else {
                self.notify("Open the repository as a tab first".into(), false);
                continue;
            };
            self.select_tab(i);
            let tab = &mut self.tabs[i];
            if tab.repo.is_head_unborn() {
                self.notify(
                    "Make a first commit before starting an agent — it works on a copy of your branch".into(),
                    false,
                );
                continue;
            }
            tab.view = View::Agents;
            let base = if tab.refs.head_detached {
                tab.refs
                    .head_oid
                    .map(|o| o.to_string())
                    .unwrap_or_else(|| "HEAD".into())
            } else {
                tab.refs.head_name.clone().unwrap_or_else(|| "HEAD".into())
            };
            let (path, name) = (tab.path.clone(), tab.name.clone());
            self.agents.open_new(&path, &name, &base, &prompt);
            self.agents.hint_branch(&path, &identifier, &branch);
        }
    }

    /// Projects ClickUp tasks can go to: the open ones (active first), then the other saved ones.
    pub(super) fn clickup_repos(&self) -> Vec<(PathBuf, String)> {
        let mut v = self.linear_repos();
        for pr in crate::tabs::sorted_projects(&self.projects) {
            let path = PathBuf::from(&pr.path);
            if !v.iter().any(|(p, _)| *p == path) {
                v.push((path, pr.name()));
            }
        }
        v
    }

    /// The tab of `repo` (opened when it isn't), selected.
    fn tab_for_repo(&mut self, repo: &Path) -> Option<usize> {
        let i = match self.tabs.iter().position(|t| t.path == repo) {
            Some(i) => i,
            None if self.open_repo_quiet(repo) => self.active,
            None => {
                self.notify(
                    format!(
                        "{} isn't a git repository FoxLayers can open",
                        repo.display()
                    ),
                    false,
                );
                return None;
            }
        };
        self.select_tab(i);
        if self.tabs[i].repo.is_head_unborn() {
            self.notify(
                "Make a first commit before starting an agent — it works on a copy of your branch"
                    .into(),
                false,
            );
            return None;
        }
        Some(i)
    }

    /// The branch (or commit) a new agent chat in tab `i` starts from.
    fn agent_base(&self, i: usize) -> String {
        let tab = &self.tabs[i];
        if tab.refs.head_detached {
            tab.refs
                .head_oid
                .map(|o| o.to_string())
                .unwrap_or_else(|| "HEAD".into())
        } else {
            tab.refs.head_name.clone().unwrap_or_else(|| "HEAD".into())
        }
    }

    /// ClickUp → ✨ Ask an agent (New chat dialog, prefilled) or Start (chats right away).
    pub(super) fn apply_clickup_events(&mut self, events: Vec<crate::clickup::Event>) {
        use crate::clickup::Event;
        for e in events {
            match e {
                // a task's chip: the chat working on it
                Event::OpenChat { repo, chat } => {
                    if let Some(ctx) = crate::instance::CTX.get().cloned() {
                        self.go_chat(&repo, chat, &ctx);
                    }
                }
                Event::AddToChat { chat, tasks } => {
                    let keys: Vec<String> = tasks.iter().map(|p| p.link.key.clone()).collect();
                    match self.agents.add_linked(chat, tasks) {
                        Some(title) => self.notify(
                            format!(
                                "{} → “{title}” — sent when the chat is free",
                                keys.join(", ")
                            ),
                            true,
                        ),
                        None => self.notify("That chat isn't there any more".into(), false),
                    }
                }
                Event::AskAgent {
                    repo,
                    prompt,
                    branch,
                    link,
                } => {
                    let Some(i) = self.tab_for_repo(&repo) else {
                        continue;
                    };
                    self.tabs[i].view = View::Agents;
                    let base = self.agent_base(i);
                    let (path, name) = (self.tabs[i].path.clone(), self.tabs[i].name.clone());
                    let key = crate::clickup::work::tag(&link.id);
                    self.agents.open_new(&path, &name, &base, &prompt);
                    self.agents.hint_task(&path, &key, &branch, vec![link]);
                }
                Event::Start {
                    repo,
                    base,
                    kind,
                    model,
                    one_by_one,
                    tasks,
                    pr,
                    direct,
                    merge,
                } => {
                    let Some(i) = self.tab_for_repo(&repo) else {
                        continue;
                    };
                    let Some(exe) = kind.find() else {
                        self.notify(format!("{} isn't installed", kind.name()), false);
                        continue;
                    };
                    let n = tasks.len();
                    // the start bar's "Start from" (it lists only existing branches), else
                    // the project's current branch
                    let base = if base.trim().is_empty() {
                        self.agent_base(i)
                    } else {
                        base
                    };
                    // "work right on [base]": the commits go onto its local branch when done
                    let land = direct.then(|| local_branch(&self.tabs[i].path, &base));
                    let ids = self.agents.start_linked(crate::agents::LinkedStart {
                        repo: self.tabs[i].path.clone(),
                        repo_name: self.tabs[i].name.clone(),
                        base,
                        kind,
                        exe,
                        model,
                        one_by_one,
                        tasks,
                        pr,
                        land,
                        merge,
                    });
                    self.tabs[i].view = View::Agents;
                    self.tabs[i].agent_chat = if ids.len() == 1 {
                        ids.first().copied()
                    } else {
                        None
                    };
                    self.notify(
                        match (one_by_one, n) {
                            (_, 1) => format!("{} started on the ClickUp task", kind.name()),
                            (true, _) => format!(
                                "{} works through {n} ClickUp tasks one by one",
                                kind.name()
                            ),
                            (false, _) => format!("Started {n} chats side by side"),
                        },
                        true,
                    );
                }
            }
        }
    }

    /// Every frame: ClickUp's results, the chats' reports → write-back, pull requests opened.
    pub(super) fn clickup_logic(&mut self) {
        for (text, ok) in self.clickup.poll() {
            self.notify(text, ok);
        }
        for (chat, text) in self.clickup.take_chat_notes() {
            self.agents.chat_note(chat, text);
        }
        for e in self.agents.take_link_events() {
            self.clickup.on_chat_event(e);
        }
        for (repo, head, url) in self.hub.take_opened_prs() {
            for e in self.agents.pr_opened(&repo, &head, &url) {
                self.clickup.on_chat_event(e);
            }
        }
        // which tasks agent chats are working on (rows say so; they can't be ticked twice)
        let busy = self.agents.clickup_activity();
        self.clickup.set_in_chat(busy);
        // the start bar's "Add to …": the shown project's last chat
        let target = self.last_chat_of_shown_project();
        self.clickup.set_chat_target(target);
        let events = self.clickup.take_events();
        if !events.is_empty() {
            self.apply_clickup_events(events);
        }
    }

    /// The chat last shown in the shown project — (chat, title, project).
    fn last_chat_of_shown_project(&self) -> Option<(u64, String, std::path::PathBuf)> {
        if self.show_home || self.show_launcher {
            return None;
        }
        let t = self.tabs.get(self.active)?;
        let pn = self.nav.get(&t.path.display().to_string());
        let id = pn
            .last
            .into_iter()
            .chain(pn.recent.iter().rev().copied())
            .find_map(|x| match x {
                crate::nav::model::Item::Chat(id) if self.agents.has(id) => Some(id),
                _ => None,
            })?;
        Some((id, self.agents.title_of(id)?, t.path.clone()))
    }

    /// A chat's branch on GitHub for its PR & CI tab: pushed (and the commit CI ran on, read
    /// with libgit2 at most every few seconds), its open pull request, the checks.
    pub(super) fn chat_git(
        &mut self,
        i: usize,
        id: u64,
    ) -> crate::agents::workbench::model::ChatGit {
        use crate::agents::workbench::model::{ChatGit, CheckBrief, CheckLight, PrBrief};
        use crate::github::CheckState;
        let Some((branch, _here)) = self.agents.branch_of(id) else {
            return ChatGit::default();
        };
        let info = self.hub_info(i);
        let (Some(slug), Some(token)) = (info.slug.clone(), info.token.clone()) else {
            return ChatGit::default();
        };
        let path = self.tabs[i].path.clone();
        let fresh = self
            .navui
            .chat_git
            .get(&id)
            .filter(|(at, _, _)| at.elapsed() < std::time::Duration::from_secs(5))
            .map(|(_, p, s)| (*p, s.clone()));
        let (pushed, sha) = match fresh {
            Some(x) => x,
            None => {
                let x = branch_on_remote(&path, &branch);
                self.navui
                    .chat_git
                    .insert(id, (std::time::Instant::now(), x.0, x.1.clone()));
                x
            }
        };
        let pr = self.hub.branch_pr(&info, &branch).map(|p| PrBrief {
            number: p.number,
            title: p.title,
            url: p.html_url,
            draft: p.draft,
        });
        let checks = match (&sha, pushed) {
            (Some(s), true) => match self.hub.commit_checks(&slug, &token, s) {
                Some(Some(v)) => Some(
                    v.into_iter()
                        .map(|c| CheckBrief {
                            name: c.name,
                            light: match c.state {
                                CheckState::Pending => CheckLight::Running,
                                CheckState::Success => CheckLight::Passed,
                                CheckState::Failure => CheckLight::Failed,
                                CheckState::Neutral => CheckLight::Skipped,
                            },
                            url: c.url,
                        })
                        .collect(),
                ),
                Some(None) => None,
                None => Some(Vec::new()),
            },
            _ => None,
        };
        ChatGit {
            github: true,
            pushed,
            sha,
            pr,
            checks,
        }
    }

    /// What `#` in a chat's message box offers in project `i`: the ClickUp tasks of its Lists
    /// (they join the chat), GitHub issues / pull requests assigned to you in it (their text).
    pub(super) fn task_picks(
        &mut self,
        i: usize,
    ) -> Vec<crate::agents::workbench::model::TaskPick> {
        use crate::agents::workbench::model::{PickAct, TaskPick};
        let path = self.tabs[i].path.clone();
        let mut v: Vec<TaskPick> = self
            .clickup
            .picks(&path)
            .into_iter()
            .map(|(id, key, name, status)| TaskPick {
                key,
                name,
                detail: format!("ClickUp · {status}"),
                act: PickAct::ClickUp(id),
            })
            .collect();
        let items: Vec<crate::inbox::Item> = self
            .inbox
            .items()
            .iter()
            .filter(|it| it.section == crate::inbox::Section::Assigned)
            .cloned()
            .collect();
        for it in items {
            let mine = self
                .github
                .local_path(&it.repo, &self.projects)
                .is_some_and(|l| crate::shell::model::same(std::path::Path::new(&l), &path));
            if !mine {
                continue;
            }
            let what = if it.is_pr { "pull request" } else { "issue" };
            v.push(TaskPick {
                key: format!("#{}", it.number),
                name: it.title.clone(),
                detail: format!("GitHub {what}"),
                act: PickAct::Text(format!(
                    "GitHub {what} #{} “{}” ({})",
                    it.number, it.title, it.url
                )),
            });
        }
        v
    }

    /// Answer the CLI requests that came in since the last frame.
    pub(super) fn serve_cli(&mut self, ctx: &egui::Context) {
        for p in crate::cli::take_pending() {
            let reply = self.answer_cli(&p.req, ctx);
            p.answer(reply);
        }
    }

    /// Open (or switch to) the repository's tab and bring the window forward.
    fn cli_tab(&mut self, repo: &str, ctx: &egui::Context) -> Result<usize, String> {
        if !self.open_repo_quiet(Path::new(repo)) {
            return Err(format!("{repo} isn't a git repository FoxLayers can open"));
        }
        let i = self.active;
        self.select_tab(i);
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        Ok(i)
    }

    fn answer_cli(&mut self, req: &Request, ctx: &egui::Context) -> Reply {
        match self.try_answer_cli(req, ctx) {
            Ok(v) => Reply::ok(v),
            Err(e) => Reply::err(e),
        }
    }

    fn try_answer_cli(&mut self, req: &Request, ctx: &egui::Context) -> Result<Value, String> {
        match req {
            Request::Ping => Ok(json!({ "version": crate::update::VERSION })),
            Request::Open { paths } => {
                let mut opened = Vec::new();
                for p in paths {
                    let i = self.cli_tab(p, ctx)?;
                    opened.push(self.tabs[i].path.display().to_string());
                }
                Ok(json!({ "opened": opened }))
            }
            Request::Status => Ok(Value::Array({
                // fresh numbers (the file watcher only follows the active tab, with a delay)
                for t in &mut self.tabs {
                    t.reload_fast();
                }
                self.tabs
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        let head = t.head_branch();
                        let path = t.path.display().to_string();
                        json!({
                            "name": t.name,
                            "path": if path.len() > 1 { path.trim_end_matches(['/', '\\']) } else { &path },
                            "branch": t.refs.head_name.clone().unwrap_or_else(|| "(detached)".into()),
                            "detached": t.refs.head_detached,
                            "upstream": head.and_then(|b| b.upstream.clone()),
                            "ahead": head.map(|b| b.ahead).unwrap_or(0),
                            "behind": head.map(|b| b.behind).unwrap_or(0),
                            "staged": t.status.staged.len(),
                            "unstaged": t.status.unstaged.len(),
                            "changes": t.status.staged.len() + t.status.unstaged.len(),
                            "active": i == self.active && !self.show_launcher,
                        })
                    })
                    .collect()
            })),
            Request::Diff { repo, file } => {
                let i = self.cli_tab(repo, ctx)?;
                let tab = &mut self.tabs[i];
                tab.view = View::FileStatus;
                tab.reload_fast();
                if let Some(f) = file {
                    let target = if tab.status.unstaged.iter().any(|c| &c.path == f) {
                        crate::git::DiffTarget::Unstaged { path: f.clone() }
                    } else if tab.status.staged.iter().any(|c| &c.path == f) {
                        crate::git::DiffTarget::Staged { path: f.clone() }
                    } else {
                        return Err(format!("{f} has no changes in {}", tab.name));
                    };
                    tab.select_diff(target);
                }
                Ok(json!({ "repo": tab.path.display().to_string() }))
            }
            Request::Log { repo, file } => {
                let i = self.cli_tab(repo, ctx)?;
                self.tabs[i].view = View::History;
                if let Some(f) = file {
                    self.apply_actions(vec![Action::FileHistory(f.clone(), false)], ctx);
                }
                Ok(json!({ "repo": self.tabs[i].path.display().to_string() }))
            }
            Request::PrNew { repo } => {
                let i = self.cli_tab(repo, ctx)?;
                let info = self.hub_info(i);
                self.tabs[i].view = View::GitHub;
                self.hub.open_create_for_branch(&info)?;
                Ok(json!({ "repo": self.tabs[i].path.display().to_string() }))
            }
            Request::AgentList => Ok(crate::agents::remote::list(&self.agents)),
            Request::AgentNew {
                repo,
                prompt,
                agent,
                model,
                base,
            } => {
                let i = self.cli_tab(repo, ctx)?;
                let tab = &self.tabs[i];
                if tab.repo.is_head_unborn() {
                    return Err("make a first commit before starting an agent".into());
                }
                let base = match base {
                    Some(b) => b.clone(),
                    None if tab.refs.head_detached => tab
                        .refs
                        .head_oid
                        .map(|o| o.to_string())
                        .unwrap_or_else(|| "HEAD".into()),
                    None => tab.refs.head_name.clone().unwrap_or_else(|| "HEAD".into()),
                };
                if tab.repo.repo.revparse_single(&base).is_err() {
                    return Err(format!("no branch or commit “{base}” in {}", tab.name));
                }
                let (path, name) = (tab.path.clone(), tab.name.clone());
                let v = crate::agents::remote::start(
                    &mut self.agents,
                    &path,
                    &name,
                    &base,
                    prompt,
                    agent.as_deref(),
                    model.as_deref(),
                    |k| k.find(),
                )?;
                self.tabs[i].view = View::Agents;
                self.tabs[i].agent_chat = v["id"].as_u64();
                Ok(v)
            }
        }
    }
}

/// `origin/x` → `x` when `origin/x` is a remote-tracking branch and no local branch has that
/// name (libgit2; the branch is made when the work goes onto it).
fn local_branch(repo: &std::path::Path, branch: &str) -> String {
    let Ok(r) = git2::Repository::open(repo) else {
        return branch.to_string();
    };
    let local = r.find_reference(&format!("refs/heads/{branch}")).is_ok();
    let remote = r.find_reference(&format!("refs/remotes/{branch}")).is_ok();
    match branch.split_once('/') {
        Some((_, rest)) if !local && remote => rest.to_string(),
        _ => branch.to_string(),
    }
}

/// Whether `branch` is on one of the project's remotes, and the commit CI ran on: the remote
/// branch's tip, else the local one.
fn branch_on_remote(repo: &std::path::Path, branch: &str) -> (bool, Option<String>) {
    let Ok(r) = git2::Repository::open(repo) else {
        return (false, None);
    };
    let remotes: Vec<String> = r
        .remotes()
        .map(|a| a.iter().flatten().flatten().map(String::from).collect())
        .unwrap_or_default();
    for name in remotes {
        if let Ok(rf) = r.find_reference(&format!("refs/remotes/{name}/{branch}")) {
            if let Some(o) = rf.target() {
                return (true, Some(o.to_string()));
            }
        }
    }
    let local = r
        .find_reference(&format!("refs/heads/{branch}"))
        .ok()
        .and_then(|rf| rf.target())
        .map(|o| o.to_string());
    (false, local)
}
