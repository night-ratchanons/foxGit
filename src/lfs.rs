//! Git LFS.
//!
//! * Detection (libgit2 + files, on `repotools`' background thread): tracked patterns from the
//!   `.gitattributes` files (`filter=lfs`), whether `git-lfs` is installed (login-shell PATH) and
//!   set up in this clone (filter config + pre-push hook).
//! * Writing: `LfsOp` (wrapped by `Op::Lfs`) runs `git lfs track / untrack / fetch / pull /
//!   install --local / lock / unlock`.
//! * Locks: `git lfs locks --json` on a thread (`fetch_locks`), friendly errors for servers
//!   without the locking API.
//! * Diffs: a pointer file shows "Git LFS object · 12.3 MB · sha256 1a2b…" instead of its text.

use crate::app::{Action, Dialog, RepoTab};
use crate::git::{run_git_ext, CmdOutput, DiffLine, DiffTarget, LineKind, Op};
use crate::repotools::{ToolAction, ToolWindow};
use crate::submodule::run_steps;
use crate::theme::pal;
use eframe::egui;
use egui::RichText;
use git2::Repository;
use std::path::Path;

pub const INSTALL_HELP: &str = "Git LFS isn't installed (the git-lfs command wasn't found).\n\
     • macOS: brew install git-lfs\n\
     • Debian / Ubuntu: sudo apt install git-lfs\n\
     • Fedora: sudo dnf install git-lfs\n\
     • Windows: included with Git for Windows, or winget install GitHub.GitLFS\n\
     • Other systems: https://git-lfs.com\n\
     Then run once: git lfs install";

pub const SITE: &str = "https://git-lfs.com";

// ---------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------

/// A `.gitattributes` pattern stored in LFS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tracked {
    pub pattern: String,
    /// The `.gitattributes` file it's in, relative to the repository root.
    pub file: String,
    pub lockable: bool,
}

impl Tracked {
    /// Folder of its `.gitattributes` ("" for the root).
    pub fn dir(&self) -> &str {
        self.file
            .strip_suffix(".gitattributes")
            .unwrap_or("")
            .trim_end_matches('/')
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LfsInfo {
    pub tracked: Vec<Tracked>,
    pub installed: bool,
    /// `filter.lfs.*` is configured (globally or here).
    pub filter: bool,
    /// The pre-push hook calls git-lfs.
    pub hooks: bool,
}

impl LfsInfo {
    pub fn used(&self) -> bool {
        !self.tracked.is_empty()
    }

    /// Installed and set up so that new files go to LFS and pushes upload them.
    pub fn ready(&self) -> bool {
        self.installed && self.filter && self.hooks
    }
}

/// Patterns with `filter=lfs` in one `.gitattributes` text: (pattern, lockable).
pub fn lfs_patterns(text: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("[attr]") {
            continue;
        }
        let (pattern, rest) = if let Some(q) = line.strip_prefix('"') {
            // C-style quoted pattern
            let mut pat = String::new();
            let mut chars = q.char_indices();
            let mut end = None;
            while let Some((i, c)) = chars.next() {
                match c {
                    '\\' => {
                        if let Some((_, n)) = chars.next() {
                            pat.push(match n {
                                't' => '\t',
                                'n' => '\n',
                                other => other,
                            });
                        }
                    }
                    '"' => {
                        end = Some(i + 1);
                        break;
                    }
                    c => pat.push(c),
                }
            }
            match end {
                Some(e) => (pat, &q[e..]),
                None => continue,
            }
        } else {
            match line.split_once(char::is_whitespace) {
                Some((p, r)) => (p.to_string(), r),
                None => continue,
            }
        };
        let attrs: Vec<&str> = rest.split_whitespace().collect();
        if attrs.contains(&"filter=lfs") {
            out.push((pattern, attrs.contains(&"lockable")));
        }
    }
    out
}

/// Everything LFS about `repo` (reads files; off the UI thread).
pub fn info(repo: &Repository) -> LfsInfo {
    let mut info = LfsInfo {
        installed: crate::desktop::which("git-lfs").is_some(),
        ..Default::default()
    };
    let Some(workdir) = repo.workdir() else {
        return info;
    };
    let mut files = vec![".gitattributes".to_string()];
    if let Ok(index) = repo.index() {
        for e in index.iter() {
            let p = String::from_utf8_lossy(&e.path).to_string();
            if p.ends_with("/.gitattributes") {
                files.push(p);
            }
        }
    }
    for f in files {
        let text = std::fs::read_to_string(workdir.join(&f)).unwrap_or_default();
        for (pattern, lockable) in lfs_patterns(&text) {
            info.tracked.push(Tracked {
                pattern,
                file: f.clone(),
                lockable,
            });
        }
    }
    if let Ok(cfg) = repo.config() {
        info.filter = cfg.get_string("filter.lfs.process").is_ok()
            || cfg.get_string("filter.lfs.smudge").is_ok();
        let hooks = cfg
            .get_path("core.hooksPath")
            .ok()
            .map(|p| if p.is_relative() { workdir.join(p) } else { p })
            .unwrap_or_else(|| repo.commondir().join("hooks"));
        info.hooks = std::fs::read_to_string(hooks.join("pre-push"))
            .is_ok_and(|t| t.contains("git lfs") || t.contains("git-lfs"));
    }
    info
}

/// Is `path` stored in LFS by the `.gitattributes` rules?
pub fn is_tracked(repo: &Repository, path: &str) -> bool {
    repo.get_attr(
        Path::new(path),
        "filter",
        git2::AttrCheckFlags::FILE_THEN_INDEX,
    )
    .ok()
    .flatten()
        == Some("lfs")
}

// ---------------------------------------------------------------------------
// Pointer files
// ---------------------------------------------------------------------------

/// The content of a Git LFS pointer file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pointer {
    /// sha256 of the real content (hex).
    pub oid: String,
    pub size: u64,
}

/// Parse a pointer file (spec v1; also the pre-release "hawser" version line).
pub fn parse_pointer(text: &str) -> Option<Pointer> {
    if text.len() > 1024 {
        return None;
    }
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let version = lines.next()?.strip_prefix("version ")?;
    if !version.starts_with("https://git-lfs.github.com/spec/")
        && !version.starts_with("https://hawser.github.com/spec/")
    {
        return None;
    }
    let (mut oid, mut size) = (None, None);
    for l in lines {
        let (k, v) = l.split_once(' ')?;
        match k {
            "oid" => {
                let hex = v.strip_prefix("sha256:")?;
                if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                oid = Some(hex.to_ascii_lowercase());
            }
            "size" => size = v.parse::<u64>().ok(),
            _ => {} // ext-N-… lines
        }
    }
    Some(Pointer {
        oid: oid?,
        size: size?,
    })
}

/// "12.3 MB" (decimal units, like GitHub shows file sizes).
pub fn human_size(n: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    if n < 1000 {
        return format!("{n} bytes");
    }
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1000.0 && u < UNITS.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    format!("{v:.1} {}", UNITS[u])
}

/// Old and new side of a diff when they are pointer files.
pub fn pointer_sides(lines: &[DiffLine]) -> (Option<Pointer>, Option<Pointer>) {
    let mut old = String::new();
    let mut new = String::new();
    let (mut no, mut nn) = (0, 0);
    for l in lines {
        let (o, n) = match l.kind {
            LineKind::Context => (true, true),
            LineKind::Removed => (true, false),
            LineKind::Added => (false, true),
            _ => (false, false),
        };
        if o && no < 12 {
            old.push_str(&l.text);
            old.push('\n');
            no += 1;
        }
        if n && nn < 12 {
            new.push_str(&l.text);
            new.push('\n');
            nn += 1;
        }
        if no >= 12 && nn >= 12 {
            break;
        }
    }
    (parse_pointer(&old), parse_pointer(&new))
}

// ---------------------------------------------------------------------------
// Locks
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct Lock {
    pub id: String,
    pub path: String,
    #[serde(default)]
    pub owner: Owner,
    #[serde(default)]
    pub locked_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
pub struct Owner {
    #[serde(default)]
    pub name: String,
}

pub fn parse_locks(json: &str) -> Result<Vec<Lock>, String> {
    let start = json.find('[').ok_or_else(|| first_line(json))?;
    serde_json::from_str::<Vec<Lock>>(&json[start..]).map_err(|e| e.to_string())
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("$ "))
        .unwrap_or("no output")
        .to_string()
}

/// Turn git-lfs errors into something a person can act on.
pub fn friendly_error(text: &str) -> String {
    let t = text.to_lowercase();
    if t.contains("'lfs' is not a git command") || t.contains("git-lfs: command not found") {
        return INSTALL_HELP.to_string();
    }
    if (t.contains("lock") && (t.contains("not supported") || t.contains("does not support")))
        || t.contains("404")
        || t.contains("not found")
        || t.contains("not implemented")
    {
        return "This server doesn't support Git LFS file locking (GitHub, GitLab and Bitbucket do; \
                plain git servers and some LFS servers don't)."
            .to_string();
    }
    if t.contains("lock exists") || t.contains("already locked") || t.contains("already created") {
        return format!("Someone already locked this file.\n{}", first_line(text));
    }
    if t.contains("401")
        || t.contains("403")
        || t.contains("authentication")
        || t.contains("credentials")
    {
        return format!(
            "The LFS server refused the request — check your sign-in and permission to write.\n{}",
            first_line(text)
        );
    }
    if t.contains("missing protocol") || t.contains("no remote") || t.contains("no git remote") {
        return "This repository has no remote, so there's no LFS server to ask.".to_string();
    }
    first_line(text)
}

/// `git lfs locks --json` (network). `background`: never pop up a credential prompt.
pub fn fetch_locks(dir: &Path, background: bool) -> Result<Vec<Lock>, String> {
    if crate::desktop::which("git-lfs").is_none() {
        return Err(INSTALL_HELP.into());
    }
    let out = run_git_ext(
        dir,
        &["lfs".to_string(), "locks".into(), "--json".into()],
        None,
        background,
    );
    if !out.ok {
        return Err(friendly_error(&out.text));
    }
    parse_locks(&out.text).map_err(|e| friendly_error(&format!("{e}\n{}", out.text)))
}

// ---------------------------------------------------------------------------
// Write operations
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum LfsOp {
    Track {
        pattern: String,
        lockable: bool,
    },
    /// Remove a pattern from the `.gitattributes` in `dir` ("" = the root).
    Untrack {
        pattern: String,
        dir: String,
    },
    Fetch,
    /// Download (and check out) LFS files; only `include` when set.
    Pull {
        include: Option<String>,
    },
    /// `git lfs install --local`: filter config + hooks for this clone.
    InstallLocal,
    Lock(String),
    Unlock {
        path: String,
        force: bool,
    },
    /// The commit guard's offer: track these patterns, then stage `paths` again so they
    /// become pointers (`setup` = `git lfs install --local` first).
    TrackAndStage {
        patterns: Vec<String>,
        paths: Vec<String>,
        setup: bool,
    },
}

impl LfsOp {
    pub fn title(&self) -> String {
        match self {
            LfsOp::Track { pattern, .. } => format!("LFS: track {pattern}"),
            LfsOp::Untrack { pattern, .. } => format!("LFS: untrack {pattern}"),
            LfsOp::Fetch => "LFS: fetch objects".into(),
            LfsOp::Pull { include: None } => "LFS: download files".into(),
            LfsOp::Pull { include: Some(p) } => format!("LFS: download {p}"),
            LfsOp::InstallLocal => "LFS: set up this repository".into(),
            LfsOp::Lock(p) => format!("LFS: lock {p}"),
            LfsOp::Unlock { path, force } => format!(
                "LFS: {} {path}",
                if *force { "force unlock" } else { "unlock" }
            ),
            LfsOp::TrackAndStage { patterns, .. } => {
                format!("LFS: track {} and stage again", patterns.join(", "))
            }
        }
    }

    pub fn steps(&self) -> Vec<Vec<String>> {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        match self {
            LfsOp::Track { pattern, lockable } => {
                let mut c = s(&["lfs", "track"]);
                if *lockable {
                    c.push("--lockable".into());
                }
                c.push("--".into());
                c.push(pattern.clone());
                vec![c]
            }
            LfsOp::Untrack { pattern, dir } => {
                let mut c = Vec::new();
                if !dir.is_empty() {
                    c.extend(s(&["-C", dir]));
                }
                c.extend(s(&["lfs", "untrack", "--", pattern]));
                vec![c]
            }
            LfsOp::Fetch => vec![s(&["lfs", "fetch"])],
            LfsOp::Pull { include } => {
                let mut c = s(&["lfs", "pull"]);
                if let Some(p) = include {
                    c.push(format!("--include={p}"));
                }
                vec![c]
            }
            LfsOp::InstallLocal => vec![s(&["lfs", "install", "--local"])],
            LfsOp::Lock(p) => vec![s(&["lfs", "lock", "--", p])],
            LfsOp::Unlock { path, force } => {
                let mut c = s(&["lfs", "unlock"]);
                if *force {
                    c.push("--force".into());
                }
                c.push("--".into());
                c.push(path.clone());
                vec![c]
            }
            LfsOp::TrackAndStage {
                patterns,
                paths,
                setup,
            } => {
                let mut v = Vec::new();
                if *setup {
                    v.push(s(&["lfs", "install", "--local"]));
                }
                let mut track = s(&["lfs", "track", "--"]);
                track.extend(patterns.iter().cloned());
                v.push(track);
                v.push(s(&["add", "--", ".gitattributes"]));
                let mut add = s(&["add", "--renormalize", "--"]);
                add.extend(paths.iter().cloned());
                v.push(add);
                v
            }
        }
    }

    pub fn run(&self, dir: &Path) -> CmdOutput {
        if crate::desktop::which("git-lfs").is_none() {
            return CmdOutput {
                ok: false,
                text: INSTALL_HELP.into(),
            };
        }
        let mut out = run_steps(dir, &self.steps());
        if !out.ok && matches!(self, LfsOp::Lock(_) | LfsOp::Unlock { .. }) {
            out.text = format!("{}\n{}", friendly_error(&out.text), out.text);
        }
        out
    }
}

// ---------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------

/// What the diff panel shows on each side.
#[derive(Clone, Debug)]
enum Side {
    None,
    Pointer(Pointer),
    /// Real content in the working copy (not stored in LFS yet).
    Content(u64),
    /// The file itself, stored in Git (not in LFS).
    Git,
}

/// Show "Git LFS object …" instead of the pointer text. Returns true when it did.
pub fn diff_panel(ui: &mut egui::Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) -> bool {
    let Some(Ok(diff)) = &tab.diff else {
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
    let has = |k: LineKind| diff.lines.iter().any(|l| l.kind == k);
    let workfile = || {
        Side::Content(
            std::fs::metadata(tab.path.join(&path))
                .map(|m| m.len())
                .unwrap_or(0),
        )
    };
    let (mut old, mut new) = match pointer_sides(&diff.lines) {
        (Some(o), Some(n)) => (Side::Pointer(o), Side::Pointer(n)),
        // deleted pointer file, or real content replacing the pointer
        (Some(o), None) => (
            Side::Pointer(o),
            match (has(LineKind::Added), &target) {
                (false, _) => Side::None,
                (true, DiffTarget::Unstaged { .. }) => workfile(),
                (true, _) => Side::Git,
            },
        ),
        // added pointer file, or a file moved from Git into LFS
        (None, Some(n)) => (
            if has(LineKind::Removed) {
                Side::Git
            } else {
                Side::None
            },
            Side::Pointer(n),
        ),
        (None, None) => (Side::None, Side::None),
    };
    if matches!((&old, &new), (Side::None, Side::None)) {
        // binary working copy over a pointer in the index (LFS not set up when it changed)
        if !(diff.binary && matches!(target, DiffTarget::Unstaged { .. })) {
            return false;
        }
        let key = egui::Id::unique(("lfs_index_ptr", tab.path.display().to_string(), &path));
        let ptr = match ui.data(|d| d.get_temp::<Option<Pointer>>(key)) {
            Some(p) => p,
            None => {
                let p = index_pointer(&tab.repo.repo, &path);
                ui.data_mut(|d| d.insert_temp(key, p.clone()));
                p
            }
        };
        let Some(p) = ptr else {
            return false;
        };
        old = Side::Pointer(p);
        new = workfile();
    }
    ui.separator();
    let p = pal(ui);
    let lfs = tab.tools.snap.lfs.clone();
    ui.add_space(8.0);
    egui::Frame::new()
        .fill(p.raised)
        .stroke(egui::Stroke::new(1.0, p.border))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("◆").size(16.0).color(p.purple));
                ui.label(
                    RichText::new("Git LFS object")
                        .strong()
                        .size(15.0)
                        .color(p.text_strong),
                );
            });
            ui.label(
                RichText::new(
                    "The repository stores a small pointer; the file itself lives on the LFS server.",
                )
                .small()
                .color(p.faint),
            );
            ui.add_space(6.0);
            egui::Grid::new("lfs_sides")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    let row = |ui: &mut egui::Ui, label: &str, side: &Side, color| {
                        ui.label(RichText::new(label).color(p.subtext));
                        match side {
                            Side::None => {
                                ui.label(RichText::new("—").color(p.faint));
                            }
                            Side::Pointer(ptr) => {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(human_size(ptr.size))
                                            .strong()
                                            .color(color),
                                    );
                                    ui.label(
                                        RichText::new(format!("sha256 {}…", &ptr.oid[..12]))
                                            .monospace()
                                            .color(p.faint),
                                    )
                                    .on_hover_text(format!("sha256:{}", ptr.oid));
                                });
                            }
                            Side::Content(n) => {
                                ui.label(
                                    RichText::new(format!(
                                        "{} in the working copy (not in LFS yet)",
                                        human_size(*n)
                                    ))
                                    .color(color),
                                );
                            }
                            Side::Git => {
                                ui.label(
                                    RichText::new("stored in Git itself (not in LFS)").color(color),
                                );
                            }
                        }
                        ui.end_row();
                    };
                    row(ui, "Before", &old, p.red);
                    row(ui, "After", &new, p.green);
                });
            if let Side::Content(_) = new {
                ui.add_space(6.0);
                if lfs.ready() {
                    ui.label(
                        RichText::new("Staging it stores the new content in LFS (git-lfs clean filter).")
                            .small()
                            .color(p.faint),
                    );
                } else {
                    ui.label(
                        RichText::new(if lfs.installed {
                            "⚠ LFS isn't set up in this clone — staging now would put the whole file into Git. Set up LFS first."
                        } else {
                            "⚠ Git LFS isn't installed — staging now would put the whole file into Git."
                        })
                        .color(p.orange),
                    );
                }
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if !lfs.installed {
                    if ui.button("How to install Git LFS…").clicked() {
                        actions.push(Action::Tool(ToolAction::Show(ToolWindow::LfsHelp)));
                    }
                } else if (!lfs.filter || !lfs.hooks)
                    && ui
                        .button("Set up LFS for this repository")
                        .on_hover_text("git lfs install --local")
                        .clicked()
                {
                    actions.push(Action::Run(Op::Lfs(LfsOp::InstallLocal)));
                }
                let workfile_is_pointer = std::fs::read(tab.path.join(&path))
                    .ok()
                    .filter(|b| b.len() <= 1024)
                    .and_then(|b| parse_pointer(&String::from_utf8_lossy(&b)))
                    .is_some();
                if lfs.installed
                    && workfile_is_pointer
                    && ui
                        .button("Download this file")
                        .on_hover_text("The working copy only has the pointer: git lfs pull --include=<path>")
                        .clicked()
                {
                    actions.push(Action::Run(Op::Lfs(LfsOp::Pull {
                        include: Some(path.clone()),
                    })));
                }
            });
        });
    true
}

/// The pointer stored in the index for `path`, if it is one.
fn index_pointer(repo: &Repository, path: &str) -> Option<Pointer> {
    let mut index = repo.index().ok()?;
    // Git/LFS may have rewritten the index since this repository handle was opened.
    index.read(true).ok()?;
    let entry = index.get_path(Path::new(path), 0)?;
    // The index stat size describes the full worktree file, not its cleaned LFS pointer.
    // Read the object header first so ordinary large blobs are never loaded here.
    let (size, kind) = repo.odb().ok()?.read_header(entry.id).ok()?;
    if size > 1024 || kind != git2::ObjectType::Blob {
        return None;
    }
    let blob = repo.find_blob(entry.id).ok()?;
    parse_pointer(&String::from_utf8_lossy(blob.content()))
}

/// "Lock file (LFS)" / "Unlock" items for a file's context menu (Changes lists). Only for
/// files LFS stores, in repositories that use it.
pub fn file_menu(ui: &mut egui::Ui, tab: &RepoTab, path: &str, actions: &mut Vec<Action>) {
    let lfs = &tab.tools.snap.lfs;
    if !lfs.used() || !is_tracked(&tab.repo.repo, path) {
        return;
    }
    ui.separator();
    let lock = tab.tools.lock_of(path);
    match lock {
        Some(l) => {
            if ui
                .add_enabled(lfs.installed, egui::Button::new("Unlock (LFS)"))
                .on_hover_text(format!("Locked by {}", l.owner.name))
                .clicked()
            {
                actions.push(Action::Run(Op::Lfs(LfsOp::Unlock {
                    path: path.to_string(),
                    force: false,
                })));
                tab.tools.locks_changed();
                ui.close();
            }
        }
        None => {
            if ui
                .add_enabled(lfs.installed, egui::Button::new("Lock (LFS)"))
                .on_hover_text("git lfs lock — others can't push changes to it until you unlock")
                .on_disabled_hover_text("Git LFS isn't installed")
                .clicked()
            {
                actions.push(Action::Run(Op::Lfs(LfsOp::Lock(path.to_string()))));
                tab.tools.locks_changed();
                ui.close();
            }
        }
    }
    if ui.button("Git LFS locks…").clicked() {
        actions.push(Action::Tool(ToolAction::Show(ToolWindow::Lfs)));
        ui.close();
    }
}

/// LFS section of the sidebar, when the repository uses LFS.
pub fn sidebar_section(ui: &mut egui::Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    use crate::views::{section, side_row, SideRow};
    let lfs = tab.tools.snap.lfs.clone();
    if !lfs.used() {
        return;
    }
    let n = if lfs.tracked.is_empty() {
        String::new()
    } else {
        lfs.tracked.len().to_string()
    };
    if !section(ui, "file", "Git LFS", &n, false) {
        return;
    }
    let p = pal(ui);
    if !lfs.installed {
        let mut row = SideRow::new(ui, "⚠", "Git LFS isn't installed");
        row.icon_color = p.orange;
        row.label_color = p.orange;
        if side_row(ui, row)
            .on_hover_text("Click to see how to install it")
            .clicked()
        {
            actions.push(Action::Tool(ToolAction::Show(ToolWindow::LfsHelp)));
        }
    } else if !lfs.filter || !lfs.hooks {
        let mut row = SideRow::new(ui, "⚠", "Set up LFS for this repository");
        row.icon_color = p.orange;
        row.label_color = p.orange;
        if side_row(ui, row)
            .on_hover_text(
                "git lfs install --local — without it new files aren't stored in LFS and pushes don't upload them",
            )
            .clicked()
        {
            actions.push(Action::Run(Op::Lfs(LfsOp::InstallLocal)));
        }
    }
    for t in &lfs.tracked {
        let label = if t.dir().is_empty() {
            t.pattern.clone()
        } else {
            format!("{}/{}", t.dir(), t.pattern)
        };
        let mut row = SideRow::new(ui, "◆", &label);
        row.icon_color = p.purple;
        if t.lockable {
            row.chips.push(("lockable".into(), p.faint));
        }
        let r = side_row(ui, row).on_hover_text(format!(
            "Stored in Git LFS: {}\n(from {})\nRight-click to untrack",
            t.pattern, t.file
        ));
        r.context_menu(|ui| {
            if ui
                .add_enabled(lfs.installed, egui::Button::new("Untrack…"))
                .clicked()
            {
                actions.push(Action::Dialog(untrack_dialog(t)));
                ui.close();
            }
            if ui.button("Copy pattern").clicked() {
                ui.ctx().copy_text(t.pattern.clone());
                ui.close();
            }
        });
    }
    let mut row = SideRow::new(ui, "🔒", "Locks…");
    row.tree = true;
    row.icon_color = p.subtext;
    row.label_color = p.subtext;
    if let Some(Ok(l)) = &tab.tools.locks.list {
        row.count = Some(l.len());
    }
    if side_row(ui, row)
        .on_hover_text("Files locked on the LFS server")
        .clicked()
    {
        actions.push(Action::Tool(ToolAction::Show(ToolWindow::Lfs)));
    }
    let mut row = SideRow::new(ui, "✚", "Track pattern…");
    row.tree = true;
    row.icon_color = p.accent_hover;
    row.label_color = p.subtext;
    if side_row(ui, row)
        .on_hover_text("Store more files in LFS (git lfs track)")
        .clicked()
    {
        actions.push(Action::Tool(ToolAction::Show(ToolWindow::LfsTrack)));
    }
}

/// Staged files the commit guard calls large (> 50 MB, not LFS pointers): (path, size).
pub fn large_staged(repo: &Repository) -> Vec<(String, u64)> {
    const LIMIT: u64 = 50 * 1024 * 1024;
    let head = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
    let mut opts = git2::DiffOptions::new();
    opts.ignore_submodules(true);
    let Ok(diff) = repo.diff_tree_to_index(head.as_ref(), None, Some(&mut opts)) else {
        return Vec::new();
    };
    diff.deltas()
        .filter(|d| {
            matches!(
                d.status(),
                git2::Delta::Added | git2::Delta::Modified | git2::Delta::Renamed
            )
        })
        .filter_map(|d| {
            let f = d.new_file();
            let size = if f.size() > 0 {
                f.size()
            } else {
                repo.find_blob(f.id()).map(|b| b.size() as u64).unwrap_or(0)
            };
            let path = f.path()?.to_string_lossy().replace('\\', "/");
            (size > LIMIT).then_some((path, size))
        })
        .collect()
}

/// LFS patterns for files: `*.ext` by extension, else the path itself.
pub fn patterns_for(paths: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in paths {
        let name = p.rsplit('/').next().unwrap_or(p);
        let pat = match name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => format!("*.{ext}"),
            _ => p.clone(),
        };
        if !out.contains(&pat) {
            out.push(pat);
        }
    }
    out
}

/// In the commit guard's dialog: offer to move the big staged files to LFS. Returns the op to
/// run instead of the commit.
pub fn guard_offer(ui: &mut egui::Ui, tab: Option<&RepoTab>, op: &Op) -> Option<Op> {
    let tab = tab?;
    if !matches!(op, Op::Commit { .. }) {
        return None;
    }
    // once per index change, not every frame
    let stamp = std::fs::metadata(tab.repo.repo.path().join("index"))
        .and_then(|m| m.modified())
        .ok();
    let key = egui::Id::unique(("lfs_guard", tab.path.display().to_string(), stamp));
    let big = match ui.data(|d| d.get_temp::<std::sync::Arc<Vec<(String, u64)>>>(key)) {
        Some(b) => b,
        None => {
            let b = std::sync::Arc::new(large_staged(&tab.repo.repo));
            ui.data_mut(|d| d.insert_temp(key, b.clone()));
            b
        }
    };
    if big.is_empty() {
        return None;
    }
    let paths: Vec<String> = big.iter().map(|(p, _)| p.clone()).collect();
    let patterns = patterns_for(&paths);
    let lfs = &tab.tools.snap.lfs;
    let p = pal(ui);
    let mut run = None;
    ui.add_space(8.0);
    egui::Frame::new()
        .fill(crate::theme::alpha(p.purple, 0.10))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(format!(
                    "◆ Big files can live in Git LFS instead: {}",
                    patterns.join(", ")
                ))
                .color(p.text),
            );
            if !lfs.installed {
                ui.label(
                    RichText::new("Install Git LFS first (Repository → Git LFS → How to install…).")
                        .small()
                        .color(p.faint),
                );
                return;
            }
            if ui
                .button(format!("Track {} with LFS & stage again", patterns.join(", ")))
                .on_hover_text(
                    "git lfs track …, then git add --renormalize: the staged files become small LFS pointers. Commit again afterwards.",
                )
                .clicked()
            {
                run = Some(Op::Lfs(LfsOp::TrackAndStage {
                    patterns: patterns.clone(),
                    paths: paths.clone(),
                    setup: !lfs.filter,
                }));
            }
        });
    run
}

pub fn untrack_dialog(t: &Tracked) -> Dialog {
    Dialog::Confirm {
        title: "Untrack LFS pattern".into(),
        text: format!(
            "Stop storing {} in Git LFS?\nThe line is removed from {} (commit it to share the change). \
             Files already committed stay in LFS; files you add later go into Git itself.",
            t.pattern, t.file
        ),
        op: Op::Lfs(LfsOp::Untrack {
            pattern: t.pattern.clone(),
            dir: t.dir().to_string(),
        }),
        danger: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::submodule::tests::{commit, git, init};
    use std::fs;

    const PTR: &str = "version https://git-lfs.github.com/spec/v1\n\
        oid sha256:4d7a214614ab2935c943f9e0ff69d22eadbb8f32b1258daaa5e2ca24d17e2393\n\
        size 12345678\n";

    #[test]
    fn pointer_parsing() {
        let p = parse_pointer(PTR).unwrap();
        assert_eq!(p.size, 12_345_678);
        assert!(p.oid.starts_with("4d7a2146"));
        // extension lines are fine, CRLF too
        let ext = PTR
            .replace("size", "ext-0-foo sha256:00\nsize")
            .replace('\n', "\r\n");
        assert_eq!(parse_pointer(&ext), Some(p.clone()));
        assert!(
            parse_pointer("version https://example.com/spec\noid sha256:00\nsize 1\n").is_none()
        );
        assert!(parse_pointer(&PTR.replace("sha256:4d", "sha256:zz")).is_none());
        assert!(parse_pointer(&PTR.replace("size 12345678\n", "")).is_none());
        assert!(parse_pointer("hello\n").is_none());
        assert!(parse_pointer("").is_none());
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(12), "12 bytes");
        assert_eq!(human_size(12_345_678), "12.3 MB");
        assert_eq!(human_size(1_500), "1.5 KB");
        assert_eq!(human_size(3_000_000_000), "3.0 GB");
    }

    #[test]
    fn gitattributes_patterns() {
        let text = "# assets\n\
            *.psd filter=lfs diff=lfs merge=lfs -text\n\
            *.txt text eol=lf\n\
            \"my file.bin\" filter=lfs diff=lfs merge=lfs -text lockable\n\
            design/**/*.sketch filter=lfs diff=lfs merge=lfs -text\n\
            [attr]big filter=lfs\n\
            *.mp4 -filter\n\
            \n\
            onlypattern\n";
        assert_eq!(
            lfs_patterns(text),
            vec![
                ("*.psd".to_string(), false),
                ("my file.bin".to_string(), true),
                ("design/**/*.sketch".to_string(), false),
            ]
        );
        let t = Tracked {
            pattern: "*.bin".into(),
            file: "assets/.gitattributes".into(),
            lockable: false,
        };
        assert_eq!(t.dir(), "assets");
        let root = Tracked {
            file: ".gitattributes".into(),
            ..t
        };
        assert_eq!(root.dir(), "");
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
    fn pointer_diff_sides() {
        let other = PTR.replace("4d7a", "9999").replace("12345678", "2048");
        let mut lines = vec![line(LineKind::Hunk, "@@ -1,3 +1,3 @@")];
        let (a, b): (Vec<&str>, Vec<&str>) = (PTR.lines().collect(), other.lines().collect());
        lines.push(line(LineKind::Context, a[0]));
        lines.push(line(LineKind::Removed, a[1]));
        lines.push(line(LineKind::Removed, a[2]));
        lines.push(line(LineKind::Added, b[1]));
        lines.push(line(LineKind::Added, b[2]));
        let (o, n) = pointer_sides(&lines);
        assert_eq!(o.unwrap().size, 12_345_678);
        assert_eq!(n.unwrap().size, 2048);
        // ordinary text
        let (o, n) = pointer_sides(&[line(LineKind::Added, "fn main() {}")]);
        assert!(o.is_none() && n.is_none());
    }

    #[test]
    fn locks_json_and_errors() {
        let json = r#"[{"id":"7","path":"art/hero.psd","owner":{"name":"Jane"},"locked_at":"2026-01-02T03:04:05Z"}]"#;
        let l = parse_locks(json).unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!(
            (l[0].path.as_str(), l[0].owner.name.as_str()),
            ("art/hero.psd", "Jane")
        );
        assert!(parse_locks("[]").unwrap().is_empty());
        assert!(
            friendly_error("Remote \"origin\" does not support the Git LFS locking API.")
                .contains("doesn't support")
        );
        assert!(
            friendly_error("git: 'lfs' is not a git command. See 'git --help'.")
                .contains("brew install git-lfs")
        );
        assert!(friendly_error("Lock exists").contains("already locked"));
        assert!(friendly_error("batch response: Authentication required").contains("refused"));
    }

    #[test]
    fn patterns_for_big_files() {
        let paths = vec![
            "video/intro.mp4".to_string(),
            "video/outro.mp4".into(),
            "data/dump".into(),
            ".env".into(),
        ];
        assert_eq!(patterns_for(&paths), vec!["*.mp4", "data/dump", ".env"]);
        assert_eq!(
            LfsOp::TrackAndStage {
                patterns: vec!["*.mp4".into()],
                paths: vec!["video/intro.mp4".into()],
                setup: true
            }
            .steps(),
            vec![
                vec!["lfs", "install", "--local"],
                vec!["lfs", "track", "--", "*.mp4"],
                vec!["add", "--", ".gitattributes"],
                vec!["add", "--renormalize", "--", "video/intro.mp4"],
            ]
        );
    }

    #[test]
    fn finds_large_staged_files() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        init(d);
        commit(d, "README.md", "x\n", "init");
        let f = fs::File::create(d.join("big.bin")).unwrap();
        f.set_len(51 * 1024 * 1024).unwrap();
        drop(f);
        fs::write(d.join("small.txt"), "hi\n").unwrap();
        git(d, &["add", "."]);
        let repo = Repository::open(d).unwrap();
        let big = large_staged(&repo);
        assert_eq!(big.len(), 1, "{big:?}");
        assert_eq!(big[0].0, "big.bin");
    }

    #[test]
    fn op_commands() {
        assert_eq!(
            LfsOp::Track {
                pattern: "*.psd".into(),
                lockable: true
            }
            .steps(),
            vec![vec!["lfs", "track", "--lockable", "--", "*.psd"]]
        );
        assert_eq!(
            LfsOp::Untrack {
                pattern: "*.bin".into(),
                dir: "assets".into()
            }
            .steps(),
            vec![vec!["-C", "assets", "lfs", "untrack", "--", "*.bin"]]
        );
        assert_eq!(
            LfsOp::Pull {
                include: Some("a b.bin".into())
            }
            .steps(),
            vec![vec!["lfs", "pull", "--include=a b.bin"]]
        );
    }

    #[test]
    fn detects_lfs_in_a_repo() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        init(d);
        // a global `git lfs install` without git-lfs on PATH would make `git add` fail
        for k in ["process", "clean", "smudge"] {
            git(d, &["config", &format!("filter.lfs.{k}"), ""]);
        }
        git(d, &["config", "filter.lfs.required", "false"]);
        commit(
            d,
            ".gitattributes",
            "*.psd filter=lfs diff=lfs merge=lfs -text\n",
            "lfs",
        );
        commit(
            d,
            "assets/.gitattributes",
            "*.wav filter=lfs diff=lfs merge=lfs -text lockable\n",
            "nested",
        );
        commit(d, "art/hero.psd", PTR, "pointer");
        let repo = Repository::open(d).unwrap();
        let i = info(&repo);
        assert_eq!(i.tracked.len(), 2, "{i:?}");
        assert_eq!(i.tracked[1].file, "assets/.gitattributes");
        assert!(i.tracked[1].lockable);
        assert!(is_tracked(&repo, "art/hero.psd"));
        assert!(is_tracked(&repo, "assets/drum.wav"));
        assert!(!is_tracked(&repo, "README.md"));

        // the committed pointer reads as a pointer in History
        let r = crate::git::Repo::open(d).unwrap();
        let head = r.repo.head().unwrap().target().unwrap();
        let diff = r
            .diff(
                &DiffTarget::Commit {
                    oid: head,
                    path: "art/hero.psd".into(),
                },
                3,
            )
            .unwrap();
        let (o, n) = pointer_sides(&diff.lines);
        assert!(o.is_none(), "added file: no old side");
        assert_eq!(n.map(|p| p.size), Some(12_345_678));
    }

    /// The commit guard's offer with the real git-lfs; skipped when it isn't installed.
    #[test]
    fn guard_track_and_stage_with_git_lfs() {
        if crate::desktop::which("git-lfs").is_none() {
            eprintln!("skipping guard_track_and_stage_with_git_lfs: git-lfs is not installed");
            return;
        }
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        init(d);
        commit(d, "README.md", "x\n", "init");
        fs::create_dir_all(d.join("video")).unwrap();
        fs::write(d.join("video/intro.mp4"), vec![1u8; 2048]).unwrap();
        git(d, &["add", "."]);
        let out = Op::Lfs(LfsOp::TrackAndStage {
            patterns: vec!["*.mp4".into()],
            paths: vec!["video/intro.mp4".into()],
            setup: true,
        })
        .run(d);
        assert!(out.ok, "{}", out.text);
        let repo = Repository::open(d).unwrap();
        assert_eq!(
            index_pointer(&repo, "video/intro.mp4").map(|p| p.size),
            Some(2048)
        );
        assert!(fs::read_to_string(d.join(".gitattributes"))
            .unwrap()
            .contains("*.mp4 filter=lfs"));
    }

    /// Track / untrack with the real git-lfs; skipped when it isn't installed.
    #[test]
    fn track_and_untrack_with_git_lfs() {
        if crate::desktop::which("git-lfs").is_none() {
            eprintln!("skipping track_and_untrack_with_git_lfs: git-lfs is not installed");
            return;
        }
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        init(d);
        commit(d, "README.md", "x\n", "init");
        let out = Op::Lfs(LfsOp::InstallLocal).run(d);
        assert!(out.ok, "{}", out.text);
        let out = Op::Lfs(LfsOp::Track {
            pattern: "*.bin".into(),
            lockable: false,
        })
        .run(d);
        assert!(out.ok, "{}", out.text);
        let ga = fs::read_to_string(d.join(".gitattributes")).unwrap();
        assert!(ga.contains("*.bin filter=lfs"), "{ga}");
        let repo = Repository::open(d).unwrap();
        let i = info(&repo);
        assert!(i.ready(), "{i:?}");
        assert_eq!(i.tracked[0].pattern, "*.bin");
        // a staged file becomes a pointer
        fs::write(d.join("data.bin"), vec![7u8; 4096]).unwrap();
        git(d, &["add", "."]);
        assert_eq!(index_pointer(&repo, "data.bin").map(|p| p.size), Some(4096));
        let out = Op::Lfs(LfsOp::Untrack {
            pattern: "*.bin".into(),
            dir: String::new(),
        })
        .run(d);
        assert!(out.ok, "{}", out.text);
        let ga = fs::read_to_string(d.join(".gitattributes")).unwrap_or_default();
        assert!(!ga.contains("*.bin"), "{ga}");
    }
}
