//! Advanced clone (branch, shallow, submodules, partial, sparse), sparse checkout and shallow
//! history of an existing repository.
//!
//! * `CloneOpts` → `clone_args` (pure) → `clone` (the clone job, then `sparse-checkout set`).
//! * `ls_remote` lists the branches of a URL for the clone form (on a thread).
//! * `read` (libgit2 + `info/sparse-checkout`): is the repository sparse / shallow, which
//!   folders; `SparseOp` (wrapped by `Op::Sparse`) changes it.

use crate::git::{run_git_ext, CmdOutput};
use crate::submodule::test_prefix;
use crate::theme::pal;
use eframe::egui;
use egui::RichText;
use git2::Repository;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Clone options
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloneOpts {
    /// Branch to check out (empty = the remote's default).
    pub branch: String,
    pub shallow: bool,
    pub depth: u32,
    pub single_branch: bool,
    pub recurse: bool,
    /// `--filter=blob:none`: file contents are downloaded when needed.
    pub partial: bool,
    pub sparse: bool,
    /// Folders for sparse checkout, one per line (or comma separated).
    pub sparse_dirs: String,
}

impl Default for CloneOpts {
    fn default() -> Self {
        Self {
            branch: String::new(),
            shallow: false,
            depth: 1,
            single_branch: true,
            recurse: false,
            partial: false,
            sparse: false,
            sparse_dirs: String::new(),
        }
    }
}

impl CloneOpts {
    pub fn dirs(&self) -> Vec<String> {
        split_dirs(&self.sparse_dirs)
    }
}

/// Folders typed one per line or comma separated → clean relative paths.
pub fn split_dirs(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in text.split(['\n', ',']) {
        let d = d.trim().trim_matches('/').replace('\\', "/");
        if !d.is_empty() && !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

/// `git clone …` arguments (without the sparse folders step).
pub fn clone_args(url: &str, name: &str, o: &CloneOpts) -> Vec<String> {
    let mut a: Vec<String> = test_prefix();
    a.extend(["clone".into(), "--progress".into()]);
    let branch = o.branch.trim();
    if !branch.is_empty() {
        a.push("--branch".into());
        a.push(branch.into());
    }
    if o.shallow {
        a.push(format!("--depth={}", o.depth.max(1)));
        if !o.single_branch {
            a.push("--no-single-branch".into());
        }
    } else if o.single_branch && !branch.is_empty() {
        a.push("--single-branch".into());
    }
    if o.recurse {
        a.push("--recurse-submodules".into());
        if o.shallow {
            a.push("--shallow-submodules".into());
        }
    }
    if o.partial {
        a.push("--filter=blob:none".into());
    }
    if o.sparse {
        a.push("--sparse".into());
    }
    a.push("--".into());
    a.push(url.into());
    a.push(name.into());
    a
}

/// The clone job: `git clone` with the options, then the sparse folders.
pub fn clone(url: &str, parent: &Path, name: &str, o: &CloneOpts) -> CmdOutput {
    let args = clone_args(url, name, o);
    let mut text = format!("$ git {}\n", args.join(" "));
    let out = crate::git::run_git(parent, &args, None);
    text.push_str(&out.text);
    if !out.ok {
        return CmdOutput { ok: false, text };
    }
    let dirs = o.dirs();
    if o.sparse && !dirs.is_empty() {
        let set = SparseOp::Set(dirs).run(&parent.join(name));
        text.push('\n');
        text.push_str(&set.text);
        if !set.ok {
            return CmdOutput {
                ok: false,
                text: format!(
                    "{text}\n\nThe repository was cloned, but setting the sparse folders failed — \
                     open it and use Repository → Sparse checkout…"
                ),
            };
        }
    }
    CmdOutput { ok: true, text }
}

/// Branches of a remote from `git ls-remote --symref`: (default branch, branches).
pub fn parse_ls_remote(text: &str) -> (Option<String>, Vec<String>) {
    let mut head = None;
    let mut branches = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("ref: ") {
            if let Some((target, name)) = rest.split_once('\t') {
                if name.trim() == "HEAD" {
                    head = target.strip_prefix("refs/heads/").map(String::from);
                }
            }
            continue;
        }
        if let Some((_, r)) = line.split_once('\t') {
            if let Some(b) = r.trim().strip_prefix("refs/heads/") {
                branches.push(b.to_string());
            }
        }
    }
    branches.sort();
    if let Some(h) = &head {
        if let Some(i) = branches.iter().position(|b| b == h) {
            let b = branches.remove(i);
            branches.insert(0, b);
        }
    }
    (head, branches)
}

pub type Branches = Result<(Option<String>, Vec<String>), String>;

/// `git ls-remote --symref <url>` (network; call on a thread).
pub fn ls_remote(url: &str, background: bool) -> Branches {
    let url = url.trim();
    if url.is_empty() || url.starts_with('-') {
        return Err("Not a repository URL".into());
    }
    let args: Vec<String> = test_prefix()
        .into_iter()
        .chain([
            "ls-remote".into(),
            "--symref".into(),
            url.to_string(),
            "HEAD".into(),
            "refs/heads/*".into(),
        ])
        .collect();
    let out = run_git_ext(&std::env::temp_dir(), &args, None, background);
    if !out.ok {
        let first = out
            .text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("no answer")
            .to_string();
        return Err(first);
    }
    Ok(parse_ls_remote(&out.text))
}

/// The "Options" part of the Clone dialog: options + the branch list being loaded.
pub struct CloneForm {
    pub opts: CloneOpts,
    pub open: bool,
    branches: Option<Branches>,
    rx: Option<Receiver<(String, Branches)>>,
    /// The URL the branches are for / being loaded for.
    loaded_for: String,
    /// URL as typed last frame, and when it changed (to wait until typing stops).
    seen: String,
    changed: Instant,
}

impl Default for CloneForm {
    fn default() -> Self {
        Self {
            opts: CloneOpts::default(),
            open: false,
            branches: None,
            rx: None,
            loaded_for: String::new(),
            seen: String::new(),
            changed: Instant::now(),
        }
    }
}

impl CloneForm {
    #[cfg(debug_assertions)]
    pub fn demo(url: &str) -> Self {
        Self {
            opts: CloneOpts {
                branch: "main".into(),
                shallow: true,
                depth: 1,
                partial: true,
                sparse: true,
                sparse_dirs: "packages/web\ndocs".into(),
                ..Default::default()
            },
            open: true,
            branches: Some(Ok((
                Some("main".into()),
                vec!["main".into(), "develop".into(), "release/2.0".into()],
            ))),
            rx: None,
            loaded_for: url.to_string(),
            seen: url.to_string(),
            changed: Instant::now(),
        }
    }

    fn load(&mut self, ctx: &egui::Context, url: &str, background: bool) {
        let (tx, rx) = channel();
        let (u, ctx) = (url.trim().to_string(), ctx.clone());
        self.loaded_for = u.clone();
        self.branches = None;
        std::thread::spawn(move || {
            let res = ls_remote(&u, background);
            let _ = tx.send((u, res));
            ctx.request_repaint();
        });
        self.rx = Some(rx);
    }

    /// Draw the options (inside the Clone dialog, below Name).
    pub fn ui(&mut self, ui: &mut egui::Ui, url: &str) {
        let p = pal(ui);
        if let Some(rx) = &self.rx {
            if let Ok((u, res)) = rx.try_recv() {
                self.rx = None;
                if u == url.trim() {
                    self.branches = Some(res);
                }
            }
        }
        if self.seen != url {
            self.seen = url.to_string();
            self.changed = Instant::now();
        }
        ui.add_space(4.0);
        let header = egui::CollapsingHeader::new(RichText::new("Options").color(p.text))
            .id_salt("clone_options")
            .open(Some(self.open))
            .show(ui, |ui| {
                // branches of the URL, once typing stops
                let url_t = url.trim();
                if !url_t.is_empty()
                    && self.loaded_for != url_t
                    && self.rx.is_none()
                    && self.changed.elapsed() > Duration::from_millis(700)
                {
                    let ctx = ui.ctx().clone();
                    self.load(&ctx, url_t, true);
                } else if self.loaded_for != url_t && !url_t.is_empty() {
                    ui.ctx().request_repaint_after(Duration::from_millis(250));
                }
                egui::Grid::new("clone_opts_grid")
                    .num_columns(2)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Branch:");
                        ui.horizontal(|ui| {
                            let default = match &self.branches {
                                Some(Ok((Some(h), _))) => format!("default ({h})"),
                                _ => "default branch".into(),
                            };
                            ui.add(
                                egui::TextEdit::singleline(&mut self.opts.branch)
                                    .hint_text(default)
                                    .desired_width(200.0),
                            );
                            let names: Vec<String> = match &self.branches {
                                Some(Ok((_, b))) => b.clone(),
                                _ => Vec::new(),
                            };
                            let pick = ui
                                .add_enabled(!names.is_empty(), egui::Button::new("▾"))
                                .on_hover_text("Branches on the remote")
                                .on_disabled_hover_text("No branch list (yet)");
                            egui::Popup::menu(&pick).show(|ui| {
                                ui.set_min_width(220.0);
                                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                                    for b in &names {
                                        if ui.selectable_label(self.opts.branch == *b, b).clicked() {
                                            self.opts.branch = b.clone();
                                            ui.close();
                                        }
                                    }
                                });
                            });
                            if self.rx.is_some() {
                                ui.add(egui::Spinner::new().size(14.0));
                            }
                        });
                        ui.end_row();
                    });
                match &self.branches {
                    Some(Err(e)) => {
                        let mut retry = false;
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!("Couldn't list branches: {e}"))
                                    .small()
                                    .color(p.yellow),
                            );
                            retry = ui
                                .small_button("Retry")
                                .on_hover_text("Ask again (may ask for a password)")
                                .clicked();
                        });
                        if retry {
                            let ctx = ui.ctx().clone();
                            self.load(&ctx, url_t, false);
                        }
                    }
                    Some(Ok((_, b))) if !self.opts.branch.trim().is_empty()
                        && !b.iter().any(|x| x == self.opts.branch.trim()) =>
                    {
                        ui.label(
                            RichText::new("The remote has no branch with that name (a tag works too)")
                                .small()
                                .color(p.yellow),
                        );
                    }
                    _ => {}
                }
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.opts.shallow, "Shallow clone — only the last");
                    ui.add_enabled(
                        self.opts.shallow,
                        egui::DragValue::new(&mut self.opts.depth).range(1..=100_000),
                    );
                    ui.label("commit(s)");
                });
                ui.indent("clone_single", |ui| {
                    ui.add_enabled(
                        self.opts.shallow || !self.opts.branch.trim().is_empty(),
                        egui::Checkbox::new(&mut self.opts.single_branch, "Only this branch (single branch)"),
                    );
                });
                ui.checkbox(&mut self.opts.recurse, "Include submodules (--recurse-submodules)");
                ui.checkbox(
                    &mut self.opts.partial,
                    "Partial clone — download file contents when needed (--filter=blob:none)",
                );
                ui.checkbox(&mut self.opts.sparse, "Sparse checkout — only some folders");
                if self.opts.sparse {
                    ui.indent("clone_sparse", |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.opts.sparse_dirs)
                                .hint_text("One folder per line, e.g.\npackages/web\ndocs")
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        );
                        ui.label(
                            RichText::new("Files in the root folder are always checked out. Change it later: Repository → Sparse checkout…")
                                .small()
                                .color(p.faint),
                        );
                    });
                }
                ui.add_space(4.0);
                let cmd = clone_args(
                    if url_t.is_empty() { "<url>" } else { url_t },
                    "<folder>",
                    &self.opts,
                )
                .into_iter()
                .filter(|a| a != "--progress" && a != "--")
                .collect::<Vec<_>>()
                .join(" ");
                ui.label(RichText::new(format!("git {cmd}")).monospace().small().color(p.faint));
            });
        if header.header_response.clicked() {
            self.open = !self.open;
        }
    }
}

// ---------------------------------------------------------------------------
// Sparse checkout / shallow of an existing repository
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SparseInfo {
    pub enabled: bool,
    pub cone: bool,
    /// Folders checked out with everything inside (cone mode).
    pub dirs: Vec<String>,
    /// The raw patterns (non-cone mode).
    pub patterns: Vec<String>,
}

/// Folders from a cone-mode `info/sparse-checkout`: `/a/` lines not followed by `!/a/*/`
/// (those are parents of deeper folders). None when it isn't cone-shaped.
pub fn cone_dirs(text: &str) -> Option<Vec<String>> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let mut dirs = Vec::new();
    for l in &lines {
        match *l {
            "/*" | "!/*/" => continue,
            l if l.starts_with("!/") && l.ends_with("/*/") => continue,
            l if l.starts_with('/') && l.ends_with('/') && l.len() > 2 => {
                let d = &l[1..l.len() - 1];
                if !lines.contains(&format!("!/{d}/*/").as_str()) {
                    dirs.push(unescape(d));
                }
            }
            _ => return None,
        }
    }
    Some(dirs)
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(n) = chars.next() {
                out.push(n);
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Is `repo` sparse (and how)?
pub fn read(repo: &Repository) -> SparseInfo {
    let cfg = repo.config().ok();
    let flag = |k: &str| {
        cfg.as_ref()
            .and_then(|c| c.get_bool(k).ok())
            .unwrap_or(false)
    };
    let mut info = SparseInfo {
        enabled: flag("core.sparseCheckout"),
        cone: flag("core.sparseCheckoutCone"),
        ..Default::default()
    };
    if !info.enabled {
        return info;
    }
    let text = std::fs::read_to_string(repo.path().join("info").join("sparse-checkout"))
        .unwrap_or_default();
    info.patterns = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(String::from)
        .collect();
    match cone_dirs(&text) {
        Some(d) => {
            info.dirs = d;
            // older git wrote cone patterns without the config flag
            info.cone = true;
        }
        None => info.cone = false,
    }
    info
}

/// Top-level folders in HEAD's tree (for the sparse checkout picker).
pub fn top_dirs(repo: &Repository) -> Vec<String> {
    let Some(tree) = repo.head().ok().and_then(|h| h.peel_to_tree().ok()) else {
        return Vec::new();
    };
    let mut v: Vec<String> = tree
        .iter()
        .filter(|e| e.kind() == Some(git2::ObjectType::Tree))
        .filter_map(|e| e.name().ok().map(String::from))
        .collect();
    v.sort_by_key(|s| s.to_lowercase());
    v
}

#[derive(Debug, Clone, PartialEq)]
pub enum SparseOp {
    /// `sparse-checkout set --cone` with these folders (turns it on if needed).
    Set(Vec<String>),
    /// Check out every file again.
    Disable,
    /// `fetch --unshallow`: the rest of the history of a shallow clone.
    Unshallow,
}

impl SparseOp {
    pub fn title(&self) -> String {
        match self {
            SparseOp::Set(d) => match d.len() {
                0 => "Sparse checkout: root files only".into(),
                1 => format!("Sparse checkout: {}", d[0]),
                n => format!("Sparse checkout: {n} folders"),
            },
            SparseOp::Disable => "Turn off sparse checkout".into(),
            SparseOp::Unshallow => "Fetch full history".into(),
        }
    }

    pub fn run(&self, dir: &Path) -> CmdOutput {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        let (args, input): (Vec<String>, Option<Vec<u8>>) = match self {
            // folders on stdin: no quoting trouble, and a folder named "-x" isn't an option
            SparseOp::Set(dirs) => (
                s(&["sparse-checkout", "set", "--cone", "--stdin"]),
                Some(
                    dirs.iter()
                        .map(|d| format!("{d}\n"))
                        .collect::<String>()
                        .into_bytes(),
                ),
            ),
            SparseOp::Disable => (s(&["sparse-checkout", "disable"]), None),
            SparseOp::Unshallow => (s(&["fetch", "--unshallow", "--tags"]), None),
        };
        let out = crate::git::run_git(dir, &args, input.as_deref());
        CmdOutput {
            ok: out.ok,
            text: format!("$ git {}\n{}", args.join(" "), out.text)
                .trim_end()
                .to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::submodule::tests::{commit, git, init, url};
    use std::fs;

    #[test]
    fn ls_remote_parsing() {
        let text = "ref: refs/heads/main\tHEAD\n\
            1111111111111111111111111111111111111111\tHEAD\n\
            2222222222222222222222222222222222222222\trefs/heads/dev\n\
            1111111111111111111111111111111111111111\trefs/heads/main\n\
            3333333333333333333333333333333333333333\trefs/heads/feature/x\n\
            4444444444444444444444444444444444444444\trefs/tags/v1\n";
        let (head, b) = parse_ls_remote(text);
        assert_eq!(head.as_deref(), Some("main"));
        assert_eq!(b, vec!["main", "dev", "feature/x"]);
        assert_eq!(parse_ls_remote(""), (None, vec![]));
    }

    #[test]
    fn clone_arguments() {
        let o = CloneOpts::default();
        let pre = test_prefix().len();
        assert_eq!(
            &clone_args("u", "n", &o)[pre..],
            ["clone", "--progress", "--", "u", "n"]
        );
        let o = CloneOpts {
            branch: "dev".into(),
            shallow: true,
            depth: 5,
            single_branch: false,
            recurse: true,
            partial: true,
            sparse: true,
            sparse_dirs: "docs, src/\n\ndocs".into(),
        };
        assert_eq!(
            &clone_args("u", "n", &o)[pre..],
            [
                "clone",
                "--progress",
                "--branch",
                "dev",
                "--depth=5",
                "--no-single-branch",
                "--recurse-submodules",
                "--shallow-submodules",
                "--filter=blob:none",
                "--sparse",
                "--",
                "u",
                "n"
            ]
        );
        assert_eq!(o.dirs(), vec!["docs", "src"]);
        let o = CloneOpts {
            branch: "dev".into(),
            ..Default::default()
        };
        assert!(clone_args("u", "n", &o).contains(&"--single-branch".to_string()));
    }

    #[test]
    fn cone_patterns() {
        let text = "/*\n!/*/\n/a/\n/b/\n!/b/*/\n/b/c/\n/with\\ space/\n";
        assert_eq!(cone_dirs(text).unwrap(), vec!["a", "b/c", "with space"]);
        assert_eq!(cone_dirs("/*\n!/*/\n").unwrap(), Vec::<String>::new());
        assert!(cone_dirs("*.txt\n").is_none());
    }

    fn remote_with_dirs() -> (tempfile::TempDir, std::path::PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src repo");
        fs::create_dir_all(&src).unwrap();
        init(&src);
        commit(&src, "README.md", "hi\n", "one");
        commit(&src, "docs/guide.md", "guide\n", "two");
        commit(&src, "web/app.js", "app\n", "three");
        commit(&src, "api/main.go", "go\n", "four");
        git(&src, &["branch", "dev"]);
        (t, src)
    }

    #[test]
    fn shallow_sparse_partial_clone_then_widen() {
        let (t, src) = remote_with_dirs();
        let o = CloneOpts {
            branch: "main".into(),
            shallow: true,
            depth: 1,
            partial: true,
            sparse: true,
            sparse_dirs: "docs".into(),
            ..Default::default()
        };
        let out = clone(&url(&src), t.path(), "copy", &o);
        assert!(out.ok, "{}", out.text);
        let d = t.path().join("copy");
        assert!(d.join("README.md").is_file());
        assert!(d.join("docs/guide.md").is_file());
        assert!(!d.join("web").exists());
        let repo = Repository::open(&d).unwrap();
        assert!(repo.is_shallow());
        let info = read(&repo);
        assert!(info.enabled && info.cone, "{info:?}");
        assert_eq!(info.dirs, vec!["docs"]);
        assert_eq!(top_dirs(&repo), vec!["api", "docs", "web"]);
        // single branch: only main came along
        assert!(repo.find_reference("refs/remotes/origin/dev").is_err());

        // more folders
        let out = crate::git::Op::Sparse(SparseOp::Set(vec!["docs".into(), "web".into()])).run(&d);
        assert!(out.ok, "{}", out.text);
        assert!(d.join("web/app.js").is_file());
        assert_eq!(read(&repo).dirs, vec!["docs", "web"]);

        // full history
        let out = crate::git::Op::Sparse(SparseOp::Unshallow).run(&d);
        assert!(out.ok, "{}", out.text);
        assert!(!Repository::open(&d).unwrap().is_shallow());

        // everything again
        let out = crate::git::Op::Sparse(SparseOp::Disable).run(&d);
        assert!(out.ok, "{}", out.text);
        assert!(d.join("api/main.go").is_file());
        assert!(!read(&Repository::open(&d).unwrap()).enabled);
    }

    #[test]
    fn clone_recursive_with_submodules() {
        let (t, _sub, sup) = crate::submodule::tests::fixture();
        let o = CloneOpts {
            recurse: true,
            ..Default::default()
        };
        let out = clone(&url(&sup), t.path(), "full", &o);
        assert!(out.ok, "{}", out.text);
        assert!(t.path().join("full/libs/ui/button.txt").is_file());
    }

    #[test]
    fn ls_remote_local_repo() {
        let (_t, src) = remote_with_dirs();
        let (head, b) = ls_remote(&url(&src), true).unwrap();
        assert_eq!(head.as_deref(), Some("main"));
        assert_eq!(b, vec!["main", "dev"]);
        assert!(ls_remote("-oops", true).is_err());
    }

    #[test]
    fn failed_clone_reports() {
        let t = tempfile::tempdir().unwrap();
        let out = clone(
            &url(&t.path().join("nope")),
            t.path(),
            "x",
            &CloneOpts::default(),
        );
        assert!(!out.ok);
        assert!(out.text.starts_with("$ git"), "{}", out.text);
    }
}
