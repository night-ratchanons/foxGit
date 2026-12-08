//! Branch workflow glue (`branchui`): opening its dialogs, the actions they replace, follow-ups
//! after its jobs, and its entries in the app's menus.

use super::{Action, AfterJob, Dialog, FoxGitApp, View};
use crate::branchui::{After, Open, Out};
use crate::git::Op;
use crate::theme;
use eframe::egui;
use std::path::Path;

impl FoxGitApp {
    /// Protected branch patterns: Settings + the team's `.foxgit.yml`.
    fn bw_protected(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .protected_branches
            .split(',')
            .map(|b| b.trim().to_string())
            .filter(|b| !b.is_empty())
            .collect();
        if let Some(t) = self.tabs.get(self.active).and_then(|t| t.team()) {
            v.extend(t.protected.iter().cloned());
        }
        v
    }

    /// Actions a branch-workflow dialog replaces: `None` = taken over. A merge (from any menu,
    /// or a branch dropped onto another) opens the Merge dialog; cherry-pick / revert / rebase
    /// confirmations get the conflict pre-check; New tag gets the annotated / signed options.
    pub(super) fn bw_intercept(&mut self, a: Action, ctx: &egui::Context) -> Option<Action> {
        match a {
            Action::Dialog(Dialog::NewTag { commit, .. }) => {
                self.bw_open(Open::NewTag { commit }, ctx);
                None
            }
            Action::Run(Op::Merge(target))
            | Action::Dialog(Dialog::Confirm {
                op: Op::Merge(target),
                ..
            }) => {
                self.bw_open(Open::Merge(target), ctx);
                None
            }
            Action::Dialog(Dialog::Confirm {
                title,
                text,
                op: op @ (Op::CherryPick(_) | Op::Revert(_) | Op::Rebase(_)),
                danger,
            }) => {
                self.bw_open(
                    Open::Checked {
                        title,
                        text,
                        op,
                        danger,
                    },
                    ctx,
                );
                None
            }
            Action::Run(Op::Checkout(b)) => match self.bw_busy_branch(&b) {
                Some(path) => {
                    self.bw_open(
                        Open::Worktree(crate::worktree::Req::Busy { branch: b, path }),
                        ctx,
                    );
                    None
                }
                None => Some(Action::Run(Op::Checkout(b))),
            },
            a => Some(a),
        }
    }

    /// `Action::Branch`: open one of the dialogs (or do the small thing asked).
    pub(super) fn bw_open(&mut self, o: Open, ctx: &egui::Context) {
        let protected = self.bw_protected();
        let Some(tab) = self.tabs.get(self.active).filter(|_| !self.show_launcher) else {
            return;
        };
        let outs = self.bw.open(o, tab, &protected, ctx);
        self.bw_apply(outs, ctx);
    }

    /// Before the views draw: the active tab's worktrees for the sidebar (loaded on a thread,
    /// reloaded when a job ends).
    pub(super) fn bw_prepare(&mut self, ctx: &egui::Context) {
        let busy = self.running.is_some();
        if self.bw.was_busy && !busy {
            self.bw.wt.invalidate();
            self.bw.flow.invalidate();
        }
        self.bw.was_busy = busy;
        let Some(tab) = self.tabs.get(self.active).filter(|_| !self.show_launcher) else {
            return;
        };
        if !matches!(tab.view, View::History | View::FileStatus) {
            return;
        }
        let paused = self.bw.flow.paused_in(&tab.path).cloned();
        let list = self.bw.wt.get(&tab.path, ctx).to_vec();
        ctx.data_mut(|d| {
            d.insert_temp(crate::worktree::data_id(), list);
            d.insert_temp(crate::gitflow::paused_id(), paused);
        });
    }

    /// Toolbar: "Finish feature" (release, hotfix) while on a Git Flow branch.
    pub(super) fn bw_toolbar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let Some(tab) = self.tabs.get(self.active).filter(|_| !self.show_launcher) else {
            return;
        };
        let Some(branch) = tab
            .refs
            .head_name
            .clone()
            .filter(|_| !tab.refs.head_detached)
        else {
            return;
        };
        let path = tab.path.clone();
        let Some(cfg) = self.bw.flow.cfg(&path) else {
            return;
        };
        let Some((kind, _)) = cfg.kind_of(&branch) else {
            return;
        };
        if theme::ghost_button(ui, "✔", &format!("Finish {}", kind.noun()), 0, false)
            .on_hover_text(format!("Git Flow: finish {branch}"))
            .clicked()
        {
            actions.push(Action::Branch(Open::Flow(crate::gitflow::Req::Finish(
                Some(branch),
            ))));
        }
    }

    /// Checking out a branch another worktree has: explain instead of a git error.
    fn bw_busy_branch(&self, branch: &str) -> Option<std::path::PathBuf> {
        let tab = self.tabs.get(self.active)?;
        if tab.repo.repo.worktrees().map_or(true, |w| w.is_empty()) && !tab.repo.repo.is_worktree()
        {
            return None;
        }
        let list = crate::worktree::list(&tab.path, None, false).ok()?;
        crate::worktree::checked_out_elsewhere(&list, &tab.path, branch).map(|w| w.path.clone())
    }

    /// Entries in the toolbar's Repository menu (a repository tab is open).
    pub(super) fn bw_repo_menu(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.separator();
        if ui
            .button("New worktree…")
            .on_hover_text("Check out another branch in its own folder")
            .clicked()
        {
            ui.close();
            actions.push(Action::Branch(Open::Worktree(crate::worktree::Req::New(
                None,
            ))));
        }
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let path = tab.path.clone();
        let current = tab
            .refs
            .head_name
            .clone()
            .filter(|_| !tab.refs.head_detached);
        let cfg = self.bw.flow.cfg(&path);
        let paused = self.bw.flow.paused_in(&path).map(|p| p.branch.clone());
        let flow = |r: crate::gitflow::Req| Action::Branch(Open::Flow(r));
        use crate::gitflow::{Kind, Req};
        ui.menu_button("Git Flow", |ui| {
            let Some(cfg) = cfg else {
                if ui
                    .button("Initialize…")
                    .on_hover_text("Feature / release / hotfix branches, the git-flow way")
                    .clicked()
                {
                    ui.close();
                    actions.push(flow(Req::Init));
                }
                return;
            };
            for k in Kind::ALL {
                if ui.button(format!("Start {}…", k.noun())).clicked() {
                    ui.close();
                    actions.push(flow(Req::Start(k)));
                }
            }
            ui.separator();
            let on_flow = current.as_deref().filter(|c| cfg.kind_of(c).is_some());
            if let Some(b) = &paused {
                if ui.button(format!("Continue finishing {b}…")).clicked() {
                    ui.close();
                    actions.push(flow(Req::Continue));
                }
            }
            let label = match on_flow {
                Some(b) => format!("Finish {b}…"),
                None => "Finish…".to_string(),
            };
            if ui.button(label).clicked() {
                ui.close();
                actions.push(flow(Req::Finish(on_flow.map(String::from))));
            }
            ui.separator();
            if ui.button("Settings…").clicked() {
                ui.close();
                actions.push(flow(Req::Init));
            }
        });
    }

    /// The dialogs and windows, once a frame.
    pub(super) fn bw_windows(&mut self, ctx: &egui::Context) {
        let tab = self.tabs.get(self.active).filter(|_| !self.show_launcher);
        let outs = self.bw.ui(ctx, tab);
        self.bw_apply(outs, ctx);
    }

    fn bw_apply(&mut self, outs: Vec<Out>, ctx: &egui::Context) {
        let mut actions = Vec::new();
        for o in outs {
            match o {
                Out::Act(a) => actions.push(a),
                Out::Then(op, after) => {
                    if let Some(tab) = self.tabs.get(self.active) {
                        let (id, dir) = (tab.id, tab.path.clone());
                        self.enqueue_then(Some(id), dir, op, AfterJob::Branch(after));
                    }
                }
                Out::ThenIn(dir, op, after) => {
                    let id = self
                        .tabs
                        .iter()
                        .find(|t| crate::worktree::same_path(&t.path, &dir))
                        .map(|t| t.id);
                    self.enqueue_then(id, dir, op, AfterJob::Branch(after));
                }
                Out::OpenTab(p) => self.bw_open_tab(&p),
                Out::CloseTab(p) => {
                    if let Some(i) = self
                        .tabs
                        .iter()
                        .position(|t| crate::worktree::same_path(&t.path, &p))
                    {
                        self.close_tab(i);
                    }
                }
                Out::Jump(oid) => {
                    if let Some(tab) = self.tabs.get_mut(self.active) {
                        tab.view = View::History;
                        if !tab.search.is_empty() {
                            tab.search.clear();
                            tab.apply_filter();
                        }
                        tab.select_commit(oid);
                        tab.scroll_to_selected = true;
                    }
                }
            }
        }
        if !actions.is_empty() {
            self.apply_actions(actions, ctx);
        }
    }

    /// Switch to the tab of `path`, or open it.
    fn bw_open_tab(&mut self, path: &Path) {
        let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let want = canon(path);
        match self.tabs.iter().position(|t| canon(&t.path) == want) {
            Some(i) => self.select_tab(i),
            None => self.open_repo(path),
        }
    }

    /// A job started with `Out::Then` finished.
    pub(super) fn bw_after(&mut self, a: After, ok: bool) {
        match a {
            After::OpenTab(p) => {
                self.bw.wt.invalidate();
                if ok && p.exists() {
                    self.bw_open_tab(&p);
                }
            }
            After::Worktrees => self.bw.wt.invalidate(),
            After::Flow => self.bw.flow.invalidate(),
            After::FlowFinish(p) => {
                self.bw.flow.invalidate();
                let repo = p.repo.clone();
                if ok {
                    // the branch is gone now (refs not reloaded yet): Undo can bring it back
                    if !p.opts.keep && self.tabs.get(self.active).is_some_and(|t| t.path == repo) {
                        self.remember_deleted(&Op::DeleteBranch {
                            name: p.branch.clone(),
                            force: true,
                        });
                    }
                    self.bw.flow.set_paused(None, &repo);
                    self.notify(format!("Finished {} ✔", p.branch), true);
                } else {
                    self.bw.flow.set_paused(Some(p), &repo);
                }
            }
            // also after a conflict: the message is still worth having
            After::SquashMsg {
                repo,
                message,
                title,
            } => {
                let Some(tab) = self.tabs.iter_mut().find(|t| t.path == repo) else {
                    return;
                };
                let msg = message.or_else(|| {
                    let raw =
                        std::fs::read_to_string(tab.repo.repo.path().join("SQUASH_MSG")).ok()?;
                    Some(crate::branchui::squash_message(&raw, &title))
                });
                if let Some(m) = msg.filter(|m| !m.trim().is_empty()) {
                    tab.commit_msg = m;
                    tab.amend = false;
                    tab.view = View::FileStatus;
                }
            }
        }
    }
}

#[cfg(debug_assertions)]
impl FoxGitApp {
    /// Dev only: `FOXGIT_DEMO` values of the branch workflow (see `demo_hook`). Returns whether
    /// `k` was one of them.
    pub(super) fn bw_demo(&mut self, k: &str, arg: &str, ctx: &egui::Context) -> bool {
        let open = match k {
            "renamebranch" => Open::Rename(arg.to_string()),
            "setupstream" => Open::SetUpstream(arg.to_string()),
            "checkoutas" => Open::CheckoutAs(arg.to_string()),
            "tagdetails" => Open::TagDetails(arg.to_string()),
            "newtag" => {
                self.bw_open(
                    Open::NewTag {
                        commit: "HEAD".into(),
                    },
                    ctx,
                );
                self.bw.demo_tag(arg);
                return true;
            }
            // the Merge dialog (merge:<target>[:squash|noff|ffonly] would clash with others)
            "mergeopts" => {
                let (target, mode) = arg.split_once(':').unwrap_or((arg, ""));
                self.bw_open(Open::Merge(target.to_string()), ctx);
                self.bw.demo_merge(mode);
                return true;
            }
            "cherrypick" | "revertcheck" | "rebasecheck" => {
                let op = match k {
                    "cherrypick" => Op::CherryPick(arg.into()),
                    "revertcheck" => Op::Revert(arg.into()),
                    _ => Op::Rebase(arg.into()),
                };
                Open::Checked {
                    title: op.title().split(' ').next().unwrap_or("").into(),
                    text: format!(
                        "{} {arg} with the current branch?",
                        k.trim_end_matches("check")
                    ),
                    op,
                    danger: k == "rebasecheck",
                }
            }
            // squash-merge right away: the commit box fills from SQUASH_MSG (changes a repo!)
            "squashrun" => {
                let Some(tab) = self.tabs.get(self.active) else {
                    return true;
                };
                let op = Op::Branch(crate::branchops::BranchOp::Merge {
                    target: arg.into(),
                    mode: crate::branchops::MergeMode::Squash,
                    message: None,
                });
                let after = After::SquashMsg {
                    repo: tab.path.clone(),
                    message: None,
                    title: format!("Merge branch '{arg}'"),
                };
                self.bw_apply(vec![Out::Then(op, after)], ctx);
                return true;
            }
            // worktrees = History with the WORKTREES section (agent group open with `:agents`)
            "worktrees" => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.view = View::History;
                    if arg == "agents" {
                        let id = egui::Id::unique((
                            "bw_agent_worktrees",
                            tab.path.display().to_string(),
                        ));
                        ctx.data_mut(|d| d.insert_persisted(id, true));
                    }
                }
                return true;
            }
            "newworktree" => Open::Worktree(crate::worktree::Req::New(
                Some(arg).filter(|a| !a.is_empty()).map(String::from),
            )),
            // removeworktree:<folder name> / lockworktree:<folder name> (next to the repo)
            "removeworktree" | "lockworktree" => {
                let Some(tab) = self.tabs.get(self.active) else {
                    return true;
                };
                let path = tab.path.parent().unwrap_or(&tab.path).join(arg);
                Open::Worktree(if k == "removeworktree" {
                    crate::worktree::Req::Remove(path)
                } else {
                    crate::worktree::Req::Lock(path)
                })
            }
            // busybranch:<branch> = check it out (it's in another worktree)
            "busybranch" => {
                self.apply_actions(vec![Action::Run(Op::Checkout(arg.into()))], ctx);
                return true;
            }
            // Git Flow: flowinit, flowstart:feature|release|hotfix, flowfinish[:branch],
            // flowpaused:<branch> (the banner of a finish stopped on a conflict)
            "flowinit" => Open::Flow(crate::gitflow::Req::Init),
            "flowstart" => {
                use crate::gitflow::Kind;
                Open::Flow(crate::gitflow::Req::Start(match arg {
                    "release" => Kind::Release,
                    "hotfix" => Kind::Hotfix,
                    _ => Kind::Feature,
                }))
            }
            "flowfinish" => Open::Flow(crate::gitflow::Req::Finish(
                Some(arg).filter(|a| !a.is_empty()).map(String::from),
            )),
            "flowpaused" => {
                let Some(tab) = self.tabs.get_mut(self.active) else {
                    return true;
                };
                tab.view = View::FileStatus;
                let repo = tab.path.clone();
                let kind = crate::gitflow::Kind::Release;
                self.bw.flow.set_paused(
                    Some(crate::gitflow::Paused {
                        repo: repo.clone(),
                        kind,
                        branch: arg.to_string(),
                        opts: crate::gitflow::FinishOpts {
                            tag: true,
                            ..Default::default()
                        },
                    }),
                    &repo,
                );
                return true;
            }
            "deleteremote" => {
                let (remote, branch) = arg.split_once('/').unwrap_or(("origin", arg));
                Open::DeleteRemote {
                    remote: remote.into(),
                    branch: branch.into(),
                }
            }
            _ => return false,
        };
        self.bw_open(open, ctx);
        true
    }
}
