//! Branch workflow UI: extra items for the branch / remote branch / tag context menus, and the
//! dialogs they open — rename (also on the remote), set upstream, check out a remote branch under
//! another name, delete on a remote, tag details and the New tag dialog (lightweight / annotated
//! / signed), the Merge dialog (strategy, message, conflict pre-check) and the cherry-pick /
//! revert / rebase confirmations with the same pre-check. Views ask for a dialog with
//! `Action::Branch(Open::…)`; the app shows them with [`BranchUi::ui`] and applies the returned
//! [`Out`]s.

use crate::app::{Action, Dialog, RepoTab};
use crate::branchops::{self, BranchOp, MergeMode, TagKind};
use crate::git::{LocalBranch, Op, RemoteBranch};
use crate::mergecheck::{self, Check, Outcome, Pending};
use crate::theme;
use eframe::egui;
use egui::{RichText, Stroke};
use std::path::PathBuf;

/// What a view asks the app to open (`Action::Branch`).
#[derive(Clone, Debug)]
pub enum Open {
    Rename(String),
    SetUpstream(String),
    /// A remote branch (`origin/x`) as a new local branch with another name.
    CheckoutAs(String),
    DeleteRemote {
        remote: String,
        branch: String,
    },
    TagDetails(String),
    NewTag {
        commit: String,
    },
    /// Open this folder as a tab (or switch to it).
    Tab(PathBuf),
    /// The Merge dialog for merging this branch / tag / commit into HEAD.
    Merge(String),
    /// A cherry-pick / revert / rebase confirmation, with the conflict pre-check added.
    Checked {
        title: String,
        text: String,
        op: Op,
        danger: bool,
    },
    /// Worktree manager: New worktree…, lock, remove … (`worktree`).
    Worktree(crate::worktree::Req),
    /// Git Flow: initialize, start, finish, continue (`gitflow`).
    Flow(crate::gitflow::Req),
}

/// Bookkeeping when a job of this module finishes (`AfterJob::Branch`).
#[derive(Clone, Debug)]
pub enum After {
    /// Open the folder as a tab (a new worktree).
    OpenTab(PathBuf),
    /// Worktrees changed: reload the list.
    Worktrees,
    /// Git Flow settings may have changed.
    Flow,
    /// A Git Flow finish ran: when it stopped, offer to continue it.
    FlowFinish(crate::gitflow::Paused),
    /// A squash merge ran in `repo`: put `message` (else one made from git's SQUASH_MSG, with
    /// `title` as its summary) in the commit box.
    SquashMsg {
        repo: PathBuf,
        message: Option<String>,
        title: String,
    },
}

/// What the app should do after [`BranchUi::ui`].
pub enum Out {
    /// Apply like any view action (a `Run` goes through the commit / push guard).
    Act(Action),
    /// Run this, then the follow-up (only when it succeeds, unless the follow-up says so).
    Then(Op, After),
    /// [`Out::Then`], in this folder (not the active tab's).
    ThenIn(PathBuf, Op, After),
    OpenTab(PathBuf),
    /// Close the tab showing this folder (a worktree about to be removed).
    CloseTab(PathBuf),
    /// Show this commit in History.
    Jump(git2::Oid),
}

/// The remote and branch of an upstream like `origin/feature/x` (remote names may contain `/`).
pub fn split_upstream(remotes: &[String], upstream: &str) -> Option<(String, String)> {
    remotes
        .iter()
        .filter(|r| upstream.starts_with(&format!("{r}/")))
        .max_by_key(|r| r.len())
        .map(|r| (r.clone(), upstream[r.len() + 1..].to_string()))
}

/// The remote to push to when nothing says otherwise: `origin`, else the first one.
pub fn default_remote(tab: &RepoTab) -> Option<String> {
    let names = &tab.refs.remote_names;
    names
        .iter()
        .find(|r| *r == "origin")
        .or(names.first())
        .cloned()
}

fn protected_match(protected: &[String], branch: &str) -> bool {
    protected
        .iter()
        .any(|p| crate::guard::branch_matches(p, branch))
}

// --------------------------------------------------------------------------- context menus

/// Extra items of a local branch's context menu.
pub fn local_branch_menu(
    ui: &mut egui::Ui,
    tab: &RepoTab,
    b: &LocalBranch,
    actions: &mut Vec<Action>,
) {
    ui.separator();
    if ui.button("Rename…").clicked() {
        actions.push(Action::Branch(Open::Rename(b.name.clone())));
        ui.close();
    }
    // Push: to its upstream, or to a remote with -u when it has none
    let remotes = &tab.refs.remote_names;
    match b
        .upstream
        .as_deref()
        .and_then(|u| split_upstream(remotes, u))
    {
        Some((remote, theirs)) => {
            if ui
                .button(format!("Push to {remote}/{theirs}"))
                .on_hover_text(format!("git push {remote} {}:{theirs}", b.name))
                .clicked()
            {
                actions.push(Action::Run(push_op(&b.name, &remote, &theirs, false)));
                ui.close();
            }
        }
        None if remotes.len() > 1 => {
            ui.menu_button("Push and track on", |ui| {
                for r in remotes {
                    if ui.button(r).clicked() {
                        actions.push(Action::Run(push_op(&b.name, r, &b.name, true)));
                        ui.close();
                    }
                }
            });
        }
        None => {
            let r = remotes.first();
            if ui
                .add_enabled(
                    r.is_some(),
                    egui::Button::new(match r {
                        Some(r) => format!("Push to {r} (set upstream)"),
                        None => "Push".into(),
                    }),
                )
                .on_disabled_hover_text("This repository has no remote — Repository → Add remote…")
                .clicked()
            {
                if let Some(r) = r {
                    actions.push(Action::Run(push_op(&b.name, r, &b.name, true)));
                }
                ui.close();
            }
        }
    }
    if ui
        .add_enabled(!remotes.is_empty(), egui::Button::new("Set upstream…"))
        .on_hover_text("Pick the remote branch it pulls from and pushes to")
        .clicked()
    {
        actions.push(Action::Branch(Open::SetUpstream(b.name.clone())));
        ui.close();
    }
    if b.upstream.is_some()
        && ui
            .button("Unset upstream")
            .on_hover_text(format!(
                "Stop tracking {}",
                b.upstream.as_deref().unwrap_or("")
            ))
            .clicked()
    {
        actions.push(Action::Run(Op::Branch(BranchOp::UnsetUpstream {
            branch: b.name.clone(),
        })));
        ui.close();
    }
    if ui
        .add_enabled(!b.is_head, egui::Button::new("Check out in new worktree…"))
        .on_hover_text("Its own folder, so you can work on it next to this branch")
        .on_disabled_hover_text("It's checked out here — a branch can be in one worktree only")
        .clicked()
    {
        actions.push(Action::Branch(Open::Worktree(crate::worktree::Req::New(
            Some(b.name.clone()),
        ))));
        ui.close();
    }
}

fn push_op(local: &str, remote: &str, theirs: &str, set_upstream: bool) -> Op {
    Op::PushTo {
        remote: remote.to_string(),
        local: local.to_string(),
        remote_branch: theirs.to_string(),
        set_upstream,
        force: false,
    }
}

/// Extra items of a remote branch's context menu.
pub fn remote_branch_menu(
    ui: &mut egui::Ui,
    tab: &RepoTab,
    rb: &RemoteBranch,
    actions: &mut Vec<Action>,
) {
    let _ = tab;
    if ui
        .button("Check out as new local branch…")
        .on_hover_text("A local branch with a name you pick, tracking this one")
        .clicked()
    {
        actions.push(Action::Branch(Open::CheckoutAs(rb.name.clone())));
        ui.close();
    }
    if ui.button("Check out in new worktree…").clicked() {
        actions.push(Action::Branch(Open::Worktree(crate::worktree::Req::New(
            Some(rb.name.clone()),
        ))));
        ui.close();
    }
    ui.separator();
    if ui.button(format!("Delete on {}…", rb.remote)).clicked() {
        actions.push(Action::Branch(Open::DeleteRemote {
            remote: rb.remote.clone(),
            branch: rb.branch.clone(),
        }));
        ui.close();
    }
}

/// Extra items of a tag's context menu.
pub fn tag_menu(ui: &mut egui::Ui, tab: &RepoTab, name: &str, actions: &mut Vec<Action>) {
    if ui.button("Details…").clicked() {
        actions.push(Action::Branch(Open::TagDetails(name.to_string())));
        ui.close();
    }
    let remotes = &tab.refs.remote_names;
    if remotes.is_empty() {
        ui.add_enabled(false, egui::Button::new("Push tag"))
            .on_disabled_hover_text("This repository has no remote");
        return;
    }
    let mut each = |ui: &mut egui::Ui, label: &str, op: &dyn Fn(&str) -> BranchOp| {
        if remotes.len() == 1 {
            let r = &remotes[0];
            if ui.button(format!("{label} to {r}")).clicked() {
                actions.push(Action::Run(Op::Branch(op(r))));
                ui.close();
            }
        } else {
            ui.menu_button(format!("{label} to"), |ui| {
                for r in remotes {
                    if ui.button(r).clicked() {
                        actions.push(Action::Run(Op::Branch(op(r))));
                        ui.close();
                    }
                }
            });
        }
    };
    each(ui, "Push tag", &|r| BranchOp::PushTag {
        remote: r.into(),
        name: name.into(),
    });
    each(ui, "Push all tags", &|r| BranchOp::PushAllTags {
        remote: r.into(),
    });
    ui.separator();
    for r in remotes {
        if ui.button(format!("Delete on {r}…")).clicked() {
            let op = BranchOp::DeleteRemoteTag {
                remote: r.clone(),
                name: name.to_string(),
            };
            actions.push(Action::Dialog(Dialog::Confirm {
                title: "Delete tag on remote".into(),
                text: format!(
                    "Delete the tag '{name}' on {r}? Everyone who fetches from {r} stops \
                     seeing it (copies they already have stay). Your local tag is kept.\n\n{}",
                    op.commands().join("\n")
                ),
                op: Op::Branch(op),
                danger: true,
            }));
            ui.close();
        }
    }
}

// --------------------------------------------------------------------------- tag details

/// What the tag details window shows.
#[derive(Clone, Debug, PartialEq)]
pub struct TagInfo {
    pub name: String,
    pub target: git2::Oid,
    pub target_summary: String,
    /// (name, email, unix time, offset minutes) — annotated tags only.
    pub tagger: Option<(String, String, i64, i32)>,
    pub message: Option<String>,
    pub signed: bool,
}

/// Read a tag with libgit2.
pub fn tag_info(repo: &git2::Repository, name: &str) -> Result<TagInfo, String> {
    let r = repo
        .find_reference(&format!("refs/tags/{name}"))
        .map_err(|_| format!("Tag {name} not found"))?;
    let obj = r.peel(git2::ObjectType::Any).map_err(|e| e.to_string())?;
    let commit = r.peel_to_commit().map_err(|e| e.to_string())?;
    let mut info = TagInfo {
        name: name.to_string(),
        target: commit.id(),
        target_summary: commit.summary().ok().flatten().unwrap_or("").to_string(),
        tagger: None,
        message: None,
        signed: false,
    };
    // an annotated tag: the reference points at a tag object
    let direct = r.target().and_then(|o| repo.find_tag(o).ok());
    if let Some(tag) = direct.or_else(|| obj.as_tag().cloned()) {
        if let Some(t) = tag.tagger() {
            info.tagger = Some((
                t.name().unwrap_or("").to_string(),
                t.email().unwrap_or("").to_string(),
                t.when().seconds(),
                t.when().offset_minutes(),
            ));
        }
        let msg = tag.message().ok().flatten().unwrap_or("").to_string();
        let (text, signed) = strip_signature(&msg);
        info.signed = signed;
        info.message = Some(text);
    }
    Ok(info)
}

/// A tag message without its trailing PGP / SSH signature block.
pub fn strip_signature(msg: &str) -> (String, bool) {
    for marker in [
        "-----BEGIN PGP SIGNATURE-----",
        "-----BEGIN SSH SIGNATURE-----",
        "-----BEGIN SIGNED MESSAGE-----",
    ] {
        if let Some(i) = msg.find(marker) {
            return (msg[..i].trim_end().to_string(), true);
        }
    }
    (msg.trim_end().to_string(), false)
}

fn when_text(secs: i64, offset_min: i32) -> String {
    let tz = chrono::FixedOffset::east_opt(offset_min * 60)
        .unwrap_or_else(|| chrono::FixedOffset::east_opt(0).unwrap());
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|d| d.with_timezone(&tz).format("%d %b %Y %H:%M").to_string())
        .unwrap_or_default()
}

// --------------------------------------------------------------------------- merge

/// git's default merge message: "Merge branch 'x' into develop" (no "into" for main / master).
pub fn default_merge_message(kind: &str, name: &str, current: &str) -> String {
    let into = if ["main", "master", "HEAD"].contains(&current) {
        String::new()
    } else {
        format!(" into {current}")
    };
    format!("Merge {kind} '{name}'{into}")
}

/// A commit message from git's SQUASH_MSG ("Squashed commit of the following: commit … Author …
/// indented messages"): one commit → its message; several → `title` + their subjects.
pub fn squash_message(raw: &str, title: &str) -> String {
    let mut msgs: Vec<Vec<&str>> = Vec::new();
    let mut in_msg = false;
    for line in raw.lines() {
        if line.starts_with("commit ") {
            msgs.push(Vec::new());
            in_msg = false;
        } else if msgs.is_empty() {
            continue;
        } else if !in_msg {
            in_msg = line.trim().is_empty();
        } else if let Some(m) = msgs.last_mut() {
            m.push(line.strip_prefix("    ").unwrap_or(line));
        }
    }
    let msgs: Vec<String> = msgs
        .iter()
        .map(|m| m.join("\n").trim().to_string())
        .filter(|m| !m.is_empty())
        .collect();
    match msgs.len() {
        0 => raw.trim().to_string(),
        1 => msgs[0].clone(),
        _ => {
            // git lists the newest first; the log reads better oldest first
            let list: Vec<String> = msgs
                .iter()
                .rev()
                .map(|m| format!("* {}", m.lines().next().unwrap_or("")))
                .collect();
            format!("{title}\n\n{}", list.join("\n"))
        }
    }
}

/// (label for people, default message) of a merge target.
fn merge_label(tab: &RepoTab, target: &str, current: &str) -> (String, String) {
    let refs = &tab.refs;
    let kind = if refs.locals.iter().any(|b| b.name == target) {
        "branch"
    } else if refs.remotes.iter().any(|r| r.name == target) {
        "remote-tracking branch"
    } else if refs.tags.iter().any(|(n, _)| n == target) {
        "tag"
    } else {
        "commit"
    };
    if kind != "commit" {
        return (
            target.to_string(),
            default_merge_message(kind, target, current),
        );
    }
    match tab
        .repo
        .repo
        .revparse_single(target)
        .and_then(|o| o.peel_to_commit())
    {
        Ok(c) => {
            let short = c.id().to_string()[..7].to_string();
            (
                format!("{short} {}", c.summary().ok().flatten().unwrap_or("")),
                default_merge_message("commit", &short, current),
            )
        }
        Err(_) => (
            target.to_string(),
            default_merge_message("commit", target, current),
        ),
    }
}

/// The pre-check line of the Merge dialog for the picked strategy: (text, colour, can merge).
fn merge_line(
    o: &Outcome,
    mode: MergeMode,
    label: &str,
    current: &str,
    p: &theme::Palette,
) -> (String, egui::Color32, bool) {
    match (o, mode) {
        (Outcome::UpToDate, _) => (o.text("merge"), p.green, false),
        (Outcome::FastForward, MergeMode::NoFf) => (
            "↷ Could fast-forward — a merge commit is recorded anyway".into(),
            p.accent_hover,
            true,
        ),
        (Outcome::FastForward, MergeMode::Squash) => (
            "✔ Applies cleanly — staged for you to commit".into(),
            p.green,
            true,
        ),
        (Outcome::Clean { .. } | Outcome::Conflicts { .. }, MergeMode::FfOnly) => (
            format!("× Can't fast-forward — {current} has commits that {label} doesn't"),
            p.red,
            false,
        ),
        (Outcome::Conflicts { .. }, _) => (o.text("merge"), p.orange, true),
        (Outcome::Skipped(_) | Outcome::Error(_), _) => (o.text("merge"), p.faint, true),
        (Outcome::FastForward, _) => (o.text("merge"), p.accent_hover, true),
        _ => (o.text("merge"), p.green, true),
    }
}

// --------------------------------------------------------------------------- dialogs

enum Dlg {
    Rename {
        old: String,
        new: String,
        /// (remote, branch there)
        upstream: Option<(String, String)>,
        on_remote: bool,
        protected: bool,
    },
    SetUpstream {
        branch: String,
        upstream: String,
    },
    CheckoutAs {
        remote_branch: String,
        local: String,
    },
    DeleteRemote {
        remote: String,
        branch: String,
        protected: bool,
        sure: bool,
    },
    NewTag {
        commit: String,
        label: String,
        name: String,
        kind: TagKind,
        message: String,
        push: bool,
        remote: String,
    },
    Merge {
        target: String,
        /// What's merged, for people: "feature/x", "a1b2c3d Fix the thing".
        label: String,
        current: String,
        mode: MergeMode,
        edit: bool,
        message: String,
        check: Pending,
    },
    Checked {
        title: String,
        text: String,
        op: Op,
        danger: bool,
        what: &'static str,
        check: Pending,
    },
    Worktree(crate::worktree::Dlg),
    Flow(crate::gitflow::Dlg),
}

#[derive(Default)]
pub struct BranchUi {
    dialog: Option<Dlg>,
    tag: Option<Result<TagInfo, String>>,
    /// Worktree lists per repository (sidebar).
    pub wt: crate::worktree::Cache,
    /// A job was running last frame (one ending → reload worktree states).
    pub was_busy: bool,
    /// Git Flow settings per repository and paused finishes.
    pub flow: crate::gitflow::Flow,
}

impl BranchUi {
    /// Open what a view asked for. `protected` = protected branch patterns (Settings + team).
    pub fn open(
        &mut self,
        o: Open,
        tab: &RepoTab,
        protected: &[String],
        ctx: &egui::Context,
    ) -> Vec<Out> {
        match o {
            Open::Rename(old) => {
                let b = tab.refs.locals.iter().find(|b| b.name == old);
                let upstream = b
                    .and_then(|b| b.upstream.as_deref())
                    .and_then(|u| split_upstream(&tab.refs.remote_names, u))
                    // the upstream must still exist there to rename it
                    .filter(|(r, br)| {
                        tab.refs
                            .remotes
                            .iter()
                            .any(|x| &x.remote == r && &x.branch == br)
                    });
                let protected = upstream
                    .as_ref()
                    .is_some_and(|(_, br)| protected_match(protected, br))
                    || protected_match(protected, &old);
                self.dialog = Some(Dlg::Rename {
                    new: old.clone(),
                    old,
                    on_remote: upstream.is_some() && !protected,
                    upstream,
                    protected,
                });
            }
            Open::SetUpstream(branch) => {
                let current = tab
                    .refs
                    .locals
                    .iter()
                    .find(|b| b.name == branch)
                    .and_then(|b| b.upstream.clone());
                let guess = current.unwrap_or_else(|| {
                    let r = default_remote(tab).unwrap_or_default();
                    let same = format!("{r}/{branch}");
                    if tab.refs.remotes.iter().any(|x| x.name == same) {
                        same
                    } else {
                        String::new()
                    }
                });
                self.dialog = Some(Dlg::SetUpstream {
                    branch,
                    upstream: guess,
                });
            }
            Open::CheckoutAs(remote_branch) => {
                let base = tab
                    .refs
                    .remotes
                    .iter()
                    .find(|r| r.name == remote_branch)
                    .map(|r| r.branch.clone())
                    .unwrap_or_else(|| remote_branch.clone());
                let taken = |n: &str| tab.refs.locals.iter().any(|b| b.name == n);
                let local = if taken(&base) {
                    (2..)
                        .map(|i| format!("{base}-{i}"))
                        .find(|n| !taken(n))
                        .unwrap_or(base)
                } else {
                    base
                };
                self.dialog = Some(Dlg::CheckoutAs {
                    remote_branch,
                    local,
                });
            }
            Open::DeleteRemote { remote, branch } => {
                self.dialog = Some(Dlg::DeleteRemote {
                    protected: protected_match(protected, &branch)
                        || ["main", "master", "develop", "trunk"].contains(&branch.as_str()),
                    remote,
                    branch,
                    sure: false,
                });
            }
            Open::TagDetails(name) => {
                self.tag = Some(tag_info(&tab.repo.repo, &name));
            }
            Open::NewTag { commit } => {
                let label = tab
                    .repo
                    .repo
                    .revparse_single(&commit)
                    .ok()
                    .and_then(|o| o.peel_to_commit().ok())
                    .map(|c| {
                        format!(
                            "{} {}",
                            &c.id().to_string()[..7],
                            c.summary().ok().flatten().unwrap_or("")
                        )
                    })
                    .unwrap_or_else(|| commit.clone());
                self.dialog = Some(Dlg::NewTag {
                    commit,
                    label,
                    name: String::new(),
                    kind: TagKind::Lightweight,
                    message: String::new(),
                    push: false,
                    remote: default_remote(tab).unwrap_or_default(),
                });
            }
            Open::Tab(p) => return vec![Out::OpenTab(p)],
            Open::Worktree(r) => {
                let (d, outs) = crate::worktree::open(r, tab);
                if let Some(d) = d {
                    self.dialog = Some(Dlg::Worktree(d));
                }
                return outs;
            }
            Open::Flow(r) => {
                let (d, outs) = crate::gitflow::open(r, tab, &mut self.flow);
                if let Some(d) = d {
                    self.dialog = Some(Dlg::Flow(d));
                }
                return outs;
            }
            Open::Merge(target) => {
                let current = tab
                    .refs
                    .head_name
                    .clone()
                    .filter(|_| !tab.refs.head_detached)
                    .unwrap_or_else(|| "HEAD".into());
                let (label, message) = merge_label(tab, &target, &current);
                self.dialog = Some(Dlg::Merge {
                    check: Pending::start(tab.path.clone(), Check::Merge(target.clone()), ctx),
                    target,
                    label,
                    current,
                    mode: MergeMode::Default,
                    edit: false,
                    message,
                });
            }
            Open::Checked {
                title,
                text,
                op,
                danger,
            } => {
                let (what, check) = match &op {
                    Op::CherryPick(c) => ("cherry-pick", Some(Check::CherryPick(c.clone()))),
                    Op::Revert(c) => ("revert", Some(Check::Revert(c.clone()))),
                    Op::Rebase(b) => ("rebase", Some(Check::Rebase(b.clone()))),
                    _ => ("", None),
                };
                let check = match check {
                    Some(c) => Pending::start(tab.path.clone(), c, ctx),
                    None => Pending::ready(Outcome::Skipped(String::new())),
                };
                self.dialog = Some(Dlg::Checked {
                    title,
                    text,
                    op,
                    danger,
                    what,
                    check,
                });
            }
        }
        Vec::new()
    }

    /// Dialogs and the tag details window for the active tab.
    pub fn ui(&mut self, ctx: &egui::Context, tab: Option<&RepoTab>) -> Vec<Out> {
        let mut out = Vec::new();
        let Some(tab) = tab else {
            self.dialog = None;
            self.tag = None;
            return out;
        };
        self.tag_window(ctx, tab, &mut out);
        let Some(mut dlg) = self.dialog.take() else {
            return out;
        };
        let keep = dialog_ui(ctx, &mut dlg, tab, &mut out);
        if keep {
            self.dialog = Some(dlg);
        }
        out
    }

    /// Dev only: fill the New tag dialog (`newtag:annotated` / `newtag:signed`).
    #[cfg(debug_assertions)]
    pub fn demo_tag(&mut self, arg: &str) {
        if let Some(Dlg::NewTag {
            name,
            kind,
            message,
            push,
            ..
        }) = &mut self.dialog
        {
            *name = "v0.4.0".into();
            if !arg.is_empty() {
                *kind = if arg == "signed" {
                    TagKind::Signed
                } else {
                    TagKind::Annotated
                };
                *message = "Release 0.4.0\n\nRate limiting for the public API.".into();
                *push = true;
            }
        }
    }

    /// Dev only: pick a strategy in the Merge dialog (`squash`, `noff`, `ffonly`, `edit`).
    #[cfg(debug_assertions)]
    pub fn demo_merge(&mut self, arg: &str) {
        if let Some(Dlg::Merge { mode, edit, .. }) = &mut self.dialog {
            *mode = match arg {
                "squash" => MergeMode::Squash,
                "noff" | "edit" => MergeMode::NoFf,
                "ffonly" => MergeMode::FfOnly,
                _ => MergeMode::Default,
            };
            *edit = arg == "edit";
        }
    }

    fn tag_window(&mut self, ctx: &egui::Context, tab: &RepoTab, out: &mut Vec<Out>) {
        let Some(info) = &self.tag else {
            return;
        };
        let mut open = true;
        let mut close = false;
        let title = match info {
            Ok(i) => format!("🏷 {}", i.name),
            Err(_) => "Tag".to_string(),
        };
        egui::Window::new(title)
            .id(egui::Id::unique("bw_tag_details"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .anchor(egui::Align2::RIGHT_TOP, [-24.0, 96.0])
            .show(ctx, |ui| {
                let p = theme::pal(ui);
                ui.set_width(400.0);
                let info = match info {
                    Ok(i) => i,
                    Err(e) => {
                        ui.label(RichText::new(e).color(p.red));
                        return;
                    }
                };
                egui::Grid::new("bw_tag_grid")
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Kind").color(p.subtext));
                        ui.label(match (&info.tagger, info.signed) {
                            (_, true) => "Annotated, signed",
                            (Some(_), _) => "Annotated",
                            (None, _) if info.message.is_some() => "Annotated",
                            _ => "Lightweight (just a name for the commit)",
                        });
                        ui.end_row();
                        if let Some((name, email, when, off)) = &info.tagger {
                            ui.label(RichText::new("Tagger").color(p.subtext));
                            ui.label(format!("{name} <{email}>"));
                            ui.end_row();
                            ui.label(RichText::new("Date").color(p.subtext));
                            ui.label(when_text(*when, *off));
                            ui.end_row();
                        }
                        ui.label(RichText::new("Commit").color(p.subtext));
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&info.target.to_string()[..7])
                                    .monospace()
                                    .color(p.accent_hover),
                            );
                            ui.add(
                                egui::Label::new(RichText::new(&info.target_summary).color(p.text))
                                    .truncate(),
                            );
                        });
                        ui.end_row();
                    });
                if let Some(m) = info.message.as_ref().filter(|m| !m.trim().is_empty()) {
                    ui.add_space(6.0);
                    egui::Frame::new()
                        .fill(p.surface0)
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            egui::ScrollArea::vertical()
                                .max_height(180.0)
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::Label::new(RichText::new(m).color(p.text_strong))
                                            .wrap(),
                                    );
                                });
                        });
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Show commit").clicked() {
                        out.push(Out::Jump(info.target));
                    }
                    let remote = default_remote(tab);
                    if let Some(r) = &remote {
                        if ui
                            .button(format!("Push to {r}"))
                            .on_hover_text(format!("git push {r} refs/tags/{}", info.name))
                            .clicked()
                        {
                            out.push(Out::Act(Action::Run(Op::Branch(BranchOp::PushTag {
                                remote: r.clone(),
                                name: info.name.clone(),
                            }))));
                        }
                    }
                    if ui.button("Copy name").clicked() {
                        ui.ctx().copy_text(info.name.clone());
                    }
                    if ui.button("Delete…").clicked() {
                        out.push(Out::Act(Action::Dialog(Dialog::Confirm {
                            title: "Delete tag".into(),
                            text: format!("Delete local tag '{}'?", info.name),
                            op: Op::DeleteTag(info.name.clone()),
                            danger: true,
                        })));
                        close = true;
                    }
                });
            });
        if !open || close {
            self.tag = None;
        }
    }
}

/// The OK / Cancel row of a dialog: (ok clicked or Enter, cancel clicked or Escape). Enter
/// doesn't confirm destructive ones.
pub fn buttons(ui: &mut egui::Ui, ok_label: &str, enabled: bool, danger: bool) -> (bool, bool) {
    buttons_ex(ui, ok_label, enabled, danger, !danger)
}

/// [`buttons`], saying whether Enter confirms (not while a multi-line field is being typed in).
pub fn buttons_ex(
    ui: &mut egui::Ui,
    ok_label: &str,
    enabled: bool,
    danger: bool,
    enter_ok: bool,
) -> (bool, bool) {
    let p = theme::pal(ui);
    let enter = enter_ok && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
    let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
    let mut ok = false;
    let mut cancel = esc;
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        let btn = egui::Button::new(RichText::new(ok_label).strong().color(p.on_accent))
            .fill(if danger { p.red } else { p.accent })
            .stroke(Stroke::NONE)
            .min_size(egui::vec2(0.0, 28.0));
        if ui.add_enabled(enabled, btn).clicked() || (enabled && enter) {
            ok = true;
        }
        if ui
            .add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, 28.0)))
            .clicked()
        {
            cancel = true;
        }
    });
    (ok, cancel)
}

/// A modal dialog frame with a title.
pub fn modal<R>(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    width: f32,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    egui::Modal::new(egui::Id::unique(("bw_modal", id)))
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.label(
                RichText::new(title)
                    .size(16.0)
                    .strong()
                    .color(theme::pal(ui).text_strong),
            );
            ui.add_space(8.0);
            body(ui)
        })
        .inner
}

/// Monospace list of the commands a confirmation will run.
pub fn commands_box(ui: &mut egui::Ui, commands: &[String]) {
    let p = theme::pal(ui);
    egui::Frame::new()
        .fill(p.surface0)
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            for c in commands {
                ui.add(
                    egui::Label::new(RichText::new(c).monospace().size(11.5).color(p.subtext))
                        .wrap(),
                );
            }
        });
}

pub fn hint(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    ui.add(egui::Label::new(RichText::new(text).small().color(color)).wrap());
}

/// One dialog; returns whether it stays open.
fn dialog_ui(ctx: &egui::Context, dlg: &mut Dlg, tab: &RepoTab, out: &mut Vec<Out>) -> bool {
    let locals: Vec<&str> = tab.refs.locals.iter().map(|b| b.name.as_str()).collect();
    match dlg {
        Dlg::Rename {
            old,
            new,
            upstream,
            on_remote,
            protected,
        } => modal(ctx, "rename", &format!("Rename {old}"), 440.0, |ui| {
            let p = theme::pal(ui);
            ui.label("New name:");
            let r = ui.add(egui::TextEdit::singleline(new).desired_width(f32::INFINITY));
            if !r.has_focus() && new == old {
                r.request_focus();
            }
            let others: Vec<&str> = locals.iter().copied().filter(|n| n != old).collect();
            let problem = branchops::name_problem(new, "branch", &others);
            let same = new.trim() == old.as_str();
            if let Some(pr) = problem.as_ref().filter(|p| !p.is_empty()) {
                hint(ui, pr, p.red);
            }
            if let Some((remote, theirs)) = upstream.as_ref() {
                ui.add_space(6.0);
                ui.checkbox(on_remote, format!("Also rename it on {remote}"));
                if *protected {
                    hint(
                        ui,
                        &format!(
                            "⚠ {theirs} is a protected branch — renaming it on {remote} deletes it there for everyone."
                        ),
                        p.orange,
                    );
                } else if *on_remote {
                    hint(
                        ui,
                        &format!(
                            "Pushes the new name, deletes {remote}/{theirs} and tracks the new one. \
                             Open pull requests from {theirs} are closed by GitHub."
                        ),
                        p.subtext,
                    );
                } else {
                    hint(ui, &format!("Keeps tracking {remote}/{theirs}."), p.subtext);
                }
            }
            let op = BranchOp::Rename {
                old: old.clone(),
                new: new.trim().to_string(),
                remote: upstream.clone().filter(|_| *on_remote),
            };
            if problem.is_none() && !same {
                ui.add_space(6.0);
                commands_box(ui, &op.commands());
            }
            let danger = *on_remote && upstream.is_some();
            let (ok, cancel) = buttons(
                ui,
                if danger {
                    "Rename everywhere"
                } else {
                    "Rename"
                },
                problem.is_none() && !same,
                danger,
            );
            if ok {
                out.push(Out::Act(Action::Run(Op::Branch(op))));
            }
            !(ok || cancel)
        }),
        Dlg::SetUpstream { branch, upstream } => modal(
            ctx,
            "upstream",
            &format!("Upstream of {branch}"),
            440.0,
            |ui| {
                let p = theme::pal(ui);
                ui.label("Pull from and push to:");
                egui::ComboBox::from_id_salt("bw_upstream")
                    .selected_text(if upstream.is_empty() {
                        "Pick a remote branch"
                    } else {
                        upstream.as_str()
                    })
                    .width(ui.available_width())
                    .height(320.0)
                    .show_ui(ui, |ui| {
                        for rb in &tab.refs.remotes {
                            ui.selectable_value(upstream, rb.name.clone(), &rb.name);
                        }
                    });
                if tab.refs.remotes.is_empty() {
                    hint(
                        ui,
                        "No remote branches fetched yet — Fetch, or push the branch with “Push to … (set upstream)”.",
                        p.yellow,
                    );
                } else {
                    hint(
                        ui,
                        "To make a new branch on the remote, use “Push to … (set upstream)” instead.",
                        p.subtext,
                    );
                }
                let (ok, cancel) = buttons(ui, "Set upstream", !upstream.is_empty(), false);
                if ok {
                    out.push(Out::Act(Action::Run(Op::Branch(BranchOp::SetUpstream {
                        branch: branch.clone(),
                        upstream: upstream.clone(),
                    }))));
                }
                !(ok || cancel)
            },
        ),
        Dlg::CheckoutAs {
            remote_branch,
            local,
        } => modal(
            ctx,
            "checkout_as",
            "Check out as a new branch",
            440.0,
            |ui| {
                let p = theme::pal(ui);
                ui.label(RichText::new(format!("Tracking {remote_branch}")).color(p.subtext));
                ui.add_space(4.0);
                ui.label("Local branch name:");
                ui.add(egui::TextEdit::singleline(local).desired_width(f32::INFINITY))
                    .request_focus();
                let problem = branchops::name_problem(local, "branch", &locals);
                if let Some(pr) = problem.as_ref().filter(|p| !p.is_empty()) {
                    hint(ui, pr, p.red);
                }
                let (ok, cancel) = buttons(ui, "Check out", problem.is_none(), false);
                if ok {
                    out.push(Out::Act(Action::Run(Op::CheckoutRemote {
                        remote_branch: remote_branch.clone(),
                        local: local.trim().to_string(),
                    })));
                }
                !(ok || cancel)
            },
        ),
        Dlg::DeleteRemote {
            remote,
            branch,
            protected,
            sure,
        } => modal(ctx, "delete_remote", "Delete remote branch", 460.0, |ui| {
            let p = theme::pal(ui);
            ui.label(format!(
                "Delete {branch} on {remote}? It's gone for everyone who works with {remote}; \
                 local branches are not touched."
            ));
            let op = Op::DeleteRemoteBranches {
                remote: remote.clone(),
                names: vec![branch.clone()],
            };
            ui.add_space(6.0);
            commands_box(ui, &[format!("git push {remote} --delete {branch}")]);
            if *protected {
                ui.add_space(6.0);
                hint(
                    ui,
                    &format!(
                        "⚠ {branch} is a protected / main branch. Deleting it usually breaks \
                         pull requests, CI and everyone's clones."
                    ),
                    p.orange,
                );
                ui.checkbox(sure, format!("Yes, delete the protected branch {branch}"));
            }
            let (ok, cancel) = buttons(ui, "Delete on remote", !*protected || *sure, true);
            if ok {
                out.push(Out::Act(Action::Run(op)));
            }
            !(ok || cancel)
        }),
        Dlg::Worktree(d) => crate::worktree::dialog(ctx, d, tab, out),
        Dlg::Flow(d) => crate::gitflow::dialog(ctx, d, tab, out),
        Dlg::Merge {
            target,
            label,
            current,
            mode,
            edit,
            message,
            check,
        } => modal(
            ctx,
            "merge",
            &format!("Merge into {current}"),
            500.0,
            |ui| {
                let p = theme::pal(ui);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Merge").color(p.subtext));
                    ui.label(RichText::new(label.as_str()).strong().color(p.text_strong));
                    ui.label(RichText::new(format!("into {current}")).color(p.subtext));
                });
                ui.add_space(6.0);
                let mut can = true;
                match check.poll() {
                    None => {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(12.0));
                            ui.label(RichText::new("Checking for conflicts…").color(p.subtext));
                        });
                    }
                    Some(o) => {
                        let (text, color, ok) = merge_line(o, *mode, label, current, p);
                        can = ok;
                        ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
                    }
                }
                ui.add_space(8.0);
                ui.label(RichText::new("Strategy").small().color(p.faint));
                for m in MergeMode::ALL {
                    ui.radio_value(mode, m, m.label()).on_hover_text(m.hint());
                }
                hint(ui, mode.hint(), p.subtext);
                ui.add_space(6.0);
                if mode.takes_message() || *mode == MergeMode::Squash {
                    ui.checkbox(
                        edit,
                        if *mode == MergeMode::Squash {
                            "Write the commit message now"
                        } else {
                            "Edit message"
                        },
                    );
                    if *edit {
                        ui.add(
                            egui::TextEdit::multiline(message)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        );
                        if *mode == MergeMode::Squash {
                            hint(
                                ui,
                                "Goes into the commit box; nothing is committed yet.",
                                p.faint,
                            );
                        }
                    }
                }
                if !tab.status.is_clean() {
                    hint(
                    ui,
                    "⚠ You have uncommitted changes — git stops if the merge touches the same files.",
                    p.orange,
                );
                }
                let op = BranchOp::Merge {
                    target: target.clone(),
                    mode: *mode,
                    message: (*edit && mode.takes_message()).then(|| message.clone()),
                };
                ui.add_space(6.0);
                commands_box(ui, &op.commands());
                let ok_label = match mode {
                    MergeMode::Squash => "Squash",
                    MergeMode::FfOnly => "Fast-forward",
                    _ => "Merge",
                };
                let (ok, cancel) = buttons_ex(ui, ok_label, can, false, !*edit);
                if ok {
                    let op = Op::Branch(op);
                    if *mode == MergeMode::Squash {
                        out.push(Out::Then(
                            op,
                            After::SquashMsg {
                                repo: tab.path.clone(),
                                message: Some(message.clone())
                                    .filter(|m| *edit && !m.trim().is_empty()),
                                title: message.lines().next().unwrap_or("").to_string(),
                            },
                        ));
                    } else {
                        out.push(Out::Act(Action::Run(op)));
                    }
                }
                !(ok || cancel)
            },
        ),
        Dlg::Checked {
            title,
            text,
            op,
            danger,
            what,
            check,
        } => modal(ctx, "checked", title, 460.0, |ui| {
            let p = theme::pal(ui);
            ui.add(egui::Label::new(text.as_str()).wrap());
            if !what.is_empty() {
                ui.add_space(6.0);
                mergecheck::line(ui, check, what);
            }
            if !tab.status.is_clean() {
                hint(
                    ui,
                    &format!(
                        "⚠ You have uncommitted changes — git may refuse to {what} until they're committed or stashed."
                    ),
                    p.orange,
                );
            }
            let (ok, cancel) =
                buttons(ui, if *danger { "Yes, do it" } else { "OK" }, true, *danger);
            if ok {
                out.push(Out::Act(Action::Run(op.clone())));
            }
            !(ok || cancel)
        }),
        Dlg::NewTag {
            commit,
            label,
            name,
            kind,
            message,
            push,
            remote,
        } => modal(ctx, "new_tag", "New tag", 460.0, |ui| {
            let p = theme::pal(ui);
            ui.label(RichText::new(format!("At {label}")).color(p.subtext));
            ui.add_space(6.0);
            ui.label("Tag name:");
            let r = ui.add(
                egui::TextEdit::singleline(name)
                    .hint_text("v1.2.0")
                    .desired_width(f32::INFINITY),
            );
            if name.is_empty() && !r.has_focus() && message.is_empty() {
                r.request_focus();
            }
            let tags: Vec<&str> = tab.refs.tags.iter().map(|(n, _)| n.as_str()).collect();
            let problem = branchops::name_problem(name, "tag", &tags);
            if let Some(pr) = problem.as_ref().filter(|p| !p.is_empty()) {
                hint(ui, pr, p.red);
            }
            ui.add_space(6.0);
            let mut idx = match kind {
                TagKind::Lightweight => 0,
                _ => 1,
            };
            if theme::segmented(ui, &["Lightweight", "Annotated"], &mut idx) {
                *kind = if idx == 0 {
                    TagKind::Lightweight
                } else {
                    TagKind::Annotated
                };
            }
            if *kind == TagKind::Lightweight {
                hint(
                    ui,
                    "Just a name for the commit. Annotated tags also record who, when and why — use them for releases.",
                    p.subtext,
                );
            } else {
                ui.add_space(4.0);
                ui.label("Message:");
                ui.add(
                    egui::TextEdit::multiline(message)
                        .hint_text("What's in this release")
                        .desired_rows(3)
                        .desired_width(f32::INFINITY),
                );
                let mut signed = *kind == TagKind::Signed;
                if ui
                    .checkbox(&mut signed, "Sign (-s)")
                    .on_hover_text(
                        "Signs the tag with your GPG or SSH key (git config user.signingkey)",
                    )
                    .changed()
                {
                    *kind = if signed {
                        TagKind::Signed
                    } else {
                        TagKind::Annotated
                    };
                }
            }
            if !remote.is_empty() {
                ui.checkbox(push, format!("Push to {remote} after creating"));
            }
            let needs_msg = *kind != TagKind::Lightweight && message.trim().is_empty();
            if needs_msg && !name.trim().is_empty() {
                hint(ui, "An annotated tag needs a message.", p.subtext);
            }
            // Enter in the message adds a line; there only the button creates the tag
            let (ok, cancel) = buttons_ex(
                ui,
                "Create tag",
                problem.is_none() && !needs_msg,
                false,
                *kind == TagKind::Lightweight,
            );
            if ok {
                out.push(Out::Act(Action::Run(Op::Branch(BranchOp::CreateTag {
                    name: name.trim().to_string(),
                    commit: commit.clone(),
                    kind: *kind,
                    message: message.clone(),
                    push_to: push.then(|| remote.clone()).filter(|r| !r.is_empty()),
                }))));
            }
            !(ok || cancel)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::branchops::tests::{git, setup_with_remote};

    #[test]
    fn upstream_split_prefers_the_longest_remote() {
        let remotes = vec!["origin".to_string(), "origin/fork".to_string()];
        assert_eq!(
            split_upstream(&remotes, "origin/feature/x"),
            Some(("origin".into(), "feature/x".into()))
        );
        assert_eq!(
            split_upstream(&remotes, "origin/fork/main"),
            Some(("origin/fork".into(), "main".into()))
        );
        assert_eq!(split_upstream(&remotes, "upstream/main"), None);
    }

    #[test]
    fn merge_messages_and_squash_msg() {
        assert_eq!(
            default_merge_message("branch", "feature/x", "main"),
            "Merge branch 'feature/x'"
        );
        assert_eq!(
            default_merge_message("remote-tracking branch", "origin/x", "develop"),
            "Merge remote-tracking branch 'origin/x' into develop"
        );
        let raw = "Squashed commit of the following:\n\ncommit 1111\nAuthor: A <a@x>\nDate:   Mon\n\n    Second thing\n\n    with a body\n\ncommit 2222\nAuthor: A <a@x>\nDate:   Sun\n\n    First thing\n";
        assert_eq!(
            squash_message(raw, "Merge branch 'x'"),
            "Merge branch 'x'\n\n* First thing\n* Second thing"
        );
        let one = "Squashed commit of the following:\n\ncommit 1111\nAuthor: A <a@x>\nDate:   Mon\n\n    Only one\n\n    body line\n";
        assert_eq!(squash_message(one, "t"), "Only one\n\nbody line");
        assert_eq!(squash_message("odd text\n", "t"), "odd text");
    }

    #[test]
    fn real_squash_msg_parses() {
        let (t, _bare) = setup_with_remote();
        let d = t.path();
        git(d, &["checkout", "-q", "feature"]);
        git(d, &["commit", "-q", "--allow-empty", "-m", "more feature"]);
        git(d, &["checkout", "-q", "main"]);
        git(d, &["merge", "-q", "--squash", "feature"]);
        let raw = std::fs::read_to_string(d.join(".git/SQUASH_MSG")).unwrap();
        assert_eq!(
            squash_message(&raw, "Merge branch 'feature'"),
            "Merge branch 'feature'\n\n* feature work\n* more feature"
        );
    }

    #[test]
    fn tag_details_of_annotated_and_lightweight_tags() {
        let (t, _bare) = setup_with_remote();
        let d = t.path();
        git(
            d,
            &["tag", "-a", "v1", "-m", "Release one\n\nNotes", "main"],
        );
        git(d, &["tag", "light", "feature"]);
        let repo = git2::Repository::open(d).unwrap();
        let a = tag_info(&repo, "v1").unwrap();
        assert_eq!(a.message.as_deref(), Some("Release one\n\nNotes"));
        assert_eq!(a.tagger.as_ref().map(|t| t.0.as_str()), Some("Tester"));
        assert_eq!(a.target_summary, "second");
        assert!(!a.signed);
        let l = tag_info(&repo, "light").unwrap();
        assert_eq!(l.message, None);
        assert_eq!(l.tagger, None);
        assert_eq!(l.target_summary, "feature work");
        assert!(tag_info(&repo, "nope").is_err());
        assert_eq!(
            strip_signature("msg\n-----BEGIN PGP SIGNATURE-----\nxyz\n"),
            ("msg".to_string(), true)
        );
    }
}
