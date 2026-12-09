//! Git submodules.
//!
//! * Reading: the list of submodules and their state comes from libgit2 (`list`, on the
//!   background thread of `repotools::TabTools`), the commits between two recorded commits from
//!   the submodule's own repository (`summarize`).
//! * Writing: `SubOp` (wrapped by `Op::Submodule`) runs `git submodule …` / `git rm`.
//! * UI: the SUBMODULES sidebar section, the "N submodules not initialized" hint and the
//!   panel shown instead of a raw diff for a submodule pointer change.

use crate::app::{Action, Dialog, RepoTab, View};
use crate::git::{run_git, CmdOutput, DiffLine, DiffTarget, LineKind, Op};
use crate::repotools::{ToolAction, ToolWindow};
use crate::theme::{self, pal};
use eframe::egui;
use egui::RichText;
use git2::{Oid, Repository, SubmoduleIgnore, SubmoduleStatus};
use std::path::{Component, Path, PathBuf};

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubState {
    /// Checked out at the commit the repository records.
    InSync,
    /// Another commit is checked out than the recorded one.
    NewCommits,
    /// Listed but never cloned / checked out (`git submodule update --init` needed).
    NotInitialized,
    /// Its working tree has uncommitted or untracked files.
    Dirty,
    /// Recorded, but its folder is gone (or only left in `.gitmodules`).
    Missing,
    /// A pointer change is staged (the recorded commit changes with the next commit).
    Staged,
    /// Newly added (staged, not committed yet).
    Added,
    /// Removal staged.
    Removed,
}

impl SubState {
    pub fn label(self) -> &'static str {
        match self {
            SubState::InSync => "in sync",
            SubState::NewCommits => "new commits checked out",
            SubState::NotInitialized => "not initialized",
            SubState::Dirty => "uncommitted changes inside",
            SubState::Missing => "missing",
            SubState::Staged => "new commit staged",
            SubState::Added => "added (not committed yet)",
            SubState::Removed => "removal staged",
        }
    }

    /// Small glyph for the sidebar.
    pub fn glyph(self) -> &'static str {
        match self {
            SubState::InSync => "✔",
            SubState::NewCommits => "↑",
            SubState::NotInitialized => "○",
            SubState::Dirty => "●",
            SubState::Missing => "✖",
            SubState::Staged => "✚",
            SubState::Added => "✚",
            SubState::Removed => "−",
        }
    }

    pub fn color(self, p: &theme::Palette) -> egui::Color32 {
        match self {
            SubState::InSync => p.green,
            SubState::NewCommits | SubState::Staged => p.yellow,
            SubState::NotInitialized => p.faint,
            SubState::Dirty => p.orange,
            SubState::Missing | SubState::Removed => p.red,
            SubState::Added => p.green,
        }
    }
}

/// One submodule of a repository.
#[derive(Clone, Debug)]
pub struct SubInfo {
    pub name: String,
    /// Path relative to the repository root, `/`-separated.
    pub path: String,
    pub url: String,
    /// Branch configured in `.gitmodules` (used by Update from remote).
    pub branch: Option<String>,
    /// The commit the repository records (index, else HEAD).
    pub recorded: Option<Oid>,
    /// The commit checked out in the submodule's folder.
    pub checked_out: Option<Oid>,
    /// The branch checked out inside the submodule (None = detached HEAD, the usual case).
    pub head_branch: Option<String>,
    pub state: SubState,
    /// Uncommitted or untracked files inside (also when `state` says something else).
    pub dirty: bool,
}

impl SubInfo {
    /// The folder exists and holds a repository FoxLayers can open.
    pub fn initialized(&self) -> bool {
        !matches!(
            self.state,
            SubState::NotInitialized | SubState::Missing | SubState::Removed
        )
    }

    /// Multi-line description for tooltips.
    pub fn describe(&self) -> String {
        let mut s = format!("{}\n{}", self.path, self.state.label());
        if self.dirty && self.state != SubState::Dirty {
            s.push_str(", uncommitted changes inside");
        }
        if !self.url.is_empty() {
            s.push_str(&format!("\nURL: {}", self.url));
        }
        let short = |o: Option<Oid>| o.map(short).unwrap_or_else(|| "—".into());
        s.push_str(&format!("\nRecorded: {}", short(self.recorded)));
        if self.initialized() {
            s.push_str(&format!("\nChecked out: {}", short(self.checked_out)));
        }
        match (&self.head_branch, &self.branch) {
            (Some(b), _) => s.push_str(&format!("\nOn branch {b}")),
            (None, Some(b)) => s.push_str(&format!("\nTracks branch {b} (Update from remote)")),
            _ => {}
        }
        if self.name != self.path {
            s.push_str(&format!("\nName: {}", self.name));
        }
        s
    }
}

pub fn short(o: Oid) -> String {
    o.to_string()[..7].to_string()
}

/// The state shown for libgit2's status flags: (state, dirty inside).
pub fn classify(st: SubmoduleStatus) -> (SubState, bool) {
    let dirty = st.intersects(
        SubmoduleStatus::WD_INDEX_MODIFIED
            | SubmoduleStatus::WD_WD_MODIFIED
            | SubmoduleStatus::WD_UNTRACKED,
    );
    let state = if st.contains(SubmoduleStatus::INDEX_DELETED) {
        SubState::Removed
    } else if st.contains(SubmoduleStatus::WD_UNINITIALIZED) {
        SubState::NotInitialized
    } else if st.contains(SubmoduleStatus::WD_DELETED)
        || !st.intersects(SubmoduleStatus::IN_INDEX | SubmoduleStatus::IN_HEAD)
        || !st.contains(SubmoduleStatus::IN_WD)
    {
        SubState::Missing
    } else if st.contains(SubmoduleStatus::WD_MODIFIED) {
        SubState::NewCommits
    } else if st.contains(SubmoduleStatus::INDEX_ADDED) {
        SubState::Added
    } else if dirty {
        SubState::Dirty
    } else if st.contains(SubmoduleStatus::INDEX_MODIFIED) {
        SubState::Staged
    } else {
        SubState::InSync
    };
    (state, dirty)
}

/// All submodules of `repo`, sorted by path. Opens each checked-out submodule (status, HEAD),
/// so call it off the UI thread.
pub fn list(repo: &Repository) -> Vec<SubInfo> {
    let Ok(subs) = repo.submodules() else {
        return Vec::new();
    };
    let workdir = repo.workdir().map(Path::to_path_buf).unwrap_or_default();
    let mut out: Vec<SubInfo> = subs
        .iter()
        .map(|s| {
            let name = s
                .name()
                .map(String::from)
                .unwrap_or_else(|_| String::from_utf8_lossy(s.name_bytes()).to_string());
            let path = s.path().to_string_lossy().replace('\\', "/");
            let st = repo
                .submodule_status(&name, SubmoduleIgnore::Unspecified)
                .unwrap_or(SubmoduleStatus::empty());
            let (state, dirty) = classify(st);
            let sub_repo = Repository::open(workdir.join(&path)).ok().filter(|r| {
                // an empty folder inside the parent would "open" the parent itself
                r.workdir()
                    .is_some_and(|w| same_dir(w, &workdir.join(&path)))
            });
            let (checked_out, head_branch) = match &sub_repo {
                Some(r) => match r.head() {
                    Ok(h) => (
                        h.target(),
                        (!r.head_detached().unwrap_or(true))
                            .then(|| h.shorthand().ok().map(String::from))
                            .flatten(),
                    ),
                    Err(_) => (None, None),
                },
                None => (None, None),
            };
            SubInfo {
                name,
                path,
                url: s.url().ok().flatten().unwrap_or("").to_string(),
                branch: s.branch().ok().flatten().map(String::from),
                recorded: s.index_id().or(s.head_id()),
                checked_out: checked_out.or_else(|| s.workdir_id()),
                head_branch,
                state,
                dirty,
            }
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

// ---------------------------------------------------------------------------
// Write operations
// ---------------------------------------------------------------------------

/// A submodule command (run through `Op::Submodule` on the job queue).
#[derive(Debug, Clone, PartialEq)]
pub enum SubOp {
    /// `git submodule update` for `paths` (all when empty).
    Update {
        paths: Vec<String>,
        /// `--init`: clone the ones never initialized.
        init: bool,
        /// `--remote`: the newest commit of the tracked branch instead of the recorded one.
        remote: bool,
        recursive: bool,
    },
    /// Copy the URLs from `.gitmodules` into the local config (all when empty).
    Sync(Vec<String>),
    Add {
        url: String,
        path: String,
        branch: Option<String>,
    },
    /// Change the URL in `.gitmodules` and the local config.
    SetUrl { path: String, url: String },
    /// `deinit -f`, `git rm`, then delete `.git/modules/<name>`.
    Remove { name: String, path: String },
}

/// `-c` options in front of every submodule / clone command. Tests clone local `file://`
/// submodules, which git refuses by default since 2.38.1 (CVE-2022-39253); the app keeps that
/// protection.
pub fn test_prefix() -> Vec<String> {
    if cfg!(test) {
        vec!["-c".into(), "protocol.file.allow=always".into()]
    } else {
        Vec::new()
    }
}

impl SubOp {
    pub fn title(&self) -> String {
        let what = |paths: &[String]| match paths {
            [] => "all submodules".to_string(),
            [p] => p.clone(),
            v => format!("{} submodules", v.len()),
        };
        match self {
            SubOp::Update {
                paths,
                init,
                remote,
                ..
            } => {
                if *remote {
                    format!("Update {} from remote", what(paths))
                } else if *init {
                    format!("Initialize & update {}", what(paths))
                } else {
                    format!("Update {}", what(paths))
                }
            }
            SubOp::Sync(paths) => format!("Sync URL of {}", what(paths)),
            SubOp::Add { path, .. } => format!("Add submodule {path}"),
            SubOp::SetUrl { path, .. } => format!("Change URL of submodule {path}"),
            SubOp::Remove { path, .. } => format!("Remove submodule {path}"),
        }
    }

    /// The git commands, in order.
    pub fn steps(&self) -> Vec<Vec<String>> {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let pre = test_prefix();
        let with = |mut base: Vec<String>, rest: &[String]| {
            let mut v = pre.clone();
            v.append(&mut base);
            v.push("--".into());
            v.extend(rest.iter().cloned());
            v
        };
        match self {
            SubOp::Update {
                paths,
                init,
                remote,
                recursive,
            } => {
                let mut c = s(&["submodule", "update"]);
                if *init {
                    c.push("--init".into());
                }
                if *recursive {
                    c.push("--recursive".into());
                }
                if *remote {
                    c.push("--remote".into());
                }
                vec![with(c, paths)]
            }
            SubOp::Sync(paths) => vec![with(s(&["submodule", "sync", "--recursive"]), paths)],
            SubOp::Add { url, path, branch } => {
                let mut c = s(&["submodule", "add"]);
                if let Some(b) = branch.as_ref().filter(|b| !b.trim().is_empty()) {
                    c.push("-b".into());
                    c.push(b.trim().into());
                }
                let mut rest = vec![url.clone()];
                if !path.trim().is_empty() {
                    rest.push(path.trim().into());
                }
                vec![with(c, &rest)]
            }
            SubOp::SetUrl { path, url } => vec![
                with(s(&["submodule", "set-url"]), &[path.clone(), url.clone()]),
                with(s(&["submodule", "sync"]), std::slice::from_ref(path)),
            ],
            SubOp::Remove { path, .. } => vec![
                with(
                    s(&["submodule", "deinit", "-f"]),
                    std::slice::from_ref(path),
                ),
                with(s(&["rm", "-f"]), std::slice::from_ref(path)),
            ],
        }
    }

    pub fn run(&self, dir: &Path) -> CmdOutput {
        let mut out = run_steps(dir, &self.steps());
        if let (true, SubOp::Remove { name, .. }) = (out.ok, self) {
            // what `git rm` leaves behind: the submodule's own repository
            match modules_dir(dir, name) {
                Ok(Some(m)) => {
                    out.text.push_str(&format!("\n$ rm -rf {}", m.display()));
                    if let Err(e) = std::fs::remove_dir_all(&m) {
                        out.text.push_str(&format!("\n{e}"));
                        out.ok = false;
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    out.text.push_str(&format!("\n{e}"));
                    out.ok = false;
                }
            }
        }
        if !out.ok && out.text.contains("transport 'file' not allowed") {
            out.text.push_str(
                "\n\nGit refuses to clone submodules from a local folder by default (security fix \
                 for CVE-2022-39253). If you trust it, run once in a terminal:\n  git config \
                 --global protocol.file.allow always",
            );
        }
        out
    }
}

/// Run git commands one after the other, logging them like `Op::run`; stops at the first
/// failure.
pub fn run_steps(dir: &Path, steps: &[Vec<String>]) -> CmdOutput {
    let mut log = String::new();
    for args in steps {
        log.push_str(&format!("$ git {}\n", args.join(" ")));
        let out = run_git(dir, args, None);
        if !out.text.is_empty() {
            log.push_str(&out.text);
            log.push('\n');
        }
        if !out.ok {
            return CmdOutput {
                ok: false,
                text: log.trim_end().to_string(),
            };
        }
    }
    CmdOutput {
        ok: true,
        text: log.trim_end().to_string(),
    }
}

/// `.git/modules/<name>` of the repository at `dir`, if it exists. Refuses names that would
/// leave that folder.
fn modules_dir(dir: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    let rel = Path::new(name);
    if name.is_empty() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(format!(
            "Not removing .git/modules for the odd name {name:?}"
        ));
    }
    let repo = Repository::open(dir).map_err(|e| e.to_string())?;
    let m = repo.commondir().join("modules").join(rel);
    Ok(m.is_dir().then_some(m))
}

/// A default folder for a submodule from its URL (`…/ui-kit.git` → `ui-kit`).
pub fn path_from_url(url: &str) -> String {
    let u = url.trim().trim_end_matches('/');
    let last = u.rsplit(['/', ':', '\\']).next().unwrap_or(u);
    last.trim_end_matches(".git").to_string()
}

// ---------------------------------------------------------------------------
// Pointer diffs
// ---------------------------------------------------------------------------

/// A submodule pointer change, from libgit2's `Subproject commit <sha>[-dirty]` diff lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gitlink {
    pub old: Option<Oid>,
    pub new: Option<Oid>,
    /// The working-tree side has uncommitted changes inside.
    pub dirty: bool,
}

/// Recognise a submodule diff: only `Subproject commit` lines (besides the hunk header).
pub fn parse_gitlink_diff(lines: &[DiffLine]) -> Option<Gitlink> {
    if lines.is_empty() || lines.len() > 6 {
        return None;
    }
    let mut g = Gitlink {
        old: None,
        new: None,
        dirty: false,
    };
    let mut any = false;
    for l in lines {
        if matches!(l.kind, LineKind::Hunk | LineKind::Meta) {
            continue;
        }
        let rest = l.text.strip_prefix("Subproject commit ")?;
        let (sha, dirty) = match rest.strip_suffix("-dirty") {
            Some(s) => (s, true),
            None => (rest, false),
        };
        let oid = Oid::from_str(sha.trim()).ok()?;
        any = true;
        match l.kind {
            LineKind::Removed => g.old = Some(oid),
            LineKind::Added => {
                g.new = Some(oid);
                g.dirty |= dirty;
            }
            _ => {
                g.old = Some(oid);
                g.new = Some(oid);
                g.dirty |= dirty;
            }
        }
    }
    any.then_some(g)
}

/// What a pointer change brings: commits between the two recorded commits.
#[derive(Clone, Debug)]
pub struct SubDiff {
    pub link: Gitlink,
    pub path: String,
    /// The submodule's repository is there (checked out).
    pub initialized: bool,
    /// Commits `new` has that `old` doesn't (newest first): (short sha, subject).
    pub added: Vec<(String, String)>,
    /// Commits `old` has that `new` doesn't (the pointer moved back or sideways).
    pub removed: Vec<(String, String)>,
    /// More commits than listed.
    pub more: bool,
    /// Why the commits can't be shown.
    pub missing: Option<String>,
}

const MAX_LISTED: usize = 60;

/// Look the commits up in the submodule's repository (the checked-out folder, else its copy in
/// `.git/modules/<name>`).
pub fn summarize(repo_dir: &Path, path: &str, link: Gitlink) -> SubDiff {
    let mut d = SubDiff {
        link,
        path: path.to_string(),
        initialized: false,
        added: Vec::new(),
        removed: Vec::new(),
        more: false,
        missing: None,
    };
    let folder = repo_dir.join(path);
    let sub = Repository::open(&folder)
        .ok()
        .filter(|r| r.workdir().is_some_and(|w| same_dir(w, &folder)));
    d.initialized = sub.is_some();
    let sub = sub.or_else(|| {
        // not checked out: maybe its repository is still in .git/modules
        let parent = Repository::open(repo_dir).ok()?;
        let name = parent
            .submodules()
            .ok()?
            .iter()
            .find(|s| s.path().to_string_lossy().replace('\\', "/") == path)
            .and_then(|s| s.name().ok().map(String::from))?;
        Repository::open(parent.commondir().join("modules").join(name)).ok()
    });
    let Some(sub) = sub else {
        d.missing =
            Some("Commits not available — the submodule isn't checked out. Run Update.".into());
        return d;
    };
    let have = |o: Option<Oid>| o.is_none_or(|o| sub.find_commit(o).is_ok());
    if !have(link.old) || !have(link.new) {
        d.missing = Some(
            "Commits not available in the submodule's copy — run Update (or Update from remote) to fetch them."
                .into(),
        );
        return d;
    }
    let walk = |from: Oid, hide: Option<Oid>, more: &mut bool| -> Vec<(String, String)> {
        let mut out = Vec::new();
        let Ok(mut w) = sub.revwalk() else {
            return out;
        };
        let _ = w.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME);
        if w.push(from).is_err() {
            return out;
        }
        if let Some(h) = hide {
            let _ = w.hide(h);
        }
        for oid in w.flatten() {
            if out.len() >= MAX_LISTED {
                *more = true;
                break;
            }
            if let Ok(c) = sub.find_commit(oid) {
                out.push((
                    short(oid),
                    c.summary().ok().flatten().unwrap_or("").to_string(),
                ));
            }
        }
        out
    };
    match (link.old, link.new) {
        (Some(o), Some(n)) if o != n => {
            d.added = walk(n, Some(o), &mut d.more);
            d.removed = walk(o, Some(n), &mut d.more);
        }
        // added submodule: just its newest commits
        (None, Some(n)) => d.added = walk(n, None, &mut d.more),
        _ => {}
    }
    d
}

// ---------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------

/// Show the submodule panel instead of the diff body when the selected change is a submodule
/// pointer. Returns true when it did.
pub fn diff_panel(ui: &mut egui::Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) -> bool {
    let Some(Ok(diff)) = &tab.diff else {
        return false;
    };
    let Some(link) = parse_gitlink_diff(&diff.lines) else {
        return false;
    };
    let Some(target) = tab.diff_target.clone() else {
        return false;
    };
    let path = match &target {
        DiffTarget::Commit { path, .. }
        | DiffTarget::Staged { path }
        | DiffTarget::Unstaged { path } => path.clone(),
    };
    // libgit2 lookups once per pointer change (and refresh), not every frame
    let key = egui::Id::unique((
        "subdiff",
        tab.path.display().to_string(),
        path.clone(),
        link.old.map(|o| o.to_string()),
        link.new.map(|o| o.to_string()),
        tab.tools.generation(),
    ));
    let d = match ui.data(|m| m.get_temp::<std::sync::Arc<SubDiff>>(key)) {
        Some(d) => d,
        None => {
            let d = std::sync::Arc::new(summarize(&tab.path, &path, link));
            ui.data_mut(|m| m.insert_temp(key, d.clone()));
            d
        }
    };
    ui.separator();
    sub_diff_ui(ui, tab, &target, &d, actions);
    true
}

fn sub_diff_ui(
    ui: &mut egui::Ui,
    tab: &RepoTab,
    target: &DiffTarget,
    d: &SubDiff,
    actions: &mut Vec<Action>,
) {
    let p = pal(ui);
    let info = tab.tools.submodule(&d.path).cloned();
    egui::ScrollArea::vertical()
        .id_salt(("subdiff_scroll", &d.path))
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.add_space(8.0);
            egui::Frame::new()
                .fill(p.raised)
                .stroke(egui::Stroke::new(1.0, p.border))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("🗃").size(18.0).color(p.blue));
                        ui.label(
                            RichText::new(format!("Submodule {}", d.path))
                                .strong()
                                .size(15.0)
                                .color(p.text_strong),
                        );
                    });
                    ui.add_space(4.0);
                    let sha = |o: Option<Oid>| o.map(short).unwrap_or_else(|| "—".into());
                    ui.horizontal_wrapped(|ui| {
                        match (d.link.old, d.link.new) {
                            (None, Some(_)) => {
                                ui.label(RichText::new("added at").color(p.subtext));
                                ui.label(RichText::new(sha(d.link.new)).monospace().color(p.green));
                            }
                            (Some(_), None) => {
                                ui.label(RichText::new("removed (was at").color(p.subtext));
                                ui.label(RichText::new(sha(d.link.old)).monospace().color(p.red));
                                ui.label(RichText::new(")").color(p.subtext));
                            }
                            _ => {
                                ui.label(RichText::new(sha(d.link.old)).monospace().color(p.red));
                                ui.label(RichText::new("→").color(p.subtext));
                                ui.label(RichText::new(sha(d.link.new)).monospace().color(p.green));
                            }
                        }
                        let n = d.added.len();
                        let m = d.removed.len();
                        let plus = if d.more { "+" } else { "" };
                        let summary = match (n, m) {
                            (0, 0) if d.link.old == d.link.new => String::new(),
                            (0, 0) => String::new(),
                            (n, 0) => format!("{n}{plus} new commit(s)"),
                            (0, m) => format!("moved back {m}{plus} commit(s)"),
                            (n, m) => format!("{n}{plus} new, {m} dropped (another line of history)"),
                        };
                        if !summary.is_empty() {
                            ui.label(RichText::new(format!("· {summary}")).color(p.subtext));
                        }
                    });
                    let note = match target {
                        DiffTarget::Unstaged { .. } if d.link.old != d.link.new => Some(
                            "The submodule has another commit checked out than this repository records. \
                             Stage it to record the new commit, or Update to go back to the recorded one.",
                        ),
                        DiffTarget::Staged { .. } => {
                            Some("Commit to record this submodule commit in the repository.")
                        }
                        _ => None,
                    };
                    if let Some(n) = note {
                        ui.add_space(2.0);
                        ui.label(RichText::new(n).small().color(p.faint));
                    }
                    if d.link.dirty {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "● The submodule has uncommitted changes — open it to commit (or discard) them there.",
                            )
                            .color(p.orange),
                        );
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let folder = tab.path.join(&d.path);
                        if ui
                            .add_enabled(d.initialized, egui::Button::new("Open submodule"))
                            .on_hover_text("Open the submodule as a FoxLayers tab")
                            .on_disabled_hover_text("Not checked out — Update first")
                            .clicked()
                        {
                            actions.push(Action::Tool(ToolAction::OpenRepo(folder)));
                        }
                        let update = Op::Submodule(SubOp::Update {
                            paths: vec![d.path.clone()],
                            init: true,
                            remote: false,
                            recursive: true,
                        });
                        let moves_back = matches!(target, DiffTarget::Unstaged { .. })
                            && d.link.old != d.link.new;
                        if ui
                            .button("Update")
                            .on_hover_text(
                                "git submodule update --init --recursive: check out the commit this repository records",
                            )
                            .clicked()
                        {
                            if moves_back {
                                actions.push(Action::Dialog(Dialog::Confirm {
                                    title: "Update submodule".into(),
                                    text: format!(
                                        "Check out the recorded commit {} in {}?\nIts HEAD moves away from {}; those commits stay in the submodule (branches / reflog).",
                                        sha(d.link.old),
                                        d.path,
                                        sha(d.link.new)
                                    ),
                                    op: update,
                                    danger: false,
                                }));
                            } else {
                                actions.push(Action::Run(update));
                            }
                        }
                        if let Some(i) = &info {
                            ui.label(RichText::new(i.state.label()).small().color(i.state.color(p)));
                        }
                    });
                });
            ui.add_space(10.0);
            if let Some(m) = &d.missing {
                ui.label(RichText::new(m).color(p.yellow));
                return;
            }
            let list = |ui: &mut egui::Ui, title: &str, rows: &[(String, String)], color| {
                if rows.is_empty() {
                    return;
                }
                ui.label(RichText::new(title).strong().color(p.text_strong));
                ui.add_space(2.0);
                for (sha, subject) in rows {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(sha).monospace().color(color));
                        ui.label(RichText::new(subject).color(p.text));
                    });
                }
                if d.more {
                    ui.label(RichText::new("… and more").weak());
                }
                ui.add_space(8.0);
            };
            list(ui, "New commits", &d.added, p.green);
            list(ui, "Dropped commits", &d.removed, p.red);
            if d.added.is_empty() && d.removed.is_empty() && d.link.old == d.link.new {
                ui.label(RichText::new("Same commit — only the submodule's working tree changed.").weak());
            }
        });
}

/// SUBMODULES section of the sidebar.
pub fn sidebar_section(ui: &mut egui::Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    use crate::views::{section, side_row, SideRow};
    let subs = tab.tools.snap.subs.clone();
    // none: Add submodule… lives in the ☰ Repository menu
    if subs.is_empty() || !section(ui, "box", "Submodules", &subs.len().to_string(), false) {
        return;
    }
    let p = pal(ui);
    for s in &subs {
        let mut row = SideRow::new(ui, "🗃", &s.path);
        row.icon_color = s.state.color(p);
        if let Some(b) = &s.head_branch {
            row.chips.push((format!("{} {b}", theme::BRANCH), p.faint));
        }
        if let Some(o) = s.checked_out.or(s.recorded) {
            row.chips.push((short(o), p.faint));
        }
        let glyph = if s.dirty && s.state == SubState::InSync {
            SubState::Dirty
        } else {
            s.state
        };
        row.chips.push((glyph.glyph().to_string(), glyph.color(p)));
        if !s.initialized() {
            row.label_color = p.subtext;
        }
        let r = side_row(ui, row).on_hover_text(format!(
            "{}\n\nDouble-click to open · right-click for actions",
            s.describe()
        ));
        if r.double_clicked() && s.initialized() {
            actions.push(Action::Tool(ToolAction::OpenRepo(tab.path.join(&s.path))));
        }
        r.context_menu(|ui| sub_menu(ui, tab, s, actions));
    }
    let uninit = subs.iter().filter(|s| !s.initialized()).count();
    if uninit > 0 {
        let mut row = SideRow::new(ui, "⟳", "Initialize & update all");
        row.tree = true;
        row.icon_color = p.accent_hover;
        row.label_color = p.subtext;
        if side_row(ui, row)
            .on_hover_text("git submodule update --init --recursive")
            .clicked()
        {
            actions.push(Action::Run(Op::Submodule(SubOp::Update {
                paths: Vec::new(),
                init: true,
                remote: false,
                recursive: true,
            })));
        }
    }
    let mut row = SideRow::new(ui, "✚", "Add submodule…");
    row.tree = true;
    row.icon_color = p.accent_hover;
    row.label_color = p.subtext;
    if side_row(ui, row)
        .on_hover_text("Add another repository inside this one (git submodule add)")
        .clicked()
    {
        actions.push(Action::Tool(ToolAction::Show(ToolWindow::AddSubmodule)));
    }
}

/// Right-click menu of a submodule row.
fn sub_menu(ui: &mut egui::Ui, tab: &RepoTab, s: &SubInfo, actions: &mut Vec<Action>) {
    let folder = tab.path.join(&s.path);
    let paths = vec![s.path.clone()];
    let ready = s.initialized();
    if ui
        .add_enabled(ready, egui::Button::new("Open as tab"))
        .clicked()
    {
        actions.push(Action::Tool(ToolAction::OpenRepo(folder.clone())));
        ui.close();
    }
    let editor = crate::desktop::editor()
        .map(|e| format!("Open in {}", e.0))
        .unwrap_or_else(|| "Open in editor".into());
    if ui
        .add_enabled(folder.is_dir(), egui::Button::new(editor))
        .clicked()
    {
        if let Err(e) = crate::desktop::open_in_editor(&folder, None, None) {
            actions.push(Action::Notify(e, false));
        }
        ui.close();
    }
    if ui
        .add_enabled(folder.is_dir(), egui::Button::new("Reveal in file manager"))
        .clicked()
    {
        crate::tabs::reveal_in_file_manager(&folder);
        ui.close();
    }
    ui.separator();
    let update = |init: bool, remote: bool| {
        Op::Submodule(SubOp::Update {
            paths: paths.clone(),
            init,
            remote,
            recursive: true,
        })
    };
    if !ready {
        if ui.button("Initialize & update").clicked() {
            actions.push(Action::Run(update(true, false)));
            ui.close();
        }
    } else if ui
        .button("Update to recorded commit")
        .on_hover_text("git submodule update --init --recursive")
        .clicked()
    {
        let op = update(true, false);
        if s.state == SubState::NewCommits {
            actions.push(Action::Dialog(Dialog::Confirm {
                title: "Update submodule".into(),
                text: format!(
                    "Check out the recorded commit {} in {}?\nIts HEAD moves away from {}; those commits stay in the submodule (branches / reflog).",
                    s.recorded.map(short).unwrap_or_default(),
                    s.path,
                    s.checked_out.map(short).unwrap_or_default()
                ),
                op,
                danger: false,
            }));
        } else {
            actions.push(Action::Run(op));
        }
        ui.close();
    }
    if ui
        .button("Update from remote")
        .on_hover_text(match &s.branch {
            Some(b) => format!("Fetch and check out the newest commit of {b} (git submodule update --remote)"),
            None => "Fetch and check out the newest commit of the remote's default branch (git submodule update --remote)".into(),
        })
        .clicked()
    {
        actions.push(Action::Run(update(true, true)));
        ui.close();
    }
    if ui
        .button("Sync URL")
        .on_hover_text(
            "Copy the URL from .gitmodules into this clone's config (git submodule sync)",
        )
        .clicked()
    {
        actions.push(Action::Run(Op::Submodule(SubOp::Sync(paths.clone()))));
        ui.close();
    }
    if ui.button("Change URL…").clicked() {
        actions.push(Action::Tool(ToolAction::Show(ToolWindow::SubmoduleUrl {
            path: s.path.clone(),
            url: s.url.clone(),
        })));
        ui.close();
    }
    ui.separator();
    if ui.button("Copy path").clicked() {
        ui.ctx().copy_text(s.path.clone());
        ui.close();
    }
    if ui
        .add_enabled(!s.url.is_empty(), egui::Button::new("Copy URL"))
        .clicked()
    {
        ui.ctx().copy_text(s.url.clone());
        ui.close();
    }
    ui.separator();
    if ui.button("Remove submodule…").clicked() {
        actions.push(Action::Dialog(remove_dialog(s)));
        ui.close();
    }
}

pub fn remove_dialog(s: &SubInfo) -> Dialog {
    Dialog::Confirm {
        title: "Remove submodule".into(),
        text: format!(
            "Remove the submodule {}?\n\n\
             • git submodule deinit -f — its folder is emptied (uncommitted work inside is lost)\n\
             • git rm — the entry leaves .gitmodules and the index (staged; commit to finish)\n\
             • .git/modules/{} — its local copy of the repository is deleted",
            s.path, s.name
        ),
        op: Op::Submodule(SubOp::Remove {
            name: s.name.clone(),
            path: s.path.clone(),
        }),
        danger: true,
    }
}

/// "N submodules not initialized — Initialize" above History / Changes; dismissible (per
/// repository, remembered).
pub fn hint_bar(ui: &mut egui::Ui, tab: &RepoTab, actions: &mut Vec<Action>) {
    if !matches!(tab.view, View::History | View::FileStatus) {
        return;
    }
    let n = tab
        .tools
        .snap
        .subs
        .iter()
        .filter(|s| s.state == SubState::NotInitialized)
        .count();
    if n == 0 {
        return;
    }
    let id = egui::Id::unique(("submodule_hint_dismissed", tab.path.display().to_string()));
    if ui.ctx().data_mut(|d| *d.get_persisted_mut_or(id, false)) {
        return;
    }
    let p = pal(ui);
    egui::Panel::top(egui::Id::unique(("submodule_hint", tab.id)))
        .resizable(false)
        .frame(
            egui::Frame::new()
                .fill(p.base.lerp_to_gamma(p.blue, 0.12))
                .inner_margin(egui::Margin::symmetric(12, 6)),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("🗃").color(p.blue));
                ui.label(
                    RichText::new(if n == 1 {
                        "1 submodule is not initialized".to_string()
                    } else {
                        format!("{n} submodules are not initialized")
                    })
                    .color(p.text),
                );
                ui.label(
                    RichText::new("— their folders are empty until you initialize them")
                        .small()
                        .color(p.faint),
                );
                if ui
                    .button("Initialize")
                    .on_hover_text("git submodule update --init --recursive")
                    .clicked()
                {
                    actions.push(Action::Run(Op::Submodule(SubOp::Update {
                        paths: Vec::new(),
                        init: true,
                        remote: false,
                        recursive: true,
                    })));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button("✖")
                        .on_hover_text("Don't show again for this repository")
                        .clicked()
                    {
                        ui.ctx().data_mut(|d| d.insert_persisted(id, true));
                    }
                });
            });
        });
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::fs;

    pub fn git(dir: &Path, args: &[&str]) -> String {
        let mut a: Vec<String> = test_prefix();
        a.extend(args.iter().map(|s| s.to_string()));
        let out = run_git(dir, &a, None);
        assert!(out.ok, "git {args:?} failed: {}", out.text);
        out.text
    }

    pub fn init(d: &Path) {
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.name", "Tester"]);
        git(d, &["config", "user.email", "t@example.com"]);
        git(d, &["config", "commit.gpgsign", "false"]);
    }

    pub fn commit(d: &Path, file: &str, text: &str, msg: &str) {
        if let Some(parent) = Path::new(file).parent() {
            fs::create_dir_all(d.join(parent)).unwrap();
        }
        fs::write(d.join(file), text).unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", msg]);
    }

    pub fn url(p: &Path) -> String {
        format!("file://{}", p.display())
    }

    /// (temp root, sub repo, super repo): `super` has `libs/ui` → `sub` at its 2nd commit.
    pub fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let sub = t.path().join("ui-kit");
        let sup = t.path().join("app");
        fs::create_dir_all(&sub).unwrap();
        fs::create_dir_all(&sup).unwrap();
        init(&sub);
        commit(&sub, "button.txt", "button\n", "first button");
        commit(&sub, "button.txt", "button v2\n", "Better button");
        init(&sup);
        commit(&sup, "README.md", "app\n", "init");
        git(&sup, &["submodule", "add", "-q", &url(&sub), "libs/ui"]);
        git(&sup, &["commit", "-q", "-m", "add ui kit"]);
        (t, sub, sup)
    }

    fn one(dir: &Path) -> SubInfo {
        let repo = Repository::open(dir).unwrap();
        let mut l = list(&repo);
        assert_eq!(l.len(), 1, "{l:?}");
        l.remove(0)
    }

    #[test]
    fn classify_flags() {
        use SubmoduleStatus as S;
        let base = S::IN_HEAD | S::IN_INDEX | S::IN_CONFIG | S::IN_WD;
        assert_eq!(classify(base), (SubState::InSync, false));
        assert_eq!(classify(base | S::WD_MODIFIED).0, SubState::NewCommits);
        assert_eq!(classify(base | S::WD_UNTRACKED), (SubState::Dirty, true));
        assert_eq!(
            classify(base | S::WD_MODIFIED | S::WD_WD_MODIFIED),
            (SubState::NewCommits, true)
        );
        assert_eq!(
            classify(S::IN_HEAD | S::IN_INDEX | S::IN_CONFIG | S::WD_UNINITIALIZED).0,
            SubState::NotInitialized
        );
        assert_eq!(
            classify(S::IN_HEAD | S::IN_INDEX | S::IN_CONFIG | S::WD_DELETED).0,
            SubState::Missing
        );
        assert_eq!(classify(S::IN_CONFIG).0, SubState::Missing);
        assert_eq!(classify(base | S::INDEX_MODIFIED).0, SubState::Staged);
        assert_eq!(
            classify(S::IN_INDEX | S::IN_CONFIG | S::IN_WD | S::INDEX_ADDED).0,
            SubState::Added
        );
        assert_eq!(
            classify(S::IN_HEAD | S::IN_CONFIG | S::INDEX_DELETED).0,
            SubState::Removed
        );
    }

    fn line(kind: LineKind, text: &str) -> DiffLine {
        DiffLine {
            kind,
            old_no: None,
            new_no: None,
            text: text.into(),
            raw: text.as_bytes().to_vec(),
        }
    }

    #[test]
    fn gitlink_lines() {
        let a = "1111111111111111111111111111111111111111";
        let b = "2222222222222222222222222222222222222222";
        let g = parse_gitlink_diff(&[
            line(LineKind::Hunk, "@@ -1 +1 @@"),
            line(LineKind::Removed, &format!("Subproject commit {a}")),
            line(LineKind::Added, &format!("Subproject commit {b}-dirty")),
        ])
        .unwrap();
        assert_eq!(g.old, Oid::from_str(a).ok());
        assert_eq!(g.new, Oid::from_str(b).ok());
        assert!(g.dirty);
        let added = parse_gitlink_diff(&[line(LineKind::Added, &format!("Subproject commit {b}"))])
            .unwrap();
        assert_eq!((added.old, added.dirty), (None, false));
        // ordinary text is not a submodule
        assert!(parse_gitlink_diff(&[line(LineKind::Added, "Subproject commit soon")]).is_none());
        assert!(parse_gitlink_diff(&[
            line(LineKind::Removed, &format!("Subproject commit {a}")),
            line(LineKind::Added, "hello"),
        ])
        .is_none());
        assert!(parse_gitlink_diff(&[]).is_none());
    }

    #[test]
    fn default_path_from_url() {
        assert_eq!(
            path_from_url("https://github.com/acme/ui-kit.git"),
            "ui-kit"
        );
        assert_eq!(path_from_url("git@github.com:acme/ui-kit.git"), "ui-kit");
        assert_eq!(path_from_url("../ui-kit/"), "ui-kit");
        assert_eq!(path_from_url("ui"), "ui");
    }

    #[test]
    fn list_states_and_pointer_diff() {
        let (_t, sub, sup) = fixture();
        let s = one(&sup);
        assert_eq!((s.name.as_str(), s.path.as_str()), ("libs/ui", "libs/ui"));
        assert_eq!(s.state, SubState::InSync, "{s:?}");
        assert!(s.recorded.is_some() && s.recorded == s.checked_out);
        assert_eq!(s.url, url(&sub));

        // a new commit inside the submodule's checkout
        let inner = sup.join("libs/ui");
        git(&inner, &["config", "user.name", "Tester"]);
        git(&inner, &["config", "user.email", "t@example.com"]);
        git(&inner, &["config", "commit.gpgsign", "false"]);
        commit(&inner, "input.txt", "input\n", "Add input field");
        let s = one(&sup);
        assert_eq!(s.state, SubState::NewCommits, "{s:?}");
        assert_ne!(s.recorded, s.checked_out);

        // the Changes view sees a pointer change: old → new with the commit in between
        let repo = crate::git::Repo::open(&sup).unwrap();
        let st = repo.status().unwrap();
        assert!(
            st.unstaged.iter().any(|f| f.path == "libs/ui"),
            "{:?}",
            st.unstaged
        );
        let diff = repo
            .diff(
                &DiffTarget::Unstaged {
                    path: "libs/ui".into(),
                },
                3,
            )
            .unwrap();
        let link = parse_gitlink_diff(&diff.lines).expect("gitlink diff");
        assert_eq!((link.old, link.new), (s.recorded, s.checked_out));
        let d = summarize(&sup, "libs/ui", link);
        assert!(d.initialized && d.missing.is_none(), "{d:?}");
        assert_eq!(d.added.len(), 1);
        assert_eq!(d.added[0].1, "Add input field");
        assert!(d.removed.is_empty());

        // staging the pointer works with the ordinary Stage op
        assert!(Op::Stage(vec!["libs/ui".into()]).run(&sup).ok);
        let st = repo.status().unwrap();
        assert!(st.staged.iter().any(|f| f.path == "libs/ui"));
        let staged = repo
            .diff(
                &DiffTarget::Staged {
                    path: "libs/ui".into(),
                },
                3,
            )
            .unwrap();
        assert_eq!(parse_gitlink_diff(&staged.lines), Some(link));
        assert_eq!(one(&sup).state, SubState::Staged);
        git(&sup, &["commit", "-q", "-m", "bump ui"]);

        // the commit diff in History too
        let head = repo.repo.head().unwrap().target().unwrap();
        let cd = repo
            .diff(
                &DiffTarget::Commit {
                    oid: head,
                    path: "libs/ui".into(),
                },
                3,
            )
            .unwrap();
        assert_eq!(parse_gitlink_diff(&cd.lines), Some(link));

        // dirty working tree inside
        fs::write(inner.join("scratch.txt"), "x\n").unwrap();
        let s = one(&sup);
        assert!(s.dirty, "{s:?}");
        assert_eq!(s.state, SubState::Dirty);
    }

    #[test]
    fn clone_without_submodules_then_initialize() {
        let (t, _sub, sup) = fixture();
        let clone = t.path().join("clone");
        git(t.path(), &["clone", "-q", &url(&sup), "clone"]);
        let s = one(&clone);
        assert_eq!(s.state, SubState::NotInitialized, "{s:?}");
        assert!(!s.initialized());
        let d = summarize(
            &clone,
            "libs/ui",
            Gitlink {
                old: None,
                new: s.recorded,
                dirty: false,
            },
        );
        assert!(d.missing.is_some());

        let out = Op::Submodule(SubOp::Update {
            paths: Vec::new(),
            init: true,
            remote: false,
            recursive: true,
        })
        .run(&clone);
        assert!(out.ok, "{}", out.text);
        let s = one(&clone);
        assert_eq!(s.state, SubState::InSync, "{s:?}");
        assert!(clone.join("libs/ui/button.txt").is_file());
    }

    #[test]
    fn update_from_remote_and_back() {
        let (_t, sub, sup) = fixture();
        commit(&sub, "button.txt", "button v3\n", "Even better button");
        let tip = Repository::open(&sub)
            .unwrap()
            .head()
            .unwrap()
            .target()
            .unwrap();
        let op = Op::Submodule(SubOp::Update {
            paths: vec!["libs/ui".into()],
            init: true,
            remote: true,
            recursive: true,
        });
        assert_eq!(op.title(), "Update libs/ui from remote");
        let out = op.run(&sup);
        assert!(out.ok, "{}", out.text);
        let s = one(&sup);
        assert_eq!(s.checked_out, Some(tip));
        assert_eq!(s.state, SubState::NewCommits);

        // Update to the recorded commit goes back
        let out = Op::Submodule(SubOp::Update {
            paths: vec!["libs/ui".into()],
            init: true,
            remote: false,
            recursive: true,
        })
        .run(&sup);
        assert!(out.ok, "{}", out.text);
        let s = one(&sup);
        assert_eq!(s.state, SubState::InSync);
        assert_ne!(s.checked_out, Some(tip));
    }

    #[test]
    fn add_change_url_sync_and_remove() {
        let t = tempfile::tempdir().unwrap();
        let sub = t.path().join("lib one");
        let sup = t.path().join("app");
        fs::create_dir_all(&sub).unwrap();
        fs::create_dir_all(&sup).unwrap();
        init(&sub);
        commit(&sub, "a.txt", "a\n", "a");
        git(&sub, &["branch", "stable"]);
        init(&sup);
        commit(&sup, "README.md", "app\n", "init");

        let out = Op::Submodule(SubOp::Add {
            url: url(&sub),
            path: "vendor/lib".into(),
            branch: Some("stable".into()),
        })
        .run(&sup);
        assert!(out.ok, "{}", out.text);
        let s = one(&sup);
        assert_eq!(s.state, SubState::Added, "{s:?}");
        assert_eq!(s.branch.as_deref(), Some("stable"));
        git(&sup, &["commit", "-q", "-m", "add lib"]);
        assert_eq!(one(&sup).state, SubState::InSync);

        // new URL: .gitmodules and the local config
        let moved = t.path().join("moved");
        fs::rename(&sub, &moved).unwrap();
        let out = Op::Submodule(SubOp::SetUrl {
            path: "vendor/lib".into(),
            url: url(&moved),
        })
        .run(&sup);
        assert!(out.ok, "{}", out.text);
        let gm = fs::read_to_string(sup.join(".gitmodules")).unwrap();
        assert!(gm.contains(&url(&moved)), "{gm}");
        let cfg = git(&sup, &["config", "submodule.vendor/lib.url"]);
        assert_eq!(cfg.trim(), url(&moved));
        assert!(Op::Submodule(SubOp::Sync(Vec::new())).run(&sup).ok);
        git(&sup, &["commit", "-q", "-am", "move lib"]);

        // remove: gone from the index, .gitmodules and .git/modules
        let s = one(&sup);
        let out = Op::Submodule(SubOp::Remove {
            name: s.name.clone(),
            path: s.path.clone(),
        })
        .run(&sup);
        assert!(out.ok, "{}", out.text);
        assert!(!sup.join(".git/modules/vendor/lib").exists());
        assert!(!sup.join("vendor/lib").exists());
        let gm = fs::read_to_string(sup.join(".gitmodules")).unwrap_or_default();
        assert!(!gm.contains("vendor/lib"), "{gm}");
        // still in HEAD until the removal is committed
        assert_eq!(one(&sup).state, SubState::Removed);
        git(&sup, &["commit", "-q", "-m", "remove lib"]);
        assert!(list(&Repository::open(&sup).unwrap()).is_empty());
        assert!(crate::git::Repo::open(&sup)
            .unwrap()
            .status()
            .unwrap()
            .is_clean());
    }

    #[test]
    fn remove_refuses_odd_names() {
        let (_t, _sub, sup) = fixture();
        assert!(modules_dir(&sup, "../../etc").is_err());
        assert!(modules_dir(&sup, "/abs").is_err());
        assert!(modules_dir(&sup, "").is_err());
        assert!(modules_dir(&sup, "libs/ui").unwrap().is_some());
    }
}
