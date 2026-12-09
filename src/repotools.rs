//! Per-tab state and windows for submodules, Git LFS and sparse / shallow clones.
//!
//! `TabTools` (one per `RepoTab`, field `tools`) keeps a `Snapshot` — submodules, LFS setup,
//! shallow / sparse — recomputed on a background thread whenever the tab reloads, so the
//! sidebar, status bar and menus never touch the disk. The windows (Add submodule, Change URL,
//! LFS, Track pattern, Sparse checkout) live here too and push ordinary `Action`s.

#[cfg(debug_assertions)]
use crate::app::View;
use crate::app::{Action, Dialog, RepoTab};
#[cfg(debug_assertions)]
use crate::git::DiffTarget;
use crate::git::Op;
use crate::lfs::{self, LfsOp};
use crate::sparse::{self, SparseOp};
use crate::submodule::{self, SubInfo, SubOp};
use crate::theme::{self, pal};
use eframe::egui;
use egui::RichText;
use git2::Repository;
use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};

/// What the background thread found out about a repository.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub subs: Vec<SubInfo>,
    pub lfs: lfs::LfsInfo,
    pub shallow: bool,
    pub sparse: sparse::SparseInfo,
}

/// Compute a snapshot (libgit2 + a few files; off the UI thread).
pub fn snapshot(path: &Path) -> Snapshot {
    if !cfg!(test) {
        // git-lfs is usually on the login shell's PATH (Homebrew), not the app's
        let _ = crate::shellenv::wait_path();
    }
    let Ok(repo) = Repository::open(path) else {
        return Snapshot::default();
    };
    Snapshot {
        subs: submodule::list(&repo),
        lfs: lfs::info(&repo),
        shallow: repo.is_shallow(),
        sparse: sparse::read(&repo),
    }
}

/// Things the views ask for that need the app (open a tab) or this module's windows.
pub enum ToolAction {
    /// Open a folder as a FoxLayers tab (a submodule).
    OpenRepo(PathBuf),
    Show(ToolWindow),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ToolWindow {
    AddSubmodule,
    SubmoduleUrl {
        path: String,
        url: String,
    },
    LfsTrack,
    /// Tracked patterns, objects and locks.
    Lfs,
    LfsHelp,
    Sparse,
}

/// A click on a status bar pill (the status bar only has `&RepoTab`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PillReq {
    EditSparse,
    Unshallow,
    Lfs,
}

type LocksResult = Result<Vec<lfs::Lock>, String>;

#[derive(Default)]
pub struct LocksState {
    pub list: Option<LocksResult>,
    rx: Option<Receiver<LocksResult>>,
    /// A lock / unlock was queued: fetch again after the next reload.
    stale: Cell<bool>,
    #[cfg(debug_assertions)]
    demo: bool,
}

struct AddSub {
    url: String,
    path: String,
    branch: String,
    /// The folder was typed by hand (stop filling it from the URL).
    path_edited: bool,
}

struct SubUrl {
    path: String,
    old: String,
    url: String,
}

struct Track {
    pattern: String,
    lockable: bool,
}

struct SparseForm {
    top: Vec<String>,
    picked: BTreeSet<String>,
    /// Deeper folders, one per line.
    extra: String,
}

#[derive(Default)]
pub struct TabTools {
    pub snap: Snapshot,
    rx: Option<Receiver<Snapshot>>,
    /// Another refresh was asked for while one was running.
    again: bool,
    path: PathBuf,
    ctx: Option<egui::Context>,
    /// Bumped with every new snapshot (cache key for things derived from it).
    gen: u64,
    pub locks: LocksState,
    pub pill: Cell<Option<PillReq>>,
    add_sub: Option<AddSub>,
    sub_url: Option<SubUrl>,
    track: Option<Track>,
    lfs_win: bool,
    lfs_help: bool,
    sparse_win: Option<SparseForm>,
}

impl TabTools {
    /// Recompute the snapshot in the background (called by `RepoTab::reload_fast`).
    pub fn refresh(&mut self, path: &Path) {
        self.path = path.to_path_buf();
        if self.rx.is_some() {
            self.again = true;
        } else {
            self.spawn();
        }
        if self.locks.stale.replace(false) && self.locks.list.is_some() {
            self.fetch_locks(true);
        }
    }

    fn spawn(&mut self) {
        let (tx, rx) = channel();
        let (path, ctx) = (self.path.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(snapshot(&path));
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
        self.rx = Some(rx);
    }

    /// Pick up finished background work (every frame, from `FoxGitApp::logic`).
    pub fn poll(&mut self, ctx: &egui::Context) {
        if self.ctx.is_none() {
            self.ctx = Some(ctx.clone());
        }
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(s) => {
                    self.snap = s;
                    self.gen += 1;
                    self.rx = None;
                    // lockable files: know who holds which lock (quietly, no password prompt)
                    let lfs = &self.snap.lfs;
                    if lfs.installed
                        && lfs.tracked.iter().any(|t| t.lockable)
                        && self.locks.list.is_none()
                        && self.locks.rx.is_none()
                    {
                        self.fetch_locks(true);
                    }
                    if std::mem::take(&mut self.again) {
                        self.spawn();
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.rx = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.locks.rx {
            match rx.try_recv() {
                Ok(r) => {
                    self.locks.list = Some(r);
                    self.locks.rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.locks.rx = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    pub fn generation(&self) -> u64 {
        self.gen
    }

    pub fn submodule(&self, path: &str) -> Option<&SubInfo> {
        self.snap.subs.iter().find(|s| s.path == path)
    }

    pub fn lock_of(&self, path: &str) -> Option<&lfs::Lock> {
        match &self.locks.list {
            Some(Ok(l)) => l.iter().find(|l| l.path == path),
            _ => None,
        }
    }

    /// A lock / unlock was queued.
    pub fn locks_changed(&self) {
        self.locks.stale.set(true);
    }

    fn fetch_locks(&mut self, background: bool) {
        #[cfg(debug_assertions)]
        if self.locks.demo {
            return;
        }
        let (tx, rx) = channel();
        let (path, ctx) = (self.path.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(lfs::fetch_locks(&path, background));
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
        self.locks.rx = Some(rx);
    }

    /// Apply a `ToolAction`; returns a folder the app should open as a tab.
    pub fn apply(&mut self, a: ToolAction) -> Option<PathBuf> {
        match a {
            ToolAction::OpenRepo(p) => return Some(p),
            ToolAction::Show(w) => self.show(w),
        }
        None
    }

    fn show(&mut self, w: ToolWindow) {
        match w {
            ToolWindow::AddSubmodule => {
                self.add_sub = Some(AddSub {
                    url: String::new(),
                    path: String::new(),
                    branch: String::new(),
                    path_edited: false,
                })
            }
            ToolWindow::SubmoduleUrl { path, url } => {
                self.sub_url = Some(SubUrl {
                    path,
                    old: url.clone(),
                    url,
                })
            }
            ToolWindow::LfsTrack => {
                self.track = Some(Track {
                    pattern: String::new(),
                    lockable: false,
                })
            }
            ToolWindow::Lfs => {
                self.lfs_win = true;
                if self.locks.rx.is_none() && self.snap.lfs.installed {
                    self.fetch_locks(false);
                }
            }
            ToolWindow::LfsHelp => self.lfs_help = true,
            ToolWindow::Sparse => {
                let top = Repository::open(&self.path)
                    .map(|r| sparse::top_dirs(&r))
                    .unwrap_or_default();
                let cur = &self.snap.sparse;
                let mut picked = BTreeSet::new();
                let mut extra = Vec::new();
                for d in &cur.dirs {
                    if top.contains(d) {
                        picked.insert(d.clone());
                    } else {
                        extra.push(d.clone());
                    }
                }
                if !cur.enabled {
                    // a sensible start: everything that's there now
                    picked = top.iter().cloned().collect();
                }
                self.sparse_win = Some(SparseForm {
                    top,
                    picked,
                    extra: extra.join("\n"),
                })
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Menus, status bar, command palette
// ---------------------------------------------------------------------------

/// A command palette entry of this module.
#[derive(Clone, Debug, PartialEq)]
pub enum PaletteCmd {
    Run(Op),
    Show(ToolWindow),
    Open(PathBuf),
}

impl PaletteCmd {
    pub fn into_action(self) -> Action {
        match self {
            PaletteCmd::Run(op) => Action::Run(op),
            PaletteCmd::Show(w) => Action::Tool(ToolAction::Show(w)),
            PaletteCmd::Open(p) => Action::Tool(ToolAction::OpenRepo(p)),
        }
    }
}

/// Command palette items for the active tab.
pub fn palette_items(tab: &RepoTab) -> Vec<crate::palette::Item> {
    use crate::palette::{Cmd, Item};
    let snap = &tab.tools.snap;
    let item = |group, label: &str, c: PaletteCmd| Item::new(group, label, Cmd::Tool(c));
    let update = |remote| {
        PaletteCmd::Run(Op::Submodule(SubOp::Update {
            paths: Vec::new(),
            init: true,
            remote,
            recursive: true,
        }))
    };
    let mut v = vec![item(
        "Submodules",
        "Add submodule…",
        PaletteCmd::Show(ToolWindow::AddSubmodule),
    )];
    if !snap.subs.is_empty() {
        v.push(item("Submodules", "Initialize & update all", update(false)));
        v.push(item("Submodules", "Update all from remote", update(true)));
        for s in snap.subs.iter().filter(|s| s.initialized()) {
            v.push(
                item(
                    "Submodules",
                    &format!("Open {}", s.path),
                    PaletteCmd::Open(tab.path.join(&s.path)),
                )
                .hint(s.state.label()),
            );
        }
    }
    v.push(item(
        "Git LFS",
        "Track pattern…",
        PaletteCmd::Show(if snap.lfs.installed {
            ToolWindow::LfsTrack
        } else {
            ToolWindow::LfsHelp
        }),
    ));
    if snap.lfs.used() {
        v.push(item(
            "Git LFS",
            "Tracked patterns & locks…",
            PaletteCmd::Show(ToolWindow::Lfs),
        ));
        v.push(item(
            "Git LFS",
            "Pull LFS objects",
            PaletteCmd::Run(Op::Lfs(LfsOp::Pull { include: None })),
        ));
    }
    v.push(item(
        "Git",
        "Sparse checkout…",
        PaletteCmd::Show(ToolWindow::Sparse),
    ));
    if snap.shallow {
        v.push(item(
            "Git",
            "Fetch full history (unshallow)",
            PaletteCmd::Run(Op::Sparse(SparseOp::Unshallow)),
        ));
    }
    v
}

/// Repository menu entries (Submodules ▸, Git LFS ▸, Sparse checkout…, Fetch full history).
pub fn repo_menu(ui: &mut egui::Ui, tab: &RepoTab, actions: &mut Vec<Action>) {
    let snap = &tab.tools.snap;
    ui.separator();
    ui.menu_button("Submodules", |ui| {
        ui.set_min_width(230.0);
        if ui.button("Add submodule…").clicked() {
            actions.push(Action::Tool(ToolAction::Show(ToolWindow::AddSubmodule)));
            ui.close();
        }
        let any = !snap.subs.is_empty();
        let all = |init: bool, remote: bool| {
            Op::Submodule(SubOp::Update {
                paths: Vec::new(),
                init,
                remote,
                recursive: true,
            })
        };
        if ui
            .add_enabled(any, egui::Button::new("Initialize & update all"))
            .on_hover_text("git submodule update --init --recursive")
            .clicked()
        {
            actions.push(Action::Run(all(true, false)));
            ui.close();
        }
        if ui
            .add_enabled(any, egui::Button::new("Update all from remote"))
            .on_hover_text("git submodule update --init --recursive --remote")
            .clicked()
        {
            actions.push(Action::Run(all(true, true)));
            ui.close();
        }
        if ui
            .add_enabled(any, egui::Button::new("Sync all URLs"))
            .on_hover_text("git submodule sync --recursive")
            .clicked()
        {
            actions.push(Action::Run(Op::Submodule(SubOp::Sync(Vec::new()))));
            ui.close();
        }
        if !any {
            ui.label(
                RichText::new("This repository has no submodules")
                    .weak()
                    .small(),
            );
        }
    });
    ui.menu_button("Git LFS", |ui| lfs_menu(ui, tab, actions));
    if ui
        .button(if snap.sparse.enabled {
            "Sparse checkout… (on)"
        } else {
            "Sparse checkout…"
        })
        .on_hover_text("Check out only some folders of this repository")
        .clicked()
    {
        actions.push(Action::Tool(ToolAction::Show(ToolWindow::Sparse)));
        ui.close();
    }
    if snap.shallow
        && ui
            .button("Fetch full history")
            .on_hover_text(
                "This is a shallow clone — git fetch --unshallow downloads the rest of the history",
            )
            .clicked()
    {
        actions.push(Action::Run(Op::Sparse(SparseOp::Unshallow)));
        ui.close();
    }
}

fn lfs_menu(ui: &mut egui::Ui, tab: &RepoTab, actions: &mut Vec<Action>) {
    ui.set_min_width(250.0);
    let lfs = &tab.tools.snap.lfs;
    let show = |w: ToolWindow| Action::Tool(ToolAction::Show(w));
    if !lfs.installed {
        ui.label(RichText::new("Git LFS isn't installed").color(pal(ui).orange));
        if ui.button("How to install…").clicked() {
            actions.push(show(ToolWindow::LfsHelp));
            ui.close();
        }
        return;
    }
    if ui.button("Track pattern…").clicked() {
        actions.push(show(ToolWindow::LfsTrack));
        ui.close();
    }
    if ui
        .button(format!("Tracked patterns & locks… ({})", lfs.tracked.len()))
        .clicked()
    {
        actions.push(show(ToolWindow::Lfs));
        ui.close();
    }
    ui.separator();
    if ui
        .add_enabled(lfs.used(), egui::Button::new("Fetch LFS objects"))
        .on_hover_text(
            "git lfs fetch — download the files of the current branch into the local LFS store",
        )
        .clicked()
    {
        actions.push(Action::Run(Op::Lfs(LfsOp::Fetch)));
        ui.close();
    }
    if ui
        .add_enabled(lfs.used(), egui::Button::new("Pull LFS objects"))
        .on_hover_text("git lfs pull — download and put the real files in the working copy")
        .clicked()
    {
        actions.push(Action::Run(Op::Lfs(LfsOp::Pull { include: None })));
        ui.close();
    }
    if !lfs.filter || !lfs.hooks {
        ui.separator();
        if ui
            .button("Install LFS hooks for this repo")
            .on_hover_text(
                "git lfs install --local — filter config and pre-push hook for this clone",
            )
            .clicked()
        {
            actions.push(Action::Run(Op::Lfs(LfsOp::InstallLocal)));
            ui.close();
        }
    }
}

/// "shallow" / "sparse" / "LFS" pills in the status bar.
pub fn status_pills(ui: &mut egui::Ui, tab: &RepoTab) {
    let p = pal(ui);
    let snap = &tab.tools.snap;
    let pill = |ui: &mut egui::Ui, text: &str, color: egui::Color32| {
        ui.add(
            egui::Button::new(RichText::new(text).small().color(color))
                .fill(theme::alpha(color, 0.14))
                .stroke(egui::Stroke::NONE)
                .corner_radius(8.0)
                .min_size(egui::vec2(0.0, 16.0)),
        )
    };
    if snap.shallow {
        let r = pill(ui, "shallow", p.orange).on_hover_text(
            "Shallow clone: only recent history is on this computer.\nClick → Fetch full history",
        );
        egui::Popup::menu(&r).show(|ui| {
            if ui
                .button("Fetch full history (git fetch --unshallow)")
                .clicked()
            {
                tab.tools.pill.set(Some(PillReq::Unshallow));
                ui.close();
            }
        });
    }
    if snap.sparse.enabled {
        let what = if snap.sparse.cone {
            match snap.sparse.dirs.len() {
                0 => "only the files in the root folder".to_string(),
                _ => snap.sparse.dirs.join(", "),
            }
        } else {
            format!("{} pattern(s)", snap.sparse.patterns.len())
        };
        if pill(ui, "sparse", p.teal)
            .on_hover_text(format!("Sparse checkout: {what}\nClick to change"))
            .clicked()
        {
            tab.tools.pill.set(Some(PillReq::EditSparse));
        }
    }
    if snap.lfs.used() {
        let (text, color, tip) = if !snap.lfs.installed {
            (
                "LFS ⚠",
                p.orange,
                "This repository uses Git LFS, but git-lfs isn't installed",
            )
        } else if !snap.lfs.filter || !snap.lfs.hooks {
            ("LFS ⚠", p.orange, "Git LFS isn't set up in this clone yet")
        } else {
            (
                "LFS",
                p.purple,
                "This repository stores big files in Git LFS",
            )
        };
        if pill(ui, text, color)
            .on_hover_text(format!("{tip}\nClick for patterns and locks"))
            .clicked()
        {
            tab.tools.pill.set(Some(PillReq::Lfs));
        }
    }
}

// ---------------------------------------------------------------------------
// Windows
// ---------------------------------------------------------------------------

fn window(title: &str) -> egui::Window<'_> {
    egui::Window::new(title)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, -40.0])
        .default_width(440.0)
}

/// OK / Cancel row. Returns (ok clicked, cancel clicked).
fn buttons(ui: &mut egui::Ui, ok: &str, enabled: bool, danger: bool) -> (bool, bool) {
    ui.add_space(10.0);
    let mut res = (false, false);
    ui.horizontal(|ui| {
        let p = pal(ui);
        let btn = egui::Button::new(RichText::new(ok).strong().color(p.on_accent))
            .fill(if danger { p.red } else { p.accent })
            .stroke(egui::Stroke::NONE)
            .min_size(egui::vec2(0.0, 28.0));
        res.0 = ui.add_enabled(enabled, btn).clicked();
        res.1 = ui
            .add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, 28.0)))
            .clicked();
    });
    res
}

/// Draw the open windows of the active tab.
pub fn windows(ctx: &egui::Context, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    match tab.tools.pill.take() {
        Some(PillReq::EditSparse) => tab.tools.show(ToolWindow::Sparse),
        Some(PillReq::Lfs) => tab.tools.show(ToolWindow::Lfs),
        Some(PillReq::Unshallow) => actions.push(Action::Run(Op::Sparse(SparseOp::Unshallow))),
        None => {}
    }
    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    add_submodule_window(ctx, tab, actions, esc);
    submodule_url_window(ctx, tab, actions, esc);
    track_window(ctx, tab, actions, esc);
    lfs_window(ctx, tab, actions);
    lfs_help_window(ctx, tab);
    sparse_window(ctx, tab, actions, esc);
}

fn add_submodule_window(
    ctx: &egui::Context,
    tab: &mut RepoTab,
    actions: &mut Vec<Action>,
    esc: bool,
) {
    let Some(f) = &mut tab.tools.add_sub else {
        return;
    };
    let mut keep = true;
    window("Add submodule").show(ctx, |ui| {
        ui.set_min_width(400.0);
        let p = pal(ui);
        ui.label("Repository URL:");
        let r = ui.add(
            egui::TextEdit::singleline(&mut f.url)
                .hint_text("https://github.com/user/library.git")
                .desired_width(f32::INFINITY),
        );
        if r.changed() && !f.path_edited {
            f.path = submodule::path_from_url(&f.url);
        }
        ui.label("Folder in this repository:");
        if ui
            .add(
                egui::TextEdit::singleline(&mut f.path)
                    .hint_text("libs/library")
                    .desired_width(f32::INFINITY),
            )
            .changed()
        {
            f.path_edited = true;
        }
        ui.label("Branch to follow (optional):");
        ui.add(
            egui::TextEdit::singleline(&mut f.branch)
                .hint_text("used by Update from remote")
                .desired_width(f32::INFINITY),
        );
        let path = f.path.trim().trim_matches('/').to_string();
        let target = tab.path.join(&path);
        let occupied = !path.is_empty()
            && target.exists()
            && std::fs::read_dir(&target).map_or(true, |mut d| d.next().is_some());
        let outside = Path::new(&path)
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)));
        if occupied {
            ui.label(RichText::new("⚠ That folder already exists and isn't empty").color(p.yellow));
        }
        if outside {
            ui.label(RichText::new("⚠ The folder must be inside the repository").color(p.yellow));
        }
        ui.label(
            RichText::new("Clones it into the folder and stages .gitmodules and the folder — commit to finish.")
                .small()
                .color(p.faint),
        );
        let valid = !f.url.trim().is_empty() && !path.is_empty() && !occupied && !outside;
        let (ok, cancel) = buttons(ui, "Add submodule", valid, false);
        if ok {
            actions.push(Action::Run(Op::Submodule(SubOp::Add {
                url: f.url.trim().to_string(),
                path,
                branch: Some(f.branch.trim().to_string()).filter(|b| !b.is_empty()),
            })));
            keep = false;
        }
        if cancel || esc {
            keep = false;
        }
    });
    if !keep {
        tab.tools.add_sub = None;
    }
}

fn submodule_url_window(
    ctx: &egui::Context,
    tab: &mut RepoTab,
    actions: &mut Vec<Action>,
    esc: bool,
) {
    let Some(f) = &mut tab.tools.sub_url else {
        return;
    };
    let mut keep = true;
    window("Change submodule URL").show(ctx, |ui| {
        ui.set_min_width(400.0);
        let p = pal(ui);
        ui.label(RichText::new(format!("Submodule {}", f.path)).strong());
        ui.label("New URL:");
        ui.add(egui::TextEdit::singleline(&mut f.url).desired_width(f32::INFINITY))
            .request_focus();
        ui.label(
            RichText::new(
                "Changes .gitmodules (commit it so others get the new URL) and this clone's config (git submodule set-url + sync).",
            )
            .small()
            .color(p.faint),
        );
        let valid = !f.url.trim().is_empty() && f.url.trim() != f.old;
        let (ok, cancel) = buttons(ui, "Change URL", valid, false);
        if ok {
            actions.push(Action::Run(Op::Submodule(SubOp::SetUrl {
                path: f.path.clone(),
                url: f.url.trim().to_string(),
            })));
            keep = false;
        }
        if cancel || esc {
            keep = false;
        }
    });
    if !keep {
        tab.tools.sub_url = None;
    }
}

fn track_window(ctx: &egui::Context, tab: &mut RepoTab, actions: &mut Vec<Action>, esc: bool) {
    let Some(f) = &mut tab.tools.track else {
        return;
    };
    let installed = tab.tools.snap.lfs.installed;
    let mut keep = true;
    window("Track files with Git LFS").show(ctx, |ui| {
        ui.set_min_width(400.0);
        let p = pal(ui);
        ui.label("Pattern (like in .gitattributes):");
        ui.add(
            egui::TextEdit::singleline(&mut f.pattern)
                .hint_text("*.psd")
                .desired_width(f32::INFINITY),
        )
        .request_focus();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Examples:").small().color(p.faint));
            for ex in ["*.psd", "*.zip", "*.mp4", "*.png", "assets/**"] {
                if ui.small_button(ex).clicked() {
                    f.pattern = ex.to_string();
                }
            }
        });
        ui.checkbox(
            &mut f.lockable,
            "Lockable — files are read-only until you lock them (for files that can't be merged)",
        );
        ui.label(
            RichText::new(
                "git lfs track adds the pattern to .gitattributes — commit it. Files committed before stay in \
                 Git's history; new commits store matching files in LFS.",
            )
            .small()
            .color(p.faint),
        );
        if !installed {
            ui.label(RichText::new("⚠ Git LFS isn't installed").color(p.orange));
        }
        let valid = installed && !f.pattern.trim().is_empty();
        let (ok, cancel) = buttons(ui, "Track", valid, false);
        if ok {
            actions.push(Action::Run(Op::Lfs(LfsOp::Track {
                pattern: f.pattern.trim().to_string(),
                lockable: f.lockable,
            })));
            keep = false;
        }
        if cancel || esc {
            keep = false;
        }
    });
    if !keep {
        tab.tools.track = None;
    }
}

fn lfs_window(ctx: &egui::Context, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    if !tab.tools.lfs_win {
        return;
    }
    let mut open = true;
    let lfs = tab.tools.snap.lfs.clone();
    let mut refresh = false;
    let mut track = false;
    let mut help = false;
    egui::Window::new("Git LFS")
        .open(&mut open)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .default_size([620.0, 460.0])
        .collapsible(false)
        .show(ctx, |ui| {
            let p = pal(ui);
            ui.horizontal_wrapped(|ui| {
                let ok = |ui: &mut egui::Ui, good: bool, text: &str| {
                    ui.label(
                        RichText::new(format!("{} {text}", if good { "✔" } else { "✖" }))
                            .color(if good { p.green } else { p.orange }),
                    );
                };
                ok(ui, lfs.installed, "git-lfs installed");
                ok(ui, lfs.filter, "filter configured");
                ok(ui, lfs.hooks, "pre-push hook");
                if !lfs.installed {
                    help = ui.small_button("How to install…").clicked();
                } else if (!lfs.filter || !lfs.hooks)
                    && ui
                        .small_button("Set up this repository")
                        .on_hover_text("git lfs install --local")
                        .clicked()
                {
                    actions.push(Action::Run(Op::Lfs(LfsOp::InstallLocal)));
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Tracked patterns").strong().color(p.text_strong));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    track = ui
                        .add_enabled(lfs.installed, egui::Button::new("✚ Track pattern…"))
                        .clicked();
                });
            });
            if lfs.tracked.is_empty() {
                ui.label(RichText::new("Nothing is stored in LFS yet").weak());
            }
            egui::ScrollArea::vertical()
                .id_salt("lfs_patterns")
                .max_height(150.0)
                .show(ui, |ui| {
                    for t in &lfs.tracked {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("◆").color(p.purple));
                            ui.label(RichText::new(&t.pattern).monospace().color(p.text));
                            if t.lockable {
                                ui.label(RichText::new("lockable").small().color(p.faint));
                            }
                            ui.label(RichText::new(&t.file).small().color(p.faint));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui
                                    .add_enabled(lfs.installed, egui::Button::new("Untrack…").small())
                                    .clicked()
                                {
                                    actions.push(Action::Dialog(lfs::untrack_dialog(t)));
                                }
                            });
                        });
                    }
                });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_enabled_ui(lfs.installed && lfs.used(), |ui| {
                    if ui
                        .button("Fetch LFS objects")
                        .on_hover_text("git lfs fetch")
                        .clicked()
                    {
                        actions.push(Action::Run(Op::Lfs(LfsOp::Fetch)));
                    }
                    if ui
                        .button("Pull LFS objects")
                        .on_hover_text("git lfs pull — download and check out the real files")
                        .clicked()
                    {
                        actions.push(Action::Run(Op::Lfs(LfsOp::Pull { include: None })));
                    }
                });
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Locks").strong().color(p.text_strong));
                if tab.tools.locks.rx.is_some() {
                    ui.add(egui::Spinner::new().size(14.0));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    refresh = ui
                        .add_enabled(
                            lfs.installed && tab.tools.locks.rx.is_none(),
                            egui::Button::new("⟳ Refresh"),
                        )
                        .clicked();
                });
            });
            match &tab.tools.locks.list {
                None if tab.tools.locks.rx.is_none() => {
                    ui.label(RichText::new("Not loaded").weak());
                }
                None => {}
                Some(Err(e)) => {
                    ui.label(RichText::new(e).color(p.yellow));
                }
                Some(Ok(list)) if list.is_empty() => {
                    ui.label(RichText::new("No files are locked").weak());
                }
                Some(Ok(list)) => {
                    let row_h = 24.0;
                    egui::ScrollArea::vertical()
                        .id_salt("lfs_locks")
                        .auto_shrink([false, true])
                        .show_rows(ui, row_h, list.len(), |ui, range| {
                            for l in &list[range] {
                                ui.allocate_ui_with_layout(
                                    egui::vec2(ui.available_width(), row_h),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.label(RichText::new("🔒").color(p.yellow));
                                        ui.label(RichText::new(&l.path).monospace().color(p.text));
                                        ui.label(
                                            RichText::new(format!(
                                                "{} · {}",
                                                l.owner.name,
                                                l.locked_at.get(..10).unwrap_or(&l.locked_at)
                                            ))
                                            .small()
                                            .color(p.faint),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui
                                                    .add(egui::Button::new("Force unlock…").small())
                                                    .on_hover_text("Remove someone else's lock (needs permission)")
                                                    .clicked()
                                                {
                                                    actions.push(Action::Dialog(Dialog::Confirm {
                                                        title: "Force unlock".into(),
                                                        text: format!(
                                                            "Remove the lock {} holds on {}?\nTheir unpushed work on it may conflict with yours.",
                                                            l.owner.name, l.path
                                                        ),
                                                        op: Op::Lfs(LfsOp::Unlock {
                                                            path: l.path.clone(),
                                                            force: true,
                                                        }),
                                                        danger: true,
                                                    }));
                                                    tab.tools.locks_changed();
                                                }
                                                if ui.add(egui::Button::new("Unlock").small()).clicked() {
                                                    actions.push(Action::Run(Op::Lfs(LfsOp::Unlock {
                                                        path: l.path.clone(),
                                                        force: false,
                                                    })));
                                                    tab.tools.locks_changed();
                                                }
                                            },
                                        );
                                    },
                                );
                            }
                        });
                }
            }
            ui.label(
                RichText::new("Lock a file: right-click it in Changes → Lock (LFS).")
                    .small()
                    .color(p.faint),
            );
        });
    if refresh {
        tab.tools.fetch_locks(false);
    }
    if track {
        tab.tools.show(ToolWindow::LfsTrack);
    }
    if help {
        tab.tools.lfs_help = true;
    }
    if !open {
        tab.tools.lfs_win = false;
    }
}

fn lfs_help_window(ctx: &egui::Context, tab: &mut RepoTab) {
    if !tab.tools.lfs_help {
        return;
    }
    let mut open = true;
    egui::Window::new("Install Git LFS")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, -40.0])
        .show(ctx, |ui| {
            let p = pal(ui);
            ui.label("Git LFS keeps big files (images, video, builds) outside the repository and downloads them when needed.");
            ui.add_space(6.0);
            for (os, cmd) in [
                ("macOS (Homebrew)", "brew install git-lfs"),
                ("Debian / Ubuntu", "sudo apt install git-lfs"),
                ("Fedora", "sudo dnf install git-lfs"),
                ("Windows", "winget install GitHub.GitLFS"),
            ] {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(os).color(p.subtext));
                    ui.label(RichText::new(cmd).monospace().color(p.text_strong));
                    if ui.small_button("⎘").on_hover_text("Copy").clicked() {
                        ui.ctx().copy_text(cmd.to_string());
                    }
                });
            }
            ui.add_space(4.0);
            ui.label(RichText::new("Then run once: git lfs install — and press Refresh (F5) here.").color(p.subtext));
            ui.add_space(6.0);
            if ui.link(lfs::SITE).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(lfs::SITE));
            }
        });
    if !open {
        tab.tools.lfs_help = false;
    }
}

fn sparse_window(ctx: &egui::Context, tab: &mut RepoTab, actions: &mut Vec<Action>, esc: bool) {
    let Some(f) = &mut tab.tools.sparse_win else {
        return;
    };
    let cur = tab.tools.snap.sparse.clone();
    let mut keep = true;
    window("Sparse checkout").show(ctx, |ui| {
        ui.set_min_width(440.0);
        let p = pal(ui);
        ui.label(if cur.enabled {
            RichText::new(if cur.cone {
                "On — only the folders below are checked out (plus the files in the root folder)."
            } else {
                "On, with custom patterns (non-cone mode). Applying switches to folders (cone mode)."
            })
            .color(p.teal)
        } else {
            RichText::new("Off — every file is checked out. Pick the folders you work on to keep the working copy small.")
                .color(p.subtext)
        });
        if cur.enabled && !cur.cone {
            egui::ScrollArea::vertical()
                .id_salt("sparse_patterns")
                .max_height(80.0)
                .show(ui, |ui| {
                    for pat in &cur.patterns {
                        ui.label(RichText::new(pat).monospace().small().color(p.faint));
                    }
                });
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Top-level folders").strong().color(p.text_strong));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("None").clicked() {
                    f.picked.clear();
                }
                if ui.small_button("All").clicked() {
                    f.picked = f.top.iter().cloned().collect();
                }
            });
        });
        if f.top.is_empty() {
            ui.label(RichText::new("No folders in the current commit").weak());
        }
        let row_h = 22.0;
        egui::ScrollArea::vertical()
            .id_salt("sparse_top")
            .max_height(220.0)
            .auto_shrink([false, true])
            .show_rows(ui, row_h, f.top.len(), |ui, range| {
                for d in &f.top[range] {
                    let mut on = f.picked.contains(d);
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), row_h),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            if ui.checkbox(&mut on, format!("🗀 {d}")).changed() {
                                if on {
                                    f.picked.insert(d.clone());
                                } else {
                                    f.picked.remove(d);
                                }
                            }
                        },
                    );
                }
            });
        ui.add_space(4.0);
        ui.label("Deeper folders (optional, one per line):");
        ui.add(
            egui::TextEdit::multiline(&mut f.extra)
                .hint_text("packages/web")
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        );
        let mut dirs: Vec<String> = f.picked.iter().cloned().collect();
        for d in sparse::split_dirs(&f.extra) {
            if !dirs.contains(&d) {
                dirs.push(d);
            }
        }
        ui.label(
            RichText::new(format!(
                "{} folder(s). With a partial clone, newly included files are downloaded.",
                dirs.len()
            ))
            .small()
            .color(p.faint),
        );
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let changed = !cur.enabled || !cur.cone || {
                let mut a = cur.dirs.clone();
                let mut b = dirs.clone();
                a.sort();
                b.sort();
                a != b
            };
            let apply = egui::Button::new(
                RichText::new(if cur.enabled { "Apply" } else { "Turn on" })
                    .strong()
                    .color(p.on_accent),
            )
            .fill(p.accent)
            .stroke(egui::Stroke::NONE)
            .min_size(egui::vec2(0.0, 28.0));
            if ui.add_enabled(changed, apply).clicked() {
                actions.push(Action::Run(Op::Sparse(SparseOp::Set(dirs.clone()))));
                keep = false;
            }
            if cur.enabled
                && ui
                    .add(egui::Button::new("Turn off…").min_size(egui::vec2(0.0, 28.0)))
                    .clicked()
            {
                actions.push(Action::Dialog(Dialog::Confirm {
                    title: "Turn off sparse checkout".into(),
                    text: "Check out every file of the repository again?\nWith a partial clone the missing files are downloaded first."
                        .into(),
                    op: Op::Sparse(SparseOp::Disable),
                    danger: false,
                }));
                keep = false;
            }
            if ui
                .add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, 28.0)))
                .clicked()
                || esc
            {
                keep = false;
            }
        });
    });
    if !keep {
        tab.tools.sparse_win = None;
    }
}

// ---------------------------------------------------------------------------
// Dev
// ---------------------------------------------------------------------------

/// Dev only (`FOXGIT_DEMO`): `submodules` · `subdiff[:path]` · `addsub` · `lfs[:help|track]` ·
/// `lfsdiff:<path>` · `sparse`.
#[cfg(debug_assertions)]
pub fn demo(tab: &mut RepoTab, k: &str, arg: &str) {
    tab.tools.snap = snapshot(&tab.path);
    tab.tools.gen += 1;
    match k {
        "submodules" => tab.view = View::History,
        "subdiff" => {
            tab.view = View::FileStatus;
            let path = if arg.is_empty() {
                tab.tools
                    .snap
                    .subs
                    .first()
                    .map(|s| s.path.clone())
                    .unwrap_or_default()
            } else {
                arg.to_string()
            };
            let target = if tab.status.staged.iter().any(|f| f.path == path) {
                DiffTarget::Staged { path }
            } else {
                DiffTarget::Unstaged { path }
            };
            tab.select_diff(target);
        }
        "addsub" => tab.tools.show(ToolWindow::AddSubmodule),
        "lfs" => match arg {
            "help" => tab.tools.lfs_help = true,
            "track" => tab.tools.show(ToolWindow::LfsTrack),
            _ => {
                tab.tools.locks.demo = true;
                tab.tools.locks.list = Some(Ok(vec![
                    lfs::Lock {
                        id: "1".into(),
                        path: "art/hero.psd".into(),
                        owner: lfs::Owner {
                            name: "jane".into(),
                        },
                        locked_at: "2026-12-01T09:30:00Z".into(),
                    },
                    lfs::Lock {
                        id: "2".into(),
                        path: "video/intro.mp4".into(),
                        owner: lfs::Owner { name: "sam".into() },
                        locked_at: "2026-12-07T16:02:00Z".into(),
                    },
                ]));
                tab.tools.lfs_win = true;
            }
        },
        "lfsdiff" => {
            tab.view = View::History;
            if let Some(oid) = tab.repo.repo.head().ok().and_then(|h| h.target()) {
                tab.select_commit(oid);
                if !arg.is_empty() {
                    tab.select_diff(DiffTarget::Commit {
                        oid,
                        path: arg.to_string(),
                    });
                }
            }
        }
        "sparse" => tab.tools.show(ToolWindow::Sparse),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn snapshot_of_a_repo_with_submodules() {
        let (_t, _sub, sup) = crate::submodule::tests::fixture();
        let s = snapshot(&sup);
        assert_eq!(s.subs.len(), 1);
        assert!(!s.shallow && !s.sparse.enabled && !s.lfs.used());
        // a fresh background refresh arrives through poll
        let mut tools = TabTools::default();
        tools.refresh(&sup);
        let ctx = egui::Context::default();
        let start = Instant::now();
        while tools.snap.subs.is_empty() && start.elapsed() < Duration::from_secs(20) {
            tools.poll(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(tools.snap.subs.len(), 1);
        assert_eq!(tools.generation(), 1);
        assert!(tools.submodule("libs/ui").is_some());
        assert_eq!(
            tools.apply(ToolAction::OpenRepo(sup.join("libs/ui"))),
            Some(sup.join("libs/ui"))
        );
        assert_eq!(
            tools.apply(ToolAction::Show(ToolWindow::AddSubmodule)),
            None
        );
        assert!(tools.add_sub.is_some());
    }

    #[test]
    fn palette_commands() {
        let c = PaletteCmd::Run(Op::Sparse(SparseOp::Unshallow));
        assert!(matches!(
            c.into_action(),
            Action::Run(Op::Sparse(SparseOp::Unshallow))
        ));
        let c = PaletteCmd::Open(PathBuf::from("/x"));
        assert!(matches!(
            c.into_action(),
            Action::Tool(ToolAction::OpenRepo(p)) if p == Path::new("/x")
        ));
    }
}
