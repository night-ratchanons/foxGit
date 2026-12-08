//! Branch workflow glue (`branchui`): opening its dialogs, the actions they replace, follow-ups
//! after its jobs, and its entries in the app's menus.

use super::{Action, AfterJob, Dialog, FoxGitApp, View};
use crate::branchui::{After, Open, Out};
use crate::git::Op;
use eframe::egui;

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

    /// A job started with `Out::Then` finished.
    pub(super) fn bw_after(&mut self, a: After, _ok: bool) {
        match a {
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
