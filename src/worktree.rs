//! Worktree manager: the WORKTREES sidebar section (path, branch, uncommitted changes, locked /
//! missing), New worktree… (an existing branch, or a new one from a base, into
//! `../<repo>-<branch>` by default), open as a tab / in the editor / Terminal app / file manager,
//! lock / unlock, remove (a dirty one only after a second, explicit "with uncommitted changes"
//! confirmation → `--force`) and prune. Reading is libgit2; every change is a `git worktree`
//! command (`BranchOp`). Agent chats' worktrees (`agent/*` branches, FoxLayers's own worktrees
//! folder) are listed dimmed in a collapsed group, without destructive actions — agents own them.

use crate::app::{Action, RepoTab};
use crate::branchops::{self, BranchOp};
use crate::branchui::{buttons, commands_box, hint, modal, After, Open, Out};
use crate::git::Op;
use crate::theme;
use eframe::egui;
use egui::RichText;
use git2::{Repository, StatusOptions, WorktreeLockStatus};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

/// One worktree of a repository.
#[derive(Clone, Debug, PartialEq)]
pub struct Wt {
    pub path: PathBuf,
    /// libgit2's name for a linked worktree (None = the main one).
    pub name: Option<String>,
    pub branch: Option<String>,
    pub head: Option<git2::Oid>,
    /// Some(reason, maybe empty) when locked.
    pub locked: Option<String>,
    /// Its folder is gone (`git worktree prune` forgets it).
    pub missing: bool,
    /// Uncommitted changes (None = not counted).
    pub dirty: Option<usize>,
    pub main: bool,
    /// Made by an agent chat.
    pub agent: bool,
}

impl Wt {
    pub fn folder(&self) -> String {
        self.path
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_else(|| self.path.display().to_string())
    }

    /// "feature/x", or "detached at a1b2c3d" (a missing one: its folder name).
    pub fn what(&self) -> String {
        if self.missing {
            return self.folder();
        }
        match (&self.branch, self.head) {
            (Some(b), _) => b.clone(),
            (None, Some(o)) => format!("detached at {}", &o.to_string()[..7]),
            (None, None) => "no commit yet".into(),
        }
    }
}

/// Where agent chats put their worktrees (same as `agents`).
pub fn agent_root() -> Option<PathBuf> {
    eframe::storage_dir(crate::DATA_DIR).map(|d| d.join("worktrees"))
}

fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    canon(a) == canon(b)
}

fn changes(repo: &Repository) -> Option<usize> {
    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(false)
        .include_ignored(false)
        .exclude_submodules(true);
    repo.statuses(Some(&mut opts)).ok().map(|s| s.len())
}

fn describe(repo: &Repository, path: &Path, name: Option<String>, with_dirty: bool) -> Wt {
    let head = repo.head().ok();
    let branch = head
        .as_ref()
        .filter(|h| h.is_branch())
        .and_then(|h| h.shorthand().ok().map(String::from));
    Wt {
        path: path.to_path_buf(),
        main: name.is_none(),
        name,
        head: head.and_then(|h| h.target()),
        branch,
        locked: None,
        missing: false,
        dirty: if with_dirty { changes(repo) } else { None },
        agent: false,
    }
}

/// Every worktree of the repository `path` belongs to: the main one first, then the linked
/// ones by path. `with_dirty` counts uncommitted changes too (slower: a status per worktree).
pub fn list(path: &Path, agent_root: Option<&Path>, with_dirty: bool) -> Result<Vec<Wt>, String> {
    let repo = Repository::open(path).map_err(|e| e.message().to_string())?;
    let mut out = Vec::new();
    if let Ok(main) = Repository::open(repo.commondir()) {
        if let Some(wd) = main.workdir() {
            out.push(describe(&main, wd, None, with_dirty));
        }
    }
    let names = repo.worktrees().map_err(|e| e.message().to_string())?;
    let agent_root = agent_root.map(canon);
    let mut linked = Vec::new();
    for name in names.iter().flatten().flatten() {
        let Ok(wt) = repo.find_worktree(name) else {
            continue;
        };
        let p = wt.path().to_path_buf();
        let mut info = match (wt.validate(), Repository::open_from_worktree(&wt)) {
            (Ok(()), Ok(r)) => describe(&r, &p, Some(name.to_string()), with_dirty),
            _ => Wt {
                path: p.clone(),
                name: Some(name.to_string()),
                branch: None,
                head: None,
                locked: None,
                missing: true,
                dirty: None,
                main: false,
                agent: false,
            },
        };
        info.locked = match wt.is_locked() {
            Ok(WorktreeLockStatus::Locked(r)) => Some(r.unwrap_or_default().trim().to_string()),
            _ => None,
        };
        info.agent = info
            .branch
            .as_deref()
            .is_some_and(|b| b.starts_with("agent/"))
            || agent_root
                .as_ref()
                .is_some_and(|root| canon(&p).starts_with(root));
        linked.push(info);
    }
    linked.sort_by(|a, b| a.path.cmp(&b.path));
    out.extend(linked);
    Ok(out)
}

/// The worktree (other than `here`) that has `branch` checked out.
pub fn checked_out_elsewhere<'a>(list: &'a [Wt], here: &Path, branch: &str) -> Option<&'a Wt> {
    list.iter()
        .find(|w| w.branch.as_deref() == Some(branch) && !same_path(&w.path, here))
}

/// `../<repo>-<branch>` next to the main worktree (`feature/x` → `repo-feature-x`).
pub fn default_folder(main: &Path, branch: &str) -> PathBuf {
    let repo = main
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_else(|| "repo".into());
    let slug: String = branch
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '.' || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let slug = slug.trim_matches('-');
    let name = if slug.is_empty() {
        format!("{repo}-worktree")
    } else {
        format!("{repo}-{slug}")
    };
    main.parent().unwrap_or(main).join(name)
}

/// Why a new worktree can't go into `folder`, if it can't.
pub fn folder_problem(folder: &str) -> Option<String> {
    let f = folder.trim();
    if f.is_empty() {
        return Some(String::new());
    }
    let p = Path::new(f);
    if !p.is_absolute() {
        return Some("Use a full path".into());
    }
    if p.is_file() {
        return Some("A file with that name exists".into());
    }
    if p.is_dir()
        && std::fs::read_dir(p)
            .map(|mut d| d.next().is_some())
            .unwrap_or(true)
    {
        return Some("That folder exists and isn't empty".into());
    }
    None
}

// --------------------------------------------------------------------------- cache

struct Entry {
    list: Vec<Wt>,
    at: Option<Instant>,
    rx: Option<Receiver<Vec<Wt>>>,
}

/// Worktree lists per repository, reloaded on a thread (every 15 s while shown, or when told).
#[derive(Default)]
pub struct Cache {
    map: HashMap<PathBuf, Entry>,
}

const TTL: Duration = Duration::from_secs(15);

impl Cache {
    /// The list for `repo` as known now (empty until the first load is back).
    pub fn get(&mut self, repo: &Path, ctx: &egui::Context) -> &[Wt] {
        let e = self.map.entry(repo.to_path_buf()).or_insert(Entry {
            list: Vec::new(),
            at: None,
            rx: None,
        });
        if let Some(rx) = &e.rx {
            if let Ok(list) = rx.try_recv() {
                e.list = list;
                e.rx = None;
            }
        }
        if e.rx.is_none() && e.at.is_none_or(|t| t.elapsed() > TTL) {
            let (tx, rx) = channel();
            let (path, ctx2) = (repo.to_path_buf(), ctx.clone());
            std::thread::spawn(move || {
                let root = agent_root();
                let list = list(&path, root.as_deref(), true).unwrap_or_default();
                let _ = tx.send(list);
                ctx2.request_repaint();
            });
            e.rx = Some(rx);
            e.at = Some(Instant::now());
        }
        ctx.request_repaint_after(TTL);
        &e.list
    }

    /// Reload soon (after a worktree command, a job …).
    pub fn invalidate(&mut self) {
        for e in self.map.values_mut() {
            e.at = None;
        }
    }
}

/// Where the app leaves the active tab's worktree list for [`sidebar_section`] each frame.
pub fn data_id() -> egui::Id {
    egui::Id::unique("bw_worktrees")
}

// --------------------------------------------------------------------------- sidebar

/// The WORKTREES section of the sidebar (shown when there's more than one, agents' aside).
pub fn sidebar_section(ui: &mut egui::Ui, tab: &RepoTab, actions: &mut Vec<Action>) {
    let list: Vec<Wt> = ui.ctx().data(|d| d.get_temp(data_id())).unwrap_or_default();
    let (agents, own): (Vec<&Wt>, Vec<&Wt>) = list.iter().partition(|w| w.agent);
    if own.len() < 2 {
        return;
    }
    let p = theme::pal(ui);
    if !crate::views::plain_section(ui, "layers", "Worktrees", own.len()) {
        return;
    }
    for w in &own {
        wt_row(ui, tab, w, 0, actions);
    }
    if !agents.is_empty() {
        let id = egui::Id::unique(("bw_agent_worktrees", tab.path.display().to_string()));
        let mut open = ui.ctx().data_mut(|d| *d.get_persisted_mut_or(id, false));
        let label = format!("Agent worktrees ({})", agents.len());
        let r = crate::views::plain_row(
            ui,
            crate::views::PlainRow {
                depth: 0,
                caret: Some(open),
                icon: "✨",
                icon_color: p.faint,
                label: &label,
                label_color: p.faint,
                selected: false,
                chips: Vec::new(),
            },
        )
        .on_hover_text("Worktrees of agent chats — managed in Agents mode");
        if r.clicked() {
            open = !open;
            ui.ctx().data_mut(|d| d.insert_persisted(id, open));
        }
        if open {
            for w in agents {
                wt_row(ui, tab, w, 1, actions);
            }
        }
    }
    if list.iter().any(|w| w.missing && w.locked.is_none()) {
        let r = crate::views::plain_row(
            ui,
            crate::views::PlainRow {
                depth: 0,
                caret: None,
                icon: "✂",
                icon_color: p.faint,
                label: "Prune missing worktrees",
                label_color: p.faint,
                selected: false,
                chips: Vec::new(),
            },
        )
        .on_hover_text("git worktree prune — forget worktrees whose folder was deleted");
        if r.clicked() {
            actions.push(Action::Branch(Open::Worktree(Req::Prune)));
        }
    }
    let r = crate::views::plain_row(
        ui,
        crate::views::PlainRow {
            depth: 0,
            caret: None,
            icon: "✚",
            icon_color: p.accent_hover,
            label: "New worktree…",
            label_color: p.subtext,
            selected: false,
            chips: Vec::new(),
        },
    )
    .on_hover_text("Check out another branch in its own folder");
    if r.clicked() {
        actions.push(Action::Branch(Open::Worktree(Req::New(None))));
    }
}

fn wt_row(ui: &mut egui::Ui, tab: &RepoTab, w: &Wt, depth: usize, actions: &mut Vec<Action>) {
    let p = theme::pal(ui);
    let here = same_path(&w.path, &tab.path);
    let mut chips = Vec::new();
    if let Some(n) = w.dirty.filter(|n| *n > 0) {
        chips.push((format!("±{n}"), p.orange));
    }
    if w.locked.is_some() {
        chips.push(("locked".to_string(), p.yellow));
    }
    if w.missing {
        chips.push(("missing".to_string(), p.red));
    }
    let label = w.what();
    let dim = w.agent || w.missing;
    let r = crate::views::plain_row(
        ui,
        crate::views::PlainRow {
            depth,
            caret: None,
            icon: if here { "●" } else { "🗀" },
            icon_color: if here {
                p.green
            } else if dim {
                p.faint
            } else {
                p.yellow
            },
            label: &label,
            label_color: if dim {
                p.faint
            } else if here {
                p.text_strong
            } else {
                p.text
            },
            selected: false,
            chips,
        },
    );
    let mut tip = format!(
        "{}\n{}{label}",
        w.path.display(),
        if w.main { "Main worktree · " } else { "" }
    );
    match w.dirty {
        Some(0) => tip.push_str(" · no uncommitted changes"),
        Some(n) => tip.push_str(&format!(" · {n} uncommitted change(s)")),
        None => {}
    }
    if let Some(reason) = &w.locked {
        tip.push_str(&if reason.is_empty() {
            "\nLocked".to_string()
        } else {
            format!("\nLocked: {reason}")
        });
    }
    if w.missing {
        tip.push_str("\nIts folder is gone — Prune forgets it");
    } else if here {
        tip.push_str("\nThis tab");
    } else {
        tip.push_str("\nDouble-click to open it as a tab");
    }
    let r = r.on_hover_text(tip);
    if r.double_clicked() && !w.missing && !here {
        actions.push(Action::Branch(Open::Tab(w.path.clone())));
    }
    r.context_menu(|ui| menu(ui, w, here, actions));
}

fn menu(ui: &mut egui::Ui, w: &Wt, here: bool, actions: &mut Vec<Action>) {
    if !w.missing {
        if ui
            .add_enabled(!here, egui::Button::new("Open as tab"))
            .clicked()
        {
            actions.push(Action::Branch(Open::Tab(w.path.clone())));
            ui.close();
        }
        let editor = crate::desktop::editor()
            .map(|e| format!("Open in {}", e.0))
            .unwrap_or_else(|| "Open in editor".into());
        if ui.button(editor).clicked() {
            if let Err(e) = crate::desktop::open_in_editor(&w.path, None, None) {
                actions.push(Action::Notify(e, false));
            }
            ui.close();
        }
        if ui.button("Open in Terminal app").clicked() {
            if let Err(e) = crate::desktop::open_terminal_app(&w.path) {
                actions.push(Action::Notify(e, false));
            }
            ui.close();
        }
        if ui.button("Show in file manager").clicked() {
            crate::tabs::reveal_in_file_manager(&w.path);
            ui.close();
        }
    }
    if ui.button("Copy path").clicked() {
        ui.ctx().copy_text(w.path.display().to_string());
        ui.close();
    }
    if w.main || w.agent {
        if w.agent {
            ui.separator();
            ui.label(
                RichText::new("An agent chat owns this one — manage it in Agents")
                    .small()
                    .weak(),
            );
        }
        return;
    }
    ui.separator();
    if w.locked.is_some() {
        if ui.button("Unlock").clicked() {
            actions.push(Action::Branch(Open::Worktree(Req::Unlock(w.path.clone()))));
            ui.close();
        }
    } else if ui
        .button("Lock…")
        .on_hover_text("Keep git from pruning it (e.g. on a removable disk)")
        .clicked()
    {
        actions.push(Action::Branch(Open::Worktree(Req::Lock(w.path.clone()))));
        ui.close();
    }
    if w.missing {
        if ui.button("Prune missing worktrees").clicked() {
            actions.push(Action::Branch(Open::Worktree(Req::Prune)));
            ui.close();
        }
    } else if ui.button("Remove…").clicked() {
        actions.push(Action::Branch(Open::Worktree(Req::Remove(w.path.clone()))));
        ui.close();
    }
}

// --------------------------------------------------------------------------- dialogs

/// What a view asks for (`Open::Worktree`).
#[derive(Clone, Debug)]
pub enum Req {
    /// New worktree… for this branch (local `x` or remote `origin/x`), or pick one.
    New(Option<String>),
    Lock(PathBuf),
    Unlock(PathBuf),
    Remove(PathBuf),
    Prune,
    /// `branch` is checked out in the worktree at `path`: explain, offer to open it.
    Busy {
        branch: String,
        path: PathBuf,
    },
}

pub enum Dlg {
    New {
        /// 0 = existing branch, 1 = new branch
        mode: usize,
        branch: String,
        name: String,
        base: String,
        folder: String,
        /// The folder follows the branch until it's edited by hand.
        auto: bool,
        open_after: bool,
        list: Vec<Wt>,
        main: PathBuf,
    },
    Lock {
        path: PathBuf,
        reason: String,
    },
    Remove {
        wt: Wt,
        force: bool,
        /// Run git here (the main worktree: the one removed may be the open tab).
        run_in: PathBuf,
    },
    Busy {
        branch: String,
        path: PathBuf,
    },
}

/// Open a request: a dialog, or what to do right away.
pub fn open(r: Req, tab: &RepoTab) -> (Option<Dlg>, Vec<Out>) {
    let run = |op: BranchOp| Out::Then(Op::Branch(op), After::Worktrees);
    let path_s = |p: &Path| p.display().to_string();
    match r {
        Req::Unlock(p) => (
            None,
            vec![run(BranchOp::UnlockWorktree { path: path_s(&p) })],
        ),
        Req::Prune => (None, vec![run(BranchOp::PruneWorktrees)]),
        Req::Lock(path) => (
            Some(Dlg::Lock {
                path,
                reason: String::new(),
            }),
            Vec::new(),
        ),
        Req::Busy { branch, path } => (Some(Dlg::Busy { branch, path }), Vec::new()),
        Req::Remove(p) => {
            let list = list(&tab.path, agent_root().as_deref(), false).unwrap_or_default();
            let run_in = list
                .iter()
                .find(|w| w.main)
                .map(|w| w.path.clone())
                .unwrap_or_else(|| tab.path.clone());
            let Some(mut wt) = list.into_iter().find(|w| same_path(&w.path, &p)) else {
                return (
                    None,
                    vec![Out::Act(Action::Notify(
                        format!("{} isn't a worktree of this repository", p.display()),
                        false,
                    ))],
                );
            };
            // count again now: removing must not lose changes made a second ago
            wt.dirty = Repository::open(&wt.path).ok().and_then(|r| changes(&r));
            (
                Some(Dlg::Remove {
                    wt,
                    force: false,
                    run_in,
                }),
                Vec::new(),
            )
        }
        Req::New(branch) => {
            let list = list(&tab.path, agent_root().as_deref(), false).unwrap_or_default();
            let main = list
                .iter()
                .find(|w| w.main)
                .map(|w| w.path.clone())
                .unwrap_or_else(|| tab.path.clone());
            let busy = |b: &str| list.iter().any(|w| w.branch.as_deref() == Some(b));
            // a remote branch with a local one of the same name → that local one
            let branch = branch.map(|b| match tab.refs.remotes.iter().find(|r| r.name == b) {
                Some(rb) if tab.refs.locals.iter().any(|l| l.name == rb.branch) => {
                    rb.branch.clone()
                }
                _ => b,
            });
            let pick = branch.clone().filter(|b| !busy(b)).unwrap_or_else(|| {
                tab.refs
                    .locals
                    .iter()
                    .map(|b| b.name.clone())
                    .find(|b| !busy(b))
                    .unwrap_or_default()
            });
            // a busy branch asked for → a new branch from it instead
            let mode = usize::from(branch.as_deref().is_some_and(busy) || pick.is_empty());
            let base = branch
                .clone()
                .or_else(|| tab.refs.head_name.clone())
                .unwrap_or_else(|| "HEAD".into());
            let target = if mode == 0 {
                local_name(tab, &pick)
            } else {
                String::new()
            };
            (
                Some(Dlg::New {
                    mode,
                    folder: if target.is_empty() {
                        String::new()
                    } else {
                        default_folder(&main, &target).display().to_string()
                    },
                    branch: pick,
                    name: String::new(),
                    base,
                    auto: true,
                    open_after: true,
                    list,
                    main,
                }),
                Vec::new(),
            )
        }
    }
}

/// The local branch a pick ends up as (`origin/x` → `x`).
fn local_name(tab: &RepoTab, pick: &str) -> String {
    tab.refs
        .remotes
        .iter()
        .find(|r| r.name == pick)
        .map(|r| r.branch.clone())
        .unwrap_or_else(|| pick.to_string())
}

/// The command for the New worktree dialog's state (None while it's incomplete).
fn new_op(
    tab: &RepoTab,
    mode: usize,
    branch: &str,
    name: &str,
    base: &str,
    folder: &str,
) -> BranchOp {
    let is_remote = |b: &str| tab.refs.remotes.iter().any(|r| r.name == b);
    let path = folder.trim().to_string();
    if mode == 0 {
        if is_remote(branch) {
            BranchOp::AddWorktree {
                path,
                start: branch.to_string(),
                new_branch: Some(local_name(tab, branch)),
                track: true,
            }
        } else {
            BranchOp::AddWorktree {
                path,
                start: branch.to_string(),
                new_branch: None,
                track: false,
            }
        }
    } else {
        BranchOp::AddWorktree {
            path,
            start: base.to_string(),
            new_branch: Some(name.trim().to_string()),
            track: is_remote(base),
        }
    }
}

/// One dialog; returns whether it stays open.
pub fn dialog(ctx: &egui::Context, d: &mut Dlg, tab: &RepoTab, out: &mut Vec<Out>) -> bool {
    match d {
        Dlg::New {
            mode,
            branch,
            name,
            base,
            folder,
            auto,
            open_after,
            list,
            main,
        } => modal(ctx, "wt_new", "New worktree", 500.0, |ui| {
            let p = theme::pal(ui);
            hint(
                ui,
                "A second folder with its own checked-out branch — work on two branches at once, no stashing.",
                p.subtext,
            );
            ui.add_space(8.0);
            let mut changed = theme::segmented(ui, &["Existing branch", "New branch"], mode);
            ui.add_space(8.0);
            let busy_in = |b: &str| {
                list.iter()
                    .find(|w| w.branch.as_deref() == Some(b))
                    .map(|w| w.folder())
            };
            let mut problem: Option<String> = None;
            egui::Grid::new("wt_new_grid")
                .num_columns(2)
                .spacing([10.0, 8.0])
                .show(ui, |ui| {
                    if *mode == 0 {
                        ui.label("Branch:");
                        egui::ComboBox::from_id_salt("wt_branch")
                            .selected_text(if branch.is_empty() {
                                "Pick a branch"
                            } else {
                                branch.as_str()
                            })
                            .width(360.0)
                            .height(320.0)
                            .show_ui(ui, |ui| {
                                for b in &tab.refs.locals {
                                    match busy_in(&b.name) {
                                        Some(f) => {
                                            ui.add_enabled(
                                                false,
                                                egui::Button::selectable(
                                                    false,
                                                    format!("{}   · in {f}", b.name),
                                                ),
                                            );
                                        }
                                        None => {
                                            if ui
                                                .selectable_value(branch, b.name.clone(), &b.name)
                                                .clicked()
                                            {
                                                changed = true;
                                            }
                                        }
                                    }
                                }
                                let remote_only: Vec<_> = tab
                                    .refs
                                    .remotes
                                    .iter()
                                    .filter(|r| !tab.refs.locals.iter().any(|l| l.name == r.branch))
                                    .collect();
                                if !remote_only.is_empty() {
                                    ui.separator();
                                    for r in remote_only {
                                        if ui
                                            .selectable_value(
                                                branch,
                                                r.name.clone(),
                                                format!("{}   → new local {}", r.name, r.branch),
                                            )
                                            .clicked()
                                        {
                                            changed = true;
                                        }
                                    }
                                }
                            });
                        ui.end_row();
                        if branch.is_empty() {
                            problem = Some(String::new());
                        } else if let Some(f) = busy_in(branch) {
                            problem = Some(format!("{branch} is checked out in {f}"));
                        }
                    } else {
                        ui.label("Name:");
                        let r = ui.add(
                            egui::TextEdit::singleline(name)
                                .hint_text("feature/new-idea")
                                .desired_width(360.0),
                        );
                        if r.changed() {
                            changed = true;
                        }
                        ui.end_row();
                        ui.label("Start from:");
                        egui::ComboBox::from_id_salt("wt_base")
                            .selected_text(base.as_str())
                            .width(360.0)
                            .height(320.0)
                            .show_ui(ui, |ui| {
                                for b in &tab.refs.locals {
                                    ui.selectable_value(base, b.name.clone(), &b.name);
                                }
                                ui.separator();
                                for r in &tab.refs.remotes {
                                    ui.selectable_value(base, r.name.clone(), &r.name);
                                }
                                if !tab.refs.tags.is_empty() {
                                    ui.separator();
                                    for (t, _) in &tab.refs.tags {
                                        ui.selectable_value(base, t.clone(), format!("🏷 {t}"));
                                    }
                                }
                            });
                        ui.end_row();
                        let locals: Vec<&str> =
                            tab.refs.locals.iter().map(|b| b.name.as_str()).collect();
                        problem = branchops::name_problem(name, "branch", &locals);
                    }
                    ui.label("Folder:");
                    ui.horizontal(|ui| {
                        if ui
                            .add(egui::TextEdit::singleline(folder).desired_width(282.0))
                            .changed()
                        {
                            *auto = false;
                        }
                        if ui.button("Browse…").clicked() {
                            let start = Path::new(folder.as_str())
                                .parent()
                                .map(Path::to_path_buf)
                                .unwrap_or_else(|| main.clone());
                            if let Some(dir) = rfd::FileDialog::new()
                                .set_directory(&start)
                                .set_title("Put the new worktree in…")
                                .pick_folder()
                            {
                                let leaf = Path::new(folder.as_str())
                                    .file_name()
                                    .map(|f| f.to_os_string())
                                    .unwrap_or_else(|| "worktree".into());
                                *folder = dir.join(leaf).display().to_string();
                                *auto = false;
                            }
                        }
                    });
                    ui.end_row();
                });
            if changed && *auto {
                let target = if *mode == 0 {
                    local_name(tab, branch)
                } else {
                    name.trim().to_string()
                };
                *folder = if target.is_empty() {
                    String::new()
                } else {
                    default_folder(main, &target).display().to_string()
                };
            }
            let folder_bad = folder_problem(folder);
            if let Some(pr) = problem
                .as_ref()
                .or(folder_bad.as_ref())
                .filter(|p| !p.is_empty())
            {
                hint(ui, pr, p.red);
            }
            ui.add_space(4.0);
            ui.checkbox(open_after, "Open it as a tab");
            let ok_enabled = problem.is_none() && folder_bad.is_none();
            let op = new_op(tab, *mode, branch, name, base, folder);
            if ok_enabled {
                ui.add_space(4.0);
                commands_box(ui, &op.commands());
            }
            let (ok, cancel) = buttons(ui, "Create worktree", ok_enabled, false);
            if ok {
                let path = PathBuf::from(folder.trim());
                out.push(Out::Then(
                    Op::Branch(op),
                    if *open_after {
                        After::OpenTab(path)
                    } else {
                        After::Worktrees
                    },
                ));
            }
            !(ok || cancel)
        }),
        Dlg::Lock { path, reason } => modal(ctx, "wt_lock", "Lock worktree", 440.0, |ui| {
            let p = theme::pal(ui);
            ui.label(
                RichText::new(path.display().to_string())
                    .monospace()
                    .color(p.subtext),
            );
            ui.add_space(6.0);
            ui.label("Reason (optional):");
            ui.add(
                egui::TextEdit::singleline(reason)
                    .hint_text("on an external disk")
                    .desired_width(f32::INFINITY),
            )
            .request_focus();
            hint(
                ui,
                "A locked worktree isn't pruned or removed by git, even when its folder is missing.",
                p.subtext,
            );
            let (ok, cancel) = buttons(ui, "Lock", true, false);
            if ok {
                out.push(Out::Then(
                    Op::Branch(BranchOp::LockWorktree {
                        path: path.display().to_string(),
                        reason: reason.clone(),
                    }),
                    After::Worktrees,
                ));
            }
            !(ok || cancel)
        }),
        Dlg::Remove { wt, force, run_in } => modal(
            ctx,
            "wt_remove",
            &format!("Remove worktree {}", wt.folder()),
            480.0,
            |ui| {
                let p = theme::pal(ui);
                ui.label(
                    RichText::new(wt.path.display().to_string())
                        .monospace()
                        .color(p.subtext),
                );
                ui.add_space(6.0);
                let branch_note = match &wt.branch {
                    Some(b) => {
                        format!("Deletes the folder. The branch {b} stays in the repository.")
                    }
                    None => "Deletes the folder (it's on a detached HEAD).".into(),
                };
                ui.add(egui::Label::new(branch_note).wrap());
                let dirty = wt.dirty.unwrap_or(0);
                let locked = wt.locked.is_some();
                if locked {
                    ui.add_space(6.0);
                    hint(
                        ui,
                        &format!(
                            "It's locked{} — unlock it first.",
                            wt.locked
                                .as_deref()
                                .filter(|r| !r.is_empty())
                                .map(|r| format!(" ({r})"))
                                .unwrap_or_default()
                        ),
                        p.yellow,
                    );
                } else if dirty > 0 {
                    ui.add_space(6.0);
                    hint(
                    ui,
                    &format!(
                        "⚠ It has {dirty} uncommitted change(s) — git refuses to remove it. Removing it anyway deletes them for good."
                    ),
                    p.orange,
                );
                    ui.checkbox(force, "Remove with uncommitted changes");
                }
                let op = BranchOp::RemoveWorktree {
                    path: wt.path.display().to_string(),
                    force: *force && dirty > 0,
                };
                ui.add_space(6.0);
                commands_box(ui, &op.commands());
                let can = !locked && (dirty == 0 || *force);
                let (ok, cancel) = buttons(
                    ui,
                    if *force && dirty > 0 {
                        "Remove with changes"
                    } else {
                        "Remove"
                    },
                    can,
                    true,
                );
                if ok {
                    out.push(Out::CloseTab(wt.path.clone()));
                    out.push(Out::ThenIn(
                        run_in.clone(),
                        Op::Branch(op),
                        After::Worktrees,
                    ));
                }
                !(ok || cancel)
            },
        ),
        Dlg::Busy { branch, path } => modal(
            ctx,
            "wt_busy",
            "Checked out in another worktree",
            460.0,
            |ui| {
                let p = theme::pal(ui);
                ui.add(
                egui::Label::new(format!(
                    "{branch} is checked out in the worktree at\n{}\n\nA branch can be checked out in only one worktree at a time. Open that worktree to work on it, or check out another branch here.",
                    path.display()
                ))
                .wrap(),
            );
                let _ = p;
                let (ok, cancel) = buttons(ui, "Open that worktree", true, false);
                if ok {
                    out.push(Out::OpenTab(path.clone()));
                }
                !(ok || cancel)
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::branchops::tests::{git, setup_with_remote};

    #[test]
    fn lists_worktrees_with_state() {
        let (t, _bare) = setup_with_remote();
        let d = t.path();
        let parent = tempfile::tempdir().unwrap();
        let a = parent.path().join("repo-feature");
        let b = parent.path().join("repo-agent");
        let gone = parent.path().join("repo-gone");
        git(
            d,
            &["worktree", "add", "-q", a.to_str().unwrap(), "feature"],
        );
        git(
            d,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "agent/x",
                b.to_str().unwrap(),
                "main",
            ],
        );
        git(
            d,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "tmp",
                gone.to_str().unwrap(),
                "main",
            ],
        );
        git(
            d,
            &[
                "worktree",
                "lock",
                "--reason",
                "usb disk",
                a.to_str().unwrap(),
            ],
        );
        std::fs::write(a.join("new.txt"), "x").unwrap();
        std::fs::write(a.join("f.txt"), "changed").unwrap();
        std::fs::remove_dir_all(&gone).unwrap();

        // from the main worktree and from a linked one: the same list
        for from in [d, a.as_path()] {
            let l = list(from, None, true).unwrap();
            assert_eq!(l.len(), 4, "{l:?}");
            assert!(l[0].main && same_path(&l[0].path, d));
            assert_eq!(l[0].branch.as_deref(), Some("main"));
            assert_eq!(l[0].dirty, Some(0));
            let fa = l
                .iter()
                .find(|w| w.branch.as_deref() == Some("feature"))
                .unwrap();
            assert_eq!(fa.locked.as_deref(), Some("usb disk"));
            assert_eq!(fa.dirty, Some(2));
            assert!(!fa.agent);
            let ag = l
                .iter()
                .find(|w| w.branch.as_deref() == Some("agent/x"))
                .unwrap();
            assert!(ag.agent);
            let g = l.iter().find(|w| w.missing).unwrap();
            assert_eq!(g.name.as_deref(), Some("repo-gone"));
            assert_eq!(
                checked_out_elsewhere(&l, d, "feature").map(|w| w.folder()),
                Some("repo-feature".into())
            );
            assert!(checked_out_elsewhere(&l, &a, "feature").is_none());
        }
        // agent worktrees also by folder
        let l = list(d, Some(parent.path()), false).unwrap();
        assert!(l.iter().filter(|w| !w.main).all(|w| w.agent));
        assert_eq!(l[0].dirty, None);
    }

    #[test]
    fn default_folders_and_problems() {
        assert_eq!(
            default_folder(Path::new("/work/shop-api"), "feature/login"),
            PathBuf::from("/work/shop-api-feature-login")
        );
        assert_eq!(
            default_folder(Path::new("/work/app"), "fix:ü"),
            PathBuf::from("/work/app-fix-ü")
        );
        assert_eq!(folder_problem(""), Some(String::new()));
        assert!(folder_problem("relative/dir").is_some());
        let t = tempfile::tempdir().unwrap();
        assert_eq!(
            folder_problem(t.path().to_str().unwrap()),
            None,
            "empty dir is fine"
        );
        std::fs::write(t.path().join("x"), "").unwrap();
        assert!(folder_problem(t.path().to_str().unwrap()).is_some());
        assert_eq!(folder_problem(t.path().join("new").to_str().unwrap()), None);
    }
}
