//! Work that comes from outside the window: answers to the `foxgit` command-line tool
//! (`cli.rs` — requests arrive from the single-instance listener and are answered between
//! frames, from `logic()`), and Linear's "Ask an agent" (`linear.rs`).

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
            return Err(format!("{repo} isn't a git repository FoxGit can open"));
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
