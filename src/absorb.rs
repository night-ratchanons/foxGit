//! Absorb (Changes → Staged files → Absorb…), like `git absorb` / GitButler: each staged hunk
//! goes into the commit of yours that last touched its lines — libgit2 blame of the hunk's
//! pre-image lines (an insertion: the lines around it) — but only when exactly one of your
//! commits owns them; everything else stays staged. "Yours" = HEAD's commits since its
//! upstream, or since the default branch (at most 50, never past a merge: `rewrite::line`).
//!
//! Apply (`Op::Absorb` → `run`): one `fixup! <sha>` commit per target, built with plumbing on
//! the real index (`read-tree` / `hash-object --no-filters` / `update-index --index-info` /
//! `write-tree` / `commit-tree`; the work tree is never touched), `update-ref -m "absorb: …"`,
//! the index put back to everything staged, then `git rebase -i --autosquash --autostash`.
//! If the rebase stops on a conflict it is aborted and everything is put back as it was.
//! Undo (`undo::plan`) recognises the `absorb:` reflog entry before the rebase and goes back
//! with `reset --soft` (the absorbed changes staged again).

use crate::app::{Action, Dialog, RepoTab};
use crate::git::{run_git, CmdOutput, Op};
use crate::theme;
use eframe::egui;
use egui::{vec2, RichText};
use git2::{Delta, DiffOptions, Oid, Repository};
use std::path::Path;
use std::sync::mpsc::{channel, Receiver};

/// At most this many of HEAD's own commits are candidates.
const MAX_COMMITS: usize = 50;
/// Without an upstream or a default branch: the last few commits.
const FALLBACK_COMMITS: usize = 10;

/// HEAD's lines `old_start .. old_start + old_lines` (1-based) are replaced by a hunk; who
/// owns them? An insertion (`old_lines == 0`, after line `old_start`) goes by the lines around
/// it. `owner(line)` = the commit that last changed it; only `candidates` can be targets.
pub fn assign(
    old_start: u32,
    old_lines: u32,
    total: u32,
    owner: impl Fn(u32) -> Option<Oid>,
    candidates: &[Oid],
) -> Result<Oid, String> {
    let lines: Vec<u32> = if old_lines > 0 {
        (old_start..old_start + old_lines).collect()
    } else {
        [old_start, old_start + 1]
            .into_iter()
            .filter(|&n| n >= 1 && n <= total)
            .collect()
    };
    if lines.is_empty() {
        return Err("No lines around it to go by".into());
    }
    let mut owners: Vec<Option<Oid>> = lines.iter().map(|&n| owner(n)).collect();
    owners.dedup();
    match owners.as_slice() {
        [Some(o)] if candidates.contains(o) => Ok(*o),
        [_] => Err("Last changed before your own commits".into()),
        _ if old_lines == 0 => Err("Added between lines of different commits".into()),
        _ => Err("Touches lines of several commits".into()),
    }
}

/// `old` with each hunk's lines replaced: `(old_start, old_lines, new bytes)`, sorted, not
/// overlapping (zero-context hunks of one diff). Byte-exact: line endings are kept.
pub fn splice(old: &[u8], hunks: &[(u32, u32, &[u8])]) -> Vec<u8> {
    let lines: Vec<&[u8]> = old.split_inclusive(|&b| b == b'\n').collect();
    let mut out = Vec::with_capacity(old.len());
    let mut next = 0usize;
    for &(start, n, new) in hunks {
        // an insertion goes after line `start`; a change replaces lines from `start`
        let from = if n == 0 {
            start as usize
        } else {
            start as usize - 1
        };
        let from = from.min(lines.len()).max(next);
        for l in &lines[next..from] {
            out.extend_from_slice(l);
        }
        out.extend_from_slice(new);
        next = (from + n as usize).min(lines.len());
    }
    for l in &lines[next..] {
        out.extend_from_slice(l);
    }
    out
}

/// One staged change: a zero-context hunk of HEAD → index, or a whole file.
#[derive(Clone, Debug)]
pub struct Hunk {
    pub path: String,
    /// Index into `Analysis::files` (`None` = a whole file that stays staged).
    file: Option<usize>,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    new: Vec<u8>,
    pub added: usize,
    pub removed: usize,
    pub preview: String,
    /// The commit it goes into, or why it stays staged.
    pub target: Result<Oid, String>,
    pub on: bool,
}

#[derive(Clone, Debug)]
struct FileData {
    path: String,
    mode: u32,
    head: Vec<u8>,
    index_id: Oid,
}

#[derive(Clone, Debug)]
pub struct Cand {
    pub oid: Oid,
    pub subject: String,
    pub pushed: bool,
}

#[derive(Clone, Debug)]
pub struct Analysis {
    head: Oid,
    /// "since origin/main" …
    pub since: String,
    /// Newest first.
    pub cands: Vec<Cand>,
    files: Vec<FileData>,
    pub hunks: Vec<Hunk>,
    /// HEAD's line (newest first) and the parent of its oldest row, for the rebase base.
    line: Vec<Oid>,
    below: Option<Oid>,
}

/// Where HEAD's own commits start: upstream, else the default branch (merge-base with it).
fn base_of(repo: &Repository, head: Oid) -> (Option<Oid>, String) {
    let upstream = repo
        .head()
        .ok()
        .filter(|h| h.is_branch())
        .and_then(|h| h.shorthand().ok().map(String::from))
        .and_then(|b| repo.find_branch(&b, git2::BranchType::Local).ok())
        .and_then(|b| b.upstream().ok())
        .and_then(|u| {
            let name = u.name().ok().flatten().map(String::from)?;
            Some((u.get().target()?, name))
        });
    let current = repo
        .head()
        .ok()
        .and_then(|h| h.shorthand().ok().map(String::from));
    let default = || {
        let mut names: Vec<String> = Vec::new();
        let remotes = repo.remotes().ok();
        let mut rs: Vec<String> = remotes
            .iter()
            .flat_map(|r| r.iter().flatten().flatten().map(String::from))
            .collect();
        rs.sort_by_key(|r| r != "origin");
        for r in &rs {
            for b in ["HEAD", "main", "master"] {
                names.push(format!("refs/remotes/{r}/{b}"));
            }
        }
        for b in ["main", "master"] {
            if current.as_deref() != Some(b) {
                names.push(format!("refs/heads/{b}"));
            }
        }
        names.iter().find_map(|n| {
            let r = repo.find_reference(n).ok()?.resolve().ok()?;
            let short = r.shorthand().ok().map(String::from).unwrap_or_default();
            Some((r.target()?, short))
        })
    };
    match upstream.or_else(default) {
        Some((tip, name)) => match repo.merge_base(tip, head) {
            Ok(mb) => (Some(mb), format!("since {name}")),
            Err(_) => (None, String::new()),
        },
        None => (None, String::new()),
    }
}

fn first_line(m: &str) -> String {
    m.lines().next().unwrap_or("").trim().to_string()
}

/// Work out where each staged hunk goes (runs on a thread: blame can take a moment).
pub fn analyze(path: &Path) -> Result<Analysis, String> {
    let e = |e: git2::Error| e.message().to_string();
    let repo = Repository::open(path).map_err(e)?;
    if let Some(b) = crate::rewrite::blocked(&repo) {
        return Err(b);
    }
    let head = repo.head().and_then(|h| h.peel_to_commit()).map_err(e)?;
    let line = crate::rewrite::line(&repo, crate::rewrite::MAX_LINE)?;
    let (base, mut since) = base_of(&repo, head.id());
    let mut cands = Vec::new();
    for (i, r) in line.rows.iter().enumerate() {
        let stop = match base {
            Some(b) => r.oid == b || repo.graph_descendant_of(b, r.oid).unwrap_or(false),
            None => i >= FALLBACK_COMMITS,
        };
        if stop || cands.len() >= MAX_COMMITS {
            break;
        }
        cands.push(Cand {
            oid: r.oid,
            subject: first_line(&r.message),
            pushed: line.is_pushed(r.oid),
        });
    }
    if base.is_none() {
        since = format!("the last {} commits (no upstream)", cands.len());
    }
    if cands.is_empty() {
        return Err(if line.rows.is_empty() {
            "HEAD is a merge commit — there are no commits of yours after it to absorb into".into()
        } else {
            format!("HEAD has no commits of its own {since} to absorb into")
        });
    }
    let ids: Vec<Oid> = cands.iter().map(|c| c.oid).collect();
    // blame stops at the parent of the oldest candidate (older lines aren't ours anyway)
    let oldest = line
        .rows
        .get(cands.len())
        .map(|r| r.oid)
        .or(if cands.len() == line.rows.len() {
            line.below
        } else {
            None
        });
    let tree = head.tree().map_err(e)?;
    let mut opts = DiffOptions::new();
    opts.context_lines(0).interhunk_lines(0);
    let diff = repo
        .diff_tree_to_index(Some(&tree), None, Some(&mut opts))
        .map_err(e)?;
    let mut files = Vec::new();
    let mut hunks = Vec::new();
    for idx in 0..diff.deltas().len() {
        let Some(delta) = diff.get_delta(idx) else {
            continue;
        };
        let raw_path = delta.new_file().path().or(delta.old_file().path());
        let path = raw_path
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let whole = |reason: &str| Hunk {
            path: path.clone(),
            file: None,
            old_start: 0,
            old_lines: 0,
            new_start: 0,
            new: Vec::new(),
            added: 0,
            removed: 0,
            preview: String::new(),
            target: Err(reason.to_string()),
            on: false,
        };
        let reason = match delta.status() {
            Delta::Modified => None,
            Delta::Added => Some("New file — nothing to absorb into"),
            Delta::Deleted => Some("Deleted file"),
            Delta::Renamed | Delta::Copied => Some("Renamed file"),
            Delta::Typechange => Some("File type changed"),
            _ => Some("Can't be absorbed"),
        }
        .or_else(|| {
            raw_path
                .and_then(|p| p.to_str())
                .is_none()
                .then_some("Path isn't UTF-8")
        })
        .or_else(|| {
            (delta.old_file().mode() != delta.new_file().mode()).then_some("File mode changed")
        })
        .or_else(|| (delta.new_file().mode() == git2::FileMode::Commit).then_some("Submodule"));
        if let Some(r) = reason {
            hunks.push(whole(r));
            continue;
        }
        let Some(patch) = git2::Patch::from_diff(&diff, idx).map_err(e)? else {
            continue;
        };
        if patch.delta().flags().is_binary() {
            hunks.push(whole("Binary file"));
            continue;
        }
        let head_blob = repo
            .find_blob(delta.old_file().id())
            .map_err(e)?
            .content()
            .to_vec();
        let total = head_blob.split_inclusive(|&b| b == b'\n').count() as u32;
        let mut bo = git2::BlameOptions::new();
        bo.newest_commit(head.id()).first_parent(true);
        if let Some(o) = oldest {
            bo.oldest_commit(o);
        }
        let blame = repo.blame_file(Path::new(&path), Some(&mut bo));
        let fi = files.len();
        files.push(FileData {
            path: path.clone(),
            mode: u32::from(delta.new_file().mode()),
            head: head_blob,
            index_id: delta.new_file().id(),
        });
        for h in 0..patch.num_hunks() {
            let (dh, n) = patch.hunk(h).map_err(e)?;
            let (mut new, mut added, mut removed, mut preview) = (Vec::new(), 0, 0, None);
            for l in 0..n {
                let dl = patch.line_in_hunk(h, l).map_err(e)?;
                match dl.origin() {
                    '+' => {
                        new.extend_from_slice(dl.content());
                        added += 1;
                    }
                    '-' => removed += 1,
                    _ => continue,
                }
                if preview.is_none() {
                    let t = String::from_utf8_lossy(dl.content()).trim().to_string();
                    if !t.is_empty() {
                        preview = Some(format!("{}{t}", dl.origin()));
                    }
                }
            }
            let target = match &blame {
                Ok(b) => assign(
                    dh.old_start(),
                    dh.old_lines(),
                    total,
                    |n| b.get_line(n as usize).map(|h| h.final_commit_id()),
                    &ids,
                ),
                Err(err) => Err(format!("No blame: {}", err.message())),
            };
            hunks.push(Hunk {
                path: path.clone(),
                file: Some(fi),
                old_start: dh.old_start(),
                old_lines: dh.old_lines(),
                new_start: dh.new_start(),
                new,
                added,
                removed,
                preview: preview.unwrap_or_default(),
                on: target.is_ok(),
                target,
            });
        }
    }
    if hunks.is_empty() {
        return Err("Nothing is staged".into());
    }
    Ok(Analysis {
        head: head.id(),
        since,
        cands,
        files,
        hunks,
        line: line.rows.iter().map(|r| r.oid).collect(),
        below: line.below,
    })
}

/// What `Op::Absorb` does: fixup commits for these groups, then the autosquash rebase.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// HEAD when the plan was made.
    pub head: String,
    /// Rebase base: parent of the oldest target, or `--root`.
    pub base: String,
    /// Oldest target first.
    pub groups: Vec<Group>,
    /// Index entries the plan was made from: (path, blob) — a changed index means a stale plan.
    pub index: Vec<(String, String)>,
    pub hunks: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub target: String,
    /// Whole new contents (path, mode, bytes): HEAD's file with the hunks of this and the
    /// earlier groups.
    pub files: Vec<(String, u32, Vec<u8>)>,
}

impl Analysis {
    fn pos(&self, oid: Oid) -> usize {
        self.line.iter().position(|o| *o == oid).unwrap_or(0)
    }

    /// The ticked hunks as a plan.
    pub fn plan(&self) -> Result<Plan, String> {
        let on: Vec<&Hunk> = self
            .hunks
            .iter()
            .filter(|h| h.on && h.target.is_ok() && h.file.is_some())
            .collect();
        if on.is_empty() {
            return Err("No change is ticked".into());
        }
        let mut targets: Vec<Oid> = on.iter().filter_map(|h| h.target.clone().ok()).collect();
        // oldest first = highest position in the newest-first line
        targets.sort_by_key(|t| std::cmp::Reverse(self.pos(*t)));
        targets.dedup();
        let rank = |t: &Oid| targets.iter().position(|x| x == t).unwrap_or(usize::MAX);
        let mut groups = Vec::new();
        for (g, t) in targets.iter().enumerate() {
            let mut files: Vec<usize> = on
                .iter()
                .filter(|h| h.target.as_ref().ok() == Some(t))
                .filter_map(|h| h.file)
                .collect();
            files.dedup();
            let writes = files
                .into_iter()
                .map(|fi| {
                    let f = &self.files[fi];
                    let mut hs: Vec<&Hunk> = on
                        .iter()
                        .copied()
                        .filter(|h| h.file == Some(fi))
                        .filter(|h| h.target.as_ref().is_ok_and(|x| rank(x) <= g))
                        .collect();
                    hs.sort_by_key(|h| h.old_start);
                    let parts: Vec<(u32, u32, &[u8])> = hs
                        .iter()
                        .map(|h| (h.old_start, h.old_lines, h.new.as_slice()))
                        .collect();
                    (f.path.clone(), f.mode, splice(&f.head, &parts))
                })
                .collect();
            groups.push(Group {
                target: t.to_string(),
                files: writes,
            });
        }
        let oldest = self.pos(targets[0]);
        let base = match self.line.get(oldest + 1) {
            Some(p) => p.to_string(),
            None => self
                .below
                .map(|b| b.to_string())
                .unwrap_or_else(|| "--root".into()),
        };
        Ok(Plan {
            head: self.head.to_string(),
            base,
            groups,
            index: self
                .files
                .iter()
                .map(|f| (f.path.clone(), f.index_id.to_string()))
                .collect(),
            hunks: on.len(),
        })
    }

    fn pushed_targets(&self) -> bool {
        self.hunks
            .iter()
            .filter(|h| h.on)
            .filter_map(|h| h.target.as_ref().ok())
            .any(|t| self.cands.iter().any(|c| c.oid == *t && c.pushed))
    }
}

/// Run a plan (`Op::Absorb`). Returns the commands run with their output.
pub fn run(dir: &Path, plan: &Plan) -> CmdOutput {
    let mut log = String::new();
    let result = apply(dir, plan, &mut log);
    if let Err(e) = &result {
        log.push_str(e);
    }
    CmdOutput {
        ok: result.is_ok(),
        text: log.trim_end().to_string(),
    }
}

fn git(
    dir: &Path,
    log: &mut String,
    args: &[&str],
    input: Option<&[u8]>,
) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    // plumbing chatter (blob / tree ids) stays out of the log
    let quiet = matches!(
        args.first().map(String::as_str),
        Some("hash-object" | "update-index" | "write-tree" | "read-tree" | "commit-tree")
    );
    if !quiet {
        log.push_str(&format!("$ git {}\n", args.join(" ")));
    }
    let out = run_git(dir, &args, input);
    if (!quiet || !out.ok) && !out.text.is_empty() {
        log.push_str(&out.text);
        log.push('\n');
    }
    if out.ok {
        Ok(out.text.trim().to_string())
    } else {
        Err(format!("git {} failed", args.join(" ")))
    }
}

fn apply(dir: &Path, plan: &Plan, log: &mut String) -> Result<(), String> {
    let e = |e: git2::Error| e.message().to_string();
    {
        let repo = Repository::open(dir).map_err(e)?;
        if let Some(b) = crate::rewrite::blocked(&repo) {
            return Err(b);
        }
        let head = repo.head().ok().and_then(|h| h.target());
        let index = repo.index().map_err(e)?;
        let same = plan.index.iter().all(|(p, id)| {
            index
                .get_path(Path::new(p), 0)
                .is_some_and(|en| en.id.to_string() == *id)
        });
        if head.map(|h| h.to_string()).as_deref() != Some(plan.head.as_str()) || !same {
            return Err(
                "HEAD or the staged changes changed since the plan was made — open Absorb again"
                    .into(),
            );
        }
    }
    let full = git(dir, log, &["write-tree"], None)?;
    let mut tree = git(
        dir,
        log,
        &["rev-parse", &format!("{}^{{tree}}", plan.head)],
        None,
    )?;
    let mut tip = plan.head.clone();
    let commits = (|| -> Result<(), String> {
        for g in &plan.groups {
            git(dir, log, &["read-tree", "--reset", &tree], None)?;
            let mut info = Vec::new();
            for (path, mode, content) in &g.files {
                let blob = git(
                    dir,
                    log,
                    &["hash-object", "-w", "--no-filters", "--stdin"],
                    Some(content),
                )?;
                info.extend_from_slice(format!("{mode:o} {blob}\t{path}").as_bytes());
                info.push(0);
            }
            git(
                dir,
                log,
                &["update-index", "-z", "--index-info"],
                Some(&info),
            )?;
            tree = git(dir, log, &["write-tree"], None)?;
            tip = git(
                dir,
                log,
                &[
                    "commit-tree",
                    "--no-gpg-sign",
                    &tree,
                    "-p",
                    &tip,
                    "-m",
                    &format!("fixup! {}", g.target),
                ],
                None,
            )?;
        }
        let n = plan.groups.len();
        let msg = format!(
            "absorb: {} change{} into {n} commit{}",
            plan.hunks,
            if plan.hunks == 1 { "" } else { "s" },
            if n == 1 { "" } else { "s" }
        );
        git(
            dir,
            log,
            &["update-ref", "-m", &msg, "HEAD", &tip, &plan.head],
            None,
        )?;
        Ok(())
    })();
    // everything staged again (relative to the fixups: only what wasn't absorbed)
    let restored = git(dir, log, &["read-tree", "--reset", &full], None);
    commits?;
    restored?;
    let rebase = git(
        dir,
        log,
        &[
            "-c",
            "sequence.editor=true",
            "rebase",
            "-i",
            "--autosquash",
            "--autostash",
            &plan.base,
        ],
        None,
    );
    if rebase.is_err() {
        // stopped (a conflict): put everything back as it was
        let rebasing = Repository::open(dir)
            .map(|r| r.state() != git2::RepositoryState::Clean)
            .unwrap_or(false);
        if rebasing {
            git(dir, log, &["rebase", "--abort"], None)?;
        }
        git(dir, log, &["reset", "-q", "--soft", &plan.head], None)?;
        git(dir, log, &["read-tree", "--reset", &full], None)?;
        return Err(
            "The changes don't apply cleanly to the commits after their targets — absorb was \
             undone, nothing changed. Commit them normally or use Interactive rebase."
                .into(),
        );
    }
    // the autostash brings what wasn't absorbed back unstaged: stage it again
    let now = git(dir, log, &["rev-parse", "HEAD^{tree}"], None)?;
    if now == tree {
        git(dir, log, &["read-tree", "--reset", &full], None)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// UI: the Staged header button and the plan window
// ---------------------------------------------------------------------------

pub enum Absorb {
    Loading(Receiver<Result<Analysis, String>>),
    Ready(Box<Analysis>),
    Failed(String),
}

/// "Absorb…" in the Staged files header (one call from `views::file_status_view`).
pub fn header_button(ui: &mut egui::Ui, tab: &mut RepoTab) {
    let why = crate::rewrite::blocked(&tab.repo.repo).or_else(|| {
        tab.repo
            .is_head_unborn()
            .then(|| "Make a first commit first".to_string())
    });
    let r = ui
        .add_enabled(
            why.is_none() && !tab.status.staged.is_empty() && tab.absorb.is_none(),
            egui::Button::new("Absorb…"),
        )
        .on_hover_text(
            "Absorb into commits: each staged change goes into the commit of yours that last \
             touched those lines (fixup + autosquash). The rest stays staged.",
        );
    let r = match &why {
        Some(w) => r.on_disabled_hover_text(w),
        None => r,
    };
    if r.clicked() {
        start(tab, ui.ctx());
    }
}

fn start(tab: &mut RepoTab, ctx: &egui::Context) {
    let (tx, rx) = channel();
    let (dir, ctx) = (tab.path.clone(), ctx.clone());
    std::thread::spawn(move || {
        let _ = tx.send(analyze(&dir));
        ctx.request_repaint();
    });
    tab.absorb = Some(Absorb::Loading(rx));
}

/// The plan window of the active tab.
pub fn window(ctx: &egui::Context, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    if let Some(Absorb::Loading(rx)) = &tab.absorb {
        if let Ok(r) = rx.try_recv() {
            tab.absorb = Some(match r {
                Ok(a) => Absorb::Ready(Box::new(a)),
                Err(e) => Absorb::Failed(e),
            });
        }
    }
    let Some(st) = &mut tab.absorb else {
        return;
    };
    let p = theme::palette(ctx.global_style().visuals.dark_mode);
    let mut close = false;
    let mut go = None;
    egui::Modal::new(egui::Id::unique("absorb_plan")).show(ctx, |ui| {
        ui.set_width(780.0);
        ui.heading("Absorb staged changes");
        ui.add_space(2.0);
        ui.label(
            RichText::new(
                "Each staged change goes into the commit of yours that last touched those lines \
                 (fixup! commits, then an autosquash rebase). Changes without exactly one such \
                 commit stay staged.",
            )
            .small()
            .color(p.subtext),
        );
        ui.add_space(8.0);
        match st {
            Absorb::Loading(_) => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    ui.label(RichText::new("Looking at who changed those lines…").color(p.subtext));
                });
            }
            Absorb::Failed(e) => {
                ui.label(RichText::new(e.as_str()).color(p.orange));
            }
            Absorb::Ready(a) => {
                plan_list(ui, a, p);
                let ticked = a.hunks.iter().filter(|h| h.on && h.target.is_ok()).count();
                let targets = {
                    let mut t: Vec<Oid> = a
                        .hunks
                        .iter()
                        .filter(|h| h.on)
                        .filter_map(|h| h.target.clone().ok())
                        .collect();
                    t.sort();
                    t.dedup();
                    t.len()
                };
                let stay = a.hunks.len() - ticked;
                ui.add_space(6.0);
                let nc = a.cands.len();
                let looking = if a.since.starts_with("the last") {
                    format!("Looking at your last {nc} commits (no upstream).")
                } else {
                    format!(
                        "Looking at {nc} commit{} {}.",
                        if nc == 1 { "" } else { "s" },
                        a.since
                    )
                };
                ui.label(
                    RichText::new(format!(
                        "{looking} {stay} change{} stay{} staged. {} undoes it.",
                        if stay == 1 { "" } else { "s" },
                        if stay == 1 { "s" } else { "" },
                        theme::shortcut("Z"),
                    ))
                    .small()
                    .color(p.faint),
                );
                if a.pushed_targets() {
                    ui.label(
                        RichText::new(
                            "⚠ Some target commits are already on the remote — pushing \
                             afterwards needs --force (with lease).",
                        )
                        .small()
                        .color(p.orange),
                    );
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let label = if ticked == 0 {
                        "Absorb".to_string()
                    } else {
                        format!(
                            "Absorb {ticked} change{} into {targets} commit{}",
                            if ticked == 1 { "" } else { "s" },
                            if targets == 1 { "" } else { "s" }
                        )
                    };
                    if theme::primary_button(ui, &label, ticked > 0).clicked() {
                        go = Some(a.plan().map(|pl| (pl, a.pushed_targets())));
                    }
                    if ui
                        .add(egui::Button::new("Cancel").min_size(vec2(0.0, 28.0)))
                        .clicked()
                    {
                        close = true;
                    }
                });
                return;
            }
        }
        ui.add_space(10.0);
        if ui
            .add(egui::Button::new("Close").min_size(vec2(0.0, 28.0)))
            .clicked()
        {
            close = true;
        }
    });
    if ui_escape(ctx) {
        close = true;
    }
    match go {
        Some(Ok((plan, pushed))) => {
            let op = Op::Absorb(Box::new(plan));
            actions.push(if pushed {
                Action::Dialog(Dialog::Confirm {
                    title: "Rewrite pushed commits?".into(),
                    text: "Some target commits are already on the remote. Afterwards, pushing \
                           needs --force (with lease), and anyone who has them must rebase too."
                        .into(),
                    op,
                    danger: true,
                })
            } else {
                Action::Run(op)
            });
            close = true;
        }
        Some(Err(e)) => actions.push(Action::Notify(e, false)),
        None => {}
    }
    if close {
        tab.absorb = None;
    }
}

fn ui_escape(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.key_pressed(egui::Key::Escape))
}

const ROW: f32 = 26.0;

/// A left-aligned column of a plan row.
fn cell(ui: &mut egui::Ui, w: f32, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(
        vec2(w, ROW),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_width(w);
            add(ui);
        },
    );
}

fn plan_list(ui: &mut egui::Ui, a: &mut Analysis, p: &theme::Palette) {
    let n = a.hunks.len();
    let cands = a.cands.clone();
    egui::ScrollArea::vertical()
        .max_height(360.0)
        .auto_shrink([false, true])
        .show_rows(ui, ROW, n, |ui, range| {
            for i in range {
                let h = &mut a.hunks[i];
                ui.horizontal(|ui| {
                    ui.set_height(ROW);
                    let ok = h.target.is_ok();
                    ui.add_enabled(ok, egui::Checkbox::without_text(&mut h.on));
                    let loc = if h.file.is_some() {
                        let end = h.new_start + (h.added as u32).saturating_sub(1);
                        if h.added > 1 {
                            format!("{} · L{}–{end}", h.path, h.new_start)
                        } else {
                            format!("{} · L{}", h.path, h.new_start.max(h.old_start))
                        }
                    } else {
                        h.path.clone()
                    };
                    let color = if ok && h.on { p.text_strong } else { p.subtext };
                    let counts = if h.file.is_some() {
                        format!("+{} −{}", h.added, h.removed)
                    } else {
                        String::new()
                    };
                    let preview = h.preview.clone();
                    cell(ui, 250.0, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(loc).monospace().size(12.0).color(color),
                            )
                            .truncate(),
                        )
                        .on_hover_text(preview);
                    });
                    cell(ui, 64.0, |ui| {
                        ui.label(RichText::new(counts).monospace().size(11.5).color(p.faint));
                    });
                    match &h.target {
                        Ok(t) => {
                            ui.label(RichText::new("→").color(if h.on {
                                p.accent
                            } else {
                                p.faint
                            }));
                            let c = cands.iter().find(|c| c.oid == *t);
                            ui.label(
                                RichText::new(&t.to_string()[..7])
                                    .monospace()
                                    .color(p.accent_hover),
                            );
                            let subj = c.map(|c| c.subject.clone()).unwrap_or_default();
                            ui.add(
                                egui::Label::new(RichText::new(subj).color(if h.on {
                                    p.text
                                } else {
                                    p.faint
                                }))
                                .truncate(),
                            );
                            if !h.on {
                                ui.label(RichText::new("· stays staged").small().color(p.faint));
                            }
                        }
                        Err(why) => {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("stays staged — {why}"))
                                        .small()
                                        .italics()
                                        .color(p.faint),
                                )
                                .truncate(),
                            );
                        }
                    }
                });
            }
        });
}

/// Debug `FOXGIT_DEMO=absorb` (the real plan of the staged changes) / `absorbfake` (made-up
/// hunks against the newest commits, for screenshots).
#[cfg(debug_assertions)]
pub fn demo(tab: &mut RepoTab, key: &str, ctx: &egui::Context) {
    if key == "absorb" {
        start(tab, ctx);
        return;
    }
    let Ok(line) = crate::rewrite::line(&tab.repo.repo, 3) else {
        return;
    };
    let cands: Vec<Cand> = line
        .rows
        .iter()
        .map(|r| Cand {
            oid: r.oid,
            subject: first_line(&r.message),
            pushed: false,
        })
        .collect();
    let t = |i: usize| cands.get(i).map(|c| c.oid).ok_or_else(String::new);
    let h =
        |path: &str, at: u32, add: usize, rem: usize, prev: &str, target: Result<Oid, String>| {
            Hunk {
                path: path.into(),
                file: Some(0),
                old_start: at,
                old_lines: rem as u32,
                new_start: at,
                new: Vec::new(),
                added: add,
                removed: rem,
                preview: prev.into(),
                on: target.is_ok(),
                target,
            }
        };
    let mut hunks = vec![
        h("src/limits.rs", 12, 3, 1, "+let burst = 20;", t(0)),
        h("src/health.rs", 4, 1, 1, "+    status: \"ok\",", t(1)),
        h(
            "src/search.rs",
            40,
            2,
            0,
            "+    .filter(|p| p.in_stock)",
            t(2),
        ),
        h("src/search.rs", 88, 1, 1, "+    limit: 50,", t(2)),
        h(
            "src/main.rs",
            3,
            1,
            1,
            "+mod limits;",
            Err("Touches lines of several commits".into()),
        ),
        h(
            "README.md",
            1,
            2,
            0,
            "+## Setup",
            Err("Last changed before your own commits".into()),
        ),
    ];
    hunks[3].on = false;
    let mut new_file = hunks[5].clone();
    new_file.path = "src/rate.rs".into();
    new_file.file = None;
    new_file.target = Err("New file — nothing to absorb into".into());
    hunks.push(new_file);
    tab.absorb = Some(Absorb::Ready(Box::new(Analysis {
        head: line.rows.first().map(|r| r.oid).unwrap_or(Oid::ZERO_SHA1),
        since: "since origin/main".into(),
        line: cands.iter().map(|c| c.oid).collect(),
        cands,
        files: Vec::new(),
        hunks,
        below: None,
    })));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oid(b: u8) -> Oid {
        Oid::from_bytes(&[b; 20]).unwrap()
    }

    #[test]
    fn assigns_a_hunk_to_the_one_commit_owning_its_lines() {
        // lines 1-3 by A, 4-6 by B, 7-8 by an older commit (not ours)
        let owner = |n: u32| {
            Some(match n {
                1..=3 => oid(1),
                4..=6 => oid(2),
                _ => oid(9),
            })
        };
        let ours = [oid(1), oid(2)];
        assert_eq!(assign(2, 2, 8, owner, &ours), Ok(oid(1)));
        assert_eq!(assign(4, 3, 8, owner, &ours), Ok(oid(2)));
        assert!(assign(3, 2, 8, owner, &ours)
            .unwrap_err()
            .contains("several"));
        assert!(assign(7, 1, 8, owner, &ours)
            .unwrap_err()
            .contains("before"));
        // insertions go by the lines around them
        assert_eq!(assign(4, 0, 8, owner, &ours), Ok(oid(2)));
        assert!(assign(3, 0, 8, owner, &ours)
            .unwrap_err()
            .contains("between"));
        // at the very start / end only one neighbour exists
        assert_eq!(assign(0, 0, 8, owner, &ours), Ok(oid(1)));
        assert!(assign(8, 0, 8, owner, &ours).is_err());
        assert!(assign(0, 0, 0, owner, &ours).is_err());
        // unknown owner
        assert!(assign(1, 1, 8, |_| None, &ours).is_err());
    }

    #[test]
    fn splices_hunks_byte_exactly() {
        let old = b"one\r\ntwo\nthree\nfour";
        // change line 2, insert after line 3, replace the last line (no final newline)
        let out = splice(
            old,
            &[(2, 1, b"TWO\n"), (3, 0, b"3.5\n"), (4, 1, b"four\n")],
        );
        assert_eq!(out, b"one\r\nTWO\nthree\n3.5\nfour\n");
        // insert at the top, delete a line
        assert_eq!(
            splice(old, &[(0, 0, b"zero\n"), (3, 1, b"")]),
            b"zero\none\r\ntwo\nfour"
        );
        assert_eq!(splice(b"", &[(0, 0, b"new\n")]), b"new\n");
        assert_eq!(splice(old, &[]), old);
    }
}
